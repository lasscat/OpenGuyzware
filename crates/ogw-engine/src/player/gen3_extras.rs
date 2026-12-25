use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use ogw_gfx::{
    compose_phyre_scene_commands, mat4_from_offset_yaw_scale, mat4_mul,
    push_gallery_header_overlay_ui, push_gen3_free_photo_ui, push_gen3_sns_browser_ui, DecodedGim,
    DrawCommand, Gen3FreePhotoHudView, Gen3SnsBrowserView, Gen3SnsPostCardView,
    Gen3SnsRouteTabView, GimPixelFormat, PhyreCamera, PhyreLightingPreset, PhyreRenderOptions,
    PhyreScenePart, PhyreSubmesh, QuadCommand, SceneCompositor, UiHitRect, VIRTUAL_HEIGHT,
    VIRTUAL_WIDTH,
};
use ogw_script::{MotionKind, SnsPostEntry, SnsRecordKind};
use ogw_vfs::EngineGeneration;

use super::{
    AudioOutputBackend, GalleryTab, PlayerAction, PlayerOverlayMode, ToradoraExtraTab, VnPlayerCore,
};
use crate::assets::{
    Gen3PhyreModelBundle, Gen3PhyrePartRole, ResolvedGimAsset, SceneAssetResolver, UiSfxKind,
};
use crate::gen3_catalog::{
    decode_gen3_sns_avatar_gim, load_gen3_free_photo_catalog, load_gen3_sns_catalog,
    match_gen3_accessory_bundle_stem, Gen3FreePhotoCatalog, Gen3SnsCatalog, Gen3SnsRouteCatalog,
};
use crate::scene::{gen3_face_expr_alias, gen3_stage_bundle_for_name, Gen3ActorState};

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
    pub(super) resolver: Option<SceneAssetResolver>,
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
            resolver: None,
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

#[derive(Default)]
pub(super) struct Gen3SnsUiState {
    pub(super) route_index: usize,
    pub(super) scroll_index: usize,
    pub(super) drag_accum_px: f32,
    pub(super) filter: Gen3SnsPostFilter,
    pub(super) avatar_cache: HashMap<String, Option<ResolvedGimAsset>>,
    pub(super) avatar_cell_cache: HashMap<(String, usize), DecodedGim>,
}

/// Returns allowed stage indices for `costume_idx`, falling back to all stages when
/// `stage_allowed` is empty or contains no `true` entries.
pub(super) fn allowed_stage_indices_for_costume(
    catalog: &Gen3FreePhotoCatalog,
    costume_idx: usize,
) -> Vec<usize> {
    let total = catalog.stages.len();
    if total == 0 {
        return Vec::new();
    }
    if let Some(costume) = catalog.costumes.get(costume_idx) {
        if !costume.stage_allowed.is_empty() {
            let allowed: Vec<usize> = (0..total)
                .filter(|&i| costume.stage_allowed.get(i).copied().unwrap_or(false))
                .collect();
            if !allowed.is_empty() {
                return allowed;
            }
        }
    }
    (0..total).collect()
}

fn heroine_prefix_hint(heroine: &str, model_stem: Option<&str>) -> Option<&'static str> {
    let h = heroine.trim().to_ascii_lowercase();
    let m = model_stem.unwrap_or("").trim().to_ascii_lowercase();
    if heroine.contains("桐乃") || h.contains("kirino") || m.starts_with("kirino") {
        Some("kirino")
    } else if heroine.contains("黒猫")
        || heroine.contains("瑠璃")
        || h.contains("kuroneko")
        || h.contains("ruri")
        || m.starts_with("kuroneko")
    {
        Some("kuroneko")
    } else if heroine.contains("あやせ") || h.contains("ayase") || m.starts_with("ayase") {
        Some("ayase")
    } else if heroine.contains("加奈子") || h.contains("kanako") || m.starts_with("kanako") {
        Some("kanako")
    } else if heroine.contains("麻奈実") || h.contains("manami") || m.starts_with("manami") {
        Some("manami")
    } else {
        None
    }
}

fn motion_list_prefix_for_heroine(prefix: &str) -> &'static str {
    match prefix {
        "kirino" => "kiri",
        "kuroneko" => "kuro",
        "ayase" => "ayas",
        "kanako" => "kana",
        "manami" => "mana",
        _ => "",
    }
}

fn build_motion_options_for_costume(
    catalog: &Gen3FreePhotoCatalog,
    costume_idx: usize,
    actor: Option<&Gen3ActorState>,
) -> Vec<FreePhotoMotionOption> {
    let mut out = Vec::new();
    let costume = catalog.costumes.get(costume_idx);

    let matched_list = costume.and_then(|c| {
        if let Some(ref mb_stem) = c.motion_bundle_stem {
            let low = mb_stem.to_ascii_lowercase();
            if let Some(list) = catalog.motion_lists.get(&low) {
                return Some(list);
            }
        }
        let hero_prefix = heroine_prefix_hint(&c.heroine_name, c.model_bundle_stem.as_deref())?;
        let ml_prefix = motion_list_prefix_for_heroine(hero_prefix);
        if ml_prefix.is_empty() {
            return None;
        }
        let suffix = c
            .model_bundle_stem
            .as_deref()
            .and_then(|s| s.split_once('_').map(|(_, suf)| suf))
            .unwrap_or("");
        if !suffix.is_empty() {
            if let Some((_, list)) = catalog
                .motion_lists
                .iter()
                .find(|(k, _)| k.contains(ml_prefix) && k.ends_with(suffix))
            {
                return Some(list);
            }
        }
        catalog
            .motion_lists
            .iter()
            .find(|(k, _)| k.contains(ml_prefix))
            .map(|(_, list)| list)
    });

    if let Some(list) = matched_list {
        for entry in &list.entries {
            if matches!(entry.kind, MotionKind::Idle | MotionKind::Behave)
                && !out
                    .iter()
                    .any(|m: &FreePhotoMotionOption| m.motion_name == entry.motion_name)
            {
                out.push(FreePhotoMotionOption {
                    motion_name: entry.motion_name.clone(),
                    clip_stem: entry.clip_stem.clone(),
                });
            }
        }
    }

    // Fallback to clip names embedded in the active `.ags.phyre` body animation bundle
    if out.is_empty() {
        if let Some(body_anim) = actor
            .and_then(|a| a.motion_bundle.as_ref())
            .and_then(|mb| mb.body_anim.as_ref())
        {
            for clip in &body_anim.clips {
                let raw = clip.short_name();
                let stem = raw
                    .strip_suffix("_body")
                    .or_else(|| raw.strip_suffix("_BODY"))
                    .unwrap_or(raw);
                if !stem.is_empty() && !out.iter().any(|m| m.clip_stem == stem) {
                    out.push(FreePhotoMotionOption {
                        motion_name: stem.to_string(),
                        clip_stem: stem.to_string(),
                    });
                }
            }
        }
    }
    out
}

fn find_clip_name_in_set(
    anim_set: &ogw_gfx::PhyreAnimationSet,
    stem: &str,
    suffix: &str,
) -> Option<String> {
    let exact_part = format!("{stem}_{suffix}").to_ascii_lowercase();
    let exact_stem = stem.to_ascii_lowercase();
    anim_set
        .clips
        .iter()
        .find(|c| {
            let sn = c.short_name().to_ascii_lowercase();
            sn == exact_part || sn == exact_stem
        })
        .map(|c| c.name.clone())
}

fn resolve_face_clip_for_preset(
    heroine_prefix: Option<&str>,
    preset_suffix: &str,
    actor: &Gen3ActorState,
) -> String {
    let base_candidate = match heroine_prefix {
        Some(prefix) => format!("{prefix}_{preset_suffix}"),
        None => preset_suffix.to_string(),
    };
    let aliased = gen3_face_expr_alias(&base_candidate).to_string();

    if let Some(face_set) = actor
        .motion_bundle
        .as_ref()
        .and_then(|mb| mb.face_anim.as_ref())
    {
        let mut suffixes = vec![preset_suffix.to_string()];
        match preset_suffix {
            "normal" => suffixes.push("nomal".to_string()),
            "laugh" => suffixes.push("laght".to_string()),
            "unique" => suffixes.push("unipue".to_string()),
            "serious" => suffixes.push("seriou".to_string()),
            _ => {}
        }
        // Prefer exact `<heroine>_<suffix>` clips (excluding `_eye` / `_mouth` sub-layers).
        for sfx in &suffixes {
            let exact = match heroine_prefix {
                Some(p) => format!("{p}_{sfx}"),
                None => sfx.clone(),
            };
            let exact_alias = gen3_face_expr_alias(&exact).to_ascii_lowercase();
            if let Some(found) = face_set
                .clips
                .iter()
                .find(|c| c.short_name().to_ascii_lowercase() == exact_alias)
            {
                return found.short_name().to_string();
            }
        }
        for sfx in &suffixes {
            if let Some(found) = face_set.clips.iter().find(|c| {
                let sn = c.short_name().to_ascii_lowercase();
                !sn.ends_with("_eye") && !sn.ends_with("_mouth") && sn.contains(sfx)
            }) {
                return found.short_name().to_string();
            }
        }
    }
    aliased
}

