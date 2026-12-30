use std::collections::HashMap;
use std::sync::Arc;

use ogw_audio::AwbEntry;
use ogw_gfx::{DecodedGim, DecodedPspTex, GimPixelFormat};
use ogw_script::{AnoUvEntry, AnoUvTable};

use super::audio_tables::resolve_cached_awb_index;
use super::phyre3d::{
    infer_gen3_part_role, match_gen3_texture_key, should_keep_gen3_mesh, DecodedBundleTex,
    Gen3PhyrePartRole,
};
use super::portraits::{build_ano_portrait_asset, find_ano_uv_entry};
use super::textures::{
    crop_padded_512_right_black_bar, crop_padded_512_top_layer, is_excluded_title_backdrop_name,
    is_excluded_title_backdrop_path, is_excluded_title_logo_path, is_valid_title_backdrop_image,
    is_valid_title_logo_image, maybe_crop_ano_fullscreen,
};

#[test]
fn crops_padded_512x512_top_aligned_layers_and_preserves_full_frames() {
    let mut rgba = vec![0u8; 512 * 512 * 4];
    for y in 0..300 {
        for x in 0..512 {
            let i = (y * 512 + x) * 4;
            rgba[i] = 120;
            rgba[i + 1] = 180;
            rgba[i + 2] = 220;
            rgba[i + 3] = 255;
        }
    }
    let padded = DecodedGim {
        width: 512,
        height: 512,
        rgba,
        pixel_format: GimPixelFormat::Rgba8888,
        swizzled: false,
        file_info: None,
    };
    let cropped = crop_padded_512_top_layer(&padded).expect("crops 512x300 content");
    assert_eq!(cropped.width, 512);
    assert_eq!(cropped.height, 300);
    assert_eq!(cropped.rgba.len(), 512 * 300 * 4);

    let full = DecodedGim {
        width: 512,
        height: 512,
        rgba: vec![255u8; 512 * 512 * 4],
        pixel_format: GimPixelFormat::Rgba8888,
        swizzled: false,
        file_info: None,
    };
    assert!(crop_padded_512_top_layer(&full).is_none());
}

#[test]
fn crops_padded_512x512_right_black_bar() {
    let mut rgba = vec![0u8; 512 * 512 * 4];
    for y in 0..512 {
        for x in 0..480 {
            let i = (y * 512 + x) * 4;
            rgba[i..i + 4].copy_from_slice(&[120, 90, 60, 255]);
        }
        for x in 480..512 {
            let i = (y * 512 + x) * 4;
            rgba[i..i + 4].copy_from_slice(&[0, 0, 0, 255]);
        }
    }
    let padded = DecodedGim {
        width: 512,
        height: 512,
        rgba,
        pixel_format: ogw_gfx::GimPixelFormat::Rgba5650,
        swizzled: false,
        file_info: None,
    };
    let cropped = crop_padded_512_right_black_bar(&padded).expect("crops 480x512");
    assert_eq!((cropped.width, cropped.height), (480, 512));

    // 480x272 content embedded in 512x512 with 1px bleed at x=480 crops to 480x272
    let mut rgba272 = vec![0u8; 512 * 512 * 4];
    for y in 0..272 {
        for x in 0..=480 {
            let i = (y * 512 + x) * 4;
            rgba272[i..i + 4].copy_from_slice(&[80, 120, 160, 255]);
        }
    }
    let padded272 = DecodedGim {
        width: 512,
        height: 512,
        rgba: rgba272,
        pixel_format: ogw_gfx::GimPixelFormat::Rgba5650,
        swizzled: false,
        file_info: None,
    };
    let cropped272 = crop_padded_512_right_black_bar(&padded272).expect("crops 480x272");
    assert_eq!((cropped272.width, cropped272.height), (480, 272));

    let mut non_black = padded;
    let idx = (10 * 512 + 500) * 4;
    non_black.rgba[idx] = 200;
    assert!(crop_padded_512_right_black_bar(&non_black).is_none());
}

