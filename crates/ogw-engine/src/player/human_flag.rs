use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::VnPlayerCore;
use crate::audit::{
    sanitize_for_issue, ReviewStatus, BUG_KEY_MARKER_PREFIX, BUG_KEY_MARKER_SUFFIX,
};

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub status: ReviewStatus,
    #[serde(default)]
    pub updated_at_unix_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ppsspp_screenshot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_emulator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare_screenshot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_issue_url: Option<String>,
}

impl HumanBugFlag {
    /// Returns the effective companion reference emulator label for this flag,
    /// falling back to `"PPSSPP"` for legacy bundles that only record `ppsspp_screenshot`.
    pub fn effective_reference_emulator(&self) -> Option<&str> {
        if let Some(trimmed) = self
            .reference_emulator
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(trimmed);
        }
        if self.ppsspp_screenshot.is_some() {
            Some("PPSSPP")
        } else {
            None
        }
    }
}

/// Normalizes a companion reference emulator label for clean-room persistence and UI badges.
///
/// Maps `"ppsspp"` -> `"PPSSPP"`, `"rpcs3"` -> `"RPCS3"`, and `"vita3k"` -> `"Vita3K"`
/// case-insensitively while preserving other sanitized non-empty labels.
pub fn normalize_reference_emulator_label(raw: &str) -> Option<String> {
    let clean = sanitize_for_issue(raw);
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = match trimmed.to_ascii_lowercase().as_str() {
        "ppsspp" => "PPSSPP".to_string(),
        "rpcs3" => "RPCS3".to_string(),
        "vita3k" => "Vita3K".to_string(),
        _ => trimmed.to_string(),
    };
    Some(normalized)
}

/// Returns the uppercase ASCII label used in 5×7 bitmap tile headers on comparison strips
/// (e.g. `"PPSSPP"`, `"RPCS3"`, or `"VITA3K"`), defaulting to `"PPSSPP"` when blank.
pub fn reference_emulator_header_label(raw: &str) -> String {
    normalize_reference_emulator_label(raw)
        .unwrap_or_else(|| "PPSSPP".to_string())
        .to_ascii_uppercase()
}

/// On-disk human bug flag bundle resolved from `diagnostics/human-flags/<bundle>/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanFlagBundleRecord {
    pub bundle_dir: PathBuf,
    pub bundle_name: String,
    pub flag: HumanBugFlag,
    pub clean_image_path: Option<PathBuf>,
    pub annotated_image_path: Option<PathBuf>,
    pub ppsspp_image_path: Option<PathBuf>,
    pub compare_image_path: Option<PathBuf>,
}