fn sns_route_display_label(route_name: &str) -> String {
    let low = route_name.to_ascii_lowercase();
    if low.contains("kirino") {
        "Kirino".to_string()
    } else if low.contains("kuroneko") {
        "Kuroneko".to_string()
    } else if low.contains("ayase") {
        "Ayase".to_string()
    } else if low.contains("kanako") {
        "Kanako".to_string()
    } else if low.contains("manami") {
        "Manami".to_string()
    } else {
        route_name
            .trim()
            .split('_')
            .skip(1)
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .enumerate()
            .map(|(i, c)| if i == 0 { c.to_ascii_uppercase() } else { c })
            .collect()
    }
}

fn sns_speaker_style(code: &str) -> (String, &'static str, [f32; 3]) {
    let low = code.trim().to_ascii_lowercase();
    if low.starts_with("kir") || code.contains("桐乃") || code.contains("きり") {
        ("Kirino".to_string(), "KI", [0.98, 0.56, 0.24])
    } else if low.starts_with("kur") || code.contains("黒猫") || code.contains("瑠璃") {
        ("Kuroneko".to_string(), "KU", [0.68, 0.50, 0.96])
    } else if low.starts_with("aya") || code.contains("あやせ") {
        ("Ayase".to_string(), "AY", [0.44, 0.78, 0.98])
    } else if low.starts_with("kan") || code.contains("加奈子") {
        ("Kanako".to_string(), "KA", [0.98, 0.46, 0.66])
    } else if low.starts_with("man") || code.contains("麻奈実") {
        ("Manami".to_string(), "MA", [0.44, 0.88, 0.62])
    } else if low.starts_with("kyo") || code.contains("京介") || code.contains("きょう") {
        ("Kyosuke".to_string(), "KY", [0.56, 0.70, 0.92])
    } else if low.starts_with("sao") || code.contains("沙織") {
        ("Saori".to_string(), "SA", [0.96, 0.76, 0.34])
    } else if low.starts_with("sen") || code.contains("瀬菜") {
        ("Sena".to_string(), "SE", [0.40, 0.86, 0.88])
    } else if low.starts_with("aka") || code.contains("赤城") || code.contains("浩平") {
        ("Akagi".to_string(), "AK", [0.76, 0.62, 0.96])
    } else if low.starts_with("dai") || code.contains("大介") {
        ("Daisuke".to_string(), "DA", [0.62, 0.68, 0.76])
    } else if low.starts_with("yos") || code.contains("佳乃") {
        ("Yoshino".to_string(), "YO", [0.92, 0.66, 0.56])
    } else if low.starts_with("bur") || code.contains("ブリジット") {
        ("Bridget".to_string(), "BR", [0.94, 0.54, 0.78])
    } else if low.starts_with("hin") || code.contains("日向") {
        ("Hinata".to_string(), "HI", [0.98, 0.68, 0.46])
    } else if low.starts_with("tam") || code.contains("珠希") {
        ("Tamaki".to_string(), "TA", [0.56, 0.84, 0.74])
    } else if low.starts_with("iwa") || code.contains("ロック") {
        ("Rock".to_string(), "RK", [0.58, 0.66, 0.86])
    } else if low.starts_with("jij") || code.contains("爺ちゃん") {
        ("Grandpa".to_string(), "GP", [0.74, 0.72, 0.64])
    } else if low.starts_with("kat") || code.contains("彼方") {
        ("Kanata".to_string(), "KT", [0.66, 0.62, 0.92])
    } else if low.starts_with("mis") || code.contains("美咲") {
        ("Misaki".to_string(), "MS", [0.88, 0.58, 0.66])
    } else if low.starts_with("mik") || code.contains("御鏡") {
        ("Mikagami".to_string(), "MK", [0.52, 0.74, 0.88])
    } else if low.starts_with("say") || code.contains("沙也佳") {
        ("Sayaka".to_string(), "SY", [0.92, 0.72, 0.50])
    } else {
        let name = if code.trim().is_empty() {
            "Unknown".to_string()
        } else {
            code.trim().to_string()
        };
        let monogram = if low.starts_with("a") {
            "A"
        } else if low.starts_with("m") {
            "M"
        } else if low.starts_with("k") {
            "K"
        } else {
            "SN"
        };
        (name, monogram, [0.52, 0.68, 0.88])
    }
}

/// Maps Gen 3.0 SNS speaker codes to their `RESOURCE.DAT/character_icon.dat/tweeticon_XX.dds.phyre`
/// sheet index (matching `ENV_SNS.DAT` account order `0..=19`).
fn sns_speaker_tweeticon_index(speaker_code: &str) -> Option<usize> {
    let low = speaker_code.trim().to_ascii_lowercase();
    if low.starts_with("kyo") || speaker_code.contains("京介") || speaker_code.contains("きょう")
    {
        Some(0)
    } else if low.starts_with("kir")
        || speaker_code.contains("桐乃")
        || speaker_code.contains("きり")
    {
        Some(1)
    } else if low.starts_with("kur")
        || speaker_code.contains("黒猫")
        || speaker_code.contains("瑠璃")
    {
        Some(2)
    } else if low.starts_with("aya") || speaker_code.contains("あやせ") {
        Some(3)
    } else if low.starts_with("kan") || speaker_code.contains("加奈子") {
        Some(4)
    } else if low.starts_with("man") || speaker_code.contains("麻奈実") {
        Some(5)
    } else if low.starts_with("sao") || speaker_code.contains("沙織") {
        Some(6)
    } else if low.starts_with("sen") || speaker_code.contains("瀬菜") {
        Some(7)
    } else if low.starts_with("aka")
        || speaker_code.contains("赤城")
        || speaker_code.contains("浩平")
    {
        Some(8)
    } else if low.starts_with("dai") || speaker_code.contains("大介") {
        Some(9)
    } else if low.starts_with("yos") || speaker_code.contains("佳乃") {
        Some(10)
    } else if low.starts_with("bur") || speaker_code.contains("ブリジット") {
        Some(11)
    } else if low.starts_with("hin") || speaker_code.contains("日向") {
        Some(12)
    } else if low.starts_with("tam") || speaker_code.contains("珠希") {
        Some(13)
    } else if low.starts_with("iwa") || speaker_code.contains("ロック") {
        Some(14)
    } else if low.starts_with("jij") || speaker_code.contains("爺ちゃん") {
        Some(15)
    } else if low.starts_with("kat") || speaker_code.contains("彼方") {
        Some(16)
    } else if low.starts_with("mis") || speaker_code.contains("美咲") {
        Some(17)
    } else if low.starts_with("mik") || speaker_code.contains("御鏡") {
        Some(18)
    } else if low.starts_with("say") || speaker_code.contains("沙也佳") {
        Some(19)
    } else {
        None
    }
}

fn sns_kind_badge(kind: SnsRecordKind) -> &'static str {
    match kind {
        SnsRecordKind::Select => "SELECT",
        SnsRecordKind::Good => "GOOD",
        SnsRecordKind::Stick => "STICK",
        SnsRecordKind::Through => "PASS",
        SnsRecordKind::Chat => "CHAT",
        SnsRecordKind::Photo => "PHOTO",
        SnsRecordKind::Bad => "BAD",
        SnsRecordKind::Table => "TABLE",
        SnsRecordKind::CTable => "EVENT",
    }
}