#[test]
fn crops_padded_1024x1024_right_black_bar_and_top_layer() {
    // 1024x1024 with 960x544 content (2px bleed at 960..=961 allowed; right pad 964..1024 black).
    let mut rgba_544 = vec![0u8; 1024 * 1024 * 4];
    for y in 0..544usize {
        for x in 0..962usize {
            let i = (y * 1024 + x) * 4;
            rgba_544[i..i + 4].copy_from_slice(&[90, 130, 170, 255]);
        }
    }
    let padded_544 = DecodedGim {
        width: 1024,
        height: 1024,
        rgba: rgba_544,
        pixel_format: GimPixelFormat::Rgba8888,
        swizzled: false,
        file_info: None,
    };
    let cropped_544 = crop_padded_512_right_black_bar(&padded_544).expect("crops 960x544");
    assert_eq!((cropped_544.width, cropped_544.height), (960, 544));

    // Content below row 548 keeps full 1024 height while cropping right black bar to 960.
    let mut rgba_tall = vec![0u8; 1024 * 1024 * 4];
    for y in 0..700usize {
        for x in 0..960usize {
            let i = (y * 1024 + x) * 4;
            rgba_tall[i..i + 4].copy_from_slice(&[120, 80, 40, 255]);
        }
    }
    let padded_tall = DecodedGim {
        width: 1024,
        height: 1024,
        rgba: rgba_tall,
        pixel_format: GimPixelFormat::Rgba8888,
        swizzled: false,
        file_info: None,
    };
    let cropped_tall = crop_padded_512_right_black_bar(&padded_tall).expect("crops 960x1024");
    assert_eq!((cropped_tall.width, cropped_tall.height), (960, 1024));

    // Top-aligned 1024x1024 transparent-bottom layer crops proportionally (600px opaque).
    let mut rgba_top = vec![0u8; 1024 * 1024 * 4];
    for y in 0..600usize {
        for x in 0..1024usize {
            let i = (y * 1024 + x) * 4;
            rgba_top[i..i + 4].copy_from_slice(&[200, 150, 100, 255]);
        }
    }
    let padded_top = DecodedGim {
        width: 1024,
        height: 1024,
        rgba: rgba_top,
        pixel_format: GimPixelFormat::Rgba8888,
        swizzled: false,
        file_info: None,
    };
    let cropped_top = crop_padded_512_top_layer(&padded_top).expect("crops 1024x600");
    assert_eq!((cropped_top.width, cropped_top.height), (1024, 600));
}

#[cfg(test)]
mod ano_tests {
    use super::*;
    use ogw_gfx::PspTexFormat;

