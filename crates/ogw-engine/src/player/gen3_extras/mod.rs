use std::collections::HashMap;
use std::sync::Arc;

use ogw_gfx::{DecodedGim, PhyreCamera, PhyreLightingPreset};
use ogw_script::{SnsPostEntry, SnsRecordKind};
use ogw_vfs::EngineGeneration;

use super::{GalleryTab, PlayerOverlayMode, ToradoraExtraTab, VnPlayerCore};
use crate::assets::{Gen3PhyreModelBundle, ResolvedGimAsset};
use crate::gen3_catalog::{
    load_gen3_free_photo_catalog, load_gen3_sns_catalog, Gen3FreePhotoCatalog, Gen3SnsCatalog,
    Gen3SnsRouteCatalog,
};
use crate::scene::Gen3ActorState;

mod free_photo;
mod render;
mod sns;

#[cfg(test)]
pub(super) use sns::{crop_tweeticon_cell, match_sns_avatar_name};

const FREE_PHOTO_TARGET_Y: f32 = 1.08;
const FREE_PHOTO_DEFAULT_YAW: f32 = 0.0;
const FREE_PHOTO_DEFAULT_PITCH: f32 = 4.0;
const FREE_PHOTO_DEFAULT_ZOOM: f32 = 2.65;
const FREE_PHOTO_MIN_ZOOM: f32 = 1.1;
const FREE_PHOTO_MAX_ZOOM: f32 = 8.5;
const FREE_PHOTO_MIN_PITCH: f32 = -35.0;
const FREE_PHOTO_MAX_PITCH: f32 = 55.0;
const FREE_PHOTO_FOV_Y_DEG: f32 = 28.0;
const FREE_PHOTO_ASPECT: f32 = 1280.0 / 720.0;
const FREE_PHOTO_HUD_TARGET_SHIFT_X: f32 = -0.24;
const FREE_PHOTO_ROW_COUNT: usize = 5;

/// Curated facial expression presets mapped via `gen3_face_expr_alias` and loaded `face_anim` clips.
pub(super) const FREE_PHOTO_EXPRESSIONS: &[(&str, &str)] = &[
    ("Neutral", "normal"),
    ("Smile", "smile"),
    ("Happy", "laugh"),
    ("Surprised", "surprise"),
    ("Angry", "angry"),
    ("Sad", "sad"),
    ("Blush", "shy"),
    ("Wink", "wink"),
];

#[derive(Debug, Clone)]
pub(super) struct FreePhotoMotionOption {
    pub(super) motion_name: String,
    pub(super) clip_stem: String,
}

pub(super) struct Gen3FreePhotoState {
    pub(super) costume_index: usize,
    pub(super) stage_index: usize,
    pub(super) motion_index: usize,
    pub(super) expression_index: usize,
    /// Selected accessory slot (`0` = `None`, `1..=N` = `catalog.accessories[idx - 1]`).
    pub(super) accessory_index: usize,
    pub(super) lighting_preset: PhyreLightingPreset,
    pub(super) focused_row: usize,
    pub(super) yaw_deg: f32,
    pub(super) pitch_deg: f32,
    pub(super) zoom_distance: f32,
    pub(super) pan_x: f32,
    pub(super) pan_y: f32,
    pub(super) auto_turntable: bool,
    pub(super) hud_hidden: bool,
    pub(super) actor_loaded_for: Option<usize>,
    pub(super) stage_loaded_for: Option<usize>,
    pub(super) actor: Option<Gen3ActorState>,
    pub(super) stage_bundle: Option<Arc<Gen3PhyreModelBundle>>,
    pub(super) stage_bg_cache: HashMap<String, Option<ResolvedGimAsset>>,
    pub(super) active_motions: Vec<FreePhotoMotionOption>,
}

impl Default for Gen3FreePhotoState {
    fn default() -> Self {
        Self {
            costume_index: 0,
            stage_index: 0,
            motion_index: 0,
            expression_index: 0,
            accessory_index: 0,
            lighting_preset: PhyreLightingPreset::Studio,
            focused_row: 0,
            yaw_deg: FREE_PHOTO_DEFAULT_YAW,
            pitch_deg: FREE_PHOTO_DEFAULT_PITCH,
            zoom_distance: FREE_PHOTO_DEFAULT_ZOOM,
            pan_x: 0.0,
            pan_y: 0.0,
            auto_turntable: false,
            hud_hidden: false,
            actor_loaded_for: None,
            stage_loaded_for: None,
            actor: None,
            stage_bundle: None,
            stage_bg_cache: HashMap::new(),
            active_motions: Vec::new(),
        }
    }
}

