use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use crate::{DiagnosticCategory, DiagnosticEvent, SceneRuntime};

use super::report::{build_finding_title, build_repro_command, sanitize_for_issue};
use super::{AuditConfig, AuditSeverity, BugFinding, FindingConfidence, FindingLocation};

/// Returns `true` for known developer entry/jump menu scripts whose choice menus
/// intentionally cycle back to the menu header instead of exiting gameplay.
pub fn is_debug_menu_script(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "AASTARTPOINT" | "STARTPOINT" | "A00_00AA0" | "KINSTALL1" | "KINSTALL2" | "KINSTALL3"
    ) || upper.starts_with("ZZ_")
}

/// Returns `true` for developer test scripts that intentionally loop forever
/// (e.g. Gen 2.2 `ZZ_*` variable/fade/skip test loops).
pub fn is_dev_test_loop_script(generation: ogw_vfs::EngineGeneration, stem: &str) -> bool {
    generation == ogw_vfs::EngineGeneration::Gen2_2 && stem.to_ascii_uppercase().starts_with("ZZ_")
}

/// Returns `true` when `ev` is a `missing_asset` emitted inside a verified non-playable
/// dev/demo/cut-stub script whose placeholder assets do not exist on retail media.
pub(super) fn should_suppress_stub_event(rt: &SceneRuntime, ev: &DiagnosticEvent) -> bool {
    if ev.code != "missing_asset" {
        return false;
    }
    let stem = ev.script_stem.as_str();
    let upper = stem.to_ascii_uppercase();
    match rt.host().generation() {
        // Verified on ULJS-00124: `s_maptest`/`s_talktest` have 0 refs on disc and reference
        // nonexistent `*_kari.gim`; `s_tgs_*` are Tokyo Game Show demo scripts referencing
        // missing `tgs_scr3_*` BTDs (only referenced by `map_tgs2.bin`).
        ogw_vfs::EngineGeneration::Gen1_0 => {
            matches!(upper.as_str(), "S_MAPTEST" | "S_TALKTEST") || upper.starts_with("S_TGS_")
        }
        // Verified on NPJH-50700: 8 `.ssb` scripts absent from `MapData.dat` (and not `*_FLG`)
        // reference placeholder assets (`BG_STREET_D.gim`, `BGM_normal.adx`, `V_M106P_AL_*.hca`)
        // that do not exist anywhere in `DATA.cpk` or `STRM.cpk`.
        ogw_vfs::EngineGeneration::CpkSsb => {
            if upper.ends_with("_FLG") {
                return false;
            }
            let Some(ref map) = rt.host().tables().toaru_map_data else {
                return false;
            };
            !map.entries.iter().any(|e| {
                let s = e.ssb_name.trim_end_matches(".ssb").trim_end_matches(".SSB");
                s.eq_ignore_ascii_case(stem)
            })
        }
        // Verified on ULJM-06115 (*Anohana*): `SE.CPK` ships 223 entries (IDs `0..=222`,
        // `sys000..sys005` + `se001..se216`); `ANO00_00_04_51` PC 60 references out-of-range
        // `SE 223` (omitted from retail `SE.CPK`).
        ogw_vfs::EngineGeneration::CpkAno => {
            upper == "ANO00_00_04_51"
                && (ev.message == "SE 223 not found"
                    || ev.message == "SE #223 not found in ACB/AWB")
        }
        _ => false,
    }
}

pub(super) struct FindingAccumulator {
    disc_id: String,
    game_title: Option<String>,
    generation: String,
    pub(super) buckets: BTreeMap<String, BugFinding>,
}

impl FindingAccumulator {
    pub(super) fn new(disc_id: &str, game_title: Option<&str>, generation: &str) -> Self {
        Self {
            disc_id: disc_id.to_string(),
            game_title: game_title.map(ToOwned::to_owned),
            generation: generation.to_string(),
            buckets: BTreeMap::new(),
        }
    }

    pub(super) fn record_event(
        &mut self,
        event: &DiagnosticEvent,
        choice_path: &[usize],
        trace: &[String],
    ) -> Option<String> {
        self.record_raw(
            AuditSeverity::from(event.severity),
            event.category,
            &event.code,
            &event.message,
            FindingLocation {
                script_id: event.script_id,
                script_stem: event.script_stem.clone(),
                pc: event.pc,
                choice_path: choice_path.to_vec(),
            },
            trace.to_vec(),
        )
    }

