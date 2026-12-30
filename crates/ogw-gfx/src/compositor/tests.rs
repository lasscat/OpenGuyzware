use super::*;

#[test]
fn viewport_preserves_psp_aspect_ratio_and_inverts_coordinates() {
    let vp = ViewportRect::fit_aspect(1920, 1080);
    assert!((vp.height - 1080.0).abs() < 0.01);
    assert!(vp.offset_x > 0.0);
    assert_eq!(vp.offset_y, 0.0);

    let center_ndc = vp.virtual_to_ndc(240.0, 136.0);
    assert!(center_ndc[0].abs() < 1e-4);
    assert!(center_ndc[1].abs() < 1e-4);

    let back = vp.physical_to_virtual(vp.offset_x + vp.width * 0.5, vp.height * 0.5);
    let (vx, vy) = back.unwrap();
    assert!((vx - 240.0).abs() < 0.01);
    assert!((vy - 136.0).abs() < 0.01);

    let tall = ViewportRect::fit_aspect(800, 600);
    assert_eq!(tall.offset_x, 0.0);
    assert!(tall.offset_y > 0.0);
    assert!(tall.physical_to_virtual(400.0, 1.0).is_none());
}

#[test]
fn camera_transform_pans_and_zooms_around_center() {
    let cam = CameraTransform {
        offset_x: 10.0,
        offset_y: -5.0,
        zoom: 2.0,
    };
    let r = cam.apply_rect([0.0, 0.0, 480.0, 272.0]);
    assert!((r[2] - 960.0).abs() < 1e-4);
    assert!((r[3] - 544.0).abs() < 1e-4);
    assert!((r[0] - (-220.0)).abs() < 1e-4);
    assert!((r[1] - (-146.0)).abs() < 1e-4);
}

#[test]
fn batches_interleaved_quads_and_indexed_meshes_by_texture_and_blend_mode() {
    let vp = ViewportRect::fit_aspect(960, 544);
    let cam = CameraTransform::default();

    let mesh_a = MeshCommand {
        texture: TextureRef::Cached("tex0".into()),
        positions: vec![[0.0, 0.0], [100.0, 0.0], [50.0, 100.0]],
        depths: None,
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
        indices: vec![0, 1, 2],
        color: [1.0, 1.0, 1.0, 1.0],
        blend_mode: BlendMode::Alpha,
        transform: MeshTransform {
            pivot: [50.0, 50.0],
            scale: [2.0, 2.0],
            translate: [240.0, 136.0],
        },
        apply_camera: true,
        depth_test: false,
        depth_write: false,
        cull_backface: false,
    };
    let mut mesh_b = mesh_a.clone();
    mesh_b.blend_mode = BlendMode::Alpha; // merges with mesh_a!
    let mut mesh_c = mesh_a.clone();
    mesh_c.blend_mode = BlendMode::Additive; // starts new batch!
    let mesh_3d = MeshCommand::projected_3d(
        "tex0",
        vec![[100.0, 50.0], [200.0, 50.0], [150.0, 150.0]],
        vec![0.2, 0.4, 0.6],
        vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
        vec![0, 1, 2],
        [1.0, 1.0, 1.0, 1.0],
        true,
        true,
        true,
        false,
    );

    let commands = vec![
        DrawCommand::Quad(QuadCommand::solid_hud(
            [0.0, 0.0, 480.0, 272.0],
            [0.1, 0.1, 0.1, 1.0],
        )),
        DrawCommand::Mesh(mesh_a),
        DrawCommand::Mesh(mesh_b),
        DrawCommand::Mesh(mesh_c),
        DrawCommand::Mesh(mesh_3d),
    ];

    let (verts, idxs, batches) = build_indexed_batches(vp, cam, &commands);
    assert_eq!(verts.len(), 4 + 3 + 3 + 3 + 3);
    assert_eq!(idxs.len(), 6 + 3 + 3 + 3 + 3);
    assert_eq!(batches.len(), 4);
    assert_eq!(batches[0].index_count, 6);
    assert_eq!(batches[1].pipeline, PipelineKind::Alpha2d);
    assert_eq!(batches[1].index_count, 6);
    assert_eq!(batches[2].pipeline, PipelineKind::Additive2d);
    assert_eq!(batches[2].index_count, 3);
    assert_eq!(batches[3].pipeline, PipelineKind::AlphaDepth3dCulled);
    assert!((verts[13].pos[2] - 0.2).abs() < 1e-5);
    assert!((verts[15].pos[2] - 0.6).abs() < 1e-5);
}