impl Gen3FreePhotoState {
    pub(super) fn reset_camera(&mut self) {
        self.yaw_deg = FREE_PHOTO_DEFAULT_YAW;
        self.pitch_deg = FREE_PHOTO_DEFAULT_PITCH;
        self.zoom_distance = FREE_PHOTO_DEFAULT_ZOOM;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
    }

    pub(super) fn effective_camera(&self) -> PhyreCamera {
        let hud_shift = if self.hud_hidden {
            0.0
        } else {
            FREE_PHOTO_HUD_TARGET_SHIFT_X
        };
        let target = [
            self.pan_x + hud_shift,
            FREE_PHOTO_TARGET_Y + self.pan_y,
            0.0,
        ];
        let yaw = self.yaw_deg.to_radians();
        let pitch = self.pitch_deg.to_radians();
        let cos_p = pitch.cos();
        let sin_p = pitch.sin();
        let dist = self
            .zoom_distance
            .clamp(FREE_PHOTO_MIN_ZOOM, FREE_PHOTO_MAX_ZOOM);
        let eye = [
            target[0] + dist * cos_p * yaw.sin(),
            target[1] + dist * sin_p,
            target[2] + dist * cos_p * yaw.cos(),
        ];
        PhyreCamera {
            eye,
            target,
            up: [0.0, 1.0, 0.0],
            fov_y_deg: FREE_PHOTO_FOV_Y_DEG,
            aspect: FREE_PHOTO_ASPECT,
            near: 0.05,
            far: 500.0,
        }
    }
}

/// Interactive post filter modes for the Gen 3.0 SNS Timeline Browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Gen3SnsPostFilter {
    #[default]
    All,
    Choices,
    Events,
    Photos,
}

impl Gen3SnsPostFilter {
    pub(super) fn index(self) -> usize {
        match self {
            Self::All => 0,
            Self::Choices => 1,
            Self::Events => 2,
            Self::Photos => 3,
        }
    }

    pub(super) fn matches(self, post: &SnsPostEntry, route: &Gen3SnsRouteCatalog) -> bool {
        match self {
            Self::All => true,
            Self::Choices => matches!(
                post.kind,
                SnsRecordKind::Select
                    | SnsRecordKind::Good
                    | SnsRecordKind::Bad
                    | SnsRecordKind::Stick
                    | SnsRecordKind::Through
            ),
            Self::Events => {
                matches!(post.kind, SnsRecordKind::CTable | SnsRecordKind::Table)
                    || (!post.thread_id.is_empty()
                        && (route
                            .b_event_triggers
                            .iter()
                            .any(|e| e.event_script_stem.eq_ignore_ascii_case(&post.thread_id))
                            || route.sa_event_triggers.iter().any(|e| {
                                e.event_script_stem.eq_ignore_ascii_case(&post.thread_id)
                            })))
            }
            Self::Photos => matches!(post.kind, SnsRecordKind::Photo),
        }
    }
}

pub(super) struct CachedSnsRouteView {
    pub(super) route_index: usize,
    pub(super) route_name: String,
    pub(super) filter: Gen3SnsPostFilter,
    pub(super) post_count: usize,
    pub(super) schedule_count: usize,
    pub(super) b_event_count: usize,
    pub(super) sa_event_count: usize,
    pub(super) filtered_indices: Vec<usize>,
    pub(super) filter_counts: [usize; 4],
    pub(super) schedule_summary: String,
    pub(super) event_badges: Vec<String>,
    pub(super) thread_meta_tags: HashMap<String, Vec<String>>,
}

#[derive(Default)]
pub(super) struct Gen3SnsUiState {
    pub(super) route_index: usize,
    pub(super) scroll_index: usize,
    pub(super) drag_accum_px: f32,
    pub(super) filter: Gen3SnsPostFilter,
    pub(super) avatar_cache: HashMap<String, Option<ResolvedGimAsset>>,
    pub(super) avatar_cell_cache: HashMap<(String, usize), DecodedGim>,
    pub(super) cached_view: Option<CachedSnsRouteView>,
}

impl VnPlayerCore {
    /// Opens the Extras / Gallery Hub directly on a specific tab.
    pub fn open_gallery_tab(&mut self, tab: GalleryTab, return_mode: PlayerOverlayMode) {
        self.open_gallery(return_mode);
        self.gallery_ui.tab = tab;
        match tab {
            GalleryTab::FreePhoto => {
                self.ensure_gen3_free_photo_loaded();
            }
            GalleryTab::Sns => {
                self.gallery_ui.sns.scroll_index = 0;
            }
            GalleryTab::ToradoraExtras
                if self.gallery_ui.toradora_tab == ToradoraExtraTab::CardAlbum =>
            {
                self.load_selected_toradora_card();
            }
            _ => {}
        }
    }

    /// Returns the currently active tab inside the Extras / Gallery Hub.
    pub fn active_gallery_tab(&self) -> GalleryTab {
        self.gallery_ui.tab
    }

