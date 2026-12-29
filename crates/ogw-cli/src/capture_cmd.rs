//! `ogw-cli capture-frames`: headless GPU frame-capture command for visual QA
//! of Title Screens, selected scripts, and full UI overlay suites across any supported disc.

use std::path::PathBuf;

use clap::{Args, ValueEnum};
use ogw_engine::{
    DiagnosticConfig, GalleryTab, NullAudioBackend, PendingConfirmAction, PlayerOverlayMode,
    RuntimeBlock, VnPlayerCore,
};
use ogw_gfx::{
    compose_contact_sheet_rgba, decode_png_rgba, encode_png_rgba, ContactSheetTile,
    PhyreLightingPreset, TransitionKind, HIT_TAB_BASE,
};
use ogw_vfs::{EngineGeneration, MultiDiscMount};

use crate::audit_cmd::HeadlessFrameCapturer;

const SETTLE_DT_SECS: f32 = 0.1;
const MAX_WAIT_SETTLE_TICKS: usize = 60;
const MAX_FADE_SETTLE_TICKS: usize = 40;
const NARRATION_LOOKAHEAD_LINES: usize = 8;
const UI_BACKLOG_TARGET_ENTRIES: usize = 4;
const UI_CHOICE_MAX_CANDIDATES: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UiOverlayTarget {
    Title,
    Dialogue,
    Choice,
    Backlog,
    SaveLoad,
    Flowchart,
    Gallery,
    FreePhoto,
    FreePhotoClean,
    Sns,
    Settings,
    Confirm,
}

impl UiOverlayTarget {
    pub(crate) const ALL: [Self; 12] = [
        Self::Title,
        Self::Dialogue,
        Self::Choice,
        Self::Backlog,
        Self::SaveLoad,
        Self::Flowchart,
        Self::Gallery,
        Self::FreePhoto,
        Self::FreePhotoClean,
        Self::Sns,
        Self::Settings,
        Self::Confirm,
    ];

    pub(crate) fn parse_token(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "title" => Ok(Self::Title),
            "dialogue" => Ok(Self::Dialogue),
            "choice" => Ok(Self::Choice),
            "backlog" => Ok(Self::Backlog),
            "saveload" | "save-load" | "save_load" => Ok(Self::SaveLoad),
            "flowchart" => Ok(Self::Flowchart),
            "gallery" => Ok(Self::Gallery),
            "free-photo" | "free_photo" | "freephoto" | "ui_free_photo" => Ok(Self::FreePhoto),
            "free-photo-clean" | "free_photo_clean" | "freephotoclean" | "ui_free_photo_clean" => {
                Ok(Self::FreePhotoClean)
            }
            "sns" | "sns-timeline" | "sns_timeline" | "ui_sns" => Ok(Self::Sns),
            "settings" => Ok(Self::Settings),
            "confirm" => Ok(Self::Confirm),
            other => Err(format!(
                "unknown overlay {other:?}; expected one of: title,dialogue,choice,backlog,saveload,flowchart,gallery,free-photo,free-photo-clean,sns,settings,confirm"
            )),
        }
    }

    pub(crate) fn parse_list(raw: &[String]) -> Result<Vec<Self>, String> {
        let mut out = Vec::new();
        for item in raw {
            for part in item.split(',') {
                let trimmed = part.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let target = Self::parse_token(trimmed)?;
                if !out.contains(&target) {
                    out.push(target);
                }
            }
        }
        Ok(out)
    }

    fn needs_dialogue_scene(self) -> bool {
        matches!(
            self,
            Self::Dialogue | Self::Backlog | Self::SaveLoad | Self::Confirm
        )
    }
}

/// In-game UI rendering mode selectable on the CLI (`--ui-mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum CliUiMode {
    /// Native game UI textures and layouts (default)
    #[default]
    Legacy,
    /// OpenGuyzware procedural UI (opt-in)
    Modern,
}

impl CliUiMode {
    pub fn is_modern(self) -> bool {
        matches!(self, Self::Modern)
    }
}

/// Legacy UI texture upscaling method selectable on the CLI (`--ui-upscale`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliUiUpscaleMethod {
    /// Disable UI texture upscaling and loose HD packs (native 1x)
    Off,
    /// Prefer loose HD UI packs when allowed, falling back to Lanczos-3 + Sharpen
    Auto,
    /// Premultiplied-alpha separable Lanczos-3 with edge-preserving sharpen
    Lanczos,
    /// Pure-Rust edge-preserving anime upscaler (2x–4x)
    CrispAnime,
    /// Load loose HD UI replacement packs only (no algorithmic fallback)
    HdPack,
}

impl CliUiUpscaleMethod {
    pub fn to_gfx(self) -> ogw_gfx::UiUpscaleMethod {
        match self {
            Self::Off => ogw_gfx::UiUpscaleMethod::None,
            Self::Auto => ogw_gfx::UiUpscaleMethod::Auto,
            Self::Lanczos => ogw_gfx::UiUpscaleMethod::LanczosSharpen,
            Self::CrispAnime => ogw_gfx::UiUpscaleMethod::CrispAnime,
            Self::HdPack => ogw_gfx::UiUpscaleMethod::ExternalHdPack,
        }
    }
}

/// Applies optional CLI UI upscaling overrides without persisting `settings.json`.
pub(crate) fn apply_cli_ui_upscale_args(
    player: &mut VnPlayerCore,
    method: Option<CliUiUpscaleMethod>,
    scale: Option<u8>,
    no_loose_hd_packs: bool,
) {
    if method.is_none() && scale.is_none() && !no_loose_hd_packs {
        return;
    }
    let mut cfg = player.ui_upscale_config();
    if let Some(m) = method {
        cfg.method = m.to_gfx();
    }
    if let Some(s) = scale {
        cfg.target_scale = s.clamp(1, 4);
    }
    if no_loose_hd_packs {
        cfg.allow_loose_hd_packs = false;
    }
    cfg.enabled = cfg.method != ogw_gfx::UiUpscaleMethod::None;
    player.apply_ui_upscale_config(cfg, false);
}

/// Real-time GPU scene sharpening / upscaling filter selectable on the CLI (`--scene-sharpen`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliSceneSharpenFilter {
    /// Disable real-time GPU scene sharpening (native bilinear / mipmaps)
    Off,
    /// FidelityFX-style Contrast Adaptive Sharpening
    Cas,
    /// Anime-tuned line-preserving sharpening
    AnimeCrisp,
}

impl CliSceneSharpenFilter {
    pub fn to_gfx(self) -> ogw_gfx::SceneUpscaleFilter {
        match self {
            Self::Off => ogw_gfx::SceneUpscaleFilter::Off,
            Self::Cas => ogw_gfx::SceneUpscaleFilter::Cas,
            Self::AnimeCrisp => ogw_gfx::SceneUpscaleFilter::AnimeCrisp,
        }
    }
}

/// Applies optional CLI GPU scene sharpening overrides without persisting `settings.json`.
pub(crate) fn apply_cli_scene_sharpen_args(
    player: &mut VnPlayerCore,
    filter: Option<CliSceneSharpenFilter>,
    strength: Option<f32>,
) {
    if filter.is_none() && strength.is_none() {
        return;
    }
    let f = filter.map_or_else(
        || player.scene_upscale_filter(),
        CliSceneSharpenFilter::to_gfx,
    );
    let s = strength.unwrap_or_else(|| player.scene_upscale_strength());
    player.apply_scene_upscale_settings(f, s, false);
}

