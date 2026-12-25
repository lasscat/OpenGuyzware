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
    push_choice_menu_ui, push_dialogue_box_ui, push_dialogue_box_ui_with_options,
    push_ois_choice_ui, push_ois_hit_indicator_ui, push_tsukkomi_hud, ChoiceButtonView,
    DialogueBoxView, OisChoiceButtonView, TsukkomiHudView,
};
pub use self::overlays::{
    push_backlog_overlay_interactive, push_backlog_overlay_ui, push_banner_ui, push_banner_ui_at,
    push_mobile_touch_hud_ui, push_mobile_touch_hud_ui_with_inset, push_movie_handoff_ui,
    push_mp_topic_menu_ui, push_oreimo_document_ui, push_toradora_hud_ui,
    push_toradora_map_select_ui, BacklogEntryView, BacklogLineView, InventoryItemView,
    MobileTouchHudView, MpTopicItemView, MpTopicMenuView, MpTopicOptionView, OreimoDocumentView,
    ToradoraHudView, ToradoraMapEventView, ToradoraMapSelectView, TouchHudButton, TouchHudHitRect,
    TownMapPinView,
};

use crate::compositor::QuadCommand;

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
