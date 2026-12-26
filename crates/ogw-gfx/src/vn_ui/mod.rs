mod debug;
mod dialogue;
mod overlays;
#[cfg(test)]
mod tests;

pub use self::debug::{
    push_debug_inspector_ui, push_visual_debug_bounds_ui, DebugDiagnosticView, DebugInspectorView,
    VisualDebugBoundsView, VisualDebugBox,
};
pub use self::dialogue::{
    push_choice_menu_ui, push_choice_menu_ui_styled, push_dialogue_box_ui,
    push_dialogue_box_ui_styled, push_dialogue_box_ui_with_options, push_ois_choice_ui,
    push_ois_choice_ui_styled, push_ois_hit_indicator_ui, push_tsukkomi_hud,
    push_tsukkomi_hud_styled, ChoiceButtonView, DialogueBoxView, OisChoiceButtonView,
    TsukkomiHudView,
};
pub use self::overlays::{
    push_backlog_overlay_interactive, push_backlog_overlay_interactive_styled,
    push_backlog_overlay_ui, push_banner_ui, push_banner_ui_at, push_banner_ui_at_styled,
    push_mobile_touch_hud_ui, push_mobile_touch_hud_ui_with_inset, push_movie_handoff_ui,
    push_movie_loading_ui, push_mp_topic_menu_ui, push_mp_topic_menu_ui_styled,
    push_oreimo_document_ui, push_oreimo_document_ui_styled, push_toradora_hud_ui,
    push_toradora_hud_ui_styled, push_toradora_map_select_ui, push_toradora_map_select_ui_styled,
    BacklogEntryView, BacklogLineView, InventoryItemView, MobileTouchHudView, MpTopicItemView,
    MpTopicMenuView, MpTopicOptionView, OreimoDocumentView, ToradoraHudView, ToradoraMapEventView,
    ToradoraMapSelectView, TouchHudButton, TouchHudHitRect, TownMapPinView,
};

use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::ui_skin::UiSpriteSlice;

pub(super) fn with_alpha(col: [f32; 4], alpha: f32) -> [f32; 4] {
    [col[0], col[1], col[2], (col[3] * alpha).clamp(0.0, 1.0)]
}

pub(super) fn rgb_with_alpha(rgb: [f32; 3], alpha: f32) -> [f32; 4] {
    [rgb[0], rgb[1], rgb[2], alpha.clamp(0.0, 1.0)]
}

pub(super) fn scale_shadow_alpha(shadow: Option<[f32; 4]>, alpha: f32) -> Option<[f32; 4]> {
    shadow.map(|s| with_alpha(s, alpha))
}

pub(super) fn status_pill_colors(
    rgb: [f32; 3],
    is_light_surface: bool,
    alpha: f32,
) -> ([f32; 4], [f32; 4], [f32; 4]) {
    let a = alpha.clamp(0.0, 1.0);
    if is_light_surface {
        (
            [0.96, 0.97, 0.98, 0.94 * a],
            [rgb[0] * 0.85, rgb[1] * 0.85, rgb[2] * 0.85, 0.92 * a],
            [rgb[0] * 0.48, rgb[1] * 0.48, rgb[2] * 0.48, a],
        )
    } else {
        (
            [rgb[0] * 0.20, rgb[1] * 0.20, rgb[2] * 0.20, 0.90 * a],
            [rgb[0], rgb[1], rgb[2], 0.78 * a],
            [rgb[0], rgb[1], rgb[2], a],
        )
    }
}

pub(super) fn aspect_fit_width(
    slice: &UiSpriteSlice,
    target_h: f32,
    min_w: f32,
    max_w: f32,
) -> f32 {
    let src_h = slice.source_size[1].max(1.0);
    let aspect = (slice.source_size[0].max(1.0) / src_h).clamp(0.25, 12.0);
    (target_h * aspect).clamp(min_w, max_w)
}

pub(super) fn clamp_rect_in_canvas(rect: [f32; 4], pad: f32) -> [f32; 4] {
    let p = pad.max(0.0);
    let max_w = (VIRTUAL_WIDTH - p * 2.0).max(1.0);
    let max_h = (VIRTUAL_HEIGHT - p * 2.0).max(1.0);
    let w = rect[2].clamp(1.0, max_w);
    let h = rect[3].clamp(1.0, max_h);
    let x = rect[0].clamp(p, VIRTUAL_WIDTH - p - w);
    let y = rect[1].clamp(p, VIRTUAL_HEIGHT - p - h);
    [x, y, w, h]
}

/// Draws a clean 4-edge perimeter border frame around `rect` without filling the interior,
/// preventing double-composited border bleed-through under translucent panels.
pub fn push_border_frame(
    out: &mut Vec<QuadCommand>,
    rect: [f32; 4],
    thickness: f32,
    color: [f32; 4],
) {
    let t = thickness.max(0.25);
    let [x, y, w, h] = rect;
    if w <= 0.0 || h <= 0.0 || color[3] <= 0.001 {
        return;
    }
    // Top and bottom span across corners; left and right fill between them (zero corner overlap).
    out.push(QuadCommand::solid_hud(
        [x - t, y - t, w + t * 2.0, t],
        color,
    ));
    out.push(QuadCommand::solid_hud(
        [x - t, y + h, w + t * 2.0, t],
        color,
    ));
    out.push(QuadCommand::solid_hud([x - t, y, t, h], color));
    out.push(QuadCommand::solid_hud([x + w, y, t, h], color));
}

/// Draws a translucent UI panel with an optional non-overlapping drop shadow (right/bottom edge
/// strips), clean 4-edge perimeter border, and optional subtle top specular highlight strip.
#[allow(clippy::too_many_arguments)]
pub fn push_panel_box(
    out: &mut Vec<QuadCommand>,
    rect: [f32; 4],
    fill: [f32; 4],
    border: [f32; 4],
    border_thickness: f32,
    shadow_alpha: f32,
    top_highlight: bool,
) {
    let [x, y, w, h] = rect;
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    if shadow_alpha > 0.005 {
        let s = 2.0;
        let sc = [0.0, 0.0, 0.0, shadow_alpha.clamp(0.0, 1.0)];
        // Right and bottom exterior drop-shadow strips avoid darkening translucent panel fill.
        out.push(QuadCommand::solid_hud(
            [x + w + border_thickness, y + s, s, h + border_thickness],
            sc,
        ));
        out.push(QuadCommand::solid_hud(
            [x + s, y + h + border_thickness, w, s],
            sc,
        ));
    }
    out.push(QuadCommand::solid_hud(rect, fill));
    if top_highlight && h > 4.0 {
        out.push(QuadCommand::solid_hud(
            [x, y, w, 1.0],
            [1.0, 1.0, 1.0, 0.14 * fill[3].clamp(0.0, 1.0)],
        ));
    }
    push_border_frame(out, rect, border_thickness, border);
}

/// Interactive hit-test rectangle in virtual `480×272` coordinates for mouse hover/click.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiHitRect {
    pub index: usize,
    pub rect: [f32; 4],
}

impl UiHitRect {
    pub fn contains(&self, vx: f32, vy: f32) -> bool {
        vx >= self.rect[0]
            && vx <= self.rect[0] + self.rect[2]
            && vy >= self.rect[1]
            && vy <= self.rect[1] + self.rect[3]
    }
}
