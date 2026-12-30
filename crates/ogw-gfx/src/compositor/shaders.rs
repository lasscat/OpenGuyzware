use bytemuck::{Pod, Zeroable};

/// 16-byte aligned uniform block uploaded to the WGSL post-effect & transition shader.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub struct PostEffectUniforms {
    /// `[kind, progress, softness, to_color_flag]`
    pub transition_params: [f32; 4],
    /// `[r, g, b, _]`
    pub transition_color: [f32; 4],
    /// `[r, g, b, alpha]`
    pub flash_rgba: [f32; 4],
    /// `[filter_kind, filter_strength, vignette_strength, aspect_ratio]`
    pub filter_params: [f32; 4],
    /// `[tint_r, tint_g, tint_b, shake_u]`
    pub tint_and_shake: [f32; 4],
    /// `[shake_v, sharpen_mode, sharpen_strength, 0]`
    pub extra: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(super) struct CompositorVertex {
    pub(super) pos: [f32; 3],
    pub(super) uv: [f32; 2],
    pub(super) color: [f32; 4],
    pub(super) alpha_threshold: f32,
}

pub(super) const MIP_BLIT_SHADER_WGSL: &str = r#"
struct MipVertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_mip(@builtin(vertex_index) vid: u32) -> MipVertexOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(2.0, 1.0),
        vec2<f32>(0.0, -1.0),
    );
    var out: MipVertexOut;
    out.pos = vec4<f32>(positions[vid], 0.0, 1.0);
    out.uv = uvs[vid];
    return out;
}

@group(0) @binding(0)
var t_mip_src: texture_2d<f32>;

@group(0) @binding(1)
var s_mip: sampler;

@fragment
fn fs_mip(in: MipVertexOut) -> @location(0) vec4<f32> {
    return textureSample(t_mip_src, s_mip, in.uv);
}
"#;

pub(super) const POST_EFFECT_SHADER_WGSL: &str = r#"
struct PostUniforms {
    transition_params: vec4<f32>, // [kind, progress, softness, to_color]
    transition_color: vec4<f32>,  // [r, g, b, _]
    flash_rgba: vec4<f32>,        // [r, g, b, alpha]
    filter_params: vec4<f32>,     // [filter_kind, strength, vignette, aspect]
    tint_and_shake: vec4<f32>,    // [tint_r, tint_g, tint_b, shake_u]
    extra: vec4<f32>,             // [shake_v, sharpen_mode, sharpen_strength, 0]
};

struct PostVertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_post(@builtin(vertex_index) vid: u32) -> PostVertexOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(2.0, 1.0),
        vec2<f32>(0.0, -1.0),
    );
    var out: PostVertexOut;
    out.pos = vec4<f32>(positions[vid], 0.0, 1.0);
    out.uv = uvs[vid];
    return out;
}

@group(0) @binding(0)
var t_curr: texture_2d<f32>;

@group(0) @binding(1)
var t_prev: texture_2d<f32>;

@group(0) @binding(2)
var s_post: sampler;

@group(0) @binding(3)
var<uniform> u_post: PostUniforms;

fn to_perceptual(rgb: vec3<f32>) -> vec3<f32> {
    return sqrt(max(rgb, vec3<f32>(0.0)));
}

fn from_perceptual(p: vec3<f32>) -> vec3<f32> {
    let c = max(p, vec3<f32>(0.0));
    return c * c;
}