    pub(super) fn record_synthetic(
        &mut self,
        severity: AuditSeverity,
        category: DiagnosticCategory,
        code: &str,
        message: &str,
        loc: FindingLocation,
        trace: Vec<String>,
    ) -> Option<String> {
        self.record_raw(severity, category, code, message, loc, trace)
    }

    pub(super) fn record_raw(
        &mut self,
        severity: AuditSeverity,
        category: DiagnosticCategory,
        code: &str,
        message: &str,
        loc: FindingLocation,
        trace: Vec<String>,
    ) -> Option<String> {
        let sanitized = sanitize_for_issue(message);
        let signature = normalize_finding_signature(code, &sanitized, &loc);
        let bug_key = compute_bug_key(&self.disc_id, category, code, &signature);
        let confidence = classify_confidence(severity, code);

        if let Some(existing) = self.buckets.get_mut(&bug_key) {
            existing.occurrences += 1;
            if severity > existing.severity {
                existing.severity = severity;
            }
            if confidence > existing.confidence {
                existing.confidence = confidence;
            }
            if !loc.script_stem.is_empty() && !existing.affected_scripts.contains(&loc.script_stem)
            {
                existing.affected_scripts.push(loc.script_stem.clone());
            }
            if existing.samples.len() < 5 && !existing.samples.contains(&loc) {
                existing.samples.push(loc);
            }
            if existing.sample_messages.len() < 5 && !existing.sample_messages.contains(&sanitized)
            {
                existing.sample_messages.push(sanitized);
            }
            return None;
        }

        let title = build_finding_title(&self.disc_id, code, &signature, &sanitized);
        let repro_command = build_repro_command(&loc);
        let affected_scripts = if loc.script_stem.is_empty() {
            Vec::new()
        } else {
            vec![loc.script_stem.clone()]
        };

        self.buckets.insert(
            bug_key.clone(),
            BugFinding {
                bug_key: bug_key.clone(),
                disc_id: self.disc_id.clone(),
                game_title: self.game_title.clone(),
                generation: self.generation.clone(),
                severity,
                confidence,
                category,
                code: code.to_string(),
                title,
                summary: sanitized.clone(),
                normalized_signature: signature,
                occurrences: 1,
                affected_scripts,
                samples: vec![loc],
                sample_messages: vec![sanitized],
                sample_trace: trace,
                screenshot_path: None,
                screenshot_url: None,
                repro_command,
            },
        );
        Some(bug_key)
    }

    pub(super) fn into_findings(self, config: &AuditConfig) -> Vec<BugFinding> {
        let mut findings: Vec<BugFinding> = self
            .buckets
            .into_values()
            .filter(|f| f.severity >= config.min_severity)
            .filter(|f| {
                config.include_codes.is_empty()
                    || config
                        .include_codes
                        .iter()
                        .any(|c| c.eq_ignore_ascii_case(&f.code))
            })
            .filter(|f| {
                !config
                    .exclude_codes
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case(&f.code))
            })
            .map(|mut f| {
                f.affected_scripts.sort();
                f
            })
            .collect();

        // Sort highest severity, highest confidence, then most frequent first.
        findings.sort_by(|a, b| {
            b.severity
                .cmp(&a.severity)
                .then_with(|| b.confidence.cmp(&a.confidence))
                .then_with(|| b.occurrences.cmp(&a.occurrences))
                .then_with(|| a.code.cmp(&b.code))
                .then_with(|| a.bug_key.cmp(&b.bug_key))
        });
        findings
    }
}

/// Classifies whether a diagnostic finding represents a concrete engine defect (`High`),
/// likely issue (`Medium`), or heuristic warning that may be intentional in a VN (`Low`).
pub fn classify_confidence(severity: AuditSeverity, code: &str) -> FindingConfidence {
    match code {
        "blank_dialogue" | "empty_dialogue" => FindingConfidence::Low,
        "unhandled_op"
        | "missing_asset"
        | "resolution_error"
        | "scene_error"
        | "script_load_error"
        | "branch_restore_error"
        | "stuck_loop"
        | "nan_transform"
        | "zero_scale"
        | "save_roundtrip_mismatch"
        | "broken_flowchart_ref" => FindingConfidence::High,
        "offscreen_portrait"
        | "infinite_cycle"
        | "flowchart_empty"
        | "broken_flowchart_edge"
        | "empty_gallery_cg" => FindingConfidence::Medium,
        _ => match severity {
            AuditSeverity::Error => FindingConfidence::High,
            AuditSeverity::Warn => FindingConfidence::Medium,
            AuditSeverity::Info => FindingConfidence::Low,
        },
    }
}