#[test]
fn packs_gpu_transition_and_post_filter_uniforms_cleanly() {
    let idle = PostEffectState::default();
    assert!(idle.is_identity());
    let u_idle = idle.to_uniforms();
    assert_eq!(u_idle.transition_params[0], 0.0);
    assert_eq!(u_idle.filter_params[0], 0.0);

    assert_eq!(
        TransitionKind::from_script_mode(0),
        TransitionKind::Crossfade
    );
    assert_eq!(
        TransitionKind::from_script_mode(1),
        TransitionKind::WipeLeft
    );
    assert_eq!(TransitionKind::from_script_mode(5), TransitionKind::IrisIn);
    assert_eq!(TransitionKind::from_script_mode(6), TransitionKind::Curtain);

    let active = PostEffectState {
        transition_kind: TransitionKind::IrisIn,
        transition_progress: 0.45,
        transition_softness: 0.08,
        transition_to_color: true,
        transition_color: [0.0, 0.0, 0.0],
        flash_color: [1.0, 0.9, 0.8],
        flash_alpha: 0.35,
        filter_kind: ColorFilterKind::Sepia,
        filter_strength: 0.85,
        filter_tint: [1.1, 0.9, 0.75],
        vignette_strength: 0.4,
        shake_offset_uv: [0.015, -0.01],
        scene_upscale_filter: SceneUpscaleFilter::Cas,
        scene_upscale_strength: 0.75,
    };
    assert!(!active.is_identity());
    let u = active.to_uniforms();
    assert_eq!(u.transition_params[0], 6.0);
    assert!((u.transition_params[1] - 0.45).abs() < 1e-5);
    assert_eq!(u.transition_params[3], 1.0);
    assert_eq!(u.filter_params[0], 1.0);
    assert!((u.filter_params[1] - 0.85).abs() < 1e-5);
    assert!((u.flash_rgba[3] - 0.35).abs() < 1e-5);
    assert!((u.tint_and_shake[3] - 0.015).abs() < 1e-5);
    assert!((u.extra[0] - (-0.01)).abs() < 1e-5);
    assert_eq!(u.extra[1], 1.0);
    assert!((u.extra[2] - 0.75).abs() < 1e-5);
    assert_eq!(u.extra[3], 0.0);
    assert_eq!(std::mem::size_of::<PostEffectUniforms>(), 96);
}

