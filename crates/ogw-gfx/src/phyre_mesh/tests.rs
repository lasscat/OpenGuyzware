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
            resolve_alpha_mode: None,
        },
        PhyreScenePart {
            mesh: &stage_opaque,
            world_mats: None,
            options: PhyreRenderOptions::stage_opaque(),
            resolve_texture: &resolve_stage,
            resolve_alpha_mode: None,
        },
        PhyreScenePart {
            mesh: &char_opaque,
            world_mats: None,
            options: PhyreRenderOptions::character(),
            resolve_texture: &resolve_char,
            resolve_alpha_mode: None,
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

#[test]
fn decodes_multi_mesh_0x70_0x75_triplet_material_bindings() {
    use crate::phyre_common::INSTANCE_LIST_HEADER_SIZE;
    use crate::phyre_tex::{PHYR_HEADER_MIN_SIZE, PHYR_MAGIC, PHYR_PLATFORM_GCM};

    // Build a minimal valid PHYR namespace with the 7 classes referenced below.
    let classes = [
        "PAssetReferenceImport",
        "PDataBlockGCM",
        "PMaterial",
        "PMesh",
        "PMeshSegment",
        "PParameterBuffer",
    ];
    let mut str_tbl = Vec::new();
    let mut name_offs = Vec::new();
    for c in &classes {
        name_offs.push(str_tbl.len() as u32);
        str_tbl.extend_from_slice(c.as_bytes());
        str_tbl.push(0);
    }
    let mut ns = Vec::new();
    ns.extend_from_slice(&0x0102_0304u32.to_be_bytes());
    ns.extend_from_slice(&0u32.to_be_bytes()); // ns_size patched below
    ns.extend_from_slice(&0u32.to_be_bytes()); // type_count
    ns.extend_from_slice(&(classes.len() as u32).to_be_bytes());
    ns.extend_from_slice(&0u32.to_be_bytes()); // member_count
    ns.extend_from_slice(&(str_tbl.len() as u32).to_be_bytes());
    ns.extend_from_slice(&[0u8; 8]);
    for off in &name_offs {
        // 36-byte class def with name offset at +8
        let mut rec = [0u8; 36];
        rec[8..12].copy_from_slice(&off.to_be_bytes());
        ns.extend_from_slice(&rec);
    }
    ns.extend_from_slice(&str_tbl);
    let ns_len = ns.len() as u32;
    ns[4..8].copy_from_slice(&ns_len.to_be_bytes());

    // 4 imported textures (0=sky, 1=bark, 2=leaf, 3=flower).
    let imports = [
        "stage/sky.dds",
        "stage/bark.dds",
        "stage/leaf.dds",
        "stage/flower.dds",
    ];
    let mut imp_arr = Vec::new();
    let mut imp_offs = Vec::new();
    for s in &imports {
        imp_offs.push(imp_arr.len() as u32);
        imp_arr.extend_from_slice(s.as_bytes());
        imp_arr.push(0);
    }
    let imp_objs = vec![0u8; imports.len() * 12];

    // 5 segments across 3 meshes:
    //   mesh 0: seg[0] (local_mat=0 -> global 0 sky)
    //   mesh 1: seg[1] (local_mat=0 -> global 1 bark),
    //           seg[2] (local_mat=1 -> global 2 leaf),
    //           seg[3] (local_mat=2 -> global 3 flower)
    //   mesh 2: seg[4] (local_mat=0 -> global 2 leaf)
    let seg_local_mats = [0u32, 0, 1, 2, 0];
    let mut vram = Vec::new();
    let mut seg_objs = Vec::new();
    let mut db_objs = Vec::new();
    let tri_pos: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let tri_idx: [u16; 3] = [0, 1, 2];

    for &local_mat in &seg_local_mats {
        let idx_off = vram.len() as u32;
        for &i in &tri_idx {
            vram.extend_from_slice(&i.to_be_bytes());
        }
        vram.resize(vram.len().next_multiple_of(4), 0);
        let pos_off = vram.len() as u32;
        for p in &tri_pos {
            for &c in p {
                vram.extend_from_slice(&c.to_be_bytes());
            }
        }
        let mut seg = [0u8; 104];
        seg[0x00..0x04].copy_from_slice(&local_mat.to_be_bytes());
        seg[0x04..0x08].copy_from_slice(&(-1i32).to_be_bytes());
        seg[0x14..0x18].copy_from_slice(&1u32.to_be_bytes()); // vertex_data_count = 1
        seg[0x20..0x24].copy_from_slice(&2u32.to_be_bytes()); // raw_vc = vertex_count - 1
        seg[0x24..0x28].copy_from_slice(&3u32.to_be_bytes()); // index_count
        seg[0x34..0x38].copy_from_slice(&6u32.to_be_bytes()); // index_byte_size
        seg[0x3c..0x40].copy_from_slice(&idx_off.to_be_bytes());
        seg_objs.extend_from_slice(&seg);

        let mut db = [0u8; 80];
        db[0x00..0x04].copy_from_slice(&12u32.to_be_bytes()); // stride = 12 (pos)
        db[0x04..0x08].copy_from_slice(&3u32.to_be_bytes()); // element_count = 3
        db[0x24..0x28].copy_from_slice(&pos_off.to_be_bytes());
        db_objs.extend_from_slice(&db);
    }

    // Instance lists:
    // 0: PAssetReferenceImport (cnt=4)
    // 1: PDataBlockGCM (cnt=5)
    // 2: PMaterial (cnt=4)
    // 3: PMesh (cnt=3)
    // 4: PMeshSegment (cnt=5)
    // 5..=8: PParameterBuffer (cnt=1 each)
    let list_defs: Vec<(u32, u32, Vec<u8>, Vec<u8>)> = vec![
        (1, 4, imp_objs, imp_arr),
        (2, 5, db_objs, Vec::new()),
        (3, 4, vec![0u8; 4 * 16], Vec::new()),
        (4, 3, vec![0u8; 3 * 64], Vec::new()),
        (5, 5, seg_objs, Vec::new()),
        (6, 1, vec![0u8; 88], Vec::new()),
        (6, 1, vec![0u8; 88], Vec::new()),
        (6, 1, vec![0u8; 88], Vec::new()),
        (6, 1, vec![0u8; 88], Vec::new()),
    ];

    // User fixups: uf#1..#4 point to import_idx 0..4 (u16 BE).
    let mut uf_data = Vec::new();
    let mut uf_recs = Vec::new();
    for imp_i in 0u16..4 {
        let doff = uf_data.len() as u32;
        uf_data.extend_from_slice(&imp_i.to_be_bytes());
        uf_recs.extend_from_slice(&35u32.to_be_bytes());
        uf_recs.extend_from_slice(&2u32.to_be_bytes());
        uf_recs.extend_from_slice(&doff.to_be_bytes());
    }

    // Pointer fixups:
    let mut pf = Vec::new();
    // 1. PMaterial[0..4] -> PParameterBuffer lists 5..9
    pf.extend_from_slice(&[0x58, 0xbc]);
    for pb_list in 5u8..9 {
        pf.push(0);
        pf.push(pb_list);
    }
    // 2. 0x70 0x11 <seg_list=4> (start_seg, cnt) for 3 meshes: (0,1), (1,3), (4,1)
    pf.extend_from_slice(&[0x70, 0x11, 4, 0, 1, 1, 3, 4, 1]);
    // 3. 0x75 0x79 <mat_list=2> <pc=5> with intentionally out-of-order local_mat_idx for mesh 1
    pf.extend_from_slice(&[
        0x75, 0x79, 2, 5, //
        0, 0, 0, // mesh 0, mat 0 (sky), local 0
        1, 3, 2, // mesh 1, mat 3 (flower), local 2  (out of order!)
        1, 1, 0, // mesh 1, mat 1 (bark), local 0
        1, 2, 1, // mesh 1, mat 2 (leaf), local 1
        2, 2, 0, // mesh 2, mat 2 (leaf), local 0
    ]);
    // 4. PParameterBuffer[0..4] -> PUserFixup #1..#4
    for pb_idx in 0u8..4 {
        pf.extend_from_slice(&[0x58, 0x31, pb_idx, 9, 0x48, 0x39, pb_idx + 1]);
    }

    // Array fixup for PAssetReferenceImport string offsets at field 0x04.
    let mut af = Vec::new();
    // Minimal header: list 0, field 0x04, explicit u16/u32 offsets unsupported by brute guess —
    // extract_asset_strings fallback parses null-terminated `imp_arr` directly in order!
    af.clear();

    let mut body = Vec::new();
    for (cid, cnt, objs, arrs) in &list_defs {
        let mut lh = [0u8; INSTANCE_LIST_HEADER_SIZE];
        lh[0x00..0x04].copy_from_slice(&cid.to_be_bytes());
        lh[0x04..0x08].copy_from_slice(&cnt.to_be_bytes());
        let sz = (objs.len() + arrs.len()) as u32;
        lh[0x08..0x0c].copy_from_slice(&sz.to_be_bytes());
        lh[0x0c..0x10].copy_from_slice(&(objs.len() as u32).to_be_bytes());
        lh[0x10..0x14].copy_from_slice(&(arrs.len() as u32).to_be_bytes());
        body.extend_from_slice(&lh);
    }
    for (_, _, objs, arrs) in &list_defs {
        body.extend_from_slice(objs);
        body.extend_from_slice(arrs);
    }
    body.extend_from_slice(&uf_data);
    body.extend_from_slice(&uf_recs);
    body.extend_from_slice(&pf);
    body.extend_from_slice(&af);
    body.extend_from_slice(&vram);

    let mut phyr = vec![0u8; PHYR_HEADER_MIN_SIZE];
    phyr[0x00..0x04].copy_from_slice(PHYR_MAGIC);
    phyr[0x04..0x08].copy_from_slice(&(PHYR_HEADER_MIN_SIZE as u32).to_be_bytes());
    phyr[0x08..0x0c].copy_from_slice(&(ns.len() as u32).to_be_bytes());
    phyr[0x0c..0x10].copy_from_slice(PHYR_PLATFORM_GCM);
    phyr[0x10..0x14].copy_from_slice(&(list_defs.len() as u32).to_be_bytes());
    phyr[0x14..0x18].copy_from_slice(&(af.len() as u32).to_be_bytes());
    phyr[0x1c..0x20].copy_from_slice(&(pf.len() as u32).to_be_bytes());
    phyr[0x30..0x34].copy_from_slice(&4u32.to_be_bytes()); // uf_count
    phyr[0x34..0x38].copy_from_slice(&(uf_data.len() as u32).to_be_bytes());
    phyr[0x48..0x4c].copy_from_slice(&(vram.len() as u32).to_be_bytes());
    phyr.extend_from_slice(&ns);
    phyr.extend_from_slice(&body);

    let mesh = decode_phyre_mesh(&phyr).unwrap();
    assert_eq!(mesh.submeshes.len(), 5);
    let resolved: Vec<Option<&str>> = mesh
        .submeshes
        .iter()
        .map(|s| s.resolved_texture_ref.as_deref())
        .collect();
    assert_eq!(
        resolved,
        vec![
            Some("stage/sky.dds"),
            Some("stage/bark.dds"),
            Some("stage/leaf.dds"),
            Some("stage/flower.dds"),
            Some("stage/leaf.dds"),
        ]
    );
}

#[test]
fn compose_phyre_scene_commands_honors_per_submesh_alpha_modes() {
    let make_sub = |z: f32, tex: &str, mat_idx: u32| PhyreSubmesh {
        vertex_count: 3,
        index_count: 3,
        positions: vec![[-0.2, 1.0, z], [0.2, 1.0, z], [0.0, 1.4, z]],
        normals: vec![[0.0, 0.0, 1.0]; 3],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
        indices: vec![0, 1, 2],
        bounds_min: [-0.2, 1.0, z],
        bounds_max: [0.2, 1.4, z],
        material_index: mat_idx,
        matrix_index: -1,
        skin_bones: Vec::new(),
        skin_weights: Vec::new(),
        skin_indices: Vec::new(),
        resolved_texture_ref: Some(tex.to_string()),
    };
    let stage = PhyreMesh {
        submeshes: vec![
            make_sub(-3.0, "cloud_near", 0),
            make_sub(-1.0, "ground", 1),
            make_sub(-5.0, "cloud_far", 2),
            make_sub(-2.0, "leaves", 3),
        ],
        bounds_min: [-0.2, 1.0, -5.0],
        bounds_max: [0.2, 1.4, -1.0],
        texture_refs: Vec::new(),
        asset_refs: Vec::new(),
        skeleton: None,
        nodes: Vec::new(),
        materials: Vec::new(),
        import_refs: Vec::new(),
    };
    let cam = PhyreCamera {
        eye: [0.0, 1.2, 5.0],
        target: [0.0, 1.2, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_y_deg: 35.0,
        aspect: VIRTUAL_WIDTH / VIRTUAL_HEIGHT,
        near: 0.05,
        far: 100.0,
    };
    let resolve_tex = |s: &PhyreSubmesh| s.resolved_texture_ref.clone();
    let resolve_alpha = |s: &PhyreSubmesh| match s.resolved_texture_ref.as_deref() {
        Some("cloud_near" | "cloud_far") => AlphaMode::AlphaBlend,
        Some("leaves") => AlphaMode::AlphaTest { threshold: 0.4 },
        _ => AlphaMode::Opaque,
    };
    let part = PhyreScenePart {
        mesh: &stage,
        world_mats: None,
        options: PhyreRenderOptions::stage_opaque(),
        resolve_texture: &resolve_tex,
        resolve_alpha_mode: Some(&resolve_alpha),
    };
    let cmds = compose_phyre_scene_commands(&[part], &cam);
    assert_eq!(cmds.len(), 4);
    let keys: Vec<(String, AlphaMode, bool)> = cmds
        .iter()
        .map(|c| match c {
            DrawCommand::Mesh3d(m) => match &m.texture {
                crate::compositor::TextureRef::Cached(k) => {
                    (k.clone(), m.alpha_mode, m.depth_write)
                }
                _ => panic!("expected cached texture"),
            },
            _ => panic!("expected Mesh3d"),
        })
        .collect();
    assert_eq!(
        keys,
        vec![
            ("ground".to_string(), AlphaMode::Opaque, true),
            (
                "leaves".to_string(),
                AlphaMode::AlphaTest { threshold: 0.4 },
                true
            ),
            ("cloud_far".to_string(), AlphaMode::AlphaBlend, false),
            ("cloud_near".to_string(), AlphaMode::AlphaBlend, false),
        ]
    );
}