#[derive(Args, Debug, Clone)]
pub struct CaptureFramesArgs {
    /// Path to a .iso file or extracted PSP/PS3 game directory
    pub path: PathBuf,
    /// Output directory for captured PNG files
    #[arg(long, default_value = "diagnostics/captures")]
    pub out_dir: PathBuf,
    /// Optional comma-separated list of script stems, filenames, or numeric IDs to capture
    #[arg(long, value_delimiter = ',')]
    pub scripts: Vec<String>,
    /// Capture the native Title Screen as `<DISC_ID>_TITLE.png`
    #[arg(long)]
    pub title: bool,
    /// Capture the full UI QA suite (`<DISC_ID>_UI_*.png`)
    #[arg(long)]
    pub ui_screens: bool,
    /// Capture only the listed UI overlays (comma-separated: title,dialogue,choice,backlog,saveload,flowchart,gallery,free-photo,free-photo-clean,sns,settings,confirm)
    #[arg(long, value_delimiter = ',')]
    pub overlays: Vec<String>,
    /// Optional persistent save directory (defaults to an ephemeral temporary directory)
    #[arg(long)]
    pub save_dir: Option<PathBuf>,
    /// Enable the slim mobile touch HUD bar during capture
    #[arg(long)]
    pub touch_hud: bool,
    /// In-game UI rendering mode: native game textures (legacy, default) or OpenGuyzware procedural UI (modern)
    #[arg(long, value_enum, default_value_t = CliUiMode::Legacy)]
    pub ui_mode: CliUiMode,
    /// Optional loose-file mod / translation / HD UI pack override directory (repeatable; later wins)
    #[arg(long = "override-dir")]
    pub override_dirs: Vec<PathBuf>,
    /// Legacy UI texture upscaling method (off, auto, lanczos, crisp-anime, hd-pack)
    #[arg(long = "ui-upscale", value_enum)]
    pub ui_upscale: Option<CliUiUpscaleMethod>,
    /// Target integer upscale factor (1..=4) for algorithmic Legacy UI upscaling
    #[arg(long = "ui-upscale-scale")]
    pub ui_upscale_scale: Option<u8>,
    /// Disable loading loose HD UI replacement packs from override directories
    #[arg(long = "no-loose-hd-packs")]
    pub no_loose_hd_packs: bool,
    /// Real-time GPU scene sharpening filter (off, cas, anime-crisp)
    #[arg(long = "scene-sharpen", value_enum)]
    pub scene_sharpen: Option<CliSceneSharpenFilter>,
    /// Real-time GPU scene sharpening strength (0.0..=1.0)
    #[arg(long = "scene-sharpen-strength")]
    pub scene_sharpen_strength: Option<f32>,
    /// Optional custom .ttf/.otf/.ttc font override used during capture
    #[arg(long)]
    pub font: Option<PathBuf>,
    /// Maximum interactive yields to advance per script before capturing
    #[arg(long, default_value_t = 40)]
    pub steps: usize,
    /// Optional 1-based dialogue line index to capture (advances past earlier lines)
    #[arg(long)]
    pub dialogue_index: Option<usize>,
    /// Capture width in pixels
    #[arg(long, default_value_t = 960)]
    pub width: u32,
    /// Capture height in pixels
    #[arg(long, default_value_t = 544)]
    pub height: u32,
    /// Stitch all captured frames into `<DISC_ID>_CONTACT_SHEET.png` inside `--out-dir`
    #[arg(long)]
    pub contact_sheet: bool,
    /// Number of columns in the contact sheet grid
    #[arg(long, default_value_t = 4)]
    pub contact_sheet_cols: usize,
    /// Width of each contact sheet tile in pixels
    #[arg(long, default_value_t = 320)]
    pub contact_sheet_tile_width: u32,
    /// Height of each contact sheet tile in pixels
    #[arg(long, default_value_t = 180)]
    pub contact_sheet_tile_height: u32,
}

#[derive(Debug, Clone)]
struct CaptureRow {
    target: String,
    step: usize,
    block: String,
    layers: usize,
    actors_3d: usize,
    portraits: usize,
    output_path: String,
}

/// Normalizes a comma-separated/repeated script list into trimmed non-empty stems.
pub(crate) fn parse_script_list(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw {
        for part in item.split(',') {
            let trimmed = part.trim();
            if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing == trimmed) {
                out.push(trimmed.to_string());
            }
        }
    }
    out
}

/// Converts a disc ID or script stem into a filesystem-safe uppercase token.
pub(crate) fn sanitize_filename_token(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "FRAME".to_string()
    } else {
        trimmed.to_string()
    }
}

fn count_visible_layers(player: &VnPlayerCore) -> usize {
    let s = player.runtime.state();
    let base_layers = s
        .layers
        .values()
        .filter(|l| l.visible && l.alpha > 0.01 && l.textures.is_some())
        .count();
    let stage = usize::from(
        s.gen3
            .stage_bundle
            .as_ref()
            .is_some_and(|b| !b.parts.is_empty()),
    );
    let chat_bg = usize::from(
        s.gen3
            .chat_bg_slot
            .as_ref()
            .is_some_and(|p| p.visible && p.alpha > 0.01 && p.texture.is_some()),
    );
    base_layers + stage + chat_bg
}

fn count_visible_3d_actors(player: &VnPlayerCore) -> usize {
    player
        .runtime
        .state()
        .gen3
        .actors
        .values()
        .filter(|a| a.visible && a.bundle.as_ref().is_some_and(|b| !b.parts.is_empty()))
        .count()
}

fn count_visible_portraits(player: &VnPlayerCore) -> usize {
    let s = player.runtime.state();
    let static_portraits = s
        .portraits
        .values()
        .filter(|p| p.visible && p.alpha > 0.01 && p.layers.is_some())
        .count();
    let live2d = s
        .live2d_portraits
        .values()
        .filter(|p| p.visible && p.tint[3] > 0.01)
        .count();
    let mp = usize::from(
        s.motion_portrait
            .as_ref()
            .is_some_and(|m| m.instance.visible),
    );
    let chat_portrait = usize::from(
        s.gen3
            .chat_portrait_slot
            .as_ref()
            .is_some_and(|p| p.visible && p.alpha > 0.01 && p.texture.is_some()),
    );
    static_portraits + live2d + mp + chat_portrait
}

fn is_screen_obscured(player: &VnPlayerCore) -> bool {
    let s = player.runtime.state();
    let overlay_blocking = s.screen_overlay.alpha > 0.5;
    let transition_active =
        s.scene_transition.kind != TransitionKind::None && s.scene_transition.progress < 0.99;
    overlay_blocking || transition_active
}

fn has_visible_dialogue_text(player: &VnPlayerCore) -> bool {
    player
        .runtime
        .state()
        .dialogue
        .as_ref()
        .is_some_and(|d| d.total_chars > 0)
}

fn frame_visual_score(player: &VnPlayerCore) -> u8 {
    let has_bg_or_stage = count_visible_layers(player) > 0;
    let has_char = count_visible_portraits(player) > 0 || count_visible_3d_actors(player) > 0;
    let has_dialogue = has_visible_dialogue_text(player);
    let has_choice = matches!(
        player.runtime.block(),
        RuntimeBlock::Choice | RuntimeBlock::OisChoice | RuntimeBlock::AaaChoice
    );
    let obscured = is_screen_obscured(player);
    score_scene_state(
        has_bg_or_stage,
        has_char,
        has_dialogue,
        has_choice,
        obscured,
    )
}

fn score_scene_state(
    has_bg_or_stage: bool,
    has_char: bool,
    has_dialogue: bool,
    has_choice: bool,
    obscured: bool,
) -> u8 {
    if obscured {
        return 0;
    }
    let has_prompt = has_dialogue || has_choice;
    match (has_bg_or_stage, has_char, has_prompt) {
        (true, true, true) => 4,
        (true, true, false) => 3,
        (true, false, true) => 2,
        (false, true, true) => 2,
        (true, false, false) | (false, true, false) => 1,
        (false, false, _) => 0,
    }
}

