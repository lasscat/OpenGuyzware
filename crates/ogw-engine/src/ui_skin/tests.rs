use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use ogw_gfx::{
    CompositeUiUpscaler, DecodedGim, GimPixelFormat, PassthroughUiUpscaler, UiTextureMeta,
    UiTextureUpscaler, UiUpscaleConfig, UiUpscaleMethod,
};

use super::{palette_for_surface_luma, sample_interior_luma, UiSkinBuilder};

fn make_rgba_gim(width: u32, height: u32, rgba: [u8; 4]) -> DecodedGim {
    let mut buf = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..(width * height) {
        buf.extend_from_slice(&rgba);
    }
    DecodedGim {
        width,
        height,
        rgba: buf,
        pixel_format: GimPixelFormat::Rgba8888,
        swizzled: false,
        file_info: None,
    }
}

#[test]
fn sample_interior_luma_handles_bright_dark_and_semi_transparent_interiors() {
    let white = make_rgba_gim(20, 20, [250, 250, 250, 255]);
    let black = make_rgba_gim(20, 20, [10, 10, 10, 255]);
    assert!(sample_interior_luma(&white, [0, 0, 20, 20]) > 0.95);
    assert!(sample_interior_luma(&black, [0, 0, 20, 20]) < 0.08);

    // Simulate Toradora-style parchment box: opaque dark-red border, semi-transparent cream interior
    let mut win = make_rgba_gim(40, 20, [235, 225, 200, 96]);
    for y in 0..20 {
        for x in 0..40 {
            if !(4..36).contains(&x) || !(3..17).contains(&y) {
                let i = ((y * 40 + x) * 4) as usize;
                win.rgba[i..i + 4].copy_from_slice(&[200, 20, 20, 255]);
            }
        }
    }
    // At alpha >= 128 only border pixels would match; wait, central 60% excludes the border,
    // so fallback to alpha >= 32 samples the cream interior accurately!
    let luma = sample_interior_luma(&win, [0, 0, 40, 20]);
    assert!(luma > 0.80, "expected light parchment luma, got {luma}");

    let empty = make_rgba_gim(16, 16, [0, 0, 0, 0]);
    assert_eq!(sample_interior_luma(&empty, [0, 0, 16, 16]), 0.0);
}

#[test]
fn palette_for_surface_luma_ensures_high_contrast_for_light_and_dark_surfaces() {
    let light = palette_for_surface_luma(0.85, Some(0.95), [0.42, 0.80, 0.24], [0.92, 0.44, 0.56]);
    assert!(light.is_light_surface);
    assert!(light.dialogue_text[0] < 0.25 && light.dialogue_text[1] < 0.25);
    assert!(light.body_text[0] < 0.25 && light.body_text[1] < 0.25);
    assert!(light.body_shadow.is_none());

    let dark = palette_for_surface_luma(0.18, Some(0.12), [0.24, 0.72, 0.96], [0.98, 0.62, 0.22]);
    assert!(!dark.is_light_surface);
    assert!(dark.dialogue_text[0] > 0.90 && dark.dialogue_text[1] > 0.90);
    assert!(dark.body_text[0] > 0.90 && dark.body_text[1] > 0.90);
    assert!(dark.body_shadow.is_some());

    // Mixed case: light dialogue window, dark menu backdrop
    let mixed = palette_for_surface_luma(0.82, Some(0.18), [0.80, 0.20, 0.20], [0.90, 0.60, 0.20]);
    assert!(!mixed.is_light_surface);
    assert!(mixed.dialogue_text[0] < 0.25);
    assert!(mixed.body_text[0] > 0.90);
}