/// Computes a stable 16-hex-char SHA-256 fingerprint for deduplicating findings across runs.
pub fn compute_bug_key(
    disc_id: &str,
    category: DiagnosticCategory,
    code: &str,
    normalized_signature: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(disc_id.as_bytes());
    hasher.update(b"|");
    hasher.update(format!("{category:?}").as_bytes());
    hasher.update(b"|");
    hasher.update(code.as_bytes());
    hasher.update(b"|");
    hasher.update(normalized_signature.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Normalizes a diagnostic event into a grouping signature so systemic bugs collapse
/// into a single actionable finding rather than spamming one issue per line or ID.
pub fn normalize_finding_signature(
    code: &str,
    sanitized_message: &str,
    loc: &FindingLocation,
) -> String {
    match code {
        "blank_dialogue" | "empty_dialogue" | "flowchart_empty" | "save_roundtrip_mismatch" => {
            code.to_string()
        }
        "unhandled_op" => {
            // Preserve the exact opcode number and mnemonic (e.g. "Unhandled OP 1002 (SYS_SAVE_ALLOW)").
            sanitized_message.trim().to_string()
        }
        "stuck_loop" | "infinite_cycle" => {
            format!("{}:{}#{}", code, loc.script_stem, loc.pc)
        }
        "nan_transform" | "zero_scale" | "offscreen_portrait" => {
            let kind = sanitized_message
                .split_whitespace()
                .next()
                .unwrap_or("Actor");
            format!("{code}:{kind}")
        }
        "missing_asset" => normalize_missing_asset_message(sanitized_message),
        _ => normalize_numbers_in_message(sanitized_message),
    }
}

/// Normalizes named asset lookup failures (e.g. `.funi motion 通常 not found` or
/// `BustUp foo not found`) so systemic resolver gaps group into one issue with sample names.
fn normalize_missing_asset_message(msg: &str) -> String {
    const NAMED_PREFIXES: &[&str] = &[
        ".funi motion ",
        "MotionPortrait .funi ",
        "MotionPortrait v1 ",
        "BustUp ",
        "BG ",
        "BGM ",
        "SE ",
        "Voice ",
    ];
    if let Some(body) = msg.strip_suffix(" not found") {
        for prefix in NAMED_PREFIXES {
            if let Some(rest) = body.strip_prefix(prefix) {
                if !rest.is_empty() && !rest.starts_with("channel ") && !rest.contains(" channel ")
                {
                    return format!("{prefix}<NAME> not found");
                }
            }
        }
    }
    normalize_numbers_in_message(msg)
}

/// Replaces variable numeric IDs/offsets/floats in diagnostic messages with `<N>` so
/// e.g. `Voice 42 missing` and `Voice 43 missing` group into one systemic finding.
fn normalize_numbers_in_message(msg: &str) -> String {
    let mut out = String::with_capacity(msg.len());
    let bytes = msg.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        // Handle 0xHEX tokens
        if b == b'0' && i + 2 < bytes.len() && matches!(bytes[i + 1], b'x' | b'X') {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            if i > start + 2 {
                out.push_str("<HEX>");
                continue;
            }
            i = start;
        }
        // Replace standalone numeric tokens (including negative or decimal numbers),
        // while preserving digits embedded inside identifiers like `Gen2_0c` or `ULJS-00358`.
        let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphabetic() || bytes[i - 1] == b'_');
        let starts_num = b.is_ascii_digit()
            || (b == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit());
        if starts_num && !prev_is_ident {
            let start = i;
            if b == b'-' {
                i += 1;
            }
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let next_is_ident = i < bytes.len() && bytes[i].is_ascii_alphabetic();
            if next_is_ident {
                out.push_str(&msg[start..i]);
            } else {
                out.push_str("<N>");
            }
            continue;
        }
        let ch = msg[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}