/// Resets runtime, VM locals, Gen 3.0 scene state, and transient overlays before launching an
/// isolated standalone script so no layers/portraits/actors/BG leak from the previous script.
fn reset_for_script(player: &mut VnPlayerCore, script_query: &str) -> Result<(), String> {
    let script_id = player
        .runtime
        .host()
        .find_script(script_query)
        .map(|entry| entry.script_id)
        .ok_or_else(|| format!("script {script_query:?} not found"))?;

    player.overlay_mode = PlayerOverlayMode::InGame;
    player.pending_confirm = None;
    player.active_video_frame_key = None;
    player.inventory_open = false;
    player.runtime.ui_hidden = false;
    player.runtime.backlog_open = false;

    // Clear transient UI/overlay fields not reset by `SceneRuntime::start_script_id`.
    {
        let state = &mut player.runtime.host_mut().state;
        state.banner_text = None;
        state.banner_texture_key = None;
        state.banner_texture = None;
        state.banner_remaining_secs = 0.0;
        state.chapter_title = None;
        state.keyword_toast = None;
        state.map_select = None;
        state.aaa_choice = None;
        state.window_open = true;
        state.window_alpha = 1.0;
        state.layers.clear();
        state.screen_overlay = Default::default();
        state.scene_transition = Default::default();
    }

    player
        .runtime
        .reset_for_standalone_script(script_id)
        .map_err(|err| err.to_string())
}

fn visual_alpha_snapshot(player: &VnPlayerCore) -> (f32, f32, f32) {
    let s = player.runtime.state();
    let layer_alpha: f32 = s
        .layers
        .values()
        .filter(|l| l.visible && l.textures.is_some())
        .map(|l| l.alpha)
        .sum();
    let chat_bg = s
        .gen3
        .chat_bg_slot
        .as_ref()
        .filter(|p| p.visible && p.texture.is_some())
        .map_or(0.0, |p| p.alpha);
    let chat_sp = s
        .gen3
        .chat_portrait_slot
        .as_ref()
        .filter(|p| p.visible && p.texture.is_some())
        .map_or(0.0, |p| p.alpha);
    (layer_alpha, chat_bg, chat_sp)
}

/// Advances simulation time in `SETTLE_DT_SECS` increments (matching `VnPlayerCore::tick`'s
/// `0.1s` clamp) to clear active `Wait` timers, crossfades, and fade-ins without advancing
/// past the current dialogue line.
fn settle_waits_and_fades(
    player: &mut VnPlayerCore,
    audio: &mut NullAudioBackend,
    settle_waits: bool,
) -> Result<(), String> {
    if settle_waits {
        for _ in 0..MAX_WAIT_SETTLE_TICKS {
            if !matches!(player.runtime.block(), RuntimeBlock::Wait { .. }) {
                break;
            }
            player.tick(SETTLE_DT_SECS, audio)?;
        }
    }

    let mut prev_overlay = player.runtime.state().screen_overlay.alpha;
    let mut prev_transition = player.runtime.state().scene_transition.progress;
    let mut prev_alpha = visual_alpha_snapshot(player);

    for tick_idx in 0..MAX_FADE_SETTLE_TICKS {
        // Preserve dialogue blocking: never let a long fade auto-advance past the line we want.
        let in_dialogue = matches!(player.runtime.block(), RuntimeBlock::Dialogue);
        let saved_auto = player.runtime.auto_mode;
        if in_dialogue {
            player.runtime.auto_mode = false;
        }
        let tick_res = player.tick(SETTLE_DT_SECS, audio);
        if in_dialogue {
            player.runtime.auto_mode = saved_auto;
        }
        tick_res?;

        let state = player.runtime.state();
        let cur_overlay = state.screen_overlay.alpha;
        let cur_transition = state.scene_transition.progress;
        let transition_running =
            state.scene_transition.kind != TransitionKind::None && cur_transition < 0.999;
        let overlay_present = cur_overlay > 0.02;
        let cur_alpha = visual_alpha_snapshot(player);

        let fading_in = (cur_alpha.0 > prev_alpha.0 + 1e-4)
            || (cur_alpha.1 > prev_alpha.1 + 1e-4)
            || (cur_alpha.2 > prev_alpha.2 + 1e-4);
        let progressing = (cur_overlay < prev_overlay - 1e-4)
            || (cur_transition > prev_transition + 1e-4)
            || fading_in;

        prev_overlay = cur_overlay;
        prev_transition = cur_transition;
        prev_alpha = cur_alpha;

        if !transition_running && !overlay_present && !fading_in {
            break;
        }
        if tick_idx >= 2 && !progressing {
            break;
        }
    }
    Ok(())
}

