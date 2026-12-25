use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::VnPlayerCore;
use crate::audit::sanitize_for_issue;

/// Category assigned by a human reviewer when flagging a defect during live play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanFlagCategory {
    PortraitAlignment,
    TextRubyClipping,
    MissingLayerBg,
    Rig3dShading,
    UiOverlap,
    AudioLipSync,
    Other,
}

impl HumanFlagCategory {
    pub const ALL: [Self; 7] = [
        Self::PortraitAlignment,
        Self::TextRubyClipping,
        Self::MissingLayerBg,
        Self::Rig3dShading,
        Self::UiOverlap,
        Self::AudioLipSync,
        Self::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::PortraitAlignment => "Portrait Alignment",
            Self::TextRubyClipping => "Text/Ruby Clipping",
            Self::MissingLayerBg => "Missing Layer/BG",
            Self::Rig3dShading => "3D Rig/Shading",
            Self::UiOverlap => "UI Overlap",
            Self::AudioLipSync => "Audio/LipSync",
            Self::Other => "Other",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::PortraitAlignment => "portrait_alignment",
            Self::TextRubyClipping => "text_ruby_clipping",
            Self::MissingLayerBg => "missing_layer_bg",
            Self::Rig3dShading => "rig_3d_shading",
            Self::UiOverlap => "ui_overlap",
            Self::AudioLipSync => "audio_lip_sync",
            Self::Other => "other",
        }
    }
}

/// Severity assigned by a human reviewer when flagging a defect during live play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanFlagSeverity {
    Low,
    Medium,
    High,
}

impl HumanFlagSeverity {
    pub const ALL: [Self; 3] = [Self::Low, Self::Medium, Self::High];

    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }
}

/// Clean-room structured metadata saved alongside paired `clean.png` and `annotated.png`
/// captures inside `diagnostics/human-flags/<bundle>/flag.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanBugFlag {
    pub bug_key: String,
    pub created_at_unix_secs: u64,
    pub disc_id: String,
    pub generation: String,
    pub overlay_mode: String,
    pub script_id: usize,
    pub script_stem: String,
    pub pc: usize,
    pub category: HumanFlagCategory,
    pub severity: HumanFlagSeverity,
    pub note: String,
    pub visible_layers: usize,
    pub visible_portraits: usize,
    pub visible_3d_actors: usize,
    pub qa_flag_codes: Vec<String>,
    pub vm_trace_tail: Vec<String>,
    pub repro_command: String,
    pub clean_screenshot: String,
    pub annotated_screenshot: String,
}