pub(super) fn match_sns_avatar_name(
    avatar_names: &[String],
    speaker_code: &str,
    icon_expr_id: u16,
) -> Option<String> {
    if avatar_names.is_empty() {
        return None;
    }
    // 1. Real Gen 3.0 `tweeticon_00..19.dds.phyre` speaker-sheet lookup (1 file per account).
    if let Some(sheet_idx) = sns_speaker_tweeticon_index(speaker_code) {
        let token = format!("tweeticon_{sheet_idx:02}");
        if let Some(found) = avatar_names
            .iter()
            .find(|n| n.to_ascii_lowercase().contains(&token))
        {
            return Some(found.clone());
        }
    }
    // 2. Prefix-based matching fallback for standalone per-expression/synthetic icon sets.
    let low = speaker_code.trim().to_ascii_lowercase();
    let prefix = if low.starts_with("kir") || speaker_code.contains("桐乃") {
        "kir"
    } else if low.starts_with("kur") || speaker_code.contains("黒猫") {
        "kur"
    } else if low.starts_with("aya") || speaker_code.contains("あやせ") {
        "aya"
    } else if low.starts_with("kan") || speaker_code.contains("加奈子") {
        "kan"
    } else if low.starts_with("man") || speaker_code.contains("麻奈実") {
        "man"
    } else if low.starts_with("kyo") || speaker_code.contains("京介") {
        "kyo"
    } else if low.starts_with("sao") || speaker_code.contains("沙織") {
        "sao"
    } else if low.starts_with("sen") || speaker_code.contains("瀬菜") {
        "sen"
    } else if low.starts_with("aka") || speaker_code.contains("赤城") {
        "aka"
    } else {
        low.as_str()
    };
    if prefix.is_empty() {
        return None;
    }
    let id2 = format!("{icon_expr_id:02}");
    let id3 = format!("{icon_expr_id:03}");
    avatar_names
        .iter()
        .find(|n| {
            let nl = n.to_ascii_lowercase();
            nl.contains(prefix) && (nl.contains(&id3) || nl.contains(&id2))
        })
        .or_else(|| {
            avatar_names
                .iter()
                .find(|n| n.to_ascii_lowercase().contains(prefix))
        })
        .cloned()
}

/// Crops one `110×110` expression cell out of a Gen 3.0 5-column `tweeticon_XX.dds.phyre`
/// sprite sheet (`576×228`/`340`/`452`, `2px` margin, `112px` pitch). Returns `None` for
/// standalone non-sheet icon textures.
pub(super) fn crop_tweeticon_cell(
    sheet: &DecodedGim,
    icon_expr_id: u16,
) -> Option<(usize, DecodedGim)> {
    const COLS: usize = 5;
    const MARGIN: u32 = 2;
    const STRIDE: u32 = 112;
    const CELL_SIZE: u32 = 110;

    if sheet.width < 560 || sheet.height < 224 {
        return None;
    }
    let rows = (sheet.height.saturating_sub(MARGIN) / STRIDE).max(1) as usize;
    let total_cells = COLS * rows;
    let requested = icon_expr_id.saturating_sub(1) as usize;
    let primary = if requested < total_cells {
        requested
    } else {
        0
    };

    let extract = |cell_idx: usize| -> (DecodedGim, bool) {
        let col = (cell_idx % COLS) as u32;
        let row = (cell_idx / COLS) as u32;
        let sx0 = MARGIN + col * STRIDE;
        let sy0 = MARGIN + row * STRIDE;
        let mut rgba = vec![0u8; (CELL_SIZE * CELL_SIZE * 4) as usize];
        let mut has_opaque = false;
        for dy in 0..CELL_SIZE {
            let sy = sy0 + dy;
            if sy >= sheet.height {
                break;
            }
            for dx in 0..CELL_SIZE {
                let sx = sx0 + dx;
                if sx >= sheet.width {
                    break;
                }
                let si = ((sy * sheet.width + sx) * 4) as usize;
                let di = ((dy * CELL_SIZE + dx) * 4) as usize;
                let px = &sheet.rgba[si..si + 4];
                if px[3] > 8 {
                    has_opaque = true;
                }
                rgba[di..di + 4].copy_from_slice(px);
            }
        }
        (
            DecodedGim {
                width: CELL_SIZE,
                height: CELL_SIZE,
                rgba,
                pixel_format: GimPixelFormat::Rgba8888,
                swizzled: false,
                file_info: None,
            },
            has_opaque,
        )
    };

    let (img, non_empty) = extract(primary);
    if non_empty || primary == 0 {
        Some((primary, img))
    } else {
        let (fallback, _) = extract(0);
        Some((0, fallback))
    }
}

fn filtered_sns_posts(
    route: &Gen3SnsRouteCatalog,
    filter: Gen3SnsPostFilter,
) -> Vec<&SnsPostEntry> {
    route
        .posts
        .iter()
        .filter(|p| filter.matches(p, route))
        .collect()
}