    fn make_solid_psp(w: u32, h: u32) -> DecodedPspTex {
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                rgba[off] = (x & 0xFF) as u8;
                rgba[off + 1] = (y & 0xFF) as u8;
                rgba[off + 2] = 0xAA;
                rgba[off + 3] = 0xFF;
            }
        }
        DecodedPspTex {
            width: w,
            height: h,
            format: PspTexFormat::Index8Rgba8888,
            id_or_hash: 0,
            pad0: 0,
            pad1: 0,
            rgba,
        }
    }

    #[test]
    fn crops_fullscreen_ano_bg_only() {
        let bg = make_solid_psp(512, 512);
        let cropped = maybe_crop_ano_fullscreen("BG051_01_00.PSP", bg.clone()).unwrap();
        assert_eq!((cropped.width, cropped.height), (480, 272));
        let ui = maybe_crop_ano_fullscreen("ADV_00.PSP", bg).unwrap();
        assert_eq!((ui.width, ui.height), (512, 512));
    }

    #[test]
    fn slices_ano_portrait_for_all_three_uv_layouts() {
        let tex = make_solid_psp(256, 512);
        let uv_table = AnoUvTable {
            entries: vec![
                AnoUvEntry {
                    tex_id: 0x0100,
                    mouth_rect: [0, 396, 24, 20],
                    mouth_dst: [101, 84],
                    eye_rect: [0, 288, 52, 36],
                    eye_dst: [86, 59],
                    layout_flag: 0,
                },
                AnoUvEntry {
                    tex_id: 0x2100,
                    mouth_rect: [224, 0, 28, 24],
                    mouth_dst: [96, 108],
                    eye_rect: [0, 288, 64, 44],
                    eye_dst: [77, 73],
                    layout_flag: 1,
                },
                AnoUvEntry {
                    tex_id: 0x2500,
                    mouth_rect: [224, 0, 24, 20],
                    mouth_dst: [98, 113],
                    eye_rect: [0, 288, 76, 56],
                    eye_dst: [72, 71],
                    layout_flag: 2,
                },
            ],
        };

        assert_eq!(
            find_ano_uv_entry(&uv_table, "CHR01_00_00_01.PSP")
                .unwrap()
                .tex_id,
            0x0100
        );
        // Layout 0: body 256x288, expression 1 eye starts at x=52, y=288; mouth starts at x=52, y=396
        let p0 = build_ano_portrait_asset(&tex, &uv_table.entries[0], "CHR01.PSP".into()).unwrap();
        let l0 = p0.layout.as_ref().unwrap();
        assert_eq!(l0.canvas_size, [256.0, 288.0]);
        let e1 = &l0.expression_layers[&1];
        assert_eq!(
            &p0.layers[e1.face[0]].rgba[0..4],
            &[52, 288u32 as u8, 0xAA, 0xFF]
        );
        assert_eq!(
            &p0.layers[e1.mouth[0]].rgba[0..4],
            &[52, 396u32 as u8, 0xAA, 0xFF]
        );

        // Layout 1: body 224x288, expression 1 mouth 2 is at x=224, y=(1*3+2)*24=120
        let p1 = build_ano_portrait_asset(&tex, &uv_table.entries[1], "CHR21.PSP".into()).unwrap();
        let l1 = p1.layout.as_ref().unwrap();
        assert_eq!(l1.canvas_size, [224.0, 288.0]);
        let e1_m2 = l1.expression_layers[&1].mouth[2];
        assert_eq!(&p1.layers[e1_m2].rgba[0..4], &[224, 120, 0xAA, 0xFF]);

        // Layout 2: body 224x288, expression 1 blink 2 is at x=2*76=152, y=288+56=344
        let p2 = build_ano_portrait_asset(&tex, &uv_table.entries[2], "CHR25.PSP".into()).unwrap();
        let l2 = p2.layout.as_ref().unwrap();
        assert_eq!(l2.canvas_size, [224.0, 288.0]);
        let e1_b2 = l2.expression_layers[&1].face[2];
        assert_eq!(
            &p2.layers[e1_b2].rgba[0..4],
            &[152, 344u32 as u8, 0xAA, 0xFF]
        );
    }

    #[test]
    fn find_ano_uv_entry_indexes_pose_before_outfit() {
        let uv_table = AnoUvTable {
            entries: vec![
                AnoUvEntry {
                    tex_id: 0x0500,
                    mouth_rect: [0, 396, 20, 16],
                    mouth_dst: [105, 88],
                    eye_rect: [0, 288, 52, 36],
                    eye_dst: [88, 62],
                    layout_flag: 0,
                },
                AnoUvEntry {
                    tex_id: 0x0501,
                    mouth_rect: [0, 396, 20, 16],
                    mouth_dst: [102, 90],
                    eye_rect: [0, 288, 48, 36],
                    eye_dst: [84, 65],
                    layout_flag: 0,
                },
                AnoUvEntry {
                    tex_id: 0x0600,
                    mouth_rect: [0, 384, 20, 16],
                    mouth_dst: [103, 70],
                    eye_rect: [0, 288, 48, 32],
                    eye_dst: [91, 43],
                    layout_flag: 0,
                },
                AnoUvEntry {
                    tex_id: 0x0601,
                    mouth_rect: [0, 384, 20, 16],
                    mouth_dst: [93, 70],
                    eye_rect: [0, 288, 44, 32],
                    eye_dst: [81, 42],
                    layout_flag: 0,
                },
            ],
        };

        // `CHR{ch}_{pose}_{outfit}_{variant}.PSP`: low byte of tex_id is parts[1] (pose), not parts[2] (outfit).
        assert_eq!(
            find_ano_uv_entry(&uv_table, "CHR05_00_01_01.PSP")
                .unwrap()
                .tex_id,
            0x0500
        );
        assert_eq!(
            find_ano_uv_entry(&uv_table, "CHR06_00_01_02.PSP")
                .unwrap()
                .tex_id,
            0x0600
        );
        assert_eq!(
            find_ano_uv_entry(&uv_table, "CHR06_01_00_02.PSP")
                .unwrap()
                .tex_id,
            0x0601
        );
        // Unknown pose falls back to default pose 00 for the character.
        assert_eq!(
            find_ano_uv_entry(&uv_table, "CHR06_99_00_00.PSP")
                .unwrap()
                .tex_id,
            0x0600
        );
    }

    #[test]
    fn gen3_bundle_filter_and_duplicate_face_texture_disambiguation() {
        // Fallback costumes embedded inside `kirino_uni_a.dat` and `kanako_bla.dat` must be excluded.
        assert!(should_keep_gen3_mesh(
            "kirino_uni_a",
            "kirino_uni_a_body.dae.phyre",
            false
        ));
        assert!(should_keep_gen3_mesh(
            "kirino_uni_a",
            "kirino_uni_a_hair.dae.phyre",
            false
        ));
        assert!(should_keep_gen3_mesh(
            "kirino_uni_a",
            "kirino_base_face.dae.phyre",
            false
        ));
        assert!(!should_keep_gen3_mesh(
            "kirino_uni_a",
            "kirino_uni_b_body.dae.phyre",
            false
        ));
        assert!(!should_keep_gen3_mesh(
            "kirino_uni_a",
            "kirino_uni_b_hair.dae.phyre",
            false
        ));
        assert!(should_keep_gen3_mesh(
            "kanako_bla",
            "kanako_bla_body.dae.phyre",
            false
        ));
        assert!(!should_keep_gen3_mesh(
            "kanako_bla",
            "kanako_whi_body.dae.phyre",
            false
        ));
        assert!(should_keep_gen3_mesh(
            "kanako_clo_b_h",
            "kanako_clo_b_body.dae.phyre",
            false
        ));
        assert!(should_keep_gen3_mesh(
            "kirino_uni_a",
            "kirino_acce_headphone+head_top.dae.phyre",
            false
        ));
        assert_eq!(
            infer_gen3_part_role("kanako_mel_stick+palm_r.dae.phyre", false),
            Gen3PhyrePartRole::Accessory {
                attach_bone: "palm_r".to_string()
            }
        );

        let dummy_img = Arc::new(DecodedGim {
            width: 1,
            height: 1,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            rgba: vec![255, 255, 255, 255],
            file_info: None,
        });
        let textures = vec![
            DecodedBundleTex {
                key: "uni_b_face".into(),
                name_low: "kirino_base_face.dds.phyre".into(),
                header_low: "mysis/chara/kirino/kirino_uni_b/sourceimages/kirino_base_face.dds"
                    .into(),
                raw_len: 10_000,
                img: Arc::clone(&dummy_img),
            },
            DecodedBundleTex {
                key: "main_face".into(),
                name_low: "kirino_base_face.dds.phyre".into(),
                header_low: "mysis/chara/kirino/kirino_face/sourceimages/kirino_base_face.dds"
                    .into(),
                raw_len: 1_000_000,
                img: Arc::clone(&dummy_img),
            },
            DecodedBundleTex {
                key: "facial_face".into(),
                name_low: "kirino_base_face.dds.phyre".into(),
                header_low: "mysis/chara/kirino/kirino_facial/sourceimages/kirino_base_face.dds"
                    .into(),
                raw_len: 10_000,
                img: dummy_img,
            },
        ];
        assert_eq!(
            match_gen3_texture_key(
                "mysis/chara/kirino/kirino_face/sourceimages/kirino_base_face.dds",
                &textures
            )
            .as_deref(),
            Some("main_face")
        );
        // Stem fallback prefers highest-resolution entry.
        assert_eq!(
            match_gen3_texture_key("kirino_base_face.dds", &textures).as_deref(),
            Some("main_face")
        );
    }

    #[test]
    fn cached_awb_index_lookup_matches_cue_id_and_positional_fallback() {
        let entries = vec![
            AwbEntry {
                index: 0,
                cue_id: 10,
                offset: 128,
                size: 64,
            },
            AwbEntry {
                index: 1,
                cue_id: 25,
                offset: 192,
                size: 64,
            },
        ];
        let mut cue_to_idx = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            cue_to_idx.entry(e.cue_id).or_insert(i);
        }
        assert_eq!(resolve_cached_awb_index(&entries, &cue_to_idx, 25), Some(1));
        assert_eq!(resolve_cached_awb_index(&entries, &cue_to_idx, 10), Some(0));
        assert_eq!(resolve_cached_awb_index(&entries, &cue_to_idx, 1), Some(1));
        assert_eq!(resolve_cached_awb_index(&entries, &cue_to_idx, 99), None);
    }

    #[test]
    fn title_backdrop_filters_reject_minigames_masks_and_portrait_sprites() {
        assert!(is_excluded_title_backdrop_path(
            "resource.dat/image_block.dat/image_block_title.dat/title_chara.gim.gz"
        ));
        assert!(!is_excluded_title_backdrop_path(
            "res.dat/image_title/image_title/id_bg.gim.gz"
        ));
        assert!(is_excluded_title_backdrop_name("sg_title_logo.gim.gz"));
        assert!(is_excluded_title_backdrop_name("ex_thu_01.gim.gz"));
        assert!(!is_excluded_title_backdrop_name("id_bg.gim.gz"));

        let portrait = DecodedGim {
            width: 128,
            height: 256,
            rgba: vec![255; 128 * 256 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(!is_valid_title_backdrop_image(&portrait));

        let mask = DecodedGim {
            width: 512,
            height: 272,
            rgba: vec![0; 512 * 272 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(!is_valid_title_backdrop_image(&mask));

        let mut landscape = DecodedGim {
            width: 512,
            height: 272,
            rgba: vec![255; 512 * 272 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        // Give it a dark sky color so it isn't mostly flat white.
        for px in landscape.rgba.as_chunks_mut::<4>().0 {
            *px = [64, 140, 220, 255];
        }
        assert!(is_valid_title_backdrop_image(&landscape));
    }

    #[test]
    fn title_logo_filters_reject_minigame_and_vertical_sprites() {
        assert!(is_excluded_title_logo_path(
            "resource.dat/image_block.dat/image_block_title.dat/logo.gim.gz"
        ));
        assert!(is_excluded_title_logo_path(
            "resource.dat/minigame/title/logo.gim.gz"
        ));
        assert!(!is_excluded_title_logo_path(
            "res.dat/image_title/sg_title_logo.gim.gz"
        ));

        let make_logo_rgba = |w: u32, h: u32, fill_ratio_pct: usize| -> Vec<u8> {
            let total = (w as usize) * (h as usize);
            let opaque_count = total * fill_ratio_pct / 100;
            let mut rgba = vec![0u8; total * 4];
            for (i, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                if i < opaque_count {
                    px.copy_from_slice(&[255, 255, 255, 255]);
                }
            }
            rgba
        };

        let vertical = DecodedGim {
            width: 128,
            height: 256,
            rgba: make_logo_rgba(128, 256, 35),
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(!is_valid_title_logo_image(&vertical));

        let opaque_splash = DecodedGim {
            width: 480,
            height: 272,
            rgba: make_logo_rgba(480, 272, 100),
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(!is_valid_title_logo_image(&opaque_splash));

        let horizontal = DecodedGim {
            width: 320,
            height: 120,
            rgba: make_logo_rgba(320, 120, 35),
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(is_valid_title_logo_image(&horizontal));

        let near_square = DecodedGim {
            width: 100,
            height: 110,
            rgba: make_logo_rgba(100, 110, 50),
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(is_valid_title_logo_image(&near_square));
    }

    #[test]
    fn open_cached_cpk_streams_entries_without_full_archive_reload() {
        use ogw_vfs::{build_synthetic_cpk, MountedVfs};
        use std::time::{SystemTime, UNIX_EPOCH};

        let base = std::env::temp_dir().join(format!(
            "ogw_cpk_cache_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let usrdir = base.join("PSP_GAME/USRDIR");
        std::fs::create_dir_all(&usrdir).unwrap();
        let cpk_bytes = build_synthetic_cpk(
            1,
            2048,
            &[
                ("", "sample.bin", 0, 7, b"CACHED!"),
                ("sub", "other.bin", 1, 5, b"WORLD"),
            ],
        );
        std::fs::write(usrdir.join("DATA.cpk"), &cpk_bytes).unwrap();

        let mut vfs = MountedVfs::open(&base).unwrap();
        let resolver = crate::assets::SceneAssetResolver::index(&vfs);
        let cpk1 = resolver
            .open_cached_cpk(&mut vfs, "PSP_GAME/USRDIR/DATA.cpk")
            .unwrap()
            .expect("DATA.cpk index");
        let cpk2 = resolver
            .open_cached_cpk(&mut vfs, "PSP_GAME/USRDIR/DATA.cpk")
            .unwrap()
            .expect("cached DATA.cpk index");
        assert!(Arc::ptr_eq(&cpk1, &cpk2));

        let entry = cpk1.find("sample.bin").unwrap().clone();
        let data = resolver
            .read_cpk_entry_decompressed(&mut vfs, &cpk1, "PSP_GAME/USRDIR/DATA.cpk", &entry)
            .unwrap();
        assert_eq!(data, b"CACHED!");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn builds_layered_sup_portrait_and_static_cutin_with_origin() {
        use ogw_gfx::{
            build_synthetic_sup, SupAnimFrame, SupAnimPart, SupAnimTrack, SupRect, SupSprite,
            SupSubRect,
        };

        let mut atlas = DecodedGim {
            width: 32,
            height: 32,
            rgba: vec![0u8; 32 * 32 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        let fill = |img: &mut DecodedGim, x0: u32, y0: u32, w: u32, h: u32, px: [u8; 4]| {
            for y in y0..(y0 + h) {
                for x in x0..(x0 + w) {
                    let i = ((y * img.width + x) * 4) as usize;
                    img.rgba[i..i + 4].copy_from_slice(&px);
                }
            }
        };
        // Body [0, 0, 16, 20], eye frames (4x2), mouth frames (3x2)
        fill(&mut atlas, 0, 0, 16, 20, [20, 40, 200, 255]);
        fill(&mut atlas, 16, 0, 4, 2, [0, 220, 0, 255]); // eye open
        fill(&mut atlas, 0, 20, 4, 2, [0, 160, 0, 255]); // eye half
        fill(&mut atlas, 16, 2, 4, 2, [0, 100, 0, 255]); // eye closed
        fill(&mut atlas, 4, 20, 3, 2, [220, 0, 0, 255]); // mouth closed
        fill(&mut atlas, 0, 22, 3, 2, [220, 120, 0, 255]); // mouth half
        fill(&mut atlas, 16, 4, 3, 2, [240, 240, 0, 255]); // mouth open

        let raw_bust = build_synthetic_sup(
            1.0,
            b"MIG.00.1PSP\0\0\0\0\0",
            SupRect {
                x: 0,
                y: 0,
                w: 16,
                h: 20,
            },
            &[
                SupSubRect {
                    id: 1,
                    x: 6,
                    y: 4,
                    w: 4,
                    h: 2,
                },
                SupSubRect {
                    id: 2,
                    x: 7,
                    y: 8,
                    w: 3,
                    h: 2,
                },
            ],
            &[
                SupAnimTrack {
                    chunk_type: 5,
                    name: "eye".into(),
                    param: Some(400),
                    parts: vec![SupAnimPart {
                        part_id: 1,
                        frames: vec![
                            SupAnimFrame {
                                param: 2,
                                src_x: 16,
                                src_y: 0,
                            },
                            SupAnimFrame {
                                param: 4,
                                src_x: 0,
                                src_y: 20,
                            },
                            SupAnimFrame {
                                param: 6,
                                src_x: 16,
                                src_y: 2,
                            },
                        ],
                    }],
                },
                SupAnimTrack {
                    chunk_type: 4,
                    name: "speak".into(),
                    param: None,
                    parts: vec![SupAnimPart {
                        part_id: 2,
                        frames: vec![
                            SupAnimFrame {
                                param: 4,
                                src_x: 4,
                                src_y: 20,
                            },
                            SupAnimFrame {
                                param: 8,
                                src_x: 0,
                                src_y: 22,
                            },
                            SupAnimFrame {
                                param: 12,
                                src_x: 16,
                                src_y: 4,
                            },
                        ],
                    }],
                },
                SupAnimTrack {
                    chunk_type: 4,
                    name: "close".into(),
                    param: None,
                    parts: vec![SupAnimPart {
                        part_id: 2,
                        frames: vec![SupAnimFrame {
                            param: 2,
                            src_x: 4,
                            src_y: 20,
                        }],
                    }],
                },
            ],
        );
        let sup_bust = SupSprite::parse(&raw_bust).unwrap();
        let asset = crate::assets::build_sup_portrait_asset(
            &sup_bust,
            &atlas,
            "DATA.cpk/C_TEST.SUP".into(),
        );
        assert_eq!((asset.layers[0].width, asset.layers[0].height), (16, 20));
        assert_eq!(&asset.layers[0].rgba[0..4], &[20, 40, 200, 255]);
        let layout = asset.layout.expect("bust .sup should emit layout");
        assert_eq!(layout.canvas_size, [16.0, 20.0]);
        assert_eq!(layout.origin, Some([8.0, 20.0]));
        assert_eq!(layout.face_rect, [6.0, 4.0, 4.0, 2.0]);
        assert_eq!(layout.mouth_rect, [7.0, 8.0, 3.0, 2.0]);
        let expr0 = &layout.expression_layers[&0];
        assert_eq!(&asset.layers[expr0.face[0]].rgba[0..4], &[0, 220, 0, 255]);
        assert_eq!(&asset.layers[expr0.face[1]].rgba[0..4], &[0, 160, 0, 255]);
        assert_eq!(&asset.layers[expr0.face[2]].rgba[0..4], &[0, 100, 0, 255]);
        assert_eq!(&asset.layers[expr0.mouth[0]].rgba[0..4], &[220, 0, 0, 255]);
        assert_eq!(
            &asset.layers[expr0.mouth[1]].rgba[0..4],
            &[220, 120, 0, 255]
        );
        assert_eq!(
            &asset.layers[expr0.mouth[2]].rgba[0..4],
            &[240, 240, 0, 255]
        );

        // Static cut-in with no sub-rects or tracks keeps a single cropped layer + centered origin.
        let mut raw_ci = build_synthetic_sup(
            1.0,
            b"MIG.00.1PSP\0\0\0\0\0",
            SupRect {
                x: 0,
                y: 0,
                w: 12,
                h: 10,
            },
            &[],
            &[],
        );
        // Set origin_y to 5 (vertical center, mirroring CI003.SUP).
        let t2_off = 20 + 16;
        raw_ci[t2_off + 28..t2_off + 32].copy_from_slice(&5i32.to_le_bytes());
        let sup_ci = SupSprite::parse(&raw_ci).unwrap();
        let ci_asset =
            crate::assets::build_sup_portrait_asset(&sup_ci, &atlas, "DATA.cpk/CI001.SUP".into());
        assert_eq!(ci_asset.layers.len(), 1);
        assert_eq!(
            (ci_asset.layers[0].width, ci_asset.layers[0].height),
            (12, 10)
        );
        let ci_layout = ci_asset.layout.expect("cut-in .sup should emit origin");
        assert_eq!(ci_layout.origin, Some([6.0, 5.0]));
        assert!(ci_layout.expression_layers.is_empty());
    }
}