/// Returns the default workspace directory used to persist human bug flag bundles.
pub fn default_human_flags_dir() -> PathBuf {
    PathBuf::from("diagnostics").join("human-flags")
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_safe_single_filename(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && name != "."
        && name != ".."
}

fn sanitize_optional_title(title: Option<&str>) -> Option<String> {
    let clean = sanitize_for_issue(title?);
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn sanitize_github_issue_url(url: Option<&str>) -> Option<String> {
    let trimmed = url?.trim();
    if trimmed.is_empty()
        || !trimmed.starts_with("https://github.com/")
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn resolve_bundle_image_path(
    bundle_dir: &Path,
    candidate: &str,
    fallback: &str,
) -> Option<PathBuf> {
    let fname = if is_safe_single_filename(candidate) {
        candidate
    } else {
        fallback
    };
    let full = bundle_dir.join(fname);
    full.is_file().then_some(full)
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
        let created_at_unix_secs = now_unix_secs();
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
            title: None,
            status: ReviewStatus::Pending,
            updated_at_unix_secs: created_at_unix_secs,
            ppsspp_screenshot: None,
            reference_emulator: None,
            compare_screenshot: None,
            github_issue_url: None,
        }
    }
}

/// Composes a labeled `480×272`-per-tile side-by-side PNG comparing an OpenGuyzware capture
/// against a companion reference emulator screenshot (`PPSSPP`, `RPCS3`, or `Vita3K`).
pub fn compose_side_by_side_comparison_png_labeled(
    engine_png: &[u8],
    reference_png: &[u8],
    reference_label: &str,
) -> std::result::Result<Vec<u8>, String> {
    let header_label = reference_emulator_header_label(reference_label);
    let engine = ogw_gfx::decode_png_rgba(engine_png)
        .map_err(|e| format!("failed to decode engine PNG: {e}"))?;
    let reference = ogw_gfx::decode_png_rgba(reference_png)
        .map_err(|e| format!("failed to decode {header_label} PNG: {e}"))?;
    let tile_engine = ogw_gfx::ContactSheetTile {
        label: "OPENGUYZWARE",
        width: engine.width,
        height: engine.height,
        rgba: &engine.rgba,
    };
    let tile_reference = ogw_gfx::ContactSheetTile {
        label: &header_label,
        width: reference.width,
        height: reference.height,
        rgba: &reference.rgba,
    };
    let (w, h, rgba) =
        ogw_gfx::compose_contact_sheet_rgba(&[tile_engine, tile_reference], 2, 480, 272);
    if w == 0 || h == 0 || rgba.is_empty() {
        return Err("failed to compose side-by-side comparison sheet".to_string());
    }
    ogw_gfx::encode_png_rgba(w, h, &rgba)
        .map_err(|e| format!("failed to encode comparison PNG: {e}"))
}

/// Composes a labeled `480×272`-per-tile side-by-side PNG comparing an OpenGuyzware capture
/// against a PPSSPP reference screenshot.
pub fn compose_side_by_side_comparison_png(
    engine_png: &[u8],
    ppsspp_png: &[u8],
) -> std::result::Result<Vec<u8>, String> {
    compose_side_by_side_comparison_png_labeled(engine_png, ppsspp_png, "PPSSPP")
}

/// Writes a self-contained human bug flag bundle (`clean.png`, `annotated.png`, optional
/// `ppsspp.png`, optional `compare.png`, and `flag.json`) into
/// `<base_dir>/<disc_id>_<sanitized_script>_pc<pc>_<timestamp>/`.
pub fn write_human_flag_bundle_with_reference(
    base_dir: &Path,
    flag: &HumanBugFlag,
    clean_png: &[u8],
    annotated_png: &[u8],
    ppsspp_png: Option<&[u8]>,
    compare_png: Option<&[u8]>,
) -> std::io::Result<PathBuf> {
    let safe_disc = sanitize_path_component(&flag.disc_id, "UNKNOWN");
    let safe_script = sanitize_path_component(&flag.script_stem, "unknown");
    let folder = format!(
        "{safe_disc}_{safe_script}_pc{}_{}",
        flag.pc, flag.created_at_unix_secs
    );
    let bundle_dir = base_dir.join(folder);
    std::fs::create_dir_all(&bundle_dir)?;

    let mut persisted = flag.clone();
    persisted.title = sanitize_optional_title(persisted.title.as_deref());
    persisted.note = sanitize_for_issue(&persisted.note);
    persisted.github_issue_url = sanitize_github_issue_url(persisted.github_issue_url.as_deref());
    persisted.reference_emulator = persisted
        .reference_emulator
        .as_deref()
        .and_then(normalize_reference_emulator_label);

    let clean_name = if is_safe_single_filename(&persisted.clean_screenshot) {
        persisted.clean_screenshot.clone()
    } else {
        "clean.png".to_string()
    };
    let annotated_name = if is_safe_single_filename(&persisted.annotated_screenshot) {
        persisted.annotated_screenshot.clone()
    } else {
        "annotated.png".to_string()
    };
    persisted.clean_screenshot = clean_name.clone();
    persisted.annotated_screenshot = annotated_name.clone();
    std::fs::write(bundle_dir.join(&clean_name), clean_png)?;
    std::fs::write(bundle_dir.join(&annotated_name), annotated_png)?;

    if let Some(bytes) = ppsspp_png {
        let ppsspp_name = persisted
            .ppsspp_screenshot
            .as_deref()
            .filter(|s| is_safe_single_filename(s))
            .unwrap_or("ppsspp.png")
            .to_string();
        std::fs::write(bundle_dir.join(&ppsspp_name), bytes)?;
        persisted.ppsspp_screenshot = Some(ppsspp_name);
    }
    if let Some(bytes) = compare_png {
        let compare_name = persisted
            .compare_screenshot
            .as_deref()
            .filter(|s| is_safe_single_filename(s))
            .unwrap_or("compare.png")
            .to_string();
        std::fs::write(bundle_dir.join(&compare_name), bytes)?;
        persisted.compare_screenshot = Some(compare_name);
    }

    let json = serde_json::to_vec_pretty(&persisted)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(bundle_dir.join("flag.json"), json)?;
    Ok(bundle_dir)
}

/// Writes a self-contained human bug flag bundle (`clean.png`, `annotated.png`, `flag.json`)
/// into `<base_dir>/<disc_id>_<sanitized_script>_pc<pc>_<timestamp>/`.
pub fn write_human_flag_bundle(
    base_dir: &Path,
    flag: &HumanBugFlag,
    clean_png: &[u8],
    annotated_png: &[u8],
) -> std::io::Result<PathBuf> {
    write_human_flag_bundle_with_reference(base_dir, flag, clean_png, annotated_png, None, None)
}

/// Lists all valid human bug flag bundles inside `base_dir`, sorted newest-first
/// (`created_at_unix_secs` descending, then `bundle_name` ascending).
pub fn list_human_flag_bundles(base_dir: &Path) -> Vec<HumanFlagBundleRecord> {
    let Ok(read_dir) = std::fs::read_dir(base_dir) else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for entry in read_dir.filter_map(|e| e.ok()) {
        let bundle_dir = entry.path();
        if !bundle_dir.is_dir() {
            continue;
        }
        let flag_path = bundle_dir.join("flag.json");
        let Ok(raw) = std::fs::read_to_string(&flag_path) else {
            continue;
        };
        let Ok(flag) = serde_json::from_str::<HumanBugFlag>(&raw) else {
            continue;
        };
        let bundle_name = bundle_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("flag")
            .to_string();
        let clean_image_path =
            resolve_bundle_image_path(&bundle_dir, &flag.clean_screenshot, "clean.png");
        let annotated_image_path =
            resolve_bundle_image_path(&bundle_dir, &flag.annotated_screenshot, "annotated.png");
        let ppsspp_image_path = resolve_bundle_image_path(
            &bundle_dir,
            flag.ppsspp_screenshot.as_deref().unwrap_or("ppsspp.png"),
            "ppsspp.png",
        );
        let compare_image_path = resolve_bundle_image_path(
            &bundle_dir,
            flag.compare_screenshot.as_deref().unwrap_or("compare.png"),
            "compare.png",
        );
        records.push(HumanFlagBundleRecord {
            bundle_dir,
            bundle_name,
            flag,
            clean_image_path,
            annotated_image_path,
            ppsspp_image_path,
            compare_image_path,
        });
    }
    records.sort_by(|a, b| {
        b.flag
            .created_at_unix_secs
            .cmp(&a.flag.created_at_unix_secs)
            .then_with(|| a.bundle_name.cmp(&b.bundle_name))
    });
    records
}

/// Sanitizes editable metadata on `flag`, advances `updated_at_unix_secs`, and rewrites
/// `flag.json` inside an existing bundle directory.
pub fn update_human_flag_bundle(bundle_dir: &Path, flag: &mut HumanBugFlag) -> std::io::Result<()> {
    let flag_path = bundle_dir.join("flag.json");
    if !flag_path.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "flag.json not found in bundle directory",
        ));
    }
    flag.note = sanitize_for_issue(&flag.note);
    flag.title = sanitize_optional_title(flag.title.as_deref());
    flag.github_issue_url = sanitize_github_issue_url(flag.github_issue_url.as_deref());
    flag.reference_emulator = flag
        .reference_emulator
        .as_deref()
        .and_then(normalize_reference_emulator_label);
    flag.updated_at_unix_secs = flag.updated_at_unix_secs.max(now_unix_secs());
    let json = serde_json::to_vec_pretty(flag)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(flag_path, json)
}