@fragment
fn fs_post(in: PostVertexOut) -> @location(0) vec4<f32> {
    let shake = vec2<f32>(u_post.tint_and_shake.w, u_post.extra.x);
    let suv = clamp(in.uv + shake, vec2<f32>(0.0005, 0.0005), vec2<f32>(0.9995, 0.9995));

    var curr = textureSample(t_curr, s_post, suv);
    let sharpen_mode = u32(u_post.extra.y + 0.5);
    let sharpen_strength = clamp(u_post.extra.z, 0.0, 1.0);
    if (sharpen_mode > 0u && sharpen_strength > 0.001) {
        let dims = vec2<f32>(textureDimensions(t_curr));
        let radius = clamp(dims.y / 544.0, 1.0, 2.0);
        let step = radius / max(dims, vec2<f32>(1.0, 1.0));
        let uv_min = vec2<f32>(0.0005, 0.0005);
        let uv_max = vec2<f32>(0.9995, 0.9995);

        let c = to_perceptual(curr.rgb);
        let n = to_perceptual(textureSample(t_curr, s_post, clamp(suv + vec2<f32>(0.0, -step.y), uv_min, uv_max)).rgb);
        let s = to_perceptual(textureSample(t_curr, s_post, clamp(suv + vec2<f32>(0.0, step.y), uv_min, uv_max)).rgb);
        let e = to_perceptual(textureSample(t_curr, s_post, clamp(suv + vec2<f32>(step.x, 0.0), uv_min, uv_max)).rgb);
        let w_tap = to_perceptual(textureSample(t_curr, s_post, clamp(suv + vec2<f32>(-step.x, 0.0), uv_min, uv_max)).rgb);

        let min_cross = min(c, min(min(n, s), min(e, w_tap)));
        let max_cross = max(c, max(max(n, s), max(e, w_tap)));

        var out_p = c;
        if (sharpen_mode == 1u) {
            // Contrast-Adaptive Sharpening (CAS) in perceptual space
            let amp = sqrt(clamp(min(min_cross, vec3<f32>(1.0) - max_cross) / max(max_cross, vec3<f32>(1e-4)), vec3<f32>(0.0), vec3<f32>(1.0)));
            let w = amp * (-mix(0.04, 0.20, sharpen_strength));
            out_p = clamp((c + w * (n + s + e + w_tap)) / (1.0 + 4.0 * w), min_cross, max_cross);
        } else if (sharpen_mode == 2u) {
            // Edge-guided anime linework & color-boundary crispness (8-neighbor Sobel + high-pass)
            let nw = to_perceptual(textureSample(t_curr, s_post, clamp(suv + vec2<f32>(-step.x, -step.y), uv_min, uv_max)).rgb);
            let ne = to_perceptual(textureSample(t_curr, s_post, clamp(suv + vec2<f32>(step.x, -step.y), uv_min, uv_max)).rgb);
            let sw = to_perceptual(textureSample(t_curr, s_post, clamp(suv + vec2<f32>(-step.x, step.y), uv_min, uv_max)).rgb);
            let se = to_perceptual(textureSample(t_curr, s_post, clamp(suv + vec2<f32>(step.x, step.y), uv_min, uv_max)).rgb);

            let luma_w = vec3<f32>(0.299, 0.587, 0.114);
            let l_n = dot(n, luma_w);
            let l_s = dot(s, luma_w);
            let l_e = dot(e, luma_w);
            let l_w = dot(w_tap, luma_w);
            let l_nw = dot(nw, luma_w);
            let l_ne = dot(ne, luma_w);
            let l_sw = dot(sw, luma_w);
            let l_se = dot(se, luma_w);

            let gx = (l_ne + 2.0 * l_e + l_se) - (l_nw + 2.0 * l_w + l_sw);
            let gy = (l_sw + 2.0 * l_s + l_se) - (l_nw + 2.0 * l_n + l_ne);
            let grad = length(vec2<f32>(gx, gy));
            let edge_mask = smoothstep(0.03, 0.22, grad);

            let avg_neighbors = (n + s + e + w_tap) * 0.15 + (nw + ne + sw + se) * 0.10;
            let detail = c - avg_neighbors;
            let gain = mix(0.25, 1.15, sharpen_strength) * edge_mask;
            out_p = clamp(c + detail * gain, min_cross, max_cross);
        }
        curr = vec4<f32>(from_perceptual(out_p), curr.a);
    }

    let kind = u32(u_post.transition_params.x + 0.5);
    var prev = vec4<f32>(u_post.transition_color.rgb, 1.0);
    if (kind != 0u && u_post.transition_params.w <= 0.5) {
        prev = textureSample(t_prev, s_post, suv);
    }
    let p = clamp(u_post.transition_params.y, 0.0, 1.0);
    let soft = max(u_post.transition_params.z, 0.005);

    var mask = 1.0;
    if (kind == 1u) {
        // Smooth crossfade
        mask = p;
    } else if (kind == 2u) {
        // Horizontal wipe left-to-right
        let edge = p * (1.0 + soft * 2.0) - soft;
        mask = 1.0 - smoothstep(edge - soft, edge + soft, in.uv.x);
    } else if (kind == 3u) {
        // Horizontal wipe right-to-left
        let edge = p * (1.0 + soft * 2.0) - soft;
        mask = 1.0 - smoothstep(edge - soft, edge + soft, 1.0 - in.uv.x);
    } else if (kind == 4u) {
        // Vertical wipe top-to-bottom
        let edge = p * (1.0 + soft * 2.0) - soft;
        mask = 1.0 - smoothstep(edge - soft, edge + soft, in.uv.y);
    } else if (kind == 5u) {
        // Vertical wipe bottom-to-top
        let edge = p * (1.0 + soft * 2.0) - soft;
        mask = 1.0 - smoothstep(edge - soft, edge + soft, 1.0 - in.uv.y);
    } else if (kind == 6u) {
        // Circular iris mask (aspect-corrected around center)
        let aspect = max(u_post.filter_params.w, 0.5);
        let d = vec2<f32>((in.uv.x - 0.5) * aspect, in.uv.y - 0.5);
        let max_r = length(vec2<f32>(0.5 * aspect, 0.5)) + soft;
        let radius = p * max_r;
        mask = 1.0 - smoothstep(radius - soft, radius + soft, length(d));
    } else if (kind == 7u) {
        // Theatrical curtain mask opening symmetrically from center
        let dist = abs(in.uv.x - 0.5) * 2.0;
        let edge = p * (1.0 + soft * 2.0) - soft;
        mask = 1.0 - smoothstep(edge - soft, edge + soft, dist);
    }

    var rgb = mix(prev.rgb, curr.rgb, clamp(mask, 0.0, 1.0));

    // GPU color-grading filters (Sepia, Monochrome, Mood Tint, Flashback)
    let fkind = u32(u_post.filter_params.x + 0.5);
    let fstr = clamp(u_post.filter_params.y, 0.0, 1.0);
    if (fkind == 1u && fstr > 0.001) {
        let sepia = vec3<f32>(
            dot(rgb, vec3<f32>(0.393, 0.769, 0.189)),
            dot(rgb, vec3<f32>(0.349, 0.686, 0.168)),
            dot(rgb, vec3<f32>(0.272, 0.534, 0.131)),
        );
        rgb = mix(rgb, clamp(sepia, vec3<f32>(0.0), vec3<f32>(1.0)), fstr);
    } else if (fkind == 2u && fstr > 0.001) {
        let lum = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        rgb = mix(rgb, vec3<f32>(lum, lum, lum), fstr);
    } else if (fkind == 3u && fstr > 0.001) {
        let tinted = rgb * u_post.tint_and_shake.rgb;
        rgb = mix(rgb, clamp(tinted, vec3<f32>(0.0), vec3<f32>(1.0)), fstr);
    } else if (fkind == 4u && fstr > 0.001) {
        let lum = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let flashback = vec3<f32>(lum, lum * 0.90, lum * 0.75);
        rgb = mix(rgb, clamp(flashback, vec3<f32>(0.0), vec3<f32>(1.0)), fstr);
    }

    // Optional vignette (for blur / flashback atmosphere)
    let vig = clamp(u_post.filter_params.z, 0.0, 1.0);
    if (vig > 0.001) {
        let cdist = length((in.uv - vec2<f32>(0.5, 0.5)) * vec2<f32>(1.35, 1.15));
        let factor = 1.0 - smoothstep(0.35, 0.95, cdist) * vig * 0.65;
        rgb = rgb * factor;
    }

    // Full-screen flash blend (`OP 203`) with smooth S-curve easing and soft non-clipping lift
    let flash_a = clamp(u_post.flash_rgba.a, 0.0, 1.0);
    if (flash_a > 0.001) {
        let eased = flash_a * flash_a * (3.0 - 2.0 * flash_a);
        let flash_rgb = clamp(u_post.flash_rgba.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        let blended = mix(rgb, flash_rgb, eased);
        let soft_lift = (1.0 - blended) * flash_rgb * (eased * (1.0 - eased) * 0.6);
        rgb = clamp(blended + soft_lift, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    return vec4<f32>(rgb, 1.0);
}
"#;

pub(super) const COMPOSITOR_SHADER_WGSL: &str = r#"
struct VertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) alpha_threshold: f32,
};

struct VertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) alpha_threshold: f32,
};

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.clip_pos = vec4<f32>(in.pos, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    out.alpha_threshold = in.alpha_threshold;
    return out;
}