#[test]
fn splits_fading_alpha_group_into_isolated_render_step_and_inlines_opaque_groups() {
    let vp = ViewportRect::fit_aspect(960, 544);
    let cam = CameraTransform::default();
    let bg = DrawCommand::Quad(QuadCommand::textured_world(
        "bg",
        [0.0, 0.0, 480.0, 272.0],
        [1.0, 1.0, 1.0, 1.0],
    ));
    let head_a = DrawCommand::Quad(QuadCommand::textured_world(
        "face",
        [100.0, 50.0, 80.0, 80.0],
        [1.0, 1.0, 1.0, 1.0],
    ));
    let head_b = DrawCommand::Quad(QuadCommand::textured_world(
        "hair",
        [100.0, 50.0, 80.0, 80.0],
        [1.0, 1.0, 1.0, 1.0],
    ));
    let fg = DrawCommand::Quad(QuadCommand::solid_hud(
        [0.0, 200.0, 480.0, 72.0],
        [0.0, 0.0, 0.0, 0.8],
    ));

    // Fading group (alpha = 0.5) isolates child batches into an offscreen AlphaGroup step
    let fading_cmds = vec![
        bg.clone(),
        DrawCommand::AlphaGroup {
            commands: vec![head_a.clone(), head_b.clone()],
            alpha: 0.5,
        },
        fg.clone(),
    ];
    let mut verts = Vec::new();
    let mut idxs = Vec::new();
    let steps = build_render_steps(vp, cam, &fading_cmds, false, &mut verts, &mut idxs);
    assert_eq!(steps.len(), 3);
    assert!(matches!(steps[0], RenderStep::Batches(_)));
    match &steps[1] {
        RenderStep::AlphaGroup {
            child_batches,
            blit_index_start,
            blit_index_count,
        } => {
            assert_eq!(child_batches.len(), 2);
            assert_eq!(*blit_index_count, 6);
            let blit_v = verts[idxs[*blit_index_start as usize] as usize];
            assert_eq!(blit_v.color, [0.5, 0.5, 0.5, 0.5]);
        }
        other => panic!("expected AlphaGroup step, got {other:?}"),
    }
    assert!(matches!(steps[2], RenderStep::Batches(_)));

    // Opaque group (alpha = 1.0) flattens inline into a single Batches step with zero extra passes
    let opaque_cmds = vec![
        bg,
        DrawCommand::AlphaGroup {
            commands: vec![head_a, head_b],
            alpha: 1.0,
        },
        fg,
    ];
    let mut o_verts = Vec::new();
    let mut o_idxs = Vec::new();
    let o_steps = build_render_steps(vp, cam, &opaque_cmds, false, &mut o_verts, &mut o_idxs);
    assert_eq!(o_steps.len(), 1);
    assert!(matches!(o_steps[0], RenderStep::Batches(ref bs) if bs.len() == 4));
}