/// Ensures the current dialogue line's typewriter reveal is complete without advancing past it.
fn reveal_current_dialogue(player: &mut VnPlayerCore) -> Result<(), String> {
    if matches!(player.runtime.block(), RuntimeBlock::Dialogue) {
        let incomplete = player
            .runtime
            .state()
            .dialogue
            .as_ref()
            .is_some_and(|d| !d.is_typewriter_complete());
        if incomplete {
            player.runtime.advance().map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Advances a freshly reset script to either `--dialogue-index <N>` or the best live,
/// unobscured frame (preferring visible BG/stage/chat + character/3D actor + dialogue).
/// Returns the step index reached.
fn advance_to_capture_frame(
    player: &mut VnPlayerCore,
    audio: &mut NullAudioBackend,
    max_steps: usize,
    dialogue_index: Option<usize>,
    script_query: &str,
    errors: &mut Vec<String>,
) -> usize {
    if let Err(err) = player.tick(0.016, audio) {
        errors.push(format!("{script_query} tick: {err}"));
    }

    let target_dialogue = dialogue_index.map(|n| n.max(1));
    let mut dialogue_lines_seen = 0usize;
    let mut first_good_dialogue_line: Option<usize> = None;
    let mut best: Option<(u8, usize)> = None;
    let mut current_step = 0usize;

    for step in 1..=max_steps {
        current_step = step;
        let block = player.runtime.block().clone();

        if matches!(block, RuntimeBlock::Wait { .. }) {
            if let Err(err) = settle_waits_and_fades(player, audio, true) {
                errors.push(format!("{script_query}@{step} wait settle: {err}"));
                break;
            }
            if matches!(player.runtime.block(), RuntimeBlock::Wait { .. }) {
                if let Err(err) = player.runtime.advance() {
                    errors.push(format!("{script_query}@{step}: {err}"));
                    break;
                }
            }
            if let Err(err) = player.tick(0.016, audio) {
                errors.push(format!("{script_query}@{step} tick: {err}"));
                break;
            }
            continue;
        }

        if matches!(block, RuntimeBlock::Dialogue) {
            if let Err(err) = reveal_current_dialogue(player) {
                errors.push(format!("{script_query}@{step} reveal: {err}"));
                break;
            }
            if let Err(err) = settle_waits_and_fades(player, audio, false) {
                errors.push(format!("{script_query}@{step} settle: {err}"));
                break;
            }
            dialogue_lines_seen += 1;

            if let Some(target) = target_dialogue {
                if dialogue_lines_seen >= target {
                    best = Some((frame_visual_score(player), step));
                    break;
                }
            } else {
                let score = frame_visual_score(player);
                if best.is_none_or(|(best_score, _)| score > best_score) {
                    best = Some((score, step));
                }
                // Ideal frame: unobscured BG/stage/chat + visible actor/portrait + dialogue.
                if score >= 4 {
                    break;
                }
                if score >= 2 {
                    let start = *first_good_dialogue_line.get_or_insert(dialogue_lines_seen);
                    if dialogue_lines_seen - start >= NARRATION_LOOKAHEAD_LINES {
                        break;
                    }
                }
            }
        } else if matches!(
            block,
            RuntimeBlock::Choice | RuntimeBlock::OisChoice | RuntimeBlock::AaaChoice
        ) {
            if let Err(err) = settle_waits_and_fades(player, audio, false) {
                errors.push(format!("{script_query}@{step} choice settle: {err}"));
                break;
            }
            let score = frame_visual_score(player);
            if best.is_none_or(|(best_score, _)| score > best_score) {
                best = Some((score, step));
            }
            if target_dialogue.is_none() && score >= 2 {
                break;
            }
            break;
        } else if matches!(block, RuntimeBlock::Halted | RuntimeBlock::Movie) {
            break;
        }

        if let Err(err) = player.runtime.advance() {
            errors.push(format!("{script_query}@{step}: {err}"));
            break;
        }
        if let Err(err) = player.tick(0.016, audio) {
            errors.push(format!("{script_query}@{step} tick: {err}"));
            break;
        }
    }

    // If we ended on a worse frame (e.g. faded/Halted) than an earlier observed step, replay
    // deterministically to that earlier best step so we capture the cleanest live image.
    let final_score = frame_visual_score(player);
    if target_dialogue.is_none() {
        if let Some((best_score, best_step)) = best {
            if best_score > final_score
                && best_step < current_step
                && reset_for_script(player, script_query).is_ok()
            {
                let _ = player.tick(0.016, audio);
                for step in 1..=best_step {
                    let block = player.runtime.block().clone();
                    if matches!(block, RuntimeBlock::Wait { .. }) {
                        let _ = settle_waits_and_fades(player, audio, true);
                        if matches!(player.runtime.block(), RuntimeBlock::Wait { .. })
                            && player.runtime.advance().is_err()
                        {
                            break;
                        }
                        let _ = player.tick(0.016, audio);
                        continue;
                    }
                    if step == best_step {
                        let _ = reveal_current_dialogue(player);
                        let _ = settle_waits_and_fades(player, audio, false);
                        return step;
                    }
                    if matches!(block, RuntimeBlock::Dialogue) {
                        let _ = reveal_current_dialogue(player);
                    }
                    if player.runtime.advance().is_err() {
                        break;
                    }
                    let _ = player.tick(0.016, audio);
                }
                return best_step;
            }
        }
    }

    // Final settle on the chosen frame (never advancing past dialogue).
    let _ = reveal_current_dialogue(player);
    let _ = settle_waits_and_fades(player, audio, false);
    current_step
}

fn candidate_scripts(player: &VnPlayerCore, requested: &[String], max_auto: usize) -> Vec<String> {
    let mut out = requested.to_vec();
    let host = player.runtime.host();
    let first_story = host.first_story_script_id();
    let entry = host.entry_script_id();
    let resolved = host.resolved_scripts();

    let push_id = |list: &mut Vec<String>, id: usize| {
        if let Some(entry) = resolved.get(id) {
            if !list.iter().any(|s| s.eq_ignore_ascii_case(&entry.stem)) {
                list.push(entry.stem.clone());
            }
        }
    };

    push_id(&mut out, first_story);
    for (idx, entry) in resolved.iter().enumerate() {
        if out.len() >= requested.len() + max_auto {
            break;
        }
        if idx == entry_script_skip_check(entry.stem.as_str(), idx) {
            continue;
        }
        push_id(&mut out, entry.script_id);
    }
    push_id(&mut out, entry);
    out
}

fn entry_script_skip_check(stem: &str, idx: usize) -> usize {
    let up = stem.to_ascii_uppercase();
    if matches!(up.as_str(), "STARTPOINT" | "AASTARTPOINT" | "_AASTARTPOINT") {
        idx
    } else {
        usize::MAX
    }
}

#[allow(clippy::too_many_arguments)]
fn capture_and_record(
    capturer: &mut HeadlessFrameCapturer,
    player: &mut VnPlayerCore,
    out_dir: &std::path::Path,
    filename: String,
    target_label: &str,
    step: usize,
    block_label: String,
    rows: &mut Vec<CaptureRow>,
    errors: &mut Vec<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let out_path = out_dir.join(filename);
    match capturer.capture_png(player) {
        Some(png) => {
            std::fs::write(&out_path, png)?;
            rows.push(CaptureRow {
                target: target_label.to_string(),
                step,
                block: block_label,
                layers: count_visible_layers(player),
                actors_3d: count_visible_3d_actors(player),
                portraits: count_visible_portraits(player),
                output_path: out_path.display().to_string(),
            });
        }
        None => errors.push(format!("{target_label}: headless GPU readback failed")),
    }
    Ok(())
}

/// Advances the currently active script forward until at least `target_entries` backlog items
/// exist (or `max_advances` is hit), stopping on a clean settled dialogue frame.
fn build_backlog_entries(
    player: &mut VnPlayerCore,
    audio: &mut NullAudioBackend,
    target_entries: usize,
    max_advances: usize,
) {
    let mut steps = 0usize;
    while player.runtime.state().backlog.len() < target_entries && steps < max_advances {
        steps += 1;
        let block = player.runtime.block().clone();
        if matches!(block, RuntimeBlock::Wait { .. }) {
            let _ = settle_waits_and_fades(player, audio, true);
        }
        if matches!(block, RuntimeBlock::Dialogue) {
            let _ = reveal_current_dialogue(player);
        }
        if matches!(
            block,
            RuntimeBlock::Choice
                | RuntimeBlock::OisChoice
                | RuntimeBlock::AaaChoice
                | RuntimeBlock::Halted
                | RuntimeBlock::Movie
        ) {
            break;
        }
        if player.runtime.advance().is_err() {
            break;
        }
        let _ = player.tick(0.016, audio);
    }
    let _ = reveal_current_dialogue(player);
    let _ = settle_waits_and_fades(player, audio, false);
}

/// Searches candidate scripts for a live choice prompt (`Choice`, `OisChoice`, or `AaaChoice`).
fn find_choice_scene(
    player: &mut VnPlayerCore,
    audio: &mut NullAudioBackend,
    candidates: &[String],
    max_steps: usize,
) -> Option<(String, usize)> {
    let limit = max_steps.max(80);
    for stem in candidates {
        if reset_for_script(player, stem).is_err() {
            continue;
        }
        let _ = player.tick(0.016, audio);
        for step in 1..=limit {
            let block = player.runtime.block().clone();
            if matches!(
                block,
                RuntimeBlock::Choice | RuntimeBlock::OisChoice | RuntimeBlock::AaaChoice
            ) {
                let _ = settle_waits_and_fades(player, audio, false);
                return Some((stem.clone(), step));
            }
            if matches!(block, RuntimeBlock::Wait { .. }) {
                let _ = settle_waits_and_fades(player, audio, true);
                if matches!(player.runtime.block(), RuntimeBlock::Wait { .. })
                    && player.runtime.advance().is_err()
                {
                    break;
                }
                let _ = player.tick(0.016, audio);
                continue;
            }
            if matches!(block, RuntimeBlock::Halted | RuntimeBlock::Movie) {
                break;
            }
            if matches!(block, RuntimeBlock::Dialogue) {
                let _ = reveal_current_dialogue(player);
            }
            if player.runtime.advance().is_err() {
                break;
            }
            let _ = player.tick(0.016, audio);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn capture_ui_suite(
    capturer: &mut HeadlessFrameCapturer,
    player: &mut VnPlayerCore,
    audio: &mut NullAudioBackend,
    out_dir: &std::path::Path,
    disc_id: &str,
    requested_scripts: &[String],
    targets: &[UiOverlayTarget],
    max_steps: usize,
    dialogue_index: Option<usize>,
    rows: &mut Vec<CaptureRow>,
    errors: &mut Vec<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let candidates = candidate_scripts(player, requested_scripts, UI_CHOICE_MAX_CANDIDATES);

    if targets.contains(&UiOverlayTarget::Title) {
        player.pending_confirm = None;
        player.enter_title_screen(audio);
        if let Err(err) = player.tick(0.05, audio) {
            errors.push(format!("UI_TITLE tick: {err}"));
        }
        capture_and_record(
            capturer,
            player,
            out_dir,
            format!("{disc_id}_UI_TITLE.png"),
            "UI_TITLE",
            0,
            "TitleMenu".to_string(),
            rows,
            errors,
        )?;
    }

    // Prepare a rich live in-game dialogue scene if any dependent overlay is requested.
    let need_scene = targets.iter().any(|t| t.needs_dialogue_scene());
    let mut active_scene_step = 0usize;
    let mut have_dialogue_scene = false;

    if need_scene {
        for stem in &candidates {
            if reset_for_script(player, stem).is_err() {
                continue;
            }
            let step =
                advance_to_capture_frame(player, audio, max_steps, dialogue_index, stem, errors);
            if matches!(player.runtime.block(), RuntimeBlock::Dialogue)
                || frame_visual_score(player) >= 2
            {
                active_scene_step = step;
                have_dialogue_scene = true;
                break;
            }
        }
        if !have_dialogue_scene {
            errors.push("UI suite: could not reach a dialogue frame on candidate scripts".into());
        }
    }

    if targets.contains(&UiOverlayTarget::Dialogue) && have_dialogue_scene {
        player.overlay_mode = PlayerOverlayMode::InGame;
        player.runtime.backlog_open = false;
        player.pending_confirm = None;
        capture_and_record(
            capturer,
            player,
            out_dir,
            format!("{disc_id}_UI_DIALOGUE.png"),
            "UI_DIALOGUE",
            active_scene_step,
            format!("{:?}", player.runtime.block()),
            rows,
            errors,
        )?;
    }

    // Capture a real GPU post-effect thumbnail BEFORE opening Backlog/SaveLoad/other overlays.
    if targets.contains(&UiOverlayTarget::SaveLoad) {
        if have_dialogue_scene {
            player.overlay_mode = PlayerOverlayMode::InGame;
            player.runtime.backlog_open = false;
            player.pending_confirm = None;
            capturer.refresh_thumbnail(player);
        }
        player.save_slot(0); // Save into Slot 1 with live GPU thumbnail + timestamp + metadata
        player.open_save_slot_overlay(PlayerOverlayMode::InGame);
        if let Err(err) = player.tick(0.05, audio) {
            errors.push(format!("UI_SAVELOAD tick: {err}"));
        }
        capture_and_record(
            capturer,
            player,
            out_dir,
            format!("{disc_id}_UI_SAVELOAD.png"),
            "UI_SAVELOAD",
            active_scene_step,
            "SaveSlot".to_string(),
            rows,
            errors,
        )?;
        player.overlay_mode = PlayerOverlayMode::InGame;
    }

    if targets.contains(&UiOverlayTarget::Backlog) {
        if have_dialogue_scene {
            player.overlay_mode = PlayerOverlayMode::InGame;
            player.pending_confirm = None;
            build_backlog_entries(player, audio, UI_BACKLOG_TARGET_ENTRIES, 24);
        }
        player.runtime.backlog_open = true;
        player.runtime.backlog_scroll = 0;
        if let Err(err) = player.tick(0.05, audio) {
            errors.push(format!("UI_BACKLOG tick: {err}"));
        }
        capture_and_record(
            capturer,
            player,
            out_dir,
            format!("{disc_id}_UI_BACKLOG.png"),
            "UI_BACKLOG",
            active_scene_step,
            format!("Backlog({})", player.runtime.state().backlog.len()),
            rows,
            errors,
        )?;
        player.runtime.backlog_open = false;
    }

    if targets.contains(&UiOverlayTarget::Confirm) {
        if have_dialogue_scene {
            player.overlay_mode = PlayerOverlayMode::InGame;
        } else {
            player.enter_title_screen(audio);
        }
        player.runtime.backlog_open = false;
        player.pending_confirm = Some((PendingConfirmAction::ReturnToTitle, false));
        if let Err(err) = player.tick(0.05, audio) {
            errors.push(format!("UI_CONFIRM tick: {err}"));
        }
        capture_and_record(
            capturer,
            player,
            out_dir,
            format!("{disc_id}_UI_CONFIRM.png"),
            "UI_CONFIRM",
            active_scene_step,
            "ConfirmModal".to_string(),
            rows,
            errors,
        )?;
        player.pending_confirm = None;
    }

    if targets.contains(&UiOverlayTarget::Flowchart) {
        player.pending_confirm = None;
        player.open_flowchart(PlayerOverlayMode::InGame);
        if let Err(err) = player.tick(0.05, audio) {
            errors.push(format!("UI_FLOWCHART tick: {err}"));
        }
        let node_count = player.flowchart.as_ref().map_or(0, |f| f.nodes.len());
        capture_and_record(
            capturer,
            player,
            out_dir,
            format!("{disc_id}_UI_FLOWCHART.png"),
            "UI_FLOWCHART",
            0,
            format!("Flowchart({node_count})"),
            rows,
            errors,
        )?;
    }

    if targets.contains(&UiOverlayTarget::Gallery) {
        player.pending_confirm = None;
        player.open_gallery(PlayerOverlayMode::InGame);
        if let Err(err) = player.tick(0.05, audio) {
            errors.push(format!("UI_GALLERY tick: {err}"));
        }
        capture_and_record(
            capturer,
            player,
            out_dir,
            format!("{disc_id}_UI_GALLERY.png"),
            "UI_GALLERY",
            0,
            "Gallery(CG)".to_string(),
            rows,
            errors,
        )?;

        let has_music = player
            .gallery_catalog
            .as_ref()
            .is_some_and(|c| !c.bgm_tracks.is_empty());
        if has_music {
            if let Some(hit) = player
                .choice_hit_rects
                .iter()
                .find(|h| h.index == HIT_TAB_BASE + 1)
                .copied()
            {
                let vx = hit.rect[0] + hit.rect[2] * 0.5;
                let vy = hit.rect[1] + hit.rect[3] * 0.5;
                let px = player.last_viewport.offset_x + vx * player.last_viewport.scale;
                let py = player.last_viewport.offset_y + vy * player.last_viewport.scale;
                let _ = player.handle_pointer_tap(px, py, audio);
                let _ = player.tick(0.05, audio);
                capture_and_record(
                    capturer,
                    player,
                    out_dir,
                    format!("{disc_id}_UI_GALLERY_MUSIC.png"),
                    "UI_GALLERY_MUSIC",
                    0,
                    "Gallery(Music)".to_string(),
                    rows,
                    errors,
                )?;
            }
        }
    }

    if targets.contains(&UiOverlayTarget::FreePhoto) {
        if player.runtime.host().generation() == EngineGeneration::Gen3_0 {
            player.pending_confirm = None;
            player.open_gallery_tab(GalleryTab::FreePhoto, PlayerOverlayMode::InGame);
            player.set_gen3_free_photo_hud_hidden(false);
            player.set_gen3_free_photo_lighting(PhyreLightingPreset::Studio);
            player.select_gen3_free_photo_accessory(0);
            for _ in 0..2 {
                if let Err(err) = player.tick(0.05, audio) {
                    errors.push(format!("UI_FREE_PHOTO tick: {err}"));
                }
            }
            capture_and_record(
                capturer,
                player,
                out_dir,
                format!("{disc_id}_UI_FREE_PHOTO.png"),
                "UI_FREE_PHOTO",
                0,
                "Gallery(FreePhoto)".to_string(),
                rows,
                errors,
            )?;
        } else {
            println!("Note: skipped UI_FREE_PHOTO — not a Gen 3.0 title.");
        }
    }

    if targets.contains(&UiOverlayTarget::FreePhotoClean) {
        if player.runtime.host().generation() == EngineGeneration::Gen3_0 {
            player.pending_confirm = None;
            player.open_gallery_tab(GalleryTab::FreePhoto, PlayerOverlayMode::TitleMenu);
            player.set_gen3_free_photo_lighting(PhyreLightingPreset::WarmSunset);
            if player.gen3_free_photo_accessory_count() > 0 {
                player.select_gen3_free_photo_accessory(1);
            }
            player.set_gen3_free_photo_hud_hidden(true);
            for _ in 0..3 {
                if let Err(err) = player.tick(SETTLE_DT_SECS, audio) {
                    errors.push(format!("UI_FREE_PHOTO_CLEAN tick: {err}"));
                }
            }
            capture_and_record(
                capturer,
                player,
                out_dir,
                format!("{disc_id}_UI_FREE_PHOTO_CLEAN.png"),
                "UI_FREE_PHOTO_CLEAN",
                0,
                "Gallery(FreePhotoClean)".to_string(),
                rows,
                errors,
            )?;
        } else {
            println!("Note: skipped UI_FREE_PHOTO_CLEAN — not a Gen 3.0 title.");
        }
    }

    if targets.contains(&UiOverlayTarget::Sns) {
        if player.runtime.host().generation() == EngineGeneration::Gen3_0 {
            player.pending_confirm = None;
            player.open_gallery_tab(GalleryTab::Sns, PlayerOverlayMode::InGame);
            if let Err(err) = player.tick(0.05, audio) {
                errors.push(format!("UI_SNS tick: {err}"));
            }
            capture_and_record(
                capturer,
                player,
                out_dir,
                format!("{disc_id}_UI_SNS.png"),
                "UI_SNS",
                0,
                "Gallery(Sns)".to_string(),
                rows,
                errors,
            )?;
        } else {
            println!("Note: skipped UI_SNS — not a Gen 3.0 title.");
        }
    }

    if targets.contains(&UiOverlayTarget::Settings) {
        player.pending_confirm = None;
        player.open_settings(PlayerOverlayMode::InGame);
        if let Err(err) = player.tick(0.05, audio) {
            errors.push(format!("UI_SETTINGS tick: {err}"));
        }
        capture_and_record(
            capturer,
            player,
            out_dir,
            format!("{disc_id}_UI_SETTINGS.png"),
            "UI_SETTINGS",
            0,
            "Settings".to_string(),
            rows,
            errors,
        )?;
    }

    if targets.contains(&UiOverlayTarget::Choice) {
        player.pending_confirm = None;
        if let Some((stem, step)) = find_choice_scene(player, audio, &candidates, max_steps) {
            capture_and_record(
                capturer,
                player,
                out_dir,
                format!("{disc_id}_UI_CHOICE.png"),
                "UI_CHOICE",
                step,
                format!("{:?}({stem})", player.runtime.block()),
                rows,
                errors,
            )?;
        } else {
            println!(
                "Note: skipped UI_CHOICE — no choice prompt encountered across {} candidate script(s).",
                candidates.len()
            );
        }
    }

    Ok(())
}

fn write_contact_sheet_from_rows(
    out_dir: &std::path::Path,
    disc_id: &str,
    rows: &[CaptureRow],
    cols: usize,
    tile_w: u32,
    tile_h: u32,
) -> Result<(PathBuf, u32, u32), Box<dyn std::error::Error>> {
    let mut decoded = Vec::with_capacity(rows.len());
    for row in rows {
        let bytes = std::fs::read(&row.output_path)?;
        let img = decode_png_rgba(&bytes)?;
        let label = if !row.target.trim().is_empty() {
            row.target.clone()
        } else {
            let stem = std::path::Path::new(&row.output_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("frame");
            let prefix = format!("{disc_id}_");
            stem.strip_prefix(&prefix).unwrap_or(stem).to_string()
        };
        decoded.push((label, img));
    }

    let tiles: Vec<ContactSheetTile<'_>> = decoded
        .iter()
        .map(|(label, img)| ContactSheetTile {
            label: label.as_str(),
            width: img.width,
            height: img.height,
            rgba: img.rgba.as_slice(),
        })
        .collect();

    let (sheet_w, sheet_h, sheet_rgba) = compose_contact_sheet_rgba(&tiles, cols, tile_w, tile_h);
    if sheet_w == 0 || sheet_h == 0 || sheet_rgba.is_empty() {
        return Err(
            "failed to compose contact sheet image (invalid dimensions or empty tiles)".into(),
        );
    }
    let sheet_png = encode_png_rgba(sheet_w, sheet_h, &sheet_rgba)?;
    let sheet_path = out_dir.join(format!("{disc_id}_CONTACT_SHEET.png"));
    std::fs::write(&sheet_path, sheet_png)?;
    Ok((sheet_path, sheet_w, sheet_h))
}

pub fn cmd_capture_frames(args: CaptureFramesArgs) -> Result<(), Box<dyn std::error::Error>> {
    let scripts = parse_script_list(&args.scripts);
    let overlay_targets = if !args.overlays.is_empty() {
        UiOverlayTarget::parse_list(&args.overlays)?
    } else if args.ui_screens {
        UiOverlayTarget::ALL.to_vec()
    } else {
        Vec::new()
    };

    if !args.title && scripts.is_empty() && overlay_targets.is_empty() {
        return Err(
            "specify --title, --scripts <COMMA_LIST>, --ui-screens, and/or --overlays <CSV>".into(),
        );
    }

    std::fs::create_dir_all(&args.out_dir)?;

    let mut capturer = HeadlessFrameCapturer::try_new_with_size(args.width, args.height)
        .ok_or("no compatible headless wgpu adapter available for frame capture")?;

    let mount = MultiDiscMount::open_single(&args.path, &args.override_dirs, false)?;
    let cleanup_save_dir = args.save_dir.is_none();
    let save_dir = match &args.save_dir {
        Some(dir) => {
            std::fs::create_dir_all(dir)?;
            dir.clone()
        }
        None => std::env::temp_dir().join(format!(
            "ogw_capture_saves_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        )),
    };

    let mut player = VnPlayerCore::open_with_diagnostics(
        mount,
        None,
        Some(&save_dir),
        args.touch_hud,
        DiagnosticConfig::default(),
    )?;
    player.settings.modern_ui = args.ui_mode.is_modern();
    apply_cli_ui_upscale_args(
        &mut player,
        args.ui_upscale,
        args.ui_upscale_scale,
        args.no_loose_hd_packs,
    );
    apply_cli_scene_sharpen_args(&mut player, args.scene_sharpen, args.scene_sharpen_strength);
    if args.touch_hud {
        player.show_touch_hud = true;
    }
    if let Some(ref font_path) = args.font {
        player.set_custom_font(Some(font_path.as_path()), false)?;
    }

    let mut audio = NullAudioBackend::default();
    let disc_id = sanitize_filename_token(player.runtime.host().disc_id());
    let max_steps = args.steps.max(1);

    let mut rows: Vec<CaptureRow> = Vec::new();
    let mut errors: Vec<String> = Vec::new();

    if args.title {
        player.enter_title_screen(&mut audio);
        if let Err(err) = player.tick(0.05, &mut audio) {
            errors.push(format!("TITLE tick: {err}"));
        }
        capture_and_record(
            &mut capturer,
            &mut player,
            &args.out_dir,
            format!("{disc_id}_TITLE.png"),
            "TITLE",
            0,
            "TitleScreen".to_string(),
            &mut rows,
            &mut errors,
        )?;
    }

    if !overlay_targets.is_empty() {
        capture_ui_suite(
            &mut capturer,
            &mut player,
            &mut audio,
            &args.out_dir,
            &disc_id,
            &scripts,
            &overlay_targets,
            max_steps,
            args.dialogue_index,
            &mut rows,
            &mut errors,
        )?;
    } else {
        for script_query in &scripts {
            if let Err(err) = reset_for_script(&mut player, script_query) {
                errors.push(format!("{script_query}: {err}"));
                continue;
            }

            let captured_step = advance_to_capture_frame(
                &mut player,
                &mut audio,
                max_steps,
                args.dialogue_index,
                script_query,
                &mut errors,
            );

            let safe_script = sanitize_filename_token(script_query);
            let block_label = format!("{:?}", player.runtime.block());
            capture_and_record(
                &mut capturer,
                &mut player,
                &args.out_dir,
                format!("{disc_id}_{safe_script}.png"),
                script_query,
                captured_step,
                block_label,
                &mut rows,
                &mut errors,
            )?;
        }
    }

    if cleanup_save_dir {
        let _ = std::fs::remove_dir_all(&save_dir);
    }

    println!(
        "=== Frame Capture Summary ({disc_id}, {}x{}) ===",
        args.width, args.height
    );
    println!(
        "{:<20} {:>5} {:<20} {:>7} {:>10} {:>9}  OUTPUT",
        "TARGET", "STEP", "BLOCK", "LAYERS", "PORTRAITS", "3D_ACTORS"
    );
    println!("{}", "-".repeat(104));
    for row in &rows {
        println!(
            "{:<20} {:>5} {:<20} {:>7} {:>10} {:>9}  {}",
            row.target,
            row.step,
            row.block,
            row.layers,
            row.portraits,
            row.actors_3d,
            row.output_path
        );
    }
    if args.contact_sheet && !rows.is_empty() {
        let (sheet_path, sheet_w, sheet_h) = write_contact_sheet_from_rows(
            &args.out_dir,
            &disc_id,
            &rows,
            args.contact_sheet_cols,
            args.contact_sheet_tile_width,
            args.contact_sheet_tile_height,
        )?;
        println!(
            "\nContact sheet saved: {} ({sheet_w}x{sheet_h}, {} tile(s))",
            sheet_path.display(),
            rows.len()
        );
    }

    if !errors.is_empty() {
        eprintln!("\nWarnings ({}):", errors.len());
        for err in &errors {
            eprintln!("  - {err}");
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn parses_script_list_and_sanitizes_tokens() {
        let raw = vec![
            "APR_NONE0000, BST_AYAS0000".to_string(),
            "BST_KIRI0000".to_string(),
            "APR_NONE0000, ".to_string(),
        ];
        assert_eq!(
            parse_script_list(&raw),
            vec!["APR_NONE0000", "BST_AYAS0000", "BST_KIRI0000"]
        );
        assert_eq!(sanitize_filename_token("BLJS-10238"), "BLJS-10238");
        assert_eq!(sanitize_filename_token("dir/EDG_01.obj"), "dir_EDG_01_obj");
        assert_eq!(sanitize_filename_token("///"), "FRAME");
    }

    #[test]
    fn parses_overlay_targets_and_rejects_unknown() {
        let raw = vec![
            "title, dialogue, SaveLoad".to_string(),
            "confirm, title".to_string(),
        ];
        assert_eq!(
            UiOverlayTarget::parse_list(&raw).unwrap(),
            vec![
                UiOverlayTarget::Title,
                UiOverlayTarget::Dialogue,
                UiOverlayTarget::SaveLoad,
                UiOverlayTarget::Confirm,
            ]
        );
        assert!(UiOverlayTarget::parse_list(&["bogus".to_string()]).is_err());
    }

    #[test]
    fn parses_gen3_extras_overlay_targets_and_all_list() {
        assert_eq!(UiOverlayTarget::ALL.len(), 12);
        assert!(UiOverlayTarget::ALL.contains(&UiOverlayTarget::FreePhoto));
        assert!(UiOverlayTarget::ALL.contains(&UiOverlayTarget::FreePhotoClean));
        assert!(UiOverlayTarget::ALL.contains(&UiOverlayTarget::Sns));

        for token in ["free-photo", "free_photo", "freephoto", "UI_FREE_PHOTO"] {
            assert_eq!(
                UiOverlayTarget::parse_token(token).unwrap(),
                UiOverlayTarget::FreePhoto
            );
        }
        for token in [
            "free-photo-clean",
            "free_photo_clean",
            "freephotoclean",
            "UI_FREE_PHOTO_CLEAN",
        ] {
            assert_eq!(
                UiOverlayTarget::parse_token(token).unwrap(),
                UiOverlayTarget::FreePhotoClean
            );
        }
        for token in ["sns", "sns-timeline", "sns_timeline", "UI_SNS"] {
            assert_eq!(
                UiOverlayTarget::parse_token(token).unwrap(),
                UiOverlayTarget::Sns
            );
        }

        let raw = vec![
            "Free-Photo, free_photo, FREEPHOTO".to_string(),
            "free-photo-clean, FREE_PHOTO_CLEAN, freephotoclean".to_string(),
            "sns, SNS-Timeline, sns_timeline".to_string(),
        ];
        assert_eq!(
            UiOverlayTarget::parse_list(&raw).unwrap(),
            vec![
                UiOverlayTarget::FreePhoto,
                UiOverlayTarget::FreePhotoClean,
                UiOverlayTarget::Sns
            ]
        );
    }

    #[test]
    fn parses_cli_ui_qa_flags() {
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: CaptureFramesArgs,
        }
        let parsed = Wrapper::parse_from([
            "capture-frames",
            "game.iso",
            "--ui-screens",
            "--overlays",
            "title,saveload,gallery",
            "--save-dir",
            "tmp_saves",
            "--touch-hud",
            "--font",
            "custom.otf",
        ]);
        assert!(parsed.args.ui_screens);
        assert_eq!(parsed.args.overlays, vec!["title", "saveload", "gallery"]);
        assert_eq!(parsed.args.save_dir, Some(PathBuf::from("tmp_saves")));
        assert!(parsed.args.touch_hud);
        assert_eq!(parsed.args.font, Some(PathBuf::from("custom.otf")));

        let extras_parsed = Wrapper::parse_from([
            "capture-frames",
            "game.iso",
            "--ui-screens",
            "--overlays",
            "free-photo,free-photo-clean,sns",
        ]);
        assert!(extras_parsed.args.ui_screens);
        assert_eq!(
            extras_parsed.args.overlays,
            vec!["free-photo", "free-photo-clean", "sns"]
        );
        assert_eq!(
            UiOverlayTarget::parse_list(&extras_parsed.args.overlays).unwrap(),
            vec![
                UiOverlayTarget::FreePhoto,
                UiOverlayTarget::FreePhotoClean,
                UiOverlayTarget::Sns
            ]
        );
    }

    #[test]
    fn scores_scene_states_preferring_unobscured_bg_char_dialogue() {
        // Obscured frames always score 0 even with BG + char + dialogue.
        assert_eq!(score_scene_state(true, true, true, false, true), 0);
        // Ideal frame: BG/stage/chat + character/actor + dialogue or choice.
        assert_eq!(score_scene_state(true, true, true, false, false), 4);
        assert_eq!(score_scene_state(true, true, false, true, false), 4);
        // BG + char without prompt beats BG-only narration.
        assert_eq!(score_scene_state(true, true, false, false, false), 3);
        assert_eq!(score_scene_state(true, false, true, false, false), 2);
        assert_eq!(score_scene_state(false, true, true, false, false), 2);
        assert_eq!(score_scene_state(true, false, false, false, false), 1);
        assert_eq!(score_scene_state(false, false, true, false, false), 0);
    }

    #[test]
    fn parses_contact_sheet_flags_and_stitches_png() {
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: CaptureFramesArgs,
        }
        let parsed = Wrapper::parse_from([
            "capture-frames",
            "game.iso",
            "--title",
            "--contact-sheet",
            "--contact-sheet-cols",
            "3",
            "--contact-sheet-tile-width",
            "160",
            "--contact-sheet-tile-height",
            "90",
        ]);
        assert!(parsed.args.contact_sheet);
        assert_eq!(parsed.args.contact_sheet_cols, 3);
        assert_eq!(parsed.args.contact_sheet_tile_width, 160);
        assert_eq!(parsed.args.contact_sheet_tile_height, 90);

        let tmp = std::env::temp_dir().join(format!(
            "ogw_capture_sheet_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();

        let make_png = |rgba: [u8; 4]| {
            let mut buf = Vec::with_capacity(16 * 12 * 4);
            for _ in 0..(16 * 12) {
                buf.extend_from_slice(&rgba);
            }
            encode_png_rgba(16, 12, &buf).unwrap()
        };
        let p1 = tmp.join("ULJS-00293_TITLE.png");
        let p2 = tmp.join("ULJS-00293_SCR_01.png");
        let p3 = tmp.join("ULJS-00293_UI_CHOICE.png");
        std::fs::write(&p1, make_png([200, 40, 40, 255])).unwrap();
        std::fs::write(&p2, make_png([40, 200, 40, 255])).unwrap();
        std::fs::write(&p3, make_png([40, 40, 200, 255])).unwrap();

        let rows = vec![
            CaptureRow {
                target: "TITLE".to_string(),
                step: 0,
                block: "TitleScreen".to_string(),
                layers: 1,
                actors_3d: 0,
                portraits: 0,
                output_path: p1.display().to_string(),
            },
            CaptureRow {
                target: "SCR_01".to_string(),
                step: 5,
                block: "Dialogue".to_string(),
                layers: 1,
                actors_3d: 0,
                portraits: 1,
                output_path: p2.display().to_string(),
            },
            CaptureRow {
                target: "UI_CHOICE".to_string(),
                step: 12,
                block: "Choice".to_string(),
                layers: 1,
                actors_3d: 0,
                portraits: 1,
                output_path: p3.display().to_string(),
            },
        ];

        let (sheet_path, w, h) =
            write_contact_sheet_from_rows(&tmp, "ULJS-00293", &rows, 2, 64, 36).unwrap();
        assert_eq!(sheet_path, tmp.join("ULJS-00293_CONTACT_SHEET.png"));
        assert!(sheet_path.is_file());
        assert!(w >= 128 && h >= 72);

        let decoded = decode_png_rgba(&std::fs::read(&sheet_path).unwrap()).unwrap();
        assert_eq!(decoded.width, w);
        assert_eq!(decoded.height, h);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_capture_frames_ui_mode_defaults_to_legacy_and_accepts_modern() {
        let default_cli =
            crate::Cli::try_parse_from(["ogw-cli", "capture-frames", "game.iso"]).unwrap();
        let crate::Commands::CaptureFrames(default_args) = default_cli.command else {
            panic!("expected CaptureFrames subcommand");
        };
        assert_eq!(default_args.ui_mode, CliUiMode::Legacy);
        assert!(!default_args.ui_mode.is_modern());

        let legacy_cli = crate::Cli::try_parse_from([
            "ogw-cli",
            "capture-frames",
            "game.iso",
            "--ui-mode",
            "legacy",
        ])
        .unwrap();
        let crate::Commands::CaptureFrames(legacy_args) = legacy_cli.command else {
            panic!("expected CaptureFrames subcommand");
        };
        assert_eq!(legacy_args.ui_mode, CliUiMode::Legacy);
        assert!(!legacy_args.ui_mode.is_modern());

        let modern_cli = crate::Cli::try_parse_from([
            "ogw-cli",
            "capture-frames",
            "game.iso",
            "--ui-mode",
            "modern",
        ])
        .unwrap();
        let crate::Commands::CaptureFrames(modern_args) = modern_cli.command else {
            panic!("expected CaptureFrames subcommand");
        };
        assert_eq!(modern_args.ui_mode, CliUiMode::Modern);
        assert!(modern_args.ui_mode.is_modern());

        assert!(crate::Cli::try_parse_from([
            "ogw-cli",
            "capture-frames",
            "game.iso",
            "--ui-mode",
            "invalid",
        ])
        .is_err());
    }

    #[test]
    fn parses_capture_frames_ui_upscale_and_override_flags() {
        assert_eq!(
            CliUiUpscaleMethod::Off.to_gfx(),
            ogw_gfx::UiUpscaleMethod::None
        );
        assert_eq!(
            CliUiUpscaleMethod::Auto.to_gfx(),
            ogw_gfx::UiUpscaleMethod::Auto
        );
        assert_eq!(
            CliUiUpscaleMethod::Lanczos.to_gfx(),
            ogw_gfx::UiUpscaleMethod::LanczosSharpen
        );
        assert_eq!(
            CliUiUpscaleMethod::CrispAnime.to_gfx(),
            ogw_gfx::UiUpscaleMethod::CrispAnime
        );
        assert_eq!(
            CliUiUpscaleMethod::HdPack.to_gfx(),
            ogw_gfx::UiUpscaleMethod::ExternalHdPack
        );

        let default_cli =
            crate::Cli::try_parse_from(["ogw-cli", "capture-frames", "game.iso"]).unwrap();
        let crate::Commands::CaptureFrames(default_args) = default_cli.command else {
            panic!("expected CaptureFrames subcommand");
        };
        assert!(default_args.override_dirs.is_empty());
        assert_eq!(default_args.ui_upscale, None);
        assert_eq!(default_args.ui_upscale_scale, None);
        assert!(!default_args.no_loose_hd_packs);

        let cli = crate::Cli::try_parse_from([
            "ogw-cli",
            "capture-frames",
            "game.iso",
            "--override-dir",
            "mods/base",
            "--override-dir",
            "mods/hd",
            "--ui-upscale",
            "crisp-anime",
            "--ui-upscale-scale",
            "3",
            "--no-loose-hd-packs",
        ])
        .unwrap();
        let crate::Commands::CaptureFrames(args) = cli.command else {
            panic!("expected CaptureFrames subcommand");
        };
        assert_eq!(
            args.override_dirs,
            vec![PathBuf::from("mods/base"), PathBuf::from("mods/hd")]
        );
        assert_eq!(args.ui_upscale, Some(CliUiUpscaleMethod::CrispAnime));
        assert_eq!(args.ui_upscale_scale, Some(3));
        assert!(args.no_loose_hd_packs);

        for (raw, expected) in [
            ("off", CliUiUpscaleMethod::Off),
            ("auto", CliUiUpscaleMethod::Auto),
            ("lanczos", CliUiUpscaleMethod::Lanczos),
            ("crisp-anime", CliUiUpscaleMethod::CrispAnime),
            ("hd-pack", CliUiUpscaleMethod::HdPack),
        ] {
            let parsed = crate::Cli::try_parse_from([
                "ogw-cli",
                "capture-frames",
                "game.iso",
                "--ui-upscale",
                raw,
            ])
            .unwrap();
            let crate::Commands::CaptureFrames(pargs) = parsed.command else {
                panic!("expected CaptureFrames subcommand");
            };
            assert_eq!(pargs.ui_upscale, Some(expected));
        }

        assert!(crate::Cli::try_parse_from([
            "ogw-cli",
            "capture-frames",
            "game.iso",
            "--ui-upscale",
            "bilinear",
        ])
        .is_err());
    }

    #[test]
    fn parses_capture_frames_scene_sharpen_flags() {
        assert_eq!(
            CliSceneSharpenFilter::Off.to_gfx(),
            ogw_gfx::SceneUpscaleFilter::Off
        );
        assert_eq!(
            CliSceneSharpenFilter::Cas.to_gfx(),
            ogw_gfx::SceneUpscaleFilter::Cas
        );
        assert_eq!(
            CliSceneSharpenFilter::AnimeCrisp.to_gfx(),
            ogw_gfx::SceneUpscaleFilter::AnimeCrisp
        );

        let default_cli =
            crate::Cli::try_parse_from(["ogw-cli", "capture-frames", "game.iso"]).unwrap();
        let crate::Commands::CaptureFrames(default_args) = default_cli.command else {
            panic!("expected CaptureFrames subcommand");
        };
        assert_eq!(default_args.scene_sharpen, None);
        assert_eq!(default_args.scene_sharpen_strength, None);

        for (raw, expected) in [
            ("off", CliSceneSharpenFilter::Off),
            ("cas", CliSceneSharpenFilter::Cas),
            ("anime-crisp", CliSceneSharpenFilter::AnimeCrisp),
        ] {
            let parsed = crate::Cli::try_parse_from([
                "ogw-cli",
                "capture-frames",
                "game.iso",
                "--scene-sharpen",
                raw,
                "--scene-sharpen-strength",
                "0.75",
            ])
            .unwrap();
            let crate::Commands::CaptureFrames(args) = parsed.command else {
                panic!("expected CaptureFrames subcommand");
            };
            assert_eq!(args.scene_sharpen, Some(expected));
            assert_eq!(args.scene_sharpen_strength, Some(0.75));
        }

        assert!(crate::Cli::try_parse_from([
            "ogw-cli",
            "capture-frames",
            "game.iso",
            "--scene-sharpen",
            "bicubic",
        ])
        .is_err());
    }
}
