//! `ogw-cli capture-frames`: headless GPU frame-capture command for visual QA
//! of Title Screens and selected scripts across any supported disc.

use std::path::PathBuf;

use clap::Args;
use ogw_engine::{
    DiagnosticConfig, NullAudioBackend, PlayerOverlayMode, RuntimeBlock, VnPlayerCore,
};
use ogw_gfx::TransitionKind;
use ogw_vfs::MultiDiscMount;

use crate::audit_cmd::HeadlessFrameCapturer;

const SETTLE_DT_SECS: f32 = 0.1;
const MAX_WAIT_SETTLE_TICKS: usize = 60;
const MAX_FADE_SETTLE_TICKS: usize = 40;
const NARRATION_LOOKAHEAD_LINES: usize = 8;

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
        RuntimeBlock::Choice | RuntimeBlock::OisChoice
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
        } else if matches!(block, RuntimeBlock::Choice | RuntimeBlock::OisChoice) {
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

pub fn cmd_capture_frames(args: CaptureFramesArgs) -> Result<(), Box<dyn std::error::Error>> {
    let scripts = parse_script_list(&args.scripts);
    if !args.title && scripts.is_empty() {
        return Err("specify --title and/or --scripts <COMMA_LIST>".into());
    }

    std::fs::create_dir_all(&args.out_dir)?;

    let mut capturer = HeadlessFrameCapturer::try_new_with_size(args.width, args.height)
        .ok_or("no compatible headless wgpu adapter available for frame capture")?;

    let mount = MultiDiscMount::open_single(&args.path, &[], false)?;
    let save_dir = std::env::temp_dir().join(format!(
        "ogw_capture_saves_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let mut player = VnPlayerCore::open_with_diagnostics(
        mount,
        None,
        Some(&save_dir),
        false,
        DiagnosticConfig::default(),
    )?;
    let mut audio = NullAudioBackend::default();
    let disc_id = sanitize_filename_token(player.runtime.host().disc_id());

    let mut rows: Vec<CaptureRow> = Vec::new();
    let mut errors: Vec<String> = Vec::new();

    if args.title {
        player.enter_title_screen(&mut audio);
        if let Err(err) = player.tick(0.05, &mut audio) {
            errors.push(format!("TITLE tick: {err}"));
        }
        let out_path = args.out_dir.join(format!("{disc_id}_TITLE.png"));
        match capturer.capture_png(&mut player) {
            Some(png) => {
                std::fs::write(&out_path, png)?;
                rows.push(CaptureRow {
                    target: "TITLE".to_string(),
                    step: 0,
                    block: "TitleScreen".to_string(),
                    layers: count_visible_layers(&player),
                    actors_3d: count_visible_3d_actors(&player),
                    portraits: count_visible_portraits(&player),
                    output_path: out_path.display().to_string(),
                });
            }
            None => errors.push("TITLE: headless GPU readback failed".to_string()),
        }
    }

    let max_steps = args.steps.max(1);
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
        let out_path = args.out_dir.join(format!("{disc_id}_{safe_script}.png"));
        match capturer.capture_png(&mut player) {
            Some(png) => {
                std::fs::write(&out_path, png)?;
                rows.push(CaptureRow {
                    target: script_query.clone(),
                    step: captured_step,
                    block: format!("{:?}", player.runtime.block()),
                    layers: count_visible_layers(&player),
                    actors_3d: count_visible_3d_actors(&player),
                    portraits: count_visible_portraits(&player),
                    output_path: out_path.display().to_string(),
                });
            }
            None => errors.push(format!("{script_query}: headless GPU readback failed")),
        }
    }

    let _ = std::fs::remove_dir_all(&save_dir);

    println!(
        "=== Frame Capture Summary ({disc_id}, {}x{}) ===",
        args.width, args.height
    );
    println!(
        "{:<20} {:>5} {:<16} {:>7} {:>10} {:>9}  OUTPUT",
        "TARGET", "STEP", "BLOCK", "LAYERS", "PORTRAITS", "3D_ACTORS"
    );
    println!("{}", "-".repeat(100));
    for row in &rows {
        println!(
            "{:<20} {:>5} {:<16} {:>7} {:>10} {:>9}  {}",
            row.target,
            row.step,
            row.block,
            row.layers,
            row.portraits,
            row.actors_3d,
            row.output_path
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
}