@group(0) @binding(0)
var t_diffuse: texture_2d<f32>;

@group(0) @binding(1)
var s_diffuse: sampler;

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let texel = textureSample(t_diffuse, s_diffuse, in.uv);
    return vec4<f32>(
        clamp(texel.rgb * in.color.rgb, vec3<f32>(0.0), vec3<f32>(1.0)),
        clamp(texel.a * in.color.a, 0.0, 1.0),
    );
}

@fragment
fn fs_opaque(in: VertexOutput) -> @location(0) vec4<f32> {
    let texel = textureSample(t_diffuse, s_diffuse, in.uv);
    return vec4<f32>(
        clamp(texel.rgb * in.color.rgb, vec3<f32>(0.0), vec3<f32>(1.0)),
        1.0,
    );
}

@fragment
fn fs_alpha_test(in: VertexOutput) -> @location(0) vec4<f32> {
    let texel = textureSample(t_diffuse, s_diffuse, in.uv);
    if (texel.a < in.alpha_threshold) {
        discard;
    }
    return vec4<f32>(
        clamp(texel.rgb * in.color.rgb, vec3<f32>(0.0), vec3<f32>(1.0)),
        clamp(in.color.a, 0.0, 1.0),
    );
}

@fragment
fn fs_multiply(in: VertexOutput) -> @location(0) vec4<f32> {
    let c = textureSample(t_diffuse, s_diffuse, in.uv) * in.color;
    let rgb = mix(vec3<f32>(1.0, 1.0, 1.0), c.rgb, c.a);
    return vec4<f32>(rgb, c.a);
}
"#;