#[test]
fn builder_trims_pot_padding_and_crops_512x272_fullscreen() {
    let cfg = UiUpscaleConfig::default();
    let upscaler = PassthroughUiUpscaler;
    let mut builder = UiSkinBuilder::new("ui_skin/TEST".to_string(), &upscaler, &cfg);

    // Padded sprite inside 64×32
    let mut sprite = make_rgba_gim(64, 32, [0, 0, 0, 0]);
    for y in 4..24 {
        for x in 6..46 {
            let i = ((y * 64 + x) * 4) as usize;
            sprite.rgba[i..i + 4].copy_from_slice(&[200, 120, 60, 255]);
        }
    }
    let slice = builder.slice_trimmed("btn", Arc::new(sprite), 16);
    assert_eq!(slice.tex_key, "ui_skin/TEST/btn");
    assert_eq!(slice.source_size, [40.0, 20.0]);
    assert!(slice.uv[0] > 6.0 / 64.0 && slice.uv[2] < 46.0 / 64.0);
    assert!(slice.uv[1] > 4.0 / 32.0 && slice.uv[3] < 24.0 / 32.0);
    let meta = builder.texture_meta["ui_skin/TEST/btn"];
    assert!(!meta.is_upscaled);
    assert_eq!((meta.source_width, meta.source_height), (64, 32));

    // PSP 512×272 fullscreen background crops right-edge 32px padding cleanly
    let bg = Arc::new(make_rgba_gim(512, 272, [255, 255, 255, 255]));
    let bg_slice = builder.slice_fullscreen_480x272("save_bg", bg);
    assert_eq!(bg_slice.source_size, [480.0, 272.0]);
    assert!(bg_slice.uv[2] < 480.0 / 512.0);

    // Non-512×272 fullscreen keeps full extent
    let hd_bg = Arc::new(make_rgba_gim(1280, 720, [255, 255, 255, 255]));
    let hd_slice = builder.slice_fullscreen_480x272("omake_bg", hd_bg);
    assert_eq!(hd_slice.source_size, [1280.0, 720.0]);

    // Shared atlas uploaded once across multiple slices
    let atlas = Arc::new(make_rgba_gim(128, 64, [255, 255, 255, 255]));
    let a = builder.slice_atlas_px("shared", atlas.clone(), [0, 0, 64, 32]);
    let b = builder.slice_atlas_px("shared", atlas, [64, 32, 64, 32]);
    assert_eq!(a.tex_key, b.tex_key);
    assert_eq!(builder.textures.len(), 4);
    assert!(a.uv[2] < 0.5 && b.uv[0] > 0.5);
}

#[test]
fn builder_invokes_custom_upscaler_and_scales_uv_preserving_logical_size() {
    struct Mock2xUpscaler {
        calls: AtomicUsize,
    }

    impl UiTextureUpscaler for Mock2xUpscaler {
        fn process_ui_texture(
            &self,
            _slot_id: &str,
            source: &DecodedGim,
            config: &UiUpscaleConfig,
        ) -> Option<(DecodedGim, UiTextureMeta)> {
            if !config.enabled {
                return None;
            }
            self.calls.fetch_add(1, Ordering::SeqCst);
            let upscaled = make_rgba_gim(source.width * 2, source.height * 2, [255, 255, 255, 255]);
            let meta = UiTextureMeta {
                source_width: source.width,
                source_height: source.height,
                effective_scale: 2.0,
                is_upscaled: true,
            };
            Some((upscaled, meta))
        }
    }

    let upscaler = Mock2xUpscaler {
        calls: AtomicUsize::new(0),
    };
    let cfg = UiUpscaleConfig {
        enabled: true,
        target_scale: 2,
        ..Default::default()
    };
    let mut builder = UiSkinBuilder::new("ui_skin/MOCK".to_string(), &upscaler, &cfg);

    let atlas = Arc::new(make_rgba_gim(100, 50, [255, 255, 255, 255]));
    let s1 = builder.slice_atlas_px("atlas", atlas.clone(), [10, 5, 40, 20]);
    let s2 = builder.slice_atlas_px("atlas", atlas, [50, 25, 40, 20]);

    // Atlas is processed exactly once despite two slices referencing it.
    assert_eq!(upscaler.calls.load(Ordering::SeqCst), 1);
    assert_eq!(builder.textures["ui_skin/MOCK/atlas"].width, 200);
    assert_eq!(builder.textures["ui_skin/MOCK/atlas"].height, 100);
    let meta = builder.texture_meta["ui_skin/MOCK/atlas"];
    assert!(meta.is_upscaled);
    assert!((meta.effective_scale - 2.0).abs() < f32::EPSILON);

    // Logical source_size stays unscaled; UVs stay normalized with 2x half-texel inset.
    assert_eq!(s1.source_size, [40.0, 20.0]);
    assert_eq!(s2.source_size, [40.0, 20.0]);
    assert!((s1.uv[0] - (20.5 / 200.0)).abs() < 1e-6);
    assert!((s1.uv[2] - (99.5 / 200.0)).abs() < 1e-6);
    assert!((s2.uv[1] - (50.5 / 100.0)).abs() < 1e-6);
}

#[test]
fn gen1_1_palette_keeps_notice_and_dialogue_text_high_contrast() {
    let pal = super::gen1_1::palette();
    let luma = |c: [f32; 4]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    assert!(
        luma(pal.dialogue_text) >= 0.90,
        "expected bright dialogue_text, got {:?}",
        pal.dialogue_text
    );
    assert!(
        luma(pal.notice_text) >= 0.85,
        "expected bright notice_text for OP 104 lines, got {:?}",
        pal.notice_text
    );
    assert!(
        luma(pal.nameplate_text) >= 0.90,
        "expected bright nameplate_text, got {:?}",
        pal.nameplate_text
    );
    assert!(
        luma(pal.choice_text) >= 0.90,
        "expected bright choice_text, got {:?}",
        pal.choice_text
    );
    assert!(pal.dialogue_shadow.is_some());
}