/// Writes a companion reference emulator screenshot (`ppsspp.png`, preserved for backward
/// compatibility) into an existing bundle directory, records `reference_emulator`,
/// auto-generates `compare.png` when `clean.png` is present and decodable, and persists `flag.json`.
pub fn attach_reference_to_bundle(
    bundle_dir: &Path,
    flag: &mut HumanBugFlag,
    reference_png: &[u8],
    reference_emulator: &str,
) -> std::result::Result<(), String> {
    let flag_path = bundle_dir.join("flag.json");
    if !flag_path.is_file() {
        return Err("flag.json not found in bundle directory".to_string());
    }
    std::fs::write(bundle_dir.join("ppsspp.png"), reference_png)
        .map_err(|e| format!("failed to write ppsspp.png: {e}"))?;
    flag.ppsspp_screenshot = Some("ppsspp.png".to_string());
    let emu = normalize_reference_emulator_label(reference_emulator)
        .unwrap_or_else(|| "PPSSPP".to_string());
    flag.reference_emulator = Some(emu.clone());

    let clean_path = resolve_bundle_image_path(bundle_dir, &flag.clean_screenshot, "clean.png")
        .or_else(|| {
            let fallback = bundle_dir.join("clean.png");
            fallback.is_file().then_some(fallback)
        });
    if let Some(clean_path) = clean_path {
        if let Ok(clean_bytes) = std::fs::read(clean_path) {
            if let Ok(compare_png) =
                compose_side_by_side_comparison_png_labeled(&clean_bytes, reference_png, &emu)
            {
                std::fs::write(bundle_dir.join("compare.png"), compare_png)
                    .map_err(|e| format!("failed to write compare.png: {e}"))?;
                flag.compare_screenshot = Some("compare.png".to_string());
            }
        }
    }

    update_human_flag_bundle(bundle_dir, flag)
        .map_err(|e| format!("failed to update flag.json: {e}"))
}