    /// Returns the loaded Gen 3.0 Free Photo catalog, if any.
    pub fn gen3_free_photo_catalog(&self) -> Option<&Gen3FreePhotoCatalog> {
        self.gen3_free_photo_catalog.as_ref()
    }

    /// Returns the loaded Gen 3.0 SNS timeline catalog, if any.
    pub fn gen3_sns_catalog(&self) -> Option<&Gen3SnsCatalog> {
        self.gen3_sns_catalog.as_ref()
    }

    /// Handles pointer drag gestures for interactive Gallery viewers (Free Photo 3D orbit/pan,
    /// SNS timeline scrolling, and Toradora 3D card orbit). Returns `true` when consumed.
    pub fn handle_pointer_drag(&mut self, dx_px: f32, dy_px: f32, is_pan: bool) -> bool {
        if self.overlay_mode != PlayerOverlayMode::Gallery {
            return false;
        }
        match self.gallery_ui.tab {
            GalleryTab::FreePhoto => {
                let fp = &mut self.gallery_ui.free_photo;
                if is_pan {
                    let scale = 0.0028 * (fp.zoom_distance / FREE_PHOTO_DEFAULT_ZOOM);
                    fp.pan_x = (fp.pan_x - dx_px * scale).clamp(-1.8, 1.8);
                    fp.pan_y = (fp.pan_y + dy_px * scale).clamp(-1.2, 1.2);
                } else {
                    fp.auto_turntable = false;
                    fp.yaw_deg = (fp.yaw_deg - dx_px * 0.45).rem_euclid(360.0);
                    fp.pitch_deg = (fp.pitch_deg + dy_px * 0.30)
                        .clamp(FREE_PHOTO_MIN_PITCH, FREE_PHOTO_MAX_PITCH);
                }
                true
            }
            GalleryTab::Sns => {
                let scale = self.last_viewport.scale.max(0.5);
                self.gallery_ui.sns.drag_accum_px += -dy_px / scale;
                const STEP_PX: f32 = 28.0;
                while self.gallery_ui.sns.drag_accum_px >= STEP_PX {
                    self.gallery_ui.sns.drag_accum_px -= STEP_PX;
                    self.step_gen3_sns_scroll(1);
                }
                while self.gallery_ui.sns.drag_accum_px <= -STEP_PX {
                    self.gallery_ui.sns.drag_accum_px += STEP_PX;
                    self.step_gen3_sns_scroll(-1);
                }
                true
            }
            GalleryTab::ToradoraExtras
                if self.gallery_ui.toradora_tab == ToradoraExtraTab::CardAlbum
                    && self.gallery_ui.card_rig_preview.is_some() =>
            {
                self.gallery_ui.card_auto_spin = false;
                self.gallery_ui.card_yaw_deg =
                    (self.gallery_ui.card_yaw_deg - dx_px * 0.5).rem_euclid(360.0);
                true
            }
            _ => false,
        }
    }

    /// Handles pinch-to-zoom gestures (positive `scale_delta` zooms closer). Returns `true` when consumed.
    pub fn handle_pinch_zoom(&mut self, scale_delta: f32) -> bool {
        if self.overlay_mode != PlayerOverlayMode::Gallery {
            return false;
        }
        let clamped = scale_delta.clamp(-0.5, 0.5);
        match self.gallery_ui.tab {
            GalleryTab::FreePhoto => {
                let fp = &mut self.gallery_ui.free_photo;
                fp.zoom_distance = (fp.zoom_distance * (1.0 - clamped))
                    .clamp(FREE_PHOTO_MIN_ZOOM, FREE_PHOTO_MAX_ZOOM);
                true
            }
            GalleryTab::ToradoraExtras
                if self.gallery_ui.toradora_tab == ToradoraExtraTab::CardAlbum
                    && self.gallery_ui.card_rig_preview.is_some() =>
            {
                self.gallery_ui.card_zoom_distance =
                    (self.gallery_ui.card_zoom_distance * (1.0 - clamped)).clamp(1.4, 5.5);
                true
            }
            _ => false,
        }
    }

    pub(super) fn ensure_gen3_catalogs_loaded(&mut self) {
        if self.runtime.host().generation() != EngineGeneration::Gen3_0 {
            return;
        }
        if self.gen3_free_photo_catalog.is_none() {
            if let Ok(Some(cat)) = load_gen3_free_photo_catalog(self.runtime.host_mut().vfs_mut()) {
                self.gen3_free_photo_catalog = Some(cat);
            }
        }
        if self.gen3_sns_catalog.is_none() {
            if let Ok(Some(cat)) = load_gen3_sns_catalog(self.runtime.host_mut().vfs_mut()) {
                self.gen3_sns_catalog = Some(cat);
            }
        }
    }
}