/// Computes a deterministic 16-hex-char SHA-256 fingerprint for a human-flagged defect spot.
pub fn compute_human_flag_bug_key(
    disc_id: &str,
    script_stem: &str,
    pc: usize,
    category: HumanFlagCategory,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"human_flag");
    hasher.update(b"|");
    hasher.update(disc_id.as_bytes());
    hasher.update(b"|");
    hasher.update(script_stem.as_bytes());
    hasher.update(b"|");
    hasher.update(pc.to_string().as_bytes());
    hasher.update(b"|");
    hasher.update(category.slug().as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn sanitize_path_component(input: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(input.len().min(48));
    let mut last_underscore = false;
    for ch in input.chars() {
        if out.len() >= 48 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' {
            out.push(ch);
            last_underscore = false;
        } else if !last_underscore {
            out.push('_');
            last_underscore = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn build_human_flag_repro_command(script_stem: &str) -> String {
    if script_stem.is_empty() || script_stem == "?" {
        "cargo run --release -p ogw-cli -- diagnose <path-to-iso>".to_string()
    } else {
        format!(
            "cargo run --release -p ogw-cli -- diagnose <path-to-iso> --script {script_stem} --steps 200 --trace-vm"
        )
    }
}

impl VnPlayerCore {
    /// Returns `(visible_layers, visible_portraits, visible_3d_actors)` for the current frame.
    pub fn current_scene_counts(&self) -> (usize, usize, usize) {
        let state = self.runtime.state();
        let visible_layers = state
            .layers
            .values()
            .filter(|l| l.visible && l.alpha > 0.001)
            .count();
        let visible_portraits = state
            .portraits
            .values()
            .filter(|p| p.visible && p.alpha > 0.001)
            .count()
            + state
                .live2d_portraits
                .values()
                .filter(|a| a.visible && a.tint[3] > 0.001)
                .count()
            + usize::from(
                state
                    .gen3
                    .chat_portrait_slot
                    .as_ref()
                    .is_some_and(|p| p.visible && p.alpha > 0.001),
            );
        let visible_3d_actors = usize::from(
            state
                .motion_portrait
                .as_ref()
                .is_some_and(|mp| mp.instance.visible && mp.instance.alpha > 0.001),
        ) + state
            .gen3
            .actors
            .values()
            .filter(|a| a.visible && a.bundle.is_some())
            .count();
        (visible_layers, visible_portraits, visible_3d_actors)
    }

    /// Formats the trailing VM history into compact, clean-room-safe structural op summaries
    /// (zero raw dialogue strings or expanded IR text).
    pub fn clean_vm_trace_tail(&self, max_lines: usize) -> Vec<String> {
        let trace = self.runtime.diagnostics().trace();
        let skip = trace.len().saturating_sub(max_lines);
        trace
            .iter()
            .skip(skip)
            .map(|entry| {
                let mut line = format!("{}:{}", entry.script_id, entry.pc);
                if let Some(op) = entry.opcode {
                    line.push_str(&format!(" OP {op}"));
                }
                if let Some(v) = &entry.var_write {
                    line.push_str(&format!(
                        " {:?}[{}] {}->{}",
                        v.scope, v.var_id, v.old_value, v.new_value
                    ));
                } else if let Some(b) = &entry.branch {
                    line.push_str(&format!(" branch={} -> {}", b.result, b.target_pc));
                }
                line
            })
            .collect()
    }

    /// Returns the QA flag codes observed during the most recent visual debug bounds render.
    pub fn last_visual_qa_flag_codes(&self) -> &[String] {
        &self.last_visual_qa_flag_codes
    }

    /// Builds a clean-room [`HumanBugFlag`] describing the current live player state.
    pub fn build_human_bug_flag(
        &self,
        category: HumanFlagCategory,
        severity: HumanFlagSeverity,
        note: &str,
        qa_flag_codes: Vec<String>,
    ) -> HumanBugFlag {
        let vm = self.runtime.vm().state();
        let host = self.runtime.host();
        let disc_id = host.disc_id().to_string();
        let generation = format!("{:?}", host.generation());
        let overlay_mode = format!("{:?}", self.overlay_mode);
        let script_id = vm.script_id;
        let script_stem = host
            .resolved_scripts()
            .get(script_id)
            .map(|r| r.stem.clone())
            .unwrap_or_else(|| "?".to_string());
        let pc = vm.pc;
        let bug_key = compute_human_flag_bug_key(&disc_id, &script_stem, pc, category);
        let created_at_unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let (visible_layers, visible_portraits, visible_3d_actors) = self.current_scene_counts();
        let clean_note = sanitize_for_issue(note);
        let repro_command = build_human_flag_repro_command(&script_stem);
        let mut clean_qa_codes = Vec::with_capacity(qa_flag_codes.len());
        for code in qa_flag_codes {
            let s = sanitize_for_issue(&code);
            if !s.is_empty() && !clean_qa_codes.contains(&s) {
                clean_qa_codes.push(s);
            }
        }

        HumanBugFlag {
            bug_key,
            created_at_unix_secs,
            disc_id,
            generation,
            overlay_mode,
            script_id,
            script_stem,
            pc,
            category,
            severity,
            note: clean_note,
            visible_layers,
            visible_portraits,
            visible_3d_actors,
            qa_flag_codes: clean_qa_codes,
            vm_trace_tail: self.clean_vm_trace_tail(12),
            repro_command,
            clean_screenshot: "clean.png".to_string(),
            annotated_screenshot: "annotated.png".to_string(),
        }
    }
}

/// Writes a self-contained human bug flag bundle (`clean.png`, `annotated.png`, `flag.json`)
/// into `<base_dir>/<disc_id>_<sanitized_script>_pc<pc>_<timestamp>/`.
pub fn write_human_flag_bundle(
    base_dir: &Path,
    flag: &HumanBugFlag,
    clean_png: &[u8],
    annotated_png: &[u8],
) -> std::io::Result<PathBuf> {
    let safe_disc = sanitize_path_component(&flag.disc_id, "UNKNOWN");
    let safe_script = sanitize_path_component(&flag.script_stem, "unknown");
    let folder = format!(
        "{safe_disc}_{safe_script}_pc{}_{}",
        flag.pc, flag.created_at_unix_secs
    );
    let bundle_dir = base_dir.join(folder);
    std::fs::create_dir_all(&bundle_dir)?;
    std::fs::write(bundle_dir.join(&flag.clean_screenshot), clean_png)?;
    std::fs::write(bundle_dir.join(&flag.annotated_screenshot), annotated_png)?;
    let json = serde_json::to_vec_pretty(flag)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(bundle_dir.join("flag.json"), json)?;
    Ok(bundle_dir)
}