/// Writes a PPSSPP reference screenshot (`ppsspp.png`) into an existing bundle directory,
/// auto-generates `compare.png` when `clean.png` is present and decodable, and persists `flag.json`.
pub fn attach_ppsspp_reference_to_bundle(
    bundle_dir: &Path,
    flag: &mut HumanBugFlag,
    ppsspp_png: &[u8],
) -> std::result::Result<(), String> {
    attach_reference_to_bundle(bundle_dir, flag, ppsspp_png, "PPSSPP")
}

/// Safely deletes an existing human bug flag bundle directory containing `flag.json`.
pub fn delete_human_flag_bundle(bundle_dir: &Path) -> std::io::Result<()> {
    if !bundle_dir.is_dir() || !bundle_dir.join("flag.json").is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to delete directory without flag.json",
        ));
    }
    std::fs::remove_dir_all(bundle_dir)
}

/// Formats a clean-room GitHub issue title for a [`HumanBugFlag`].
pub fn format_human_flag_issue_title(flag: &HumanBugFlag) -> String {
    let disc_id = sanitize_for_issue(&flag.disc_id);
    if let Some(custom) = sanitize_optional_title(flag.title.as_deref()) {
        if !disc_id.is_empty() && custom.contains(&disc_id) {
            custom
        } else {
            format!("[{disc_id}] {custom}")
        }
    } else {
        let script = sanitize_for_issue(&flag.script_stem);
        format!(
            "[{disc_id}] {} @ {script}#{}",
            flag.category.label(),
            flag.pc
        )
    }
}