#[test]
fn batches_mesh3d_opaque_alphatest_alphablend_and_repeat_sampler() {
    let vp = ViewportRect::fit_aspect(960, 544);
    let cam = CameraTransform::default();
    let make = |alpha_mode: AlphaMode, wrap_repeat: bool, depth_write: bool| {
        DrawCommand::Mesh3d(Mesh3dCommand {
            texture: TextureRef::Cached("char".into()),
            positions: vec![[10.0, 10.0], [50.0, 10.0], [30.0, 60.0]],
            depths: vec![0.2, 0.3, 0.4],
            uvs: vec![[0.0, 0.0], [2.5, 0.0], [1.2, 1.8]],
            vertex_colors: Some(vec![
                [0.8, 0.8, 0.8, 1.0],
                [0.9, 0.9, 0.9, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            ]),
            indices: vec![0, 1, 2],
            color: [1.0, 1.0, 1.0, 1.0],
            alpha_mode,
            wrap_repeat,
            transform: MeshTransform::IDENTITY,
            apply_camera: false,
            depth_test: true,
            depth_write,
            cull_backface: false,
        })
    };

    let cmds = vec![
        make(AlphaMode::Opaque, true, true),
        make(AlphaMode::Opaque, true, true),  // merges
        make(AlphaMode::Opaque, false, true), // splits on wrap_repeat
        make(AlphaMode::AlphaTest { threshold: 0.2 }, true, true),
        make(AlphaMode::AlphaBlend, true, false),
    ];

    let (verts, _idxs, batches) = build_indexed_batches(vp, cam, &cmds);
    assert_eq!(batches.len(), 4);
    assert_eq!(batches[0].pipeline, PipelineKind::OpaqueDepth3d);
    assert!(batches[0].wrap_repeat);
    assert_eq!(batches[0].index_count, 6);
    assert_eq!(batches[1].pipeline, PipelineKind::OpaqueDepth3d);
    assert!(!batches[1].wrap_repeat);
    assert_eq!(batches[2].pipeline, PipelineKind::AlphaTestDepth3d);
    assert_eq!(batches[3].pipeline, PipelineKind::AlphaDepth3dNoWrite);
    assert!((verts[9].alpha_threshold - 0.2).abs() < 1e-5);
    assert!((verts[0].color[0] - 0.8).abs() < 1e-5);
    assert!((verts[2].color[0] - 1.0).abs() < 1e-5);
}

#[test]
fn sanitizes_mesh3d_vertex_colors_without_nans_and_preserves_headroom() {
    let vp = ViewportRect::fit_aspect(960, 544);
    let cam = CameraTransform::default();
    let cmds = vec![DrawCommand::Mesh3d(Mesh3dCommand {
        texture: TextureRef::Cached("char".into()),
        positions: vec![[10.0, 10.0], [50.0, 10.0], [30.0, 60.0]],
        depths: vec![0.2, 0.3, 0.4],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
        vertex_colors: Some(vec![
            [1.18, 2.5, -0.4, 1.5],
            [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN],
            [0.6, 0.7, 0.8, 1.0],
        ]),
        indices: vec![0, 1, 2],
        color: [1.0, 1.0, 1.0, 1.0],
        alpha_mode: AlphaMode::Opaque,
        wrap_repeat: true,
        transform: MeshTransform::IDENTITY,
        apply_camera: false,
        depth_test: true,
        depth_write: true,
        cull_backface: false,
    })];

    let (verts, _idxs, batches) = build_indexed_batches(vp, cam, &cmds);
    assert_eq!(batches.len(), 1);
    assert_eq!(verts[0].color, [1.18, 1.25, 0.0, 1.0]);
    assert_eq!(verts[1].color, [1.0, 1.0, 1.0, 0.0]);
    assert_eq!(verts[2].color, [0.6, 0.7, 0.8, 1.0]);
}

#[test]
fn converts_srgb_ui_colors_to_linear_without_shifting_cached_textures() {
    assert_eq!(srgb_to_linear(0.0), 0.0);
    assert_eq!(srgb_to_linear(1.0), 1.0);
    // Dark navy panel [0.05, 0.07, 0.13, 0.84] must map far below 0.05 linear
    let navy = srgb_to_linear_rgba([0.05, 0.07, 0.13, 0.84]);
    assert!((navy[0] - 0.00387).abs() < 0.0005, "got {:?}", navy);
    assert!((navy[1] - 0.00605).abs() < 0.0005, "got {:?}", navy);
    assert!((navy[2] - 0.01521).abs() < 0.0005, "got {:?}", navy);
    assert_eq!(navy[3], 0.84);
    // Mid-grey sRGB 0.5 -> ~0.214 linear
    assert!((srgb_to_linear(0.5) - 0.21404).abs() < 0.0005);

    // Linear region <= 0.04045
    assert!((srgb_to_linear(0.04045) - (0.04045 / 12.92)).abs() < 1e-5);

    // Verify compositor converts SolidWhite and GlyphAtlas only when srgb_ui_colors=true,
    // leaving TextureRef::Cached untouched!
    let vp = ViewportRect::fit_aspect(960, 544);
    let cam = CameraTransform::default();
    let cmds = vec![
        DrawCommand::Quad(QuadCommand::solid_hud(
            [0.0, 0.0, 100.0, 50.0],
            [0.05, 0.07, 0.13, 0.84],
        )),
        DrawCommand::Quad(QuadCommand::glyph(
            [10.0, 10.0, 12.0, 12.0],
            [0.0, 0.0, 0.5, 0.5],
            [0.5, 0.5, 0.5, 0.9],
        )),
        DrawCommand::Quad(QuadCommand::textured_world(
            "bg0",
            [0.0, 0.0, 480.0, 272.0],
            [0.5, 0.6, 0.7, 1.0],
        )),
    ];
    let mut verts = Vec::new();
    let mut idxs = Vec::new();
    let _ = build_render_steps(vp, cam, &cmds, true, &mut verts, &mut idxs);
    assert!((verts[0].color[0] - navy[0]).abs() < 1e-5);
    assert!((verts[4].color[0] - srgb_to_linear(0.5)).abs() < 1e-5);
    assert_eq!(verts[4].color[3], 0.9);
    assert_eq!(verts[8].color, [0.5, 0.6, 0.7, 1.0]);
}

#[test]
fn calculates_full_mip_level_counts_accurately() {
    assert_eq!(calculate_mip_levels(0, 0), 1);
    assert_eq!(calculate_mip_levels(1, 1), 1);
    assert_eq!(calculate_mip_levels(2, 2), 2);
    assert_eq!(calculate_mip_levels(480, 272), 9);
    assert_eq!(calculate_mip_levels(512, 512), 10);
    assert_eq!(calculate_mip_levels(1024, 544), 11);
    assert_eq!(calculate_mip_levels(2048, 1088), 12);
}

#[test]
fn scene_upscale_filter_metadata_cycling_and_post_effect_identity() {
    assert_eq!(
        SceneUpscaleFilter::ALL,
        [
            SceneUpscaleFilter::Off,
            SceneUpscaleFilter::Cas,
            SceneUpscaleFilter::AnimeCrisp,
        ]
    );
    assert_eq!(SceneUpscaleFilter::Off.label(), "Off");
    assert_eq!(SceneUpscaleFilter::Cas.label(), "CAS Sharpen");
    assert_eq!(SceneUpscaleFilter::AnimeCrisp.label(), "Anime Crisp");

    assert_eq!(SceneUpscaleFilter::Off.short_label(), "Off");
    assert_eq!(SceneUpscaleFilter::Cas.short_label(), "CAS");
    assert_eq!(SceneUpscaleFilter::AnimeCrisp.short_label(), "Crisp");

    assert_eq!(SceneUpscaleFilter::Off.as_uniform_id(), 0.0);
    assert_eq!(SceneUpscaleFilter::Cas.as_uniform_id(), 1.0);
    assert_eq!(SceneUpscaleFilter::AnimeCrisp.as_uniform_id(), 2.0);

    assert_eq!(SceneUpscaleFilter::Off.cycle(1), SceneUpscaleFilter::Cas);
    assert_eq!(
        SceneUpscaleFilter::Cas.cycle(1),
        SceneUpscaleFilter::AnimeCrisp
    );
    assert_eq!(
        SceneUpscaleFilter::AnimeCrisp.cycle(1),
        SceneUpscaleFilter::Off
    );
    assert_eq!(
        SceneUpscaleFilter::Off.cycle(-1),
        SceneUpscaleFilter::AnimeCrisp
    );
    assert_eq!(
        SceneUpscaleFilter::AnimeCrisp.cycle(-1),
        SceneUpscaleFilter::Cas
    );

    let default_state = PostEffectState::default();
    assert_eq!(default_state.scene_upscale_filter, SceneUpscaleFilter::Off);
    assert!((default_state.scene_upscale_strength - 0.5).abs() < 1e-6);
    assert!(default_state.is_identity());

    let zero_strength = PostEffectState {
        scene_upscale_filter: SceneUpscaleFilter::AnimeCrisp,
        scene_upscale_strength: 0.0,
        ..Default::default()
    };
    assert!(zero_strength.is_identity());

    let active_crisp = PostEffectState {
        scene_upscale_filter: SceneUpscaleFilter::AnimeCrisp,
        scene_upscale_strength: 1.5,
        ..Default::default()
    };
    assert!(!active_crisp.is_identity());
    let u = active_crisp.to_uniforms();
    assert_eq!(u.extra[1], 2.0);
    assert_eq!(u.extra[2], 1.0);
    assert_eq!(u.extra[3], 0.0);
    assert_eq!(std::mem::size_of::<PostEffectUniforms>(), 96);
}

#[test]
fn mip_and_post_effect_wgsl_shaders_compile_and_generate_mips() {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster_block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: None,
        force_fallback_adapter: false,
    }));
    if let Some(adapter) = adapter {
        if let Ok((device, queue)) = pollster_block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("ogw-gfx-shader-test"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults(),
                memory_hints: wgpu::MemoryHints::default(),
            },
            None,
        )) {
            device.push_error_scope(wgpu::ErrorFilter::Validation);
            let mut compositor =
                SceneCompositor::new(&device, &queue, wgpu::TextureFormat::Rgba8UnormSrgb);
            // Tiny texture (< 256) skips mipmap generation; large texture (>= 256) queues batched mips.
            let small_pixels = [200u8, 120, 80, 255].repeat(16); // 4×4 RGBA -> mip_level_count = 1
            compositor.ensure_texture(&device, &queue, "ui_skin/small-icon", 4, 4, &small_pixels);
            assert!(compositor.has_texture("ui_skin/small-icon"));
            assert_eq!(
                compositor.cached_textures["ui_skin/small-icon"].mip_level_count,
                1
            );
            assert!(compositor.pending_mipgen.is_empty());

            let big_pixels = [120u8, 180, 220, 255].repeat(256 * 256); // 256×256 -> 9 mip levels
            compositor.ensure_texture(&device, &queue, "scene/big-bg", 256, 256, &big_pixels);
            assert_eq!(
                compositor.cached_textures["scene/big-bg"].mip_level_count,
                9
            );
            assert_eq!(compositor.pending_mipgen.len(), 1);
            compositor.flush_pending_mipmaps(&device, &queue);
            assert!(compositor.pending_mipgen.is_empty());

            // Same-size upsert on a mipmapped texture queues a mip refresh (deduplicated).
            compositor.upsert_texture(&device, &queue, "scene/big-bg", 256, 256, &big_pixels);
            compositor.upsert_texture(&device, &queue, "scene/big-bg", 256, 256, &big_pixels);
            assert_eq!(compositor.pending_mipgen, vec!["scene/big-bg".to_string()]);
            compositor.flush_pending_mipmaps(&device, &queue);
            assert!(compositor.pending_mipgen.is_empty());

            // Prefix eviction removes only matching keys and preserves other textures.
            compositor.ensure_texture(&device, &queue, "ui_skin/evict-big", 256, 256, &big_pixels);
            assert_eq!(compositor.pending_mipgen.len(), 1);
            compositor.remove_textures_with_prefix("ui_skin/");
            assert!(!compositor.has_texture("ui_skin/small-icon"));
            assert!(!compositor.has_texture("ui_skin/evict-big"));
            assert!(compositor.has_texture("scene/big-bg"));
            assert!(compositor.pending_mipgen.is_empty());

            // Verify merged identity copy + UI pass and post-effect pass compile and execute cleanly.
            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ogw-gfx-test-target"),
                size: wgpu::Extent3d {
                    width: 64,
                    height: 64,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
            let vp = ViewportRect::fit_aspect(64, 64);
            let scene_cmds = [DrawCommand::Quad(QuadCommand::textured_world(
                "scene/big-bg",
                [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                [1.0, 1.0, 1.0, 1.0],
            ))];
            let ui_cmds = [DrawCommand::Quad(QuadCommand::solid_hud(
                [4.0, 4.0, 16.0, 8.0],
                [0.2, 0.4, 0.8, 0.9],
            ))];
            let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ogw-gfx-test-render"),
            });
            compositor.render_scene_and_ui_with_effects(
                &device,
                &queue,
                &mut enc,
                &target_view,
                vp,
                CameraTransform::default(),
                &scene_cmds,
                &ui_cmds,
                PostEffectState::default(),
                false,
                wgpu::Color::BLACK,
            );
            compositor.render_scene_and_ui_with_effects(
                &device,
                &queue,
                &mut enc,
                &target_view,
                vp,
                CameraTransform::default(),
                &scene_cmds,
                &ui_cmds,
                PostEffectState {
                    transition_kind: TransitionKind::Crossfade,
                    transition_progress: 0.5,
                    ..Default::default()
                },
                true,
                wgpu::Color::BLACK,
            );
            queue.submit(Some(enc.finish()));

            // Verify glyph atlas sub-region upload handles dirty ranges cleanly.
            let atlas_rgba = vec![255u8; 64 * 64 * 4];
            compositor.update_glyph_atlas_region(
                &device,
                &queue,
                64,
                64,
                &atlas_rgba,
                Some((0, 64)),
            );
            compositor.update_glyph_atlas_region(
                &device,
                &queue,
                64,
                64,
                &atlas_rgba,
                Some((4, 12)),
            );
            compositor.update_glyph_atlas_region(&device, &queue, 64, 64, &atlas_rgba, None);

            // Verify reusable thumbnail capture works twice consecutively.
            let t1 = compositor.capture_post_effect_thumbnail_rgba(&device, &queue, 32, 18);
            let t2 = compositor.capture_post_effect_thumbnail_rgba(&device, &queue, 32, 18);
            assert!(t1.is_some() && t2.is_some());
            let s1 = compositor.capture_last_scene_thumbnail_rgba(&device, &queue, vp, 32, 18);
            let s2 = compositor.capture_last_scene_thumbnail_rgba(&device, &queue, vp, 32, 18);
            assert!(s1.is_some() && s2.is_some());

            device.poll(wgpu::Maintain::Wait);
            let validation_err = pollster_block_on(device.pop_error_scope());
            assert!(
                validation_err.is_none(),
                "wgpu validation error: {validation_err:?}"
            );
            return;
        }
    }
    // Headless fallback without a GPU adapter: assert entry points remain intact.
    assert!(shaders::MIP_BLIT_SHADER_WGSL.contains("fn vs_mip"));
    assert!(shaders::MIP_BLIT_SHADER_WGSL.contains("fn fs_mip"));
    assert!(shaders::POST_EFFECT_SHADER_WGSL.contains("fn fs_post"));
}