#[test]
fn builder_with_composite_upscaler_loads_loose_hd_png_and_preserves_logical_size() {
    let base = std::env::temp_dir().join(format!(
        "ogw_ui_skin_hd_pack_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let pack_dir = base.join("NPJH-50568/ui_hd");
    std::fs::create_dir_all(&pack_dir).unwrap();

    // Author a 200x100 loose HD PNG replacement for a 100x50 native atlas.
    let hd_src = make_rgba_gim(200, 100, [40, 180, 240, 255]);
    let png_bytes = ogw_gfx::encode_png_rgba(hd_src.width, hd_src.height, &hd_src.rgba).unwrap();
    std::fs::write(pack_dir.join("atlas.png"), png_bytes).unwrap();

    let upscaler = CompositeUiUpscaler::new(vec![base.clone()], "NPJH-50568");
    let cfg = UiUpscaleConfig {
        enabled: true,
        target_scale: 2,
        method: UiUpscaleMethod::Auto,
        allow_loose_hd_packs: true,
    };
    let mut builder = UiSkinBuilder::new("ui_skin/NPJH-50568".to_string(), &upscaler, &cfg);

    let atlas = Arc::new(make_rgba_gim(100, 50, [255, 255, 255, 255]));
    let s1 = builder.slice_atlas_px("atlas", atlas.clone(), [10, 5, 40, 20]);
    let s2 = builder.slice_atlas_px("atlas", atlas, [50, 25, 40, 20]);

    let stored = &builder.textures["ui_skin/NPJH-50568/atlas"];
    assert_eq!((stored.width, stored.height), (200, 100));
    assert_eq!(&stored.rgba[..4], &[40, 180, 240, 255]);
    let meta = builder.texture_meta["ui_skin/NPJH-50568/atlas"];
    assert!(meta.is_upscaled);
    assert!((meta.effective_scale - 2.0).abs() < f32::EPSILON);
    assert_eq!((meta.source_width, meta.source_height), (100, 50));

    // Logical source_size stays native 40x20 while UVs scale cleanly to the 200x100 PNG.
    assert_eq!(s1.source_size, [40.0, 20.0]);
    assert_eq!(s2.source_size, [40.0, 20.0]);
    assert!((s1.uv[0] - (20.5 / 200.0)).abs() < 1e-6);
    assert!((s1.uv[2] - (99.5 / 200.0)).abs() < 1e-6);
    assert!((s2.uv[1] - (50.5 / 100.0)).abs() < 1e-6);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn cpk_ssb_slices_atlases_cleanly_and_leaves_non_panel_slots_none() {
    let cfg = UiUpscaleConfig::default();
    let upscaler = PassthroughUiUpscaler;
    let mut builder = UiSkinBuilder::new("ui_skin/NPJH-50700".to_string(), &upscaler, &cfg);
    let mut skin = ogw_gfx::UiSkinSet {
        backlog_row_frame: Some(ogw_gfx::slice_full_texture("stale_backlog", 64, 256)),
        confirm_dialog_bg: Some(ogw_gfx::slice_full_texture("stale_dialog", 128, 128)),
        gallery_thumb_frame: Some(ogw_gfx::slice_full_texture("stale_gallery", 512, 512)),
        ..Default::default()
    };

    let luma = super::other_gens::apply_cpk_ssb_ui_assets(
        &mut skin,
        &mut builder,
        super::other_gens::CpkSsbUiAssets {
            common_message: Some(Arc::new(make_rgba_gim(512, 256, [48, 52, 58, 220]))),
            common_select: Some(Arc::new(make_rgba_gim(512, 64, [30, 60, 120, 230]))),
        },
    );
    assert!(luma.is_some_and(|v| v < 0.35));

    let win = skin.dialogue_window.as_ref().unwrap();
    let notice = skin.dialogue_window_notice.as_ref().unwrap();
    let skip = skin.status_skip.as_ref().unwrap();
    let auto = skin.status_auto.as_ref().unwrap();
    assert_eq!(win.source_size, [478.0, 106.0]);
    assert_eq!(notice.source_size, [478.0, 106.0]);
    assert_eq!(skip.source_size, [61.0, 17.0]);
    assert_eq!(auto.source_size, [61.0, 17.0]);
    // All slices share one uploaded atlas and never overlap vertically/horizontally.
    assert_eq!(win.tex_key, notice.tex_key);
    assert_eq!(win.tex_key, skip.tex_key);
    assert!(win.uv[3] < notice.uv[1]);
    assert!(notice.uv[3] < skip.uv[1]);
    assert!(skip.uv[2] < auto.uv[0]);
    for slice in [win, notice, skip, auto] {
        assert!(slice.uv[0] >= 0.0 && slice.uv[2] <= 1.0);
        assert!(slice.uv[1] >= 0.0 && slice.uv[3] <= 1.0);
    }

    let sel = skin.choice_selected.as_ref().unwrap();
    let norm = skin.choice_normal.as_ref().unwrap();
    assert_eq!(sel.source_size, [291.0, 26.0]);
    assert_eq!(norm.source_size, [291.0, 26.0]);
    assert!(sel.nine_slice.is_some() && norm.nine_slice.is_some());
    assert!(sel.uv[3] < norm.uv[1]);
    assert_eq!(builder.textures.len(), 2);

    assert!(skin.dialogue_layout.nameplate_integrated);
    assert!(skin.backlog_row_frame.is_none());
    assert!(skin.confirm_dialog_bg.is_none());
    assert!(skin.gallery_thumb_frame.is_none());
}

#[test]
fn cpk_ano_slices_adv_window_and_calibrates_dark_panel_palette() {
    let cfg = UiUpscaleConfig::default();
    let upscaler = PassthroughUiUpscaler;
    let mut builder = UiSkinBuilder::new("ui_skin/ULJM-06115".to_string(), &upscaler, &cfg);
    let mut skin = ogw_gfx::UiSkinSet {
        load_bg: Some(ogw_gfx::slice_full_texture("stale_save", 512, 512)),
        save_bg: Some(ogw_gfx::slice_full_texture("stale_save", 512, 512)),
        gallery_bg: Some(ogw_gfx::slice_full_texture("stale_gallery", 512, 512)),
        gallery_music_bg: Some(ogw_gfx::slice_full_texture("stale_music", 512, 512)),
        gallery_cg_bg: Some(ogw_gfx::slice_full_texture("stale_cg", 512, 512)),
        ..Default::default()
    };

    // Bright white/pink atlas surrounding the dark translucent dialogue box at [224, 240, 192, 144].
    let mut atlas = make_rgba_gim(512, 512, [255, 255, 255, 255]);
    let [ax, ay, aw, ah] = super::other_gens::ANO_ADV_WINDOW_RECT;
    for y in ay..(ay + ah) {
        for x in ax..(ax + aw) {
            let i = ((y * 512 + x) * 4) as usize;
            atlas.rgba[i..i + 4].copy_from_slice(&[34, 17, 34, 187]);
        }
    }

    let (window_luma, menu_luma) = super::other_gens::apply_cpk_ano_ui_assets(
        &mut skin,
        &mut builder,
        super::other_gens::CpkAnoUiAssets {
            adv_00: Some(Arc::new(atlas)),
            option_bg_00: Some(Arc::new(make_rgba_gim(512, 512, [250, 220, 235, 255]))),
        },
    );

    let win = skin.dialogue_window.as_ref().unwrap();
    assert_eq!(win.source_size, [192.0, 144.0]);
    assert_eq!(
        win.nine_slice,
        Some(ogw_gfx::NineSliceInsets {
            left: 12.0,
            top: 12.0,
            right: 0.0,
            bottom: 12.0,
        })
    );
    // Half-texel inset keeps UVs strictly inside [224..416, 240..384], excluding white row y=239.
    assert!(win.uv[0] > 224.0 / 512.0 && win.uv[2] < 416.0 / 512.0);
    assert!(win.uv[1] > 240.0 / 512.0 && win.uv[3] < 384.0 / 512.0);

    // Interior luminance must reflect the dark window, not the bright surrounding atlas.
    assert!(
        window_luma.is_some_and(|v| v < 0.15),
        "expected dark window luma, got {window_luma:?}"
    );
    let pal = palette_for_surface_luma(
        window_luma.unwrap(),
        menu_luma,
        [0.34, 0.72, 0.94],
        [0.94, 0.76, 0.36],
    );
    let fg_luma = 0.2126 * pal.dialogue_text[0]
        + 0.7152 * pal.dialogue_text[1]
        + 0.0722 * pal.dialogue_text[2];
    assert!(
        fg_luma > 0.90,
        "expected bright dialogue ink on dark panel, got {:?}",
        pal.dialogue_text
    );
    assert!(pal.dialogue_shadow.is_some());

    // Genuine settings background stays wired; atlas-packed overlay slots are cleared.
    assert!(skin.settings_bg.is_some());
    assert!(skin.load_bg.is_none());
    assert!(skin.save_bg.is_none());
    assert!(skin.gallery_bg.is_none());
    assert!(skin.gallery_music_bg.is_none());
    assert!(skin.gallery_cg_bg.is_none());
}
