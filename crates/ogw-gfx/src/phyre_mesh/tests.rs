use super::*;
use crate::compositor::{AlphaMode, DrawCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::phyre_common::{dot3, mat4_from_trs, mat4_identity, mat4_mul, mat4_transform_point};
use std::f32::consts::FRAC_PI_2;

#[test]
fn parses_synthetic_phyre_mesh_and_projects_quad() {
    let positions = [
        [-0.5, 0.5, 0.0],
        [0.5, 0.5, 0.0],
        [0.5, 1.5, 0.0],
        [-0.5, 1.5, 0.0],
    ];
    let normals = [[0.0, 0.0, 1.0]; 4];
    let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let indices = [0u16, 1, 2, 0, 2, 3];
    let assets = ["textures/char_body.dds", "shaders/toon.cgfx"];

    let raw = build_synthetic_phyre_mesh(&positions, &normals, &uvs, &indices, &assets);
    assert!(is_phyre_mesh(&raw));

    let mesh = decode_phyre_mesh(&raw).unwrap();
    assert_eq!(mesh.submeshes.len(), 1);
    assert_eq!(mesh.texture_refs, vec!["textures/char_body.dds"]);
    assert_eq!(mesh.asset_refs.len(), 2);
    assert_eq!(mesh.bounds_min, [-0.5, 0.5, 0.0]);
    assert_eq!(mesh.bounds_max, [0.5, 1.5, 0.0]);

    let sub = &mesh.submeshes[0];
    assert_eq!(sub.vertex_count, 4);
    assert_eq!(sub.index_count, 6);
    assert_eq!(sub.positions.len(), 4);
    assert_eq!(sub.normals.len(), 4);
    assert_eq!(sub.uvs.len(), 4);
    assert_eq!(sub.indices, vec![0, 1, 2, 0, 2, 3]);

    let cam = PhyreCameraParams::default();
    let (verts, proj_idx) = sub.project_to_mesh_draw_call(&cam, [0.0; 3], 0.0, 1.0, true);
    assert_eq!(verts.len(), 4);
    assert_eq!(proj_idx.len(), 6);
    assert!((verts[0].uv[1] - 1.0).abs() < 1e-5);
    assert!((verts[2].uv[1] - 0.0).abs() < 1e-5);
    assert!(verts[0].color[0] >= 0.68 && verts[0].color[0] <= 1.0);
    assert!((verts[0].position[0] + verts[1].position[0] - VIRTUAL_WIDTH).abs() < 0.01);
    assert!(verts[2].position[1] < verts[0].position[1]);

    let cmds = sub.project_to_mesh_commands("char_body", &cam, [0.0; 3], 0.0, 1.0, true);
    assert_eq!(cmds.len(), 1);
    assert!(cmds[0].depth_test);
    assert!(cmds[0].depth_write);
    assert_eq!(cmds[0].indices.len(), 6);
}

#[test]
fn painter_sorts_triangles_back_to_front() {
    let positions = [
        [-0.2, 0.8, 1.0],
        [0.2, 0.8, 1.0],
        [0.0, 1.2, 1.0],
        [-0.2, 0.8, -1.0],
        [0.2, 0.8, -1.0],
        [0.0, 1.2, -1.0],
    ];
    let indices = [0u16, 1, 2, 3, 4, 5];
    let raw = build_synthetic_phyre_mesh(&positions, &[], &[], &indices, &[]);
    let mesh = decode_phyre_mesh(&raw).unwrap();
    let cam = PhyreCameraParams::default();
    let (_, proj_idx) = mesh.submeshes[0].project_to_mesh_draw_call(&cam, [0.0; 3], 0.0, 1.0, true);
    assert_eq!(proj_idx, vec![3, 4, 5, 0, 1, 2]);
}

#[test]
fn row_vector_fk_ibm_identity_and_skin_bone_remap() {
    // 3-bone chain: 0=root (y=0), 1=neck (y=+1.0), 2=head (y=+0.25)
    let def_root = mat4_from_trs([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
    let def_neck = mat4_from_trs([0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
    let def_head = mat4_from_trs([0.0, 0.25, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
    let ibm_head = mat4_from_trs([0.0, -1.25, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);

    let skel = PhyreSkeleton {
        inverse_bind_matrices: vec![ibm_head],
        default_pose: vec![def_root, def_neck, def_head],
        current_pose: vec![mat4_identity(); 3],
        matrix_names: vec![String::new(), "neck".into(), "head".into()],
        matrix_parents: vec![-1, 0, 1],
    };

    // Case-insensitive lookup (`HEAD` == `head`).
    assert_eq!(skel.find_bone_index("HEAD"), Some(2));

    // Bind-pose FK world[head] * ibm[0] == I (exact row-vector skinning identity).
    let bind_world = skel.compute_world_matrices(None, None);
    let head_w = skel.find_bone_world_matrix(&bind_world, "head").unwrap();
    assert!((head_w[13] - 1.25).abs() < 1e-6);
    let skin_bind = mat4_mul(&ibm_head, &head_w);
    let id = mat4_identity();
    for i in 0..16 {
        assert!((skin_bind[i] - id[i]).abs() < 1e-6);
    }

    // Submesh mapped via PSkinBoneRemap(hier=2, skel=0) skinned with head rotated +90° Y!
    let sub = PhyreSubmesh {
        vertex_count: 1,
        index_count: 0,
        positions: vec![[1.0, 1.25, 0.0]], // 1m right of head joint
        normals: vec![[1.0, 0.0, 0.0]],
        uvs: vec![[0.0, 0.0]],
        indices: Vec::new(),
        bounds_min: [1.0, 1.25, 0.0],
        bounds_max: [1.0, 1.25, 0.0],
        material_index: 0,
        matrix_index: -1,
        skin_bones: vec![PhyreSkinBoneRemap {
            hierarchy_matrix_index: 2,
            skeleton_matrix_index: 0,
        }],
        skin_weights: vec![[1.0, 0.0, 0.0, 0.0]],
        skin_indices: vec![[0, 0, 0, 0]],
        resolved_texture_ref: None,
    };

    // Bind pose leaves vertex at [1.0, 1.25, 0.0].
    let (bp, bn) = sub.skin_vertices(&skel, &bind_world);
    assert!((bp[0][0] - 1.0).abs() < 1e-5 && (bp[0][1] - 1.25).abs() < 1e-5);
    assert!((bn[0][0] - 1.0).abs() < 1e-5);

    // Rotate head +90° around Y: (1, 0, 0) -> (0, 0, -1).
    let mut animated = skel.default_trs();
    animated[2].rotation = [0.0, (FRAC_PI_2 * 0.5).sin(), 0.0, (FRAC_PI_2 * 0.5).cos()];
    let anim_world = skel.compute_world_matrices(Some(&animated), None);
    let (ap, an) = sub.skin_vertices(&skel, &anim_world);
    assert!(
        ap[0][0].abs() < 1e-5 && (ap[0][1] - 1.25).abs() < 1e-5 && (ap[0][2] + 1.0).abs() < 1e-5
    );
    assert!(an[0][0].abs() < 1e-5 && (an[0][2] + 1.0).abs() < 1e-5);

    // Multi-part attachment: hair rooted at `body::world[head]` inherits position + rotation!
    let hair_skel = PhyreSkeleton {
        inverse_bind_matrices: vec![mat4_identity()],
        default_pose: vec![mat4_from_trs(
            [0.0, 0.2, 0.0],
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
        )],
        current_pose: vec![mat4_identity()],
        matrix_names: vec!["head_top".into()],
        matrix_parents: vec![-1],
    };
    let attached_world = hair_skel.compute_world_matrices(None, Some(&anim_world[2]));
    let top = mat4_transform_point(&attached_world[0], [0.0, 0.0, 0.0]);
    assert!((top[1] - 1.45).abs() < 1e-5);
}

#[test]
fn repeat_uv_sampling_and_telephoto_camera_framing_and_scene_compositing() {
    // 2x2 RGBA checker: (0,0)=Red, (1,0)=Green, (0,1)=Blue, (1,1)=White
    let rgba = [
        255, 0, 0, 255, 0, 255, 0, 255, //
        0, 0, 255, 255, 255, 255, 255, 255,
    ];
    assert_eq!(
        sample_rgba_repeat(&rgba, 2, 2, 2.75, -0.25),
        [255, 255, 255, 255]
    );
    assert_eq!(sample_rgba_repeat(&rgba, 2, 2, 1.1, 2.1), [255, 0, 0, 255]);

    // Telephoto VN portrait lens: eye=(0, 1.23, 8.0), target=(0, 1.23, 0.0), fov=6.5°
    let cam = PhyreCamera {
        eye: [0.0, 1.23, 8.0],
        target: [0.0, 1.23, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_y_deg: 6.5,
        aspect: VIRTUAL_WIDTH / VIRTUAL_HEIGHT,
        near: 0.05,
        far: 500.0,
    };
    let half_h = 8.0 * (3.25f32.to_radians()).tan();
    let (top_pt, _, _) = cam.project_world_point([0.0, 1.23 + half_h, 0.0]);
    let (bot_pt, _, _) = cam.project_world_point([0.0, 1.23 - half_h, 0.0]);
    assert!(top_pt[1].abs() < 0.05);
    assert!((bot_pt[1] - VIRTUAL_HEIGHT).abs() < 0.05);

    // Multi-mesh scene compositing emits opaque parts before transparent overlays.
    let make_mesh = |z: f32, tex: &str| {
        let raw = build_synthetic_phyre_mesh(
            &[[-0.2, 1.0, z], [0.2, 1.0, z], [0.0, 1.4, z]],
            &[[0.0, 0.0, 1.0]; 3],
            &[[0.0, 0.0], [2.5, 0.0], [1.2, 1.5]],
            &[0, 1, 2],
            &[tex],
        );
        decode_phyre_mesh(&raw).unwrap()
    };
    let stage_opaque = make_mesh(-2.0, "stage.dds");
    let char_opaque = make_mesh(0.0, "char.dds");
    let stage_glass = make_mesh(0.5, "glass.dds");

    let resolve_stage = |_: &PhyreSubmesh| Some("stage".to_string());
    let resolve_char = |_: &PhyreSubmesh| Some("char".to_string());
    let resolve_glass = |_: &PhyreSubmesh| Some("glass".to_string());

    let parts = [
        PhyreScenePart {
            mesh: &stage_glass,
            world_mats: None,
            options: PhyreRenderOptions::stage_transparent(),
            resolve_texture: &resolve_glass,
        },
        PhyreScenePart {
            mesh: &stage_opaque,
            world_mats: None,
            options: PhyreRenderOptions::stage_opaque(),
            resolve_texture: &resolve_stage,
        },
        PhyreScenePart {
            mesh: &char_opaque,
            world_mats: None,
            options: PhyreRenderOptions::character(),
            resolve_texture: &resolve_char,
        },
    ];

    let cmds = compose_phyre_scene_commands(&parts, &cam);
    assert_eq!(cmds.len(), 3);
    match (&cmds[0], &cmds[1], &cmds[2]) {
        (DrawCommand::Mesh3d(m0), DrawCommand::Mesh3d(m1), DrawCommand::Mesh3d(m2)) => {
            assert_eq!(m0.alpha_mode, AlphaMode::Opaque);
            assert_eq!(m1.alpha_mode, AlphaMode::Opaque);
            assert_eq!(m2.alpha_mode, AlphaMode::AlphaBlend);
            assert!(!m2.depth_write);
            assert!(m1.wrap_repeat);
            assert!((m1.uvs[2][1] - (-0.5)).abs() < 1e-5);
        }
        _ => panic!("expected three DrawCommand::Mesh3d entries"),
    }
}

#[test]
fn lighting_preset_cycles_all_variants_and_labels() {
    let all = PhyreLightingPreset::all();
    assert_eq!(
        all,
        &[
            PhyreLightingPreset::Studio,
            PhyreLightingPreset::WarmSunset,
            PhyreLightingPreset::CoolNight,
            PhyreLightingPreset::Flat,
        ]
    );
    assert_eq!(PhyreLightingPreset::default(), PhyreLightingPreset::Studio);

    let mut p = PhyreLightingPreset::Studio;
    for expected in [
        PhyreLightingPreset::WarmSunset,
        PhyreLightingPreset::CoolNight,
        PhyreLightingPreset::Flat,
        PhyreLightingPreset::Studio,
    ] {
        assert!(!p.label().is_empty());
        p = p.next();
        assert_eq!(p, expected);
    }

    for expected in [
        PhyreLightingPreset::Flat,
        PhyreLightingPreset::CoolNight,
        PhyreLightingPreset::WarmSunset,
        PhyreLightingPreset::Studio,
    ] {
        p = p.prev();
        assert_eq!(p, expected);
    }

    assert!(PhyreRenderOptions::character().cel_shading);
    assert!(!PhyreRenderOptions::stage_opaque().cel_shading);
    assert!(!PhyreRenderOptions::stage_transparent().cel_shading);
    assert_eq!(
        PhyreRenderOptions::default().lighting_preset,
        PhyreLightingPreset::Studio
    );
}

#[test]
fn normal_propagation_handles_static_skinned_nonuniform_and_degenerate_normals() {
    let positions = vec![
        [-0.2, 0.0, 0.0],
        [0.2, 0.0, 0.0],
        [0.0, 0.4, 0.0],
        [0.0, 0.2, 0.0],
    ];
    let normals = vec![
        [0.0, 0.0, 0.0],           // zero normal
        [f32::NAN, 1.0, 0.0],      // NaN normal
        [f32::INFINITY, 0.0, 0.0], // Inf normal
        [1.0, 1.0, 0.0],           // unnormalized diagonal normal
    ];
    let sub_static = PhyreSubmesh {
        vertex_count: 4,
        index_count: 6,
        positions: positions.clone(),
        normals: normals.clone(),
        uvs: vec![[0.0, 0.0]; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        bounds_min: [-0.2, 0.0, 0.0],
        bounds_max: [0.2, 0.4, 0.0],
        material_index: 0,
        matrix_index: -1,
        skin_bones: Vec::new(),
        skin_weights: Vec::new(),
        skin_indices: Vec::new(),
        resolved_texture_ref: None,
    };
    let empty_skel = PhyreSkeleton {
        inverse_bind_matrices: Vec::new(),
        default_pose: Vec::new(),
        current_pose: Vec::new(),
        matrix_names: Vec::new(),
        matrix_parents: Vec::new(),
    };

    let (_, static_nrms) = sub_static.skin_vertices(&empty_skel, &[]);
    for (i, n) in static_nrms.iter().enumerate() {
        assert!(
            n[0].is_finite() && n[1].is_finite() && n[2].is_finite(),
            "static normal {i} non-finite: {n:?}"
        );
        let len = dot3(*n, *n).sqrt();
        assert!(
            (len - 1.0).abs() < 1e-4,
            "static normal {i} not unit: {n:?}"
        );
    }
    assert_eq!(static_nrms[0], [0.0, 0.0, 1.0]);
    assert_eq!(static_nrms[1], [0.0, 0.0, 1.0]);
    assert_eq!(static_nrms[2], [0.0, 0.0, 1.0]);
    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
    assert!((static_nrms[3][0] - inv_sqrt2).abs() < 1e-4);
    assert!((static_nrms[3][1] - inv_sqrt2).abs() < 1e-4);

    // Rigid bone-attached submesh with non-uniform scale (2, 1, 1) uses inverse-transpose.
    let mut sub_rigid = sub_static.clone();
    sub_rigid.matrix_index = 0;
    let non_uniform = mat4_from_trs([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [2.0, 1.0, 1.0]);
    let (_, rigid_nrms) = sub_rigid.skin_vertices(&empty_skel, &[non_uniform]);
    // (1, 1, 0) * diag(1/2, 1, 1) = (0.5, 1.0, 0.0) normalized -> x < y
    assert!(rigid_nrms[3][0] < rigid_nrms[3][1]);
    assert!((dot3(rigid_nrms[3], rigid_nrms[3]).sqrt() - 1.0).abs() < 1e-4);
    for n in &rigid_nrms[0..3] {
        assert_eq!(*n, [0.0, 0.0, 1.0]);
    }

    // Skinned submesh with degenerate normal & NaN weight produces finite normals and colors.
    let skel = PhyreSkeleton {
        inverse_bind_matrices: vec![mat4_identity()],
        default_pose: vec![mat4_identity()],
        current_pose: vec![mat4_identity()],
        matrix_names: vec!["root".into()],
        matrix_parents: vec![-1],
    };
    let sub_skinned = PhyreSubmesh {
        vertex_count: 4,
        index_count: 6,
        positions,
        normals,
        uvs: vec![[0.0, 0.0]; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        bounds_min: [-0.2, 0.0, 0.0],
        bounds_max: [0.2, 0.4, 0.0],
        material_index: 0,
        matrix_index: -1,
        skin_bones: vec![PhyreSkinBoneRemap {
            hierarchy_matrix_index: 0,
            skeleton_matrix_index: 0,
        }],
        skin_weights: vec![
            [1.0, 0.0, 0.0, 0.0],
            [f32::NAN, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
        ],
        skin_indices: vec![[0, 0, 0, 0]; 4],
        resolved_texture_ref: None,
    };
    let rot90 = mat4_from_trs(
        [0.0, 0.0, 0.0],
        [
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        ],
        [1.0, 1.0, 1.0],
    );
    let (sp, sn) = sub_skinned.skin_vertices(&skel, &[rot90]);
    let cam = PhyreCamera {
        eye: [0.0, 0.2, 3.0],
        target: [0.0, 0.2, 0.0],
        ..PhyreCamera::default()
    };
    let opts = PhyreRenderOptions::character();
    let cmds = sub_skinned.project_skinned_to_mesh3d("test", &sp, &sn, &cam, &opts);
    assert_eq!(cmds.len(), 1);
    for c in cmds[0].vertex_colors.as_ref().unwrap() {
        for &ch in c {
            assert!(
                ch.is_finite() && (0.0..=1.25).contains(&ch),
                "bad color {c:?}"
            );
        }
    }
    assert!(
        sn[3][2] < -0.5,
        "expected +X component rotated toward -Z, got {:?}",
        sn[3]
    );
}

#[test]
fn character_half_lambert_rim_and_stage_shading_and_all_presets() {
    let cam = PhyreCamera {
        eye: [0.0, 0.0, 4.0],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_y_deg: 35.0,
        aspect: VIRTUAL_WIDTH / VIRTUAL_HEIGHT,
        near: 0.1,
        far: 100.0,
    };
    let luma = |c: [f32; 4]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];

    // 4 vertices placed near the origin so V ≈ [0, 0, 1].
    let base_opts = PhyreRenderOptions::character();
    let l = base_opts.light_dir;
    let positions = vec![[0.0, 0.0, 0.0]; 4];
    let normals = vec![
        l,                     // 0: front-lit (N == L)
        [-l[0], -l[1], -l[2]], // 1: back-lit (N == -L)
        [1.0, 0.0, 0.0],       // 2: grazing silhouette (dot(N, V) ≈ 0)
        [0.0, 0.0, -1.0],      // 3: straight away from camera (dot(N, V) ≈ -1)
    ];
    let sub = PhyreSubmesh {
        vertex_count: 4,
        index_count: 6,
        positions: positions.clone(),
        normals: normals.clone(),
        uvs: vec![[0.0, 0.0]; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        bounds_min: [-0.1, -0.1, -0.1],
        bounds_max: [0.1, 0.1, 0.1],
        material_index: 0,
        matrix_index: -1,
        skin_bones: Vec::new(),
        skin_weights: Vec::new(),
        skin_indices: Vec::new(),
        resolved_texture_ref: None,
    };

    let char_studio = sub.project_skinned_to_mesh3d("c", &positions, &normals, &cam, &base_opts);
    let stage_studio = sub.project_skinned_to_mesh3d(
        "s",
        &positions,
        &normals,
        &cam,
        &PhyreRenderOptions::stage_opaque(),
    );
    let flat_opts = PhyreRenderOptions::character().with_lighting_preset(PhyreLightingPreset::Flat);
    let flat_cmds = sub.project_skinned_to_mesh3d("f", &positions, &normals, &cam, &flat_opts);

    let cc = char_studio[0].vertex_colors.as_ref().unwrap();
    let sc = stage_studio[0].vertex_colors.as_ref().unwrap();
    let fc = flat_cmds[0].vertex_colors.as_ref().unwrap();

    // Character lit face > back-facing shadow floor, and shadow stays luminous (> 0.60 linear).
    assert!(luma(cc[0]) > luma(cc[1]) + 0.20, "cc={cc:?}");
    assert!(luma(cc[1]) > 0.60, "shadow too dark: {:?}", cc[1]);

    // Grazing silhouette normal exhibits measurable rim boost over stage_opaque and Flat.
    assert!(
        luma(cc[2]) > luma(sc[2]) + 0.10,
        "expected rim boost: char={:?} stage={:?}",
        cc[2],
        sc[2]
    );
    assert!(
        luma(cc[2]) > luma(fc[2]) + 0.05,
        "expected grazing rim > flat 1.0: char={:?} flat={:?}",
        cc[2],
        fc[2]
    );
    // Straight back-facing normal must NOT get a bogus rim boost above lit face.
    assert!(luma(cc[3]) < luma(cc[0]), "back normal rim leak: cc={cc:?}");

    // Stage keeps vibrant natural lighting without excessive contrast or rim bloom.
    assert!(luma(sc[0]) > luma(sc[2]) && luma(sc[2]) > luma(sc[1]));
    assert!(luma(sc[1]) >= 0.78, "stage shadow too dark: {:?}", sc[1]);
    assert!(
        luma(sc[2]) <= luma(sc[0]) + 1e-4,
        "stage should not rim-bloom: sc={sc:?}"
    );

    // Flat preset yields exact [1.0, 1.0, 1.0, 1.0] for both character and stage.
    for c in fc {
        assert_eq!(*c, [1.0, 1.0, 1.0, 1.0]);
    }
    let stage_flat = sub.project_skinned_to_mesh3d(
        "sf",
        &positions,
        &normals,
        &cam,
        &PhyreRenderOptions::stage_opaque().with_lighting_preset(PhyreLightingPreset::Flat),
    );
    for c in stage_flat[0].vertex_colors.as_ref().unwrap() {
        assert_eq!(*c, [1.0, 1.0, 1.0, 1.0]);
    }

    // All 4 presets produce distinct, finite, in-range RGBA vertex colors.
    let mut lit_samples = Vec::new();
    for &preset in PhyreLightingPreset::all() {
        let opts = PhyreRenderOptions::character().with_lighting_preset(preset);
        let cmds = sub.project_skinned_to_mesh3d("p", &positions, &normals, &cam, &opts);
        let cols = cmds[0].vertex_colors.as_ref().unwrap();
        for c in cols {
            for &ch in &c[..3] {
                assert!(
                    ch.is_finite() && (0.0..=1.25).contains(&ch),
                    "{preset:?} RGB out of range: {c:?}"
                );
            }
            assert_eq!(c[3], 1.0);
        }
        lit_samples.push((preset, cols[0], cols[1], cols[2]));
    }

    // Check pairwise distinctness across all 4 presets.
    for i in 0..lit_samples.len() {
        for j in (i + 1)..lit_samples.len() {
            let (_, a0, _, _) = lit_samples[i];
            let (_, b0, _, _) = lit_samples[j];
            let diff = (a0[0] - b0[0]).abs() + (a0[1] - b0[1]).abs() + (a0[2] - b0[2]).abs();
            assert!(
                diff > 0.02,
                "presets {:?} and {:?} too similar: {a0:?} vs {b0:?}",
                lit_samples[i].0,
                lit_samples[j].0
            );
        }
    }

    // WarmSunset is warmer than CoolNight; CoolNight is cooler than Studio.
    let warm_lit = lit_samples[1].1;
    let cool_lit = lit_samples[2].1;
    assert!(
        warm_lit[0] > warm_lit[2],
        "warm should lean amber: {warm_lit:?}"
    );
    assert!(
        cool_lit[2] > cool_lit[0],
        "cool should lean blue: {cool_lit:?}"
    );
}