#[test]
fn merged_identity_pass_attaches_depth_when_ui_empty_or_starts_with_alpha_group() {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(adapter) = pollster_block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: None,
        force_fallback_adapter: false,
    })) else {
        return;
    };
    let Ok((device, queue)) = pollster_block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("ogw-gfx-merged-pass-test"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_webgl2_defaults(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    )) else {
        return;
    };

    device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut compositor = SceneCompositor::new(&device, &queue, wgpu::TextureFormat::Rgba8UnormSrgb);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ogw-gfx-merged-pass-target"),
        size: wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let vp = ViewportRect::fit_aspect(64, 64);
    let scene_cmds = [DrawCommand::Quad(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.15, 0.25, 0.4, 1.0],
    ))];
    let alpha_group_ui = [DrawCommand::AlphaGroup {
        commands: vec![DrawCommand::Quad(QuadCommand::solid_hud(
            [8.0, 8.0, 24.0, 12.0],
            [0.9, 0.7, 0.3, 1.0],
        ))],
        alpha: 0.5,
    }];

    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("ogw-gfx-merged-pass-encoder"),
    });
    // (a) Identity post-effect with empty UI (e.g. UI hidden / pure scene)
    compositor.render_scene_and_ui_with_effects(
        &device,
        &queue,
        &mut enc,
        &target_view,
        vp,
        CameraTransform::default(),
        &scene_cmds,
        &[],
        PostEffectState::default(),
        false,
        wgpu::Color::BLACK,
    );
    // (b) Identity post-effect where UI starts with a fading AlphaGroup
    compositor.render_scene_and_ui_with_effects(
        &device,
        &queue,
        &mut enc,
        &target_view,
        vp,
        CameraTransform::default(),
        &scene_cmds,
        &alpha_group_ui,
        PostEffectState::default(),
        false,
        wgpu::Color::BLACK,
    );
    queue.submit(Some(enc.finish()));
    device.poll(wgpu::Maintain::Wait);
    let validation_err = pollster_block_on(device.pop_error_scope());
    assert!(
        validation_err.is_none(),
        "wgpu validation error in merged identity pass: {validation_err:?}"
    );
}

fn pollster_block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    fn clone(p: *const ()) -> RawWaker {
        RawWaker::new(p, &VTABLE)
    }
    fn noop(_: *const ()) {}
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(future);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(val) => return val,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}