/// Formats a clean-room GitHub issue body for a [`HumanBugFlag`], including the
/// `ogw-bug-key` deduplication marker and Markdown screenshot embeds.
pub fn format_human_flag_issue_body(
    flag: &HumanBugFlag,
    screenshot_urls: &[(&str, &str)],
) -> String {
    use std::fmt::Write as _;

    let bug_key = sanitize_for_issue(&flag.bug_key);
    let disc_id = sanitize_for_issue(&flag.disc_id);
    let generation = sanitize_for_issue(&flag.generation);
    let overlay_mode = sanitize_for_issue(&flag.overlay_mode);
    let script_stem = sanitize_for_issue(&flag.script_stem);
    let note = sanitize_for_issue(&flag.note);
    let repro_command = sanitize_for_issue(&flag.repro_command);

    let mut out = String::new();
    let _ = writeln!(out, "### Human-Reported Bug Flag");
    let _ = writeln!(out);
    let _ = writeln!(out, "| Field | Value |");
    let _ = writeln!(out, "| :--- | :--- |");
    let _ = writeln!(out, "| **Disc ID** | `{disc_id}` |");
    let _ = writeln!(out, "| **Generation** | `{generation}` |");
    let _ = writeln!(out, "| **Overlay Mode** | `{overlay_mode}` |");
    let _ = writeln!(
        out,
        "| **Script** | `{script_stem}` (id `{}`) |",
        flag.script_id
    );
    let _ = writeln!(out, "| **PC** | `{}` |", flag.pc);
    let _ = writeln!(out, "| **Category** | {} |", flag.category.label());
    let _ = writeln!(out, "| **Severity** | {} |", flag.severity.label());
    let _ = writeln!(out, "| **Status** | {} |", flag.status.label());
    if let Some(emu) = flag
        .effective_reference_emulator()
        .and_then(normalize_reference_emulator_label)
    {
        let _ = writeln!(out, "| **Reference Emulator** | `{emu}` |");
    }
    let _ = writeln!(
        out,
        "| **Visible Scene Counts** | layers=`{}`, portraits=`{}`, 3d_actors=`{}` |",
        flag.visible_layers, flag.visible_portraits, flag.visible_3d_actors
    );
    let _ = writeln!(out, "| **Bug Key** | `{bug_key}` |");
    let _ = writeln!(out);

    if !note.is_empty() {
        let _ = writeln!(out, "### Note");
        let _ = writeln!(out, "{note}");
        let _ = writeln!(out);
    }

    let clean_urls: Vec<(String, String)> = screenshot_urls
        .iter()
        .map(|(label, url)| (sanitize_for_issue(label), sanitize_for_issue(url)))
        .filter(|(_, url)| !url.is_empty())
        .collect();
    if !clean_urls.is_empty() {
        let _ = writeln!(out, "### Screenshots");
        for (label, url) in &clean_urls {
            let _ = writeln!(out, "![{label}]({url})");
        }
        let _ = writeln!(out);
    }

    if !flag.qa_flag_codes.is_empty() {
        let _ = writeln!(out, "### QA Flag Codes");
        for code in &flag.qa_flag_codes {
            let clean = sanitize_for_issue(code);
            if !clean.is_empty() {
                let _ = writeln!(out, "- `{clean}`");
            }
        }
        let _ = writeln!(out);
    }

    if !flag.vm_trace_tail.is_empty() {
        let _ = writeln!(out, "### Clean VM Trace Tail");
        let _ = writeln!(out, "```text");
        for line in &flag.vm_trace_tail {
            let _ = writeln!(out, "{}", sanitize_for_issue(line));
        }
        let _ = writeln!(out, "```");
        let _ = writeln!(out);
    }

    let _ = writeln!(out, "### Reproduction");
    let _ = writeln!(out, "```bash");
    let _ = writeln!(out, "{repro_command}");
    let _ = writeln!(out, "```");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "> Filed from a local OpenGuyzware human bug flag bundle. Contains structural metadata only (no copyrighted assets or dialogue)."
    );
    let _ = writeln!(
        out,
        "{BUG_KEY_MARKER_PREFIX}{bug_key}{BUG_KEY_MARKER_SUFFIX}"
    );
    out
}