fn sns_filter_counts(route: &Gen3SnsRouteCatalog) -> [usize; 4] {
    let mut counts = [0usize; 4];
    for post in &route.posts {
        counts[0] += 1;
        if Gen3SnsPostFilter::Choices.matches(post, route) {
            counts[1] += 1;
        }
        if Gen3SnsPostFilter::Events.matches(post, route) {
            counts[2] += 1;
        }
        if Gen3SnsPostFilter::Photos.matches(post, route) {
            counts[3] += 1;
        }
    }
    counts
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

    pub(super) fn has_gen3_free_photo_tab(&self) -> bool {
        self.gen3_free_photo_catalog.is_some()
            || self.runtime.host().generation() == EngineGeneration::Gen3_0
    }

    pub(super) fn has_gen3_sns_tab(&self) -> bool {
        self.gen3_sns_catalog.is_some()
            || self.runtime.host().generation() == EngineGeneration::Gen3_0
    }

    pub(super) fn tick_gen3_free_photo(&mut self, dt: f32) {
        let fp = &mut self.gallery_ui.free_photo;
        if fp.auto_turntable {
            fp.yaw_deg = (fp.yaw_deg + dt * 22.0).rem_euclid(360.0);
        }
        if let Some(ref mut actor) = fp.actor {
            actor.advance_animation(dt, 0.0);
        }
    }

    fn ensure_free_photo_resolver(&mut self) {
        if self.gallery_ui.free_photo.resolver.is_none() {
            let resolver = SceneAssetResolver::index(self.runtime.host().vfs());
            self.gallery_ui.free_photo.resolver = Some(resolver);
        }
    }

    pub(super) fn ensure_gen3_free_photo_loaded(&mut self) {
        let Some(ref cat) = self.gen3_free_photo_catalog else {
            return;
        };
        let costume_count = cat.costumes.len();
        let stage_count = cat.stages.len();
        if costume_count > 0 && self.gallery_ui.free_photo.costume_index >= costume_count {
            self.gallery_ui.free_photo.costume_index = 0;
        }
        if stage_count > 0 && self.gallery_ui.free_photo.stage_index >= stage_count {
            self.gallery_ui.free_photo.stage_index = 0;
        }

        let costume_idx = self.gallery_ui.free_photo.costume_index;
        let allowed_stages = allowed_stage_indices_for_costume(cat, costume_idx);
        if !allowed_stages.is_empty()
            && !allowed_stages.contains(&self.gallery_ui.free_photo.stage_index)
        {
            self.gallery_ui.free_photo.stage_index = allowed_stages[0];
            self.gallery_ui.free_photo.stage_loaded_for = None;
        }

        if costume_count > 0 && self.gallery_ui.free_photo.actor_loaded_for != Some(costume_idx) {
            self.load_gen3_free_photo_costume(costume_idx);
        }
        let stage_idx = self.gallery_ui.free_photo.stage_index;
        if stage_count > 0 && self.gallery_ui.free_photo.stage_loaded_for != Some(stage_idx) {
            self.load_gen3_free_photo_stage(stage_idx);
        }
    }

    fn load_gen3_free_photo_costume(&mut self, costume_idx: usize) {
        let Some(costume) = self
            .gen3_free_photo_catalog
            .as_ref()
            .and_then(|c| c.costumes.get(costume_idx))
            .cloned()
        else {
            return;
        };
        self.ensure_free_photo_resolver();

        let model_stem = costume.model_bundle_stem.clone().or_else(|| {
            let hero = heroine_prefix_hint(&costume.heroine_name, None)?;
            self.gallery_ui.free_photo.resolver.as_ref().and_then(|r| {
                let names = r.gen3_model_bundle_names();
                names.iter().find(|n| n.starts_with(hero)).cloned()
            })
        });
        let motion_stem = costume.motion_bundle_stem.clone().or_else(|| {
            let hero = heroine_prefix_hint(&costume.heroine_name, model_stem.as_deref())?;
            let ml_prefix = motion_list_prefix_for_heroine(hero);
            if ml_prefix.is_empty() {
                return None;
            }
            self.gallery_ui.free_photo.resolver.as_ref().and_then(|r| {
                r.gen3_motion_bundle_names()
                    .into_iter()
                    .find(|n| n.contains(ml_prefix))
            })
        });

        let (model_bundle, motion_bundle) = {
            let vfs = self.runtime.host_mut().vfs_mut();
            let resolver = self.gallery_ui.free_photo.resolver.as_mut().unwrap();
            let mb = model_stem
                .as_deref()
                .and_then(|s| resolver.resolve_gen3_phyre_bundle(vfs, s).ok().flatten());
            let mot = motion_stem
                .as_deref()
                .and_then(|s| resolver.resolve_gen3_motion_bundle(vfs, s).ok().flatten());
            (mb, mot)
        };

        let mut actor = Gen3ActorState {
            name: costume.heroine_name.clone(),
            visible: true,
            x_offset: 0.0,
            yaw_rad: 0.0,
            scale: 1.0,
            motion_id: Some(0),
            motion_name: None,
            motion_is_behave: false,
            idle_motion_name: None,
            motion_bundle_name: motion_stem,
            motion_bundle,
            active_body_clip: None,
            active_hair_clip: None,
            clip_time_secs: 0.0,
            prev_body_pose: None,
            prev_hair_pose: None,
            blend_elapsed_secs: 0.0,
            blend_duration_secs: 0.0,
            blend_ease: ogw_gfx::PhyreAnimEase::Linear,
            expression: None,
            face_clip_name: None,
            face_clip_time_secs: 0.0,
            blink_timer_secs: 0.0,
            costume_var: None,
            costume_labels: vec![costume.costume_name.clone()],
            bundle_name: model_stem,
            bundle: model_bundle,
            accessories: Vec::new(),
            fallback_sprite_slot: None,
        };

        let motions = self
            .gen3_free_photo_catalog
            .as_ref()
            .map(|c| build_motion_options_for_costume(c, costume_idx, Some(&actor)))
            .unwrap_or_default();
        let next_motion_idx = if motions.is_empty() {
            0
        } else {
            self.gallery_ui.free_photo.motion_index % motions.len()
        };
        if let Some(mopt) = motions.get(next_motion_idx) {
            actor.motion_name = Some(mopt.motion_name.clone());
            actor.idle_motion_name = Some(mopt.motion_name.clone());
            if let Some(ref mb) = actor.motion_bundle {
                actor.active_body_clip = mb
                    .body_anim
                    .as_ref()
                    .and_then(|s| find_clip_name_in_set(s, &mopt.clip_stem, "body"));
                actor.active_hair_clip = mb
                    .hair_anim
                    .as_ref()
                    .and_then(|s| find_clip_name_in_set(s, &mopt.clip_stem, "hair"));
            }
        }

        let hero_prefix = heroine_prefix_hint(&costume.heroine_name, actor.bundle_name.as_deref());
        let (expr_label, expr_suffix) = FREE_PHOTO_EXPRESSIONS
            [self.gallery_ui.free_photo.expression_index % FREE_PHOTO_EXPRESSIONS.len()];
        let face_clip = resolve_face_clip_for_preset(hero_prefix, expr_suffix, &actor);
        actor.expression = Some(expr_label.to_string());
        actor.face_clip_name = Some(face_clip);

        self.gallery_ui.free_photo.active_motions = motions;
        self.gallery_ui.free_photo.motion_index = next_motion_idx;
        self.gallery_ui.free_photo.actor = Some(actor);
        self.gallery_ui.free_photo.actor_loaded_for = Some(costume_idx);
        self.attach_selected_free_photo_accessory();
    }

    /// Returns the number of catalog accessories (excluding slot `0` = `None`).
    pub fn gen3_free_photo_accessory_count(&self) -> usize {
        self.gen3_free_photo_catalog
            .as_ref()
            .map_or(0, |c| c.accessories.len())
    }

    /// Shows or hides the Gen 3.0 Free Photo Studio HUD overlay.
    pub fn set_gen3_free_photo_hud_hidden(&mut self, hidden: bool) {
        self.gallery_ui.free_photo.hud_hidden = hidden;
    }

    /// Selects a Free Photo accessory slot (`0` = `None`, `1..=N` = catalog accessory) and updates
    /// `actor.accessories` immediately.
    pub fn select_gen3_free_photo_accessory(&mut self, idx: usize) {
        self.ensure_gen3_free_photo_loaded();
        let count = self.gen3_free_photo_accessory_count();
        self.gallery_ui.free_photo.accessory_index = if count == 0 { 0 } else { idx.min(count) };
        self.attach_selected_free_photo_accessory();
    }

    /// Cycles the Free Photo accessory selector across `None` (`0`) and all catalog entries (`1..=N`).
    pub fn step_gen3_free_photo_accessory(&mut self, delta: isize) {
        self.ensure_gen3_free_photo_loaded();
        let total = self.gen3_free_photo_accessory_count() + 1;
        let next = (self.gallery_ui.free_photo.accessory_index as isize + delta)
            .rem_euclid(total as isize) as usize;
        self.gallery_ui.free_photo.accessory_index = next;
        self.attach_selected_free_photo_accessory();
    }

    fn attach_selected_free_photo_accessory(&mut self) {
        let acc_idx = self.gallery_ui.free_photo.accessory_index;
        if acc_idx == 0 {
            if let Some(ref mut actor) = self.gallery_ui.free_photo.actor {
                actor.accessories.clear();
            }
            return;
        }
        let Some(acc) = self
            .gen3_free_photo_catalog
            .as_ref()
            .and_then(|c| c.accessories.get(acc_idx - 1))
            .cloned()
        else {
            if let Some(ref mut actor) = self.gallery_ui.free_photo.actor {
                actor.accessories.clear();
            }
            return;
        };
        let hero_prefix = self
            .gen3_free_photo_catalog
            .as_ref()
            .and_then(|c| c.costumes.get(self.gallery_ui.free_photo.costume_index))
            .and_then(|costume| {
                heroine_prefix_hint(&costume.heroine_name, costume.model_bundle_stem.as_deref())
            })
            .or_else(|| {
                self.gallery_ui
                    .free_photo
                    .actor
                    .as_ref()
                    .and_then(|a| heroine_prefix_hint(&a.name, a.bundle_name.as_deref()))
            });

        self.ensure_free_photo_resolver();
        let resolved_stem = {
            let resolver = self.gallery_ui.free_photo.resolver.as_ref().unwrap();
            let acc_bundles: Vec<String> = resolver
                .gen3_model_bundle_names()
                .into_iter()
                .filter(|n| n.starts_with("acc_"))
                .collect();
            match_gen3_accessory_bundle_stem(
                &acc.thumbnail_name,
                &acc.label,
                hero_prefix,
                &acc_bundles,
            )
            .or(acc.bundle_stem)
        };

        let bundle = if let Some(ref stem) = resolved_stem {
            let vfs = self.runtime.host_mut().vfs_mut();
            let resolver = self.gallery_ui.free_photo.resolver.as_mut().unwrap();
            resolver.resolve_gen3_phyre_bundle(vfs, stem).ok().flatten()
        } else {
            None
        };

        if let Some(ref mut actor) = self.gallery_ui.free_photo.actor {
            actor.accessories.clear();
            if let Some(acc_bundle) = bundle {
                actor.accessories.push(acc_bundle);
            }
        }
    }

    /// Requests a single clean HUD-free PNG snap capture on the next rendered frame.
    pub fn request_free_photo_snap(&mut self) {
        if self.free_photo_snap_prev_hud_hidden.is_none() {
            self.free_photo_snap_prev_hud_hidden = Some(self.gallery_ui.free_photo.hud_hidden);
        }
        self.gallery_ui.free_photo.hud_hidden = true;
        self.free_photo_snap_requested = true;
        self.toast_message = None;
    }

    /// Returns `true` when a HUD-free Free Photo snap capture is pending for the next frame.
    pub fn has_pending_free_photo_snap(&self) -> bool {
        self.free_photo_snap_requested
    }

    /// Computes the output PNG path under `<save_dir>/photos/<disc_id>_<unix_ms>.png`.
    pub fn next_free_photo_output_path(&self) -> PathBuf {
        let raw_disc = self.runtime.host().disc_id();
        let safe_disc: String = raw_disc
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let disc_label = if safe_disc.is_empty() {
            "unknown"
        } else {
            safe_disc.as_str()
        };
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        self.save_manager
            .save_dir()
            .join("photos")
            .join(format!("{disc_label}_{ts_ms}.png"))
    }

    /// Consumes a pending snap request, restores the previous `hud_hidden` state, and returns
    /// the target photo output path.
    pub fn take_free_photo_snap_request(&mut self) -> Option<PathBuf> {
        if !self.free_photo_snap_requested {
            return None;
        }
        self.free_photo_snap_requested = false;
        if let Some(prev) = self.free_photo_snap_prev_hud_hidden.take() {
            self.gallery_ui.free_photo.hud_hidden = prev;
        }
        Some(self.next_free_photo_output_path())
    }

    fn restore_hud_after_photo_snap(&mut self) {
        self.free_photo_snap_requested = false;
        if let Some(prev) = self.free_photo_snap_prev_hud_hidden.take() {
            self.gallery_ui.free_photo.hud_hidden = prev;
        }
    }

    /// Saves pre-encoded PNG bytes into `<save_dir>/photos/<disc_id>_<unix_ms>.png`, restores
    /// `hud_hidden`, and displays a toast notification.
    pub fn save_free_photo_png_bytes(
        &mut self,
        png_bytes: &[u8],
    ) -> std::result::Result<PathBuf, String> {
        let path = self.next_free_photo_output_path();
        self.restore_hud_after_photo_snap();
        if let Some(parent) = path.parent() {
            if let Err(err) = std::fs::create_dir_all(parent) {
                let msg = format!("Photo save failed: {err}");
                self.notify(msg.clone());
                return Err(msg);
            }
        }
        if let Err(err) = std::fs::write(&path, png_bytes) {
            let msg = format!("Photo save failed: {err}");
            self.notify(msg.clone());
            return Err(msg);
        }
        let filename = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "photo.png".to_string());
        self.notify(format!("Saved photo: {filename}"));
        Ok(path)
    }

    /// Encodes an RGBA8 buffer to PNG and saves it via [`Self::save_free_photo_png_bytes`].
    pub fn save_free_photo_rgba(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> std::result::Result<PathBuf, String> {
        match ogw_gfx::encode_png_rgba(width, height, rgba) {
            Ok(png) => self.save_free_photo_png_bytes(&png),
            Err(err) => {
                self.restore_hud_after_photo_snap();
                let msg = format!("Photo encode failed: {err}");
                self.notify(msg.clone());
                Err(msg)
            }
        }
    }

    fn load_gen3_free_photo_stage(&mut self, stage_idx: usize) {
        let Some(stage) = self
            .gen3_free_photo_catalog
            .as_ref()
            .and_then(|c| c.stages.get(stage_idx))
            .cloned()
        else {
            return;
        };
        self.ensure_free_photo_resolver();

        let bundle_stem = stage
            .stage_bundle_stem
            .clone()
            .or_else(|| {
                stage
                    .bg_texture
                    .as_deref()
                    .and_then(gen3_stage_bundle_for_name)
                    .map(str::to_string)
            })
            .or_else(|| gen3_stage_bundle_for_name(&stage.display_name).map(str::to_string));

        let stage_bundle = {
            let vfs = self.runtime.host_mut().vfs_mut();
            let resolver = self.gallery_ui.free_photo.resolver.as_mut().unwrap();
            bundle_stem
                .as_deref()
                .and_then(|s| resolver.resolve_gen3_stage_bundle(vfs, s).ok().flatten())
        };

        if let Some(ref bg) = stage.bg_texture {
            if !bg.trim().is_empty() && !self.gallery_ui.free_photo.stage_bg_cache.contains_key(bg)
            {
                let asset = self
                    .runtime
                    .host_mut()
                    .resolve_loose_gim_asset(bg)
                    .or_else(|| self.runtime.host_mut().decode_seekmap_gim_asset(bg));
                self.gallery_ui
                    .free_photo
                    .stage_bg_cache
                    .insert(bg.clone(), asset);
            }
        }

        self.gallery_ui.free_photo.stage_bundle = stage_bundle;
        self.gallery_ui.free_photo.stage_loaded_for = Some(stage_idx);
    }

    pub(super) fn step_gen3_free_photo_costume(&mut self, delta: isize) {
        let Some(len) = self
            .gen3_free_photo_catalog
            .as_ref()
            .map(|c| c.costumes.len())
            .filter(|&n| n > 0)
        else {
            return;
        };
        let next = (self.gallery_ui.free_photo.costume_index as isize + delta)
            .rem_euclid(len as isize) as usize;
        self.gallery_ui.free_photo.costume_index = next;
        self.gallery_ui.free_photo.motion_index = 0;
        self.gallery_ui.free_photo.actor_loaded_for = None;

        if let Some(ref cat) = self.gen3_free_photo_catalog {
            let allowed = allowed_stage_indices_for_costume(cat, next);
            if !allowed.is_empty() && !allowed.contains(&self.gallery_ui.free_photo.stage_index) {
                self.gallery_ui.free_photo.stage_index = allowed[0];
                self.gallery_ui.free_photo.stage_loaded_for = None;
            }
        }
        self.ensure_gen3_free_photo_loaded();
    }

    /// Returns the active 3D lighting preset for Gen 3.0 Free Photo Studio.
    pub fn gen3_free_photo_lighting(&self) -> PhyreLightingPreset {
        self.gallery_ui.free_photo.lighting_preset
    }

    /// Sets the active 3D lighting preset for Gen 3.0 Free Photo Studio.
    pub fn set_gen3_free_photo_lighting(&mut self, preset: PhyreLightingPreset) {
        self.gallery_ui.free_photo.lighting_preset = preset;
    }

    /// Steps the active 3D lighting preset forward or backward.
    pub fn step_gen3_free_photo_lighting(&mut self, delta: isize) {
        let cur = self.gallery_ui.free_photo.lighting_preset;
        self.gallery_ui.free_photo.lighting_preset =
            if delta >= 0 { cur.next() } else { cur.prev() };
    }

    pub(super) fn step_gen3_free_photo_stage(&mut self, delta: isize) {
        let Some(cat) = self.gen3_free_photo_catalog.as_ref() else {
            return;
        };
        let allowed =
            allowed_stage_indices_for_costume(cat, self.gallery_ui.free_photo.costume_index);
        if allowed.is_empty() {
            return;
        }
        let pos = allowed
            .iter()
            .position(|&s| s == self.gallery_ui.free_photo.stage_index)
            .unwrap_or(0);
        let next_pos = (pos as isize + delta).rem_euclid(allowed.len() as isize) as usize;
        let next_stage = allowed[next_pos];
        self.gallery_ui.free_photo.stage_index = next_stage;
        self.gallery_ui.free_photo.stage_loaded_for = None;
        self.load_gen3_free_photo_stage(next_stage);
    }

    pub(super) fn step_gen3_free_photo_motion(&mut self, delta: isize) {
        self.ensure_gen3_free_photo_loaded();
        let len = self.gallery_ui.free_photo.active_motions.len();
        if len == 0 {
            return;
        }
        let next = (self.gallery_ui.free_photo.motion_index as isize + delta)
            .rem_euclid(len as isize) as usize;
        self.gallery_ui.free_photo.motion_index = next;
        let mopt = self.gallery_ui.free_photo.active_motions[next].clone();
        if let Some(ref mut actor) = self.gallery_ui.free_photo.actor {
            actor.begin_pose_crossfade(0.30, ogw_gfx::PhyreAnimEase::EaseInOut);
            actor.motion_name = Some(mopt.motion_name.clone());
            actor.idle_motion_name = Some(mopt.motion_name);
            actor.motion_is_behave = false;
            actor.clip_time_secs = 0.0;
            if let Some(ref mb) = actor.motion_bundle {
                actor.active_body_clip = mb
                    .body_anim
                    .as_ref()
                    .and_then(|s| find_clip_name_in_set(s, &mopt.clip_stem, "body"));
                actor.active_hair_clip = mb
                    .hair_anim
                    .as_ref()
                    .and_then(|s| find_clip_name_in_set(s, &mopt.clip_stem, "hair"));
            }
        }
    }

    pub(super) fn step_gen3_free_photo_expression(&mut self, delta: isize) {
        self.ensure_gen3_free_photo_loaded();
        let len = FREE_PHOTO_EXPRESSIONS.len();
        let next = (self.gallery_ui.free_photo.expression_index as isize + delta)
            .rem_euclid(len as isize) as usize;
        self.gallery_ui.free_photo.expression_index = next;
        let (label, suffix) = FREE_PHOTO_EXPRESSIONS[next];
        let heroine_name = self
            .gen3_free_photo_catalog
            .as_ref()
            .and_then(|c| c.costumes.get(self.gallery_ui.free_photo.costume_index))
            .map(|c| c.heroine_name.clone())
            .unwrap_or_default();
        if let Some(ref mut actor) = self.gallery_ui.free_photo.actor {
            let hero_prefix = heroine_prefix_hint(&heroine_name, actor.bundle_name.as_deref());
            let clip_name = resolve_face_clip_for_preset(hero_prefix, suffix, actor);
            actor.expression = Some(label.to_string());
            actor.face_clip_name = Some(clip_name);
            actor.face_clip_time_secs = 0.0;
        }
    }

    pub(super) fn step_gen3_sns_route(&mut self, delta: isize) {
        let Some(len) = self
            .gen3_sns_catalog
            .as_ref()
            .map(|c| c.routes.len())
            .filter(|&n| n > 0)
        else {
            return;
        };
        let next =
            (self.gallery_ui.sns.route_index as isize + delta).rem_euclid(len as isize) as usize;
        self.gallery_ui.sns.route_index = next;
        self.gallery_ui.sns.scroll_index = 0;
        self.gallery_ui.sns.drag_accum_px = 0.0;
    }

    pub(super) fn set_gen3_sns_filter(&mut self, filter: Gen3SnsPostFilter) {
        self.gallery_ui.sns.filter = filter;
        self.gallery_ui.sns.scroll_index = 0;
        self.gallery_ui.sns.drag_accum_px = 0.0;
    }

    pub(super) fn step_gen3_sns_scroll(&mut self, delta: isize) {
        let filter = self.gallery_ui.sns.filter;
        let post_count = self
            .gen3_sns_catalog
            .as_ref()
            .and_then(|c| c.routes.get(self.gallery_ui.sns.route_index))
            .map(|r| r.posts.iter().filter(|p| filter.matches(p, r)).count())
            .unwrap_or(0);
        if post_count == 0 {
            self.gallery_ui.sns.scroll_index = 0;
            return;
        }
        let max_idx = post_count.saturating_sub(1) as isize;
        self.gallery_ui.sns.scroll_index =
            (self.gallery_ui.sns.scroll_index as isize + delta).clamp(0, max_idx) as usize;
    }

    pub(super) fn handle_gen3_free_photo_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        match action {
            PlayerAction::ToggleUiHidden => {
                self.gallery_ui.free_photo.hud_hidden = !self.gallery_ui.free_photo.hud_hidden;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::SnapFreePhoto => {
                self.request_free_photo_snap();
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
            }
            PlayerAction::CancelOrHideUi => {
                if self.gallery_ui.free_photo.hud_hidden {
                    self.gallery_ui.free_photo.hud_hidden = false;
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                } else {
                    self.exit_gallery(audio);
                }
            }
            PlayerAction::NavigateUp => {
                self.gallery_ui.free_photo.focused_row =
                    (self.gallery_ui.free_photo.focused_row + FREE_PHOTO_ROW_COUNT - 1)
                        % FREE_PHOTO_ROW_COUNT;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown => {
                self.gallery_ui.free_photo.focused_row =
                    (self.gallery_ui.free_photo.focused_row + 1) % FREE_PHOTO_ROW_COUNT;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateLeft => {
                self.cycle_focused_free_photo_row(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateRight => {
                self.cycle_focused_free_photo_row(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::Advance => {
                self.cycle_focused_free_photo_row(1);
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
            }
            _ => {}
        }
    }

    fn cycle_focused_free_photo_row(&mut self, delta: isize) {
        match self.gallery_ui.free_photo.focused_row {
            0 => self.step_gen3_free_photo_costume(delta),
            1 => self.step_gen3_free_photo_stage(delta),
            2 => self.step_gen3_free_photo_motion(delta),
            3 => self.step_gen3_free_photo_expression(delta),
            _ => self.step_gen3_free_photo_accessory(delta),
        }
    }

    pub(super) fn handle_gen3_free_photo_action_button(
        &mut self,
        hit_id: usize,
        audio: &mut impl AudioOutputBackend,
    ) {
        use ogw_gfx::hub_ui::{
            HIT_ACTION_A, HIT_ACTION_B, HIT_ACTION_C, HIT_ACTION_D, HIT_ACTION_E, HIT_ACTION_F,
            HIT_ACTION_G, HIT_ACTION_H, HIT_ACTION_I, HIT_ACTION_J, HIT_ACTION_K, HIT_ACTION_L,
            HIT_ACTION_M, HIT_ACTION_N, HIT_ACTION_O, HIT_ACTION_P, HIT_ACTION_Q, HIT_ACTION_R,
        };
        match hit_id {
            HIT_ACTION_A => {
                self.gallery_ui.free_photo.focused_row = 0;
                self.step_gen3_free_photo_costume(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_B => {
                self.gallery_ui.free_photo.focused_row = 0;
                self.step_gen3_free_photo_costume(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_C => {
                self.gallery_ui.free_photo.focused_row = 1;
                self.step_gen3_free_photo_stage(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_D => {
                self.gallery_ui.free_photo.focused_row = 1;
                self.step_gen3_free_photo_stage(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_E => {
                self.gallery_ui.free_photo.focused_row = 2;
                self.step_gen3_free_photo_motion(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_F => {
                self.gallery_ui.free_photo.focused_row = 2;
                self.step_gen3_free_photo_motion(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_G => {
                self.gallery_ui.free_photo.focused_row = 3;
                self.step_gen3_free_photo_expression(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_H => {
                self.gallery_ui.free_photo.focused_row = 3;
                self.step_gen3_free_photo_expression(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_I => {
                self.gallery_ui.free_photo.auto_turntable = false;
                self.gallery_ui.free_photo.yaw_deg =
                    (self.gallery_ui.free_photo.yaw_deg - 18.0).rem_euclid(360.0);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_J => {
                self.gallery_ui.free_photo.auto_turntable = false;
                self.gallery_ui.free_photo.yaw_deg =
                    (self.gallery_ui.free_photo.yaw_deg + 18.0).rem_euclid(360.0);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_K => {
                self.gallery_ui.free_photo.zoom_distance =
                    (self.gallery_ui.free_photo.zoom_distance + 0.35)
                        .clamp(FREE_PHOTO_MIN_ZOOM, FREE_PHOTO_MAX_ZOOM);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_L => {
                self.gallery_ui.free_photo.zoom_distance =
                    (self.gallery_ui.free_photo.zoom_distance - 0.35)
                        .clamp(FREE_PHOTO_MIN_ZOOM, FREE_PHOTO_MAX_ZOOM);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_M => {
                self.gallery_ui.free_photo.hud_hidden = !self.gallery_ui.free_photo.hud_hidden;
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
            }
            HIT_ACTION_N => {
                self.gallery_ui.free_photo.auto_turntable =
                    !self.gallery_ui.free_photo.auto_turntable;
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
            }
            HIT_ACTION_O => {
                self.gallery_ui.free_photo.reset_camera();
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
            }
            HIT_ACTION_P => {
                self.request_free_photo_snap();
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
            }
            HIT_ACTION_Q => {
                self.gallery_ui.free_photo.focused_row = 4;
                self.step_gen3_free_photo_accessory(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_R => {
                self.gallery_ui.free_photo.focused_row = 4;
                self.step_gen3_free_photo_accessory(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            _ => {}
        }
    }

    pub(super) fn handle_gen3_sns_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        match action {
            PlayerAction::CancelOrHideUi => self.exit_gallery(audio),
            PlayerAction::NavigateUp => {
                self.step_gen3_sns_scroll(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown => {
                self.step_gen3_sns_scroll(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateLeft => {
                self.step_gen3_sns_route(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateRight => {
                self.step_gen3_sns_route(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_gen3_free_photo_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &mut SceneCompositor,
        tab_defs: &[(&str, bool)],
        status_right: &str,
        commands: &mut Vec<DrawCommand>,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
    ) {
        self.ensure_gen3_free_photo_loaded();

        // 1. Studio backdrop / stage `bg_texture` behind the 3D scene
        let stage_bg_name = self
            .gen3_free_photo_catalog
            .as_ref()
            .and_then(|c| c.stages.get(self.gallery_ui.free_photo.stage_index))
            .and_then(|s| s.bg_texture.clone());
        let mut drew_bg = false;
        if let Some(ref bg_name) = stage_bg_name {
            if let Some(Some(asset)) = self.gallery_ui.free_photo.stage_bg_cache.get(bg_name) {
                if let Some(img) = asset.layers.first() {
                    let key = format!("fp_bg#{}", asset.path);
                    compositor
                        .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                    commands.push(DrawCommand::Quad(QuadCommand::textured_hud(
                        key,
                        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                        [1.0, 1.0, 1.0, 1.0],
                    )));
                    drew_bg = true;
                }
            }
        }
        if !drew_bg {
            commands.push(DrawCommand::Quad(QuadCommand::solid_hud(
                [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                [0.07, 0.09, 0.16, 1.0],
            )));
        }

        // 2. Live animated Gen 3.0 3D stage + heroine via `compose_phyre_scene_commands`
        let (has_stage_3d, has_actor_3d) = {
            let fp = &self.gallery_ui.free_photo;
            type SegTexResolver<'a> = Box<dyn Fn(&PhyreSubmesh) -> Option<String> + 'a>;
            let mut resolver_fns: Vec<SegTexResolver<'_>> = Vec::new();
            let mut part_specs: Vec<(
                &ogw_gfx::PhyreMesh,
                Option<Vec<ogw_gfx::Mat4>>,
                PhyreRenderOptions,
                usize,
            )> = Vec::new();

            if let Some(ref stage_bundle) = fp.stage_bundle {
                for (key, img) in &stage_bundle.textures {
                    compositor.ensure_texture(device, queue, key, img.width, img.height, &img.rgba);
                }
                for part in &stage_bundle.parts {
                    let mesh_ptr = &*part.mesh;
                    let seg_textures = part.segment_textures.clone();
                    let default_tex = part.default_texture_key.clone();
                    let r_idx = resolver_fns.len();
                    resolver_fns.push(Box::new(move |sub: &PhyreSubmesh| {
                        mesh_ptr
                            .submeshes
                            .iter()
                            .position(|s| std::ptr::eq(s, sub))
                            .and_then(|i| seg_textures.get(i).and_then(|o| o.clone()))
                            .or_else(|| default_tex.clone())
                    }));
                    part_specs.push((
                        &*part.mesh,
                        None,
                        PhyreRenderOptions::stage_opaque().with_lighting_preset(fp.lighting_preset),
                        r_idx,
                    ));
                }
            }

            let mut actor_3d = false;
            if let Some(ref actor) = fp.actor {
                if let Some(ref bundle) = actor.bundle {
                    if !bundle.parts.is_empty() {
                        actor_3d = true;
                        for (key, img) in &bundle.textures {
                            compositor.ensure_texture(
                                device, queue, key, img.width, img.height, &img.rgba,
                            );
                        }
                        let eval_rig = actor.evaluate_rig_poses(0.0);
                        let actor_world = mat4_from_offset_yaw_scale(
                            [actor.x_offset, 0.0, 0.0],
                            actor.yaw_rad,
                            actor.scale,
                        );
                        let mut char_opts = PhyreRenderOptions::character()
                            .with_lighting_preset(fp.lighting_preset);
                        char_opts.model_matrix = actor_world;
                        for part in &bundle.parts {
                            let world_mats = match part.role {
                                Gen3PhyrePartRole::Body => eval_rig.body_world.clone(),
                                Gen3PhyrePartRole::Hair => eval_rig.hair_world.clone(),
                                Gen3PhyrePartRole::Face => eval_rig.face_world.clone(),
                                _ => None,
                            };
                            let mesh_ptr = &*part.mesh;
                            let seg_textures = part.segment_textures.clone();
                            let default_tex = part.default_texture_key.clone();
                            let r_idx = resolver_fns.len();
                            resolver_fns.push(Box::new(move |sub: &PhyreSubmesh| {
                                mesh_ptr
                                    .submeshes
                                    .iter()
                                    .position(|s| std::ptr::eq(s, sub))
                                    .and_then(|i| seg_textures.get(i).and_then(|o| o.clone()))
                                    .or_else(|| default_tex.clone())
                            }));
                            part_specs.push((&*part.mesh, world_mats, char_opts, r_idx));
                        }

                        for (acc_idx, acc) in actor.accessories.iter().enumerate() {
                            for (key, img) in &acc.textures {
                                compositor.ensure_texture(
                                    device, queue, key, img.width, img.height, &img.rgba,
                                );
                            }
                            let acc_root = eval_rig
                                .accessory_roots
                                .get(acc_idx)
                                .copied()
                                .unwrap_or_else(ogw_gfx::mat4_identity);
                            let mut acc_opts = PhyreRenderOptions::character()
                                .with_lighting_preset(fp.lighting_preset);
                            acc_opts.model_matrix = mat4_mul(&acc_root, &actor_world);
                            for part in &acc.parts {
                                let mesh_ptr = &*part.mesh;
                                let seg_textures = part.segment_textures.clone();
                                let default_tex = part.default_texture_key.clone();
                                let r_idx = resolver_fns.len();
                                resolver_fns.push(Box::new(move |sub: &PhyreSubmesh| {
                                    mesh_ptr
                                        .submeshes
                                        .iter()
                                        .position(|s| std::ptr::eq(s, sub))
                                        .and_then(|i| seg_textures.get(i).and_then(|o| o.clone()))
                                        .or_else(|| default_tex.clone())
                                }));
                                part_specs.push((&*part.mesh, None, acc_opts, r_idx));
                            }
                        }
                    }
                }
            }

            if !part_specs.is_empty() {
                let scene_parts: Vec<PhyreScenePart<'_>> = part_specs
                    .iter()
                    .map(|(mesh, wm, opts, r_idx)| PhyreScenePart {
                        mesh,
                        world_mats: wm.as_deref(),
                        options: *opts,
                        resolve_texture: resolver_fns[*r_idx].as_ref(),
                    })
                    .collect();
                let cam = fp.effective_camera();
                commands.extend(compose_phyre_scene_commands(&scene_parts, &cam));
            }
            (fp.stage_bundle.is_some(), actor_3d)
        };

        // 3. Emit transparent header (unless in Hide HUD or snap capture mode) + Studio HUD
        if self.free_photo_snap_requested {
            self.choice_hit_rects = Vec::new();
            return;
        }
        let mut hits: Vec<UiHitRect> = if self.gallery_ui.free_photo.hud_hidden {
            Vec::new()
        } else {
            push_gallery_header_overlay_ui(
                ui_quads,
                &mut self.glyph_atlas,
                tab_defs,
                status_right,
                vp_scale,
            )
        };

        let fp = &self.gallery_ui.free_photo;
        let (costume_label, heroine_label, costume_count) = self
            .gen3_free_photo_catalog
            .as_ref()
            .map(|c| {
                let entry = c.costumes.get(fp.costume_index);
                let cl = entry
                    .map(|e| {
                        if !e.costume_name.is_empty() {
                            e.costume_name.clone()
                        } else {
                            e.call_name.clone()
                        }
                    })
                    .unwrap_or_else(|| "(No costumes)".to_string());
                let hl = entry.map(|e| e.heroine_name.clone()).unwrap_or_default();
                (cl, hl, c.costumes.len())
            })
            .unwrap_or_else(|| ("(No catalog)".to_string(), String::new(), 0));

        let (stage_label, stage_pos, stage_allowed_count) = self
            .gen3_free_photo_catalog
            .as_ref()
            .map(|c| {
                let allowed = allowed_stage_indices_for_costume(c, fp.costume_index);
                let pos = allowed
                    .iter()
                    .position(|&s| s == fp.stage_index)
                    .unwrap_or(0);
                let lbl = c
                    .stages
                    .get(fp.stage_index)
                    .map(|s| {
                        if !s.display_name.is_empty() {
                            s.display_name.clone()
                        } else {
                            s.call_name.clone()
                        }
                    })
                    .unwrap_or_else(|| "(No stages)".to_string());
                (lbl, pos, allowed.len())
            })
            .unwrap_or_else(|| ("(No catalog)".to_string(), 0, 0));

        let motion_label = fp
            .active_motions
            .get(fp.motion_index)
            .map(|m| m.motion_name.as_str())
            .unwrap_or("Bind Pose");
        let (expr_label, _) =
            FREE_PHOTO_EXPRESSIONS[fp.expression_index % FREE_PHOTO_EXPRESSIONS.len()];
        let (accessory_label, accessory_count) = self
            .gen3_free_photo_catalog
            .as_ref()
            .map(|c| {
                let total = c.accessories.len() + 1;
                let lbl = if fp.accessory_index == 0 {
                    "None".to_string()
                } else {
                    c.accessories
                        .get(fp.accessory_index - 1)
                        .map(|a| a.label.clone())
                        .unwrap_or_else(|| "None".to_string())
                };
                (lbl, total)
            })
            .unwrap_or_else(|| ("None".to_string(), 1));

        push_gen3_free_photo_ui(
            ui_quads,
            &mut self.glyph_atlas,
            &Gen3FreePhotoHudView {
                costume_label: &costume_label,
                heroine_label: &heroine_label,
                costume_index: fp.costume_index,
                costume_count,
                stage_label: &stage_label,
                stage_index: stage_pos,
                stage_count: stage_allowed_count,
                motion_label,
                motion_index: fp.motion_index,
                motion_count: fp.active_motions.len(),
                expression_label: expr_label,
                expression_index: fp.expression_index,
                expression_count: FREE_PHOTO_EXPRESSIONS.len(),
                accessory_label: &accessory_label,
                accessory_index: fp.accessory_index.min(accessory_count.saturating_sub(1)),
                accessory_count,
                yaw_deg: fp.yaw_deg,
                pitch_deg: fp.pitch_deg,
                zoom_distance: fp.zoom_distance,
                auto_turntable: fp.auto_turntable,
                hud_hidden: fp.hud_hidden,
                focused_row: fp.focused_row,
                has_stage_3d,
                has_actor_3d,
            },
            vp_scale,
            &mut hits,
        );
        self.choice_hit_rects = hits;
    }

    pub(super) fn render_gen3_sns_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &mut SceneCompositor,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
        hits: &mut Vec<UiHitRect>,
    ) {
        let route_snapshot = self.gen3_sns_catalog.as_ref().map(|cat| {
            let route_tabs: Vec<(usize, String, usize, bool)> = cat
                .routes
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    (
                        i,
                        sns_route_display_label(&r.route_name),
                        r.posts.len(),
                        i == self.gallery_ui.sns.route_index,
                    )
                })
                .collect();
            let active_route = cat.routes.get(self.gallery_ui.sns.route_index).cloned();
            (route_tabs, active_route, cat.avatar_names.clone())
        });

        let Some((route_tabs_raw, active_route_opt, avatar_names)) = route_snapshot else {
            let view = Gen3SnsBrowserView {
                routes: &[],
                posts: &[],
                scroll_index: 0,
                total_posts_in_route: 0,
                filter_index: self.gallery_ui.sns.filter.index(),
                filter_counts: [0; 4],
                schedule_summary: "No SNS catalog loaded",
                event_badges: &[],
            };
            push_gen3_sns_browser_ui(ui_quads, &mut self.glyph_atlas, &view, vp_scale, hits);
            return;
        };

        let route_tabs: Vec<Gen3SnsRouteTabView<'_>> = route_tabs_raw
            .iter()
            .map(|(i, lbl, cnt, sel)| Gen3SnsRouteTabView {
                index: *i,
                label: lbl.as_str(),
                post_count: *cnt,
                selected: *sel,
            })
            .collect();

        let active_filter = self.gallery_ui.sns.filter;
        let (schedule_summary, event_badges, filter_counts, posts_raw) = match active_route_opt {
            Some(ref route) => {
                let sum = format!(
                    "Sch:{}  B:{}  SA:{}",
                    route.schedule.len(),
                    route.b_event_triggers.len(),
                    route.sa_event_triggers.len()
                );
                let mut badges = Vec::new();
                for ev in route.b_event_triggers.iter().take(2) {
                    badges.push(format!(
                        "B {}/{}-{}/{}",
                        ev.start_month, ev.start_day, ev.end_month, ev.end_day
                    ));
                }
                for ev in route.sa_event_triggers.iter().take(2) {
                    badges.push(format!(
                        "SA {}/{}-{}/{}",
                        ev.start_month, ev.start_day, ev.end_month, ev.end_day
                    ));
                }
                let counts = sns_filter_counts(route);
                let filtered: Vec<SnsPostEntry> = filtered_sns_posts(route, active_filter)
                    .into_iter()
                    .cloned()
                    .collect();
                (sum, badges, counts, filtered)
            }
            None => (
                "No route data".to_string(),
                Vec::new(),
                [0usize; 4],
                Vec::new(),
            ),
        };
        let total_posts = posts_raw.len();

        // Clamp scroll index to filtered post list
        let scroll_idx = if total_posts == 0 {
            0
        } else {
            self.gallery_ui.sns.scroll_index.min(total_posts - 1)
        };
        self.gallery_ui.sns.scroll_index = scroll_idx;

        // Lazily resolve & upload avatars only for the small visible slice starting at `scroll_idx`
        struct PreparedPost {
            index: usize,
            kind_badge: &'static str,
            speaker_name: String,
            speaker_monogram: &'static str,
            accent_rgb: [f32; 3],
            avatar_tex_key: Option<String>,
            body_text: String,
            thread_id: String,
            meta_tags: Vec<String>,
        }

        let visible_end = (scroll_idx + 10).min(posts_raw.len());
        let mut prepared: Vec<PreparedPost> = Vec::with_capacity(posts_raw.len());
        for (idx, post) in posts_raw.iter().enumerate() {
            let (speaker_name, speaker_monogram, accent_rgb) =
                sns_speaker_style(&post.speaker_code);
            let avatar_tex_key = if (scroll_idx..visible_end).contains(&idx) {
                if let Some(av_name) =
                    match_sns_avatar_name(&avatar_names, &post.speaker_code, post.icon_expr_id)
                {
                    if !self.gallery_ui.sns.avatar_cache.contains_key(&av_name) {
                        let asset = self
                            .runtime
                            .host_mut()
                            .decode_seekmap_gim_asset(&av_name)
                            .or_else(|| {
                                decode_gen3_sns_avatar_gim(
                                    self.runtime.host_mut().vfs_mut(),
                                    &av_name,
                                )
                                .map(|(path, gim)| {
                                    ResolvedGimAsset {
                                        path,
                                        layers: Arc::new(vec![gim]),
                                    }
                                })
                            });
                        self.gallery_ui
                            .sns
                            .avatar_cache
                            .insert(av_name.clone(), asset);
                    }
                    self.gallery_ui
                        .sns
                        .avatar_cache
                        .get(&av_name)
                        .and_then(|o| o.as_ref())
                        .and_then(|asset| {
                            asset.layers.first().map(|img| {
                                if img.width >= 560 && img.height >= 224 {
                                    let cell_req = post.icon_expr_id.saturating_sub(1) as usize;
                                    let cache_key = (asset.path.clone(), cell_req);
                                    if let Some(cached_cell) =
                                        self.gallery_ui.sns.avatar_cell_cache.get(&cache_key)
                                    {
                                        let key = format!("sns_av#{}#{}", asset.path, cell_req);
                                        compositor.ensure_texture(
                                            device,
                                            queue,
                                            &key,
                                            cached_cell.width,
                                            cached_cell.height,
                                            &cached_cell.rgba,
                                        );
                                        key
                                    } else if let Some((_, cell)) =
                                        crop_tweeticon_cell(img, post.icon_expr_id)
                                    {
                                        let key = format!("sns_av#{}#{}", asset.path, cell_req);
                                        compositor.ensure_texture(
                                            device,
                                            queue,
                                            &key,
                                            cell.width,
                                            cell.height,
                                            &cell.rgba,
                                        );
                                        self.gallery_ui
                                            .sns
                                            .avatar_cell_cache
                                            .insert(cache_key, cell);
                                        key
                                    } else {
                                        let key = format!("sns_av#{}", asset.path);
                                        compositor.ensure_texture(
                                            device, queue, &key, img.width, img.height, &img.rgba,
                                        );
                                        key
                                    }
                                } else {
                                    let key = format!("sns_av#{}", asset.path);
                                    compositor.ensure_texture(
                                        device, queue, &key, img.width, img.height, &img.rgba,
                                    );
                                    key
                                }
                            })
                        })
                } else {
                    None
                }
            } else {
                None
            };

            let mut meta_tags: Vec<String> = post
                .extra_tags
                .iter()
                .filter(|t| !t.trim().is_empty())
                .cloned()
                .collect();
            if let Some(ref route) = active_route_opt {
                if !post.thread_id.is_empty() {
                    if let Some(sched) = route
                        .schedule
                        .iter()
                        .find(|s| s.thread_id.eq_ignore_ascii_case(&post.thread_id))
                    {
                        meta_tags.push(format!("M{}", sched.month));
                    }
                    if let Some(ev) = route
                        .b_event_triggers
                        .iter()
                        .find(|e| e.event_script_stem.eq_ignore_ascii_case(&post.thread_id))
                    {
                        meta_tags.push(format!(
                            "B {}/{}-{}/{}",
                            ev.start_month, ev.start_day, ev.end_month, ev.end_day
                        ));
                    }
                    if let Some(ev) = route
                        .sa_event_triggers
                        .iter()
                        .find(|e| e.event_script_stem.eq_ignore_ascii_case(&post.thread_id))
                    {
                        meta_tags.push(format!(
                            "SA {}/{}-{}/{}",
                            ev.start_month, ev.start_day, ev.end_month, ev.end_day
                        ));
                    }
                }
            }

            prepared.push(PreparedPost {
                index: idx,
                kind_badge: sns_kind_badge(post.kind),
                speaker_name,
                speaker_monogram,
                accent_rgb,
                avatar_tex_key,
                body_text: post.body_text.clone(),
                thread_id: post.thread_id.clone(),
                meta_tags,
            });
        }

        let card_views: Vec<Gen3SnsPostCardView<'_>> = prepared
            .iter()
            .map(|p| Gen3SnsPostCardView {
                index: p.index,
                kind_badge: p.kind_badge,
                speaker_name: &p.speaker_name,
                speaker_monogram: p.speaker_monogram,
                accent_rgb: p.accent_rgb,
                avatar_tex_key: p.avatar_tex_key.as_deref(),
                body_text: &p.body_text,
                thread_id: &p.thread_id,
                meta_tags: &p.meta_tags,
            })
            .collect();

        push_gen3_sns_browser_ui(
            ui_quads,
            &mut self.glyph_atlas,
            &Gen3SnsBrowserView {
                routes: &route_tabs,
                posts: &card_views,
                scroll_index: scroll_idx,
                total_posts_in_route: total_posts,
                filter_index: active_filter.index(),
                filter_counts,
                schedule_summary: &schedule_summary,
                event_badges: &event_badges,
            },
            vp_scale,
            hits,
        );
    }
}
