use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::GlyphAtlas;
use crate::vn_ui::{push_panel_box, UiHitRect};

/// Title screen menu item view model.
pub struct TitleMenuItemView<'a> {
    pub index: usize,
    pub label: &'a str,
    pub enabled: bool,
    pub selected: bool,
}

/// Complete Title Screen & Main Menu view model rendered in virtual `480×272` space.
pub struct TitleScreenView<'a> {
    pub game_title: &'a str,
    pub subtitle: &'a str,
    pub backdrop_tex_key: Option<&'a str>,
    pub logo_tex_key: Option<&'a str>,
    pub logo_aspect: f32,
    pub items: &'a [TitleMenuItemView<'a>],
    pub footer_hint: &'a str,
}

/// Emits the native Title Screen & Main Menu overlay in virtual `480×272` space, returning
/// interactive button hit rectangles.
pub fn push_title_screen_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &TitleScreenView<'_>,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    // 1. Real title backdrop (or deep navy fallback)
    if let Some(bg_key) = view.backdrop_tex_key {
        out.push(QuadCommand::textured_hud(
            bg_key,
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [1.0, 1.0, 1.0, 1.0],
        ));
        // Smooth multi-strip horizontal gradient scrim fading from deep dark left edge to clear artwork
        let strips = 18usize;
        let scrim_end_x = 270.0;
        let strip_w = scrim_end_x / strips as f32;
        for i in 0..strips {
            let t = (i as f32 + 0.5) / strips as f32;
            let falloff = (1.0 - t) * (1.0 - t);
            let alpha = 0.80 * falloff;
            out.push(QuadCommand::solid_hud(
                [i as f32 * strip_w, 0.0, strip_w + 0.25, VIRTUAL_HEIGHT],
                [0.02, 0.04, 0.09, alpha],
            ));
        }
    } else {
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [0.04, 0.06, 0.12, 1.0],
        ));
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, 48.0],
            [0.07, 0.11, 0.20, 0.92],
        ));
    }

    // 2. Title Logo texture (top-right)
    if let Some(logo_key) = view.logo_tex_key {
        let aspect = view.logo_aspect.clamp(0.5, 4.5);
        let max_w = 236.0;
        let max_h = 84.0;
        let (lw, lh) = if max_w / aspect <= max_h {
            (max_w, max_w / aspect)
        } else {
            (max_h * aspect, max_h)
        };
        let lx = 220.0 + (248.0 - lw) * 0.5;
        let ly = 24.0 + (88.0 - lh) * 0.5;
        out.push(QuadCommand::textured_hud(
            logo_key,
            [lx, ly, lw, lh],
            [1.0, 1.0, 1.0, 0.98],
        ));
    }

    // Game title & disc subtitle banner (bottom-right card, auto-sized for 1-line or 2-line titles)
    let info_x = 212.0;
    let info_w = VIRTUAL_WIDTH - info_x - 10.0;
    let title_size = 9.0;
    let sub_size = 7.4;
    let wrapped_title =
        atlas.wrap_lines(view.game_title, info_w - 16.0, title_size, viewport_scale);
    let title_lines: Vec<String> = match wrapped_title.len() {
        0 => vec![String::new()],
        1 => vec![wrapped_title[0].clone()],
        2 => vec![wrapped_title[0].clone(), wrapped_title[1].clone()],
        _ => {
            let line2_raw = wrapped_title[1..].join(" ");
            let line2 =
                atlas.truncate_plain_text(&line2_raw, info_w - 16.0, title_size, viewport_scale);
            vec![wrapped_title[0].clone(), line2]
        }
    };
    let card_h = if title_lines.len() >= 2 { 47.0 } else { 36.0 };
    let footer_h = 16.0;
    let info_y = VIRTUAL_HEIGHT - footer_h - card_h - 6.0;

    push_panel_box(
        out,
        [info_x, info_y, info_w, card_h],
        [0.04, 0.06, 0.13, 0.84],
        [0.48, 0.74, 0.98, 0.65],
        0.9,
        0.28,
        true,
    );
    let mut ty = info_y + 5.5;
    for line in &title_lines {
        atlas.push_plain_text(
            out,
            line,
            info_x + 8.0,
            ty,
            title_size,
            viewport_scale,
            [1.0, 0.98, 0.92, 1.0],
            true,
        );
        ty += 11.2;
    }
    let sub_fit = atlas.truncate_plain_text(view.subtitle, info_w - 16.0, sub_size, viewport_scale);
    atlas.push_plain_text(
        out,
        &sub_fit,
        info_x + 8.0,
        info_y + card_h - 14.0,
        sub_size,
        viewport_scale,
        [0.74, 0.86, 0.98, 0.95],
        false,
    );

    // 3. Brand header badge above left menu stack (high contrast over any backdrop)
    push_panel_box(
        out,
        [15.0, 10.0, 176.0, 17.5],
        [0.03, 0.06, 0.12, 0.76],
        [0.48, 0.76, 1.0, 0.45],
        0.6,
        0.0,
        false,
    );
    atlas.push_plain_text(
        out,
        "OPENGUYZWARE",
        22.0,
        13.5,
        9.0,
        viewport_scale,
        [0.68, 0.90, 1.0, 0.98],
        true,
    );
    out.push(QuadCommand::solid_hud(
        [18.0, 27.0, 170.0, 1.2],
        [0.50, 0.80, 1.0, 0.78],
    ));

    // 4. Interactive Main Menu buttons (compact spacing supports 8 buttons cleanly in 480×272)
    let btn_x = 18.0;
    let btn_w = 172.0;
    let btn_h = if view.items.len() >= 8 { 22.0 } else { 25.0 };
    let gap = if view.items.len() >= 8 { 3.8 } else { 5.0 };
    let start_y = if view.items.len() >= 8 { 33.0 } else { 36.0 };

    let mut hits = Vec::with_capacity(view.items.len());
    for (row, item) in view.items.iter().enumerate() {
        let y = start_y + row as f32 * (btn_h + gap);
        let rect = [btn_x, y, btn_w, btn_h];
        hits.push(UiHitRect {
            index: item.index,
            rect,
        });

        let (bg, border, text_col) = if !item.enabled {
            (
                [0.06, 0.08, 0.13, 0.64],
                [0.34, 0.40, 0.50, 0.55],
                [0.64, 0.70, 0.80, 0.92],
            )
        } else if item.selected {
            (
                [0.14, 0.28, 0.50, 0.94],
                [0.64, 0.92, 1.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else {
            (
                [0.05, 0.09, 0.17, 0.84],
                [0.46, 0.60, 0.80, 0.72],
                [0.92, 0.95, 1.0, 0.96],
            )
        };

        push_panel_box(
            out,
            rect,
            bg,
            border,
            0.9,
            if item.enabled { 0.24 } else { 0.0 },
            item.enabled,
        );
        if item.selected && item.enabled {
            out.push(QuadCommand::solid_hud(
                [btn_x, y, 3.5, btn_h],
                [0.48, 0.92, 1.0, 1.0],
            ));
        }
        let lbl_fit = atlas.truncate_plain_text(item.label, btn_w - 20.0, 9.2, viewport_scale);
        atlas.push_plain_text(
            out,
            &lbl_fit,
            btn_x + 11.0,
            y + (btn_h - 10.0) * 0.5,
            9.2,
            viewport_scale,
            text_col,
            item.enabled,
        );
    }

    // 5. Sleek dark translucent footer bar behind controls hint
    let fy = VIRTUAL_HEIGHT - footer_h;
    out.push(QuadCommand::solid_hud(
        [0.0, fy, VIRTUAL_WIDTH, footer_h],
        [0.03, 0.05, 0.10, 0.82],
    ));
    out.push(QuadCommand::solid_hud(
        [0.0, fy, VIRTUAL_WIDTH, 0.8],
        [0.48, 0.72, 0.96, 0.36],
    ));
    let hint_fit =
        atlas.truncate_plain_text(view.footer_hint, VIRTUAL_WIDTH - 24.0, 7.2, viewport_scale);
    atlas.push_plain_text(
        out,
        &hint_fit,
        12.0,
        fy + 4.0,
        7.2,
        viewport_scale,
        [0.80, 0.88, 0.98, 0.94],
        true,
    );

    hits
}
