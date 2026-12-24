use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ogw_script::{DialogueLine, IrOp, IrScript, ObjOperands, PortraitOp, TextSegment};
use ogw_vfs::{format_disc_id, normalize_disc_id};
use serde::{Deserialize, Serialize};

use crate::fingerprint::{EngineError, Result};

/// Translatable instruction category exported by `ogw-cli dump-translations`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TranslationEntryKind {
    Dialogue,
    Notice,
    Choice,
    JumpMenu,
    ChapterTitle,
    Banner,
    TopicMenu,
}

/// Single translatable script entry keyed by 0-based `.obj` instruction index.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranslationEntry {
    pub kind: TranslationEntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub original_options: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_cancel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ruby_tags: Vec<String>,
}

/// Structured per-script translation template / patch file written to
/// `<override_dir>/<GAME_ID>/translations/<script_stem>.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScriptTranslationFile {
    pub schema_version: u32,
    pub disc_id: String,
    pub script_id: usize,
    pub script_stem: String,
    pub entries: BTreeMap<usize, TranslationEntry>,
}

/// Compact runtime override map parsed from either a structured [`ScriptTranslationFile`]
/// or a minimal flat JSON map (`{ "12": "Translated line", "45": ["Choice A", "Choice B"] }`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScriptTranslationOverrides {
    /// Dialogue / Notice / ChapterTitle / Banner / Topic title single-string overrides (`insn_index -> text`).
    pub text_overrides: BTreeMap<usize, String>,
    /// Choice / JumpMenu / TopicMenu option list overrides (`insn_index -> (options, optional_cancel)`).
    pub option_overrides: BTreeMap<usize, (Vec<String>, Option<String>)>,
}

impl ScriptTranslationOverrides {
    /// Parses a translation JSON document in either structured [`ScriptTranslationFile`] format
    /// or compact flat `{ "<insn_index>": "..." | ["...", ...] }` format.
    pub fn from_json_str(json: &str) -> Result<Self> {
        let value: serde_json::Value = serde_json::from_str(json)?;
        let mut out = Self::default();

        if let Some(obj) = value.as_object() {
            if obj.contains_key("entries") {
                let parsed: ScriptTranslationFile = serde_json::from_value(value)?;
                for (insn_idx, entry) in parsed.entries {
                    if let Some(ref tr) = entry.translation {
                        if !tr.is_empty() {
                            out.text_overrides.insert(insn_idx, tr.clone());
                        }
                    }
                    let has_opt_tr = entry.options.iter().any(|s| !s.is_empty());
                    let cancel_tr = entry.cancel.filter(|s| !s.is_empty());
                    if has_opt_tr || cancel_tr.is_some() {
                        out.option_overrides
                            .insert(insn_idx, (entry.options, cancel_tr));
                    }
                }
                return Ok(out);
            }

            // Compact flat map: `"12": "Translated text"` or `"45": ["Choice 1", "Choice 2"]`
            for (k, v) in obj {
                let Ok(insn_idx) = k.parse::<usize>() else {
                    continue;
                };
                match v {
                    serde_json::Value::String(s) if !s.is_empty() => {
                        out.text_overrides.insert(insn_idx, s.clone());
                    }
                    serde_json::Value::Array(arr) => {
                        let opts: Vec<String> = arr
                            .iter()
                            .map(|el| el.as_str().unwrap_or_default().to_string())
                            .collect();
                        if opts.iter().any(|s| !s.is_empty()) {
                            out.option_overrides.insert(insn_idx, (opts, None));
                        }
                    }
                    serde_json::Value::Object(sub) => {
                        if let Some(tr) = sub
                            .get("translation")
                            .and_then(|x| x.as_str())
                            .filter(|s| !s.is_empty())
                        {
                            out.text_overrides.insert(insn_idx, tr.to_string());
                        }
                        if let Some(arr) = sub.get("options").and_then(|x| x.as_array()) {
                            let opts: Vec<String> = arr
                                .iter()
                                .map(|el| el.as_str().unwrap_or_default().to_string())
                                .collect();
                            let cancel = sub
                                .get("cancel")
                                .and_then(|x| x.as_str())
                                .filter(|s| !s.is_empty())
                                .map(str::to_string);
                            if opts.iter().any(|s| !s.is_empty()) || cancel.is_some() {
                                out.option_overrides.insert(insn_idx, (opts, cancel));
                            }
                        }
                    }
                    _ => {}
                }
            }
            return Ok(out);
        }

        Err(EngineError::Runtime(
            "translation JSON root must be a JSON object".into(),
        ))
    }

    pub fn is_empty(&self) -> bool {
        self.text_overrides.is_empty() && self.option_overrides.is_empty()
    }
}

/// Extracts all translatable instructions from an [`IrScript`] into a clean structured JSON template
/// preserving exact `.obj` instruction indices and inline ruby/control tags.
pub fn extract_translation_template(
    disc_id: &str,
    script_id: usize,
    script_stem: &str,
    ir: &IrScript,
) -> ScriptTranslationFile {
    let mut entries = BTreeMap::new();

    for insn in &ir.instructions {
        match &insn.op {
            IrOp::ShowDialogue {
                line, is_notice, ..
            } => {
                let ruby_tags = collect_ruby_tags(line);
                entries.insert(
                    insn.source_index,
                    TranslationEntry {
                        kind: if *is_notice {
                            TranslationEntryKind::Notice
                        } else {
                            TranslationEntryKind::Dialogue
                        },
                        speaker: line.speaker_name.clone(),
                        original: Some(line.raw.clone()),
                        translation: Some(String::new()),
                        original_options: Vec::new(),
                        options: Vec::new(),
                        original_cancel: None,
                        cancel: None,
                        ruby_tags,
                    },
                );
            }
            IrOp::AaaDialogue { line, .. } => {
                let ruby_tags = collect_ruby_tags(line);
                entries.insert(
                    insn.source_index,
                    TranslationEntry {
                        kind: TranslationEntryKind::Dialogue,
                        speaker: line.speaker_name.clone(),
                        original: Some(line.raw.clone()),
                        translation: Some(String::new()),
                        original_options: Vec::new(),
                        options: Vec::new(),
                        original_cancel: None,
                        cancel: None,
                        ruby_tags,
                    },
                );
            }
            IrOp::AaaChoiceOption { text, .. } if !text.is_empty() => {
                entries.insert(
                    insn.source_index,
                    TranslationEntry {
                        kind: TranslationEntryKind::Choice,
                        speaker: None,
                        original: Some(text.clone()),
                        translation: Some(String::new()),
                        original_options: Vec::new(),
                        options: Vec::new(),
                        original_cancel: None,
                        cancel: None,
                        ruby_tags: Vec::new(),
                    },
                );
            }
            IrOp::Choice {
                options,
                cancel_option,
                is_debug_menu,
            } => {
                let orig_opts: Vec<String> = options.iter().map(|o| o.text.clone()).collect();
                let empty_opts = vec![String::new(); orig_opts.len()];
                let orig_cancel = cancel_option.as_ref().map(|c| c.text.clone());
                let empty_cancel = orig_cancel.as_ref().map(|_| String::new());
                entries.insert(
                    insn.source_index,
                    TranslationEntry {
                        kind: if *is_debug_menu {
                            TranslationEntryKind::JumpMenu
                        } else {
                            TranslationEntryKind::Choice
                        },
                        speaker: None,
                        original: None,
                        translation: None,
                        original_options: orig_opts,
                        options: empty_opts,
                        original_cancel: orig_cancel,
                        cancel: empty_cancel,
                        ruby_tags: Vec::new(),
                    },
                );
            }
            IrOp::TimedChoice { options, .. } => {
                let orig_opts: Vec<String> = options.iter().map(|o| o.text.clone()).collect();
                let empty_opts = vec![String::new(); orig_opts.len()];
                entries.insert(
                    insn.source_index,
                    TranslationEntry {
                        kind: TranslationEntryKind::Choice,
                        speaker: None,
                        original: None,
                        translation: None,
                        original_options: orig_opts,
                        options: empty_opts,
                        original_cancel: None,
                        cancel: None,
                        ruby_tags: Vec::new(),
                    },
                );
            }
            IrOp::ActpediaUnlock { message, .. } if !message.is_empty() => {
                entries.insert(
                    insn.source_index,
                    TranslationEntry {
                        kind: TranslationEntryKind::Banner,
                        speaker: None,
                        original: Some(message.clone()),
                        translation: Some(String::new()),
                        original_options: Vec::new(),
                        options: Vec::new(),
                        original_cancel: None,
                        cancel: None,
                        ruby_tags: Vec::new(),
                    },
                );
            }
            IrOp::SetChapterTitle { title } if !title.is_empty() => {
                entries.insert(
                    insn.source_index,
                    TranslationEntry {
                        kind: TranslationEntryKind::ChapterTitle,
                        speaker: None,
                        original: Some(title.clone()),
                        translation: Some(String::new()),
                        original_options: Vec::new(),
                        options: Vec::new(),
                        original_cancel: None,
                        cancel: None,
                        ruby_tags: Vec::new(),
                    },
                );
            }
            IrOp::ShowBanner { text } if !text.is_empty() => {
                entries.insert(
                    insn.source_index,
                    TranslationEntry {
                        kind: TranslationEntryKind::Banner,
                        speaker: None,
                        original: Some(text.clone()),
                        translation: Some(String::new()),
                        original_options: Vec::new(),
                        options: Vec::new(),
                        original_cancel: None,
                        cancel: None,
                        ruby_tags: Vec::new(),
                    },
                );
            }
            IrOp::Portrait(PortraitOp::MotionPortrait {
                opcode: 803,
                operands: ObjOperands::ToradoraTopicMenu { title, options, .. },
                ..
            }) => {
                let orig_opts: Vec<String> = options.iter().map(|o| o.label.clone()).collect();
                let empty_opts = vec![String::new(); orig_opts.len()];
                entries.insert(
                    insn.source_index,
                    TranslationEntry {
                        kind: TranslationEntryKind::TopicMenu,
                        speaker: None,
                        original: Some(title.clone()),
                        translation: Some(String::new()),
                        original_options: orig_opts,
                        options: empty_opts,
                        original_cancel: None,
                        cancel: None,
                        ruby_tags: Vec::new(),
                    },
                );
            }
            IrOp::Sos2TopicMenu { groups } => {
                let mut orig_opts = Vec::new();
                for g in groups {
                    for o in &g.options {
                        orig_opts.push(o.label.clone());
                    }
                }
                let empty_opts = vec![String::new(); orig_opts.len()];
                let title = groups
                    .iter()
                    .map(|g| g.title.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ");
                entries.insert(
                    insn.source_index,
                    TranslationEntry {
                        kind: TranslationEntryKind::TopicMenu,
                        speaker: None,
                        original: (!title.is_empty()).then_some(title),
                        translation: Some(String::new()),
                        original_options: orig_opts,
                        options: empty_opts,
                        original_cancel: None,
                        cancel: None,
                        ruby_tags: Vec::new(),
                    },
                );
            }
            _ => {}
        }
    }

    ScriptTranslationFile {
        schema_version: 1,
        disc_id: format_disc_id(disc_id),
        script_id,
        script_stem: script_stem.to_string(),
        entries,
    }
}

/// Applies runtime translation overrides in-place onto a lowered [`IrScript`], returning the
/// number of instructions modified. Empty translation strings fall back to original text.
pub fn apply_translation_overrides(
    ir: &mut IrScript,
    overrides: &ScriptTranslationOverrides,
) -> usize {
    if overrides.is_empty() {
        return 0;
    }
    let mut applied = 0usize;
    for insn in &mut ir.instructions {
        let idx = insn.source_index;
        match &mut insn.op {
            IrOp::ShowDialogue { line, .. } | IrOp::AaaDialogue { line, .. } => {
                if let Some(tr) = overrides.text_overrides.get(&idx) {
                    if !tr.is_empty() {
                        *line = DialogueLine::parse(tr);
                        applied += 1;
                    }
                }
            }
            IrOp::AaaChoiceOption { text, .. } => {
                if let Some(tr) = overrides.text_overrides.get(&idx) {
                    if !tr.is_empty() {
                        *text = tr.clone();
                        applied += 1;
                    }
                }
            }
            IrOp::Choice {
                options,
                cancel_option,
                ..
            } => {
                let mut changed = false;
                if let Some((opt_trs, cancel_tr)) = overrides.option_overrides.get(&idx) {
                    for (opt, tr) in options.iter_mut().zip(opt_trs.iter()) {
                        if !tr.is_empty() {
                            opt.text = tr.clone();
                            changed = true;
                        }
                    }
                    if let (Some(cancel), Some(ctr)) = (cancel_option.as_mut(), cancel_tr) {
                        if !ctr.is_empty() {
                            cancel.text = ctr.clone();
                            changed = true;
                        }
                    }
                } else if let Some(tr) = overrides.text_overrides.get(&idx) {
                    // Convenience: single-string override splits on `\n` across options if needed
                    let parts: Vec<&str> = tr.split('\n').collect();
                    for (opt, part) in options.iter_mut().zip(parts.iter()) {
                        if !part.is_empty() {
                            opt.text = (*part).to_string();
                            changed = true;
                        }
                    }
                }
                if changed {
                    applied += 1;
                }
            }
            IrOp::Sos2TopicMenu { groups } => {
                let mut changed = false;
                if let Some(tr) = overrides.text_overrides.get(&idx) {
                    let titles: Vec<&str> = tr.split(" / ").collect();
                    for (g, t) in groups.iter_mut().zip(titles.iter()) {
                        if !t.is_empty() {
                            g.title = (*t).to_string();
                            changed = true;
                        }
                    }
                }
                if let Some((opt_trs, _)) = overrides.option_overrides.get(&idx) {
                    let mut cursor = 0usize;
                    for g in groups.iter_mut() {
                        for o in &mut g.options {
                            if let Some(tr) = opt_trs.get(cursor) {
                                if !tr.is_empty() {
                                    o.label = tr.clone();
                                    changed = true;
                                }
                            }
                            cursor += 1;
                        }
                    }
                }
                if changed {
                    applied += 1;
                }
            }
            IrOp::TimedChoice { options, .. } => {
                let mut changed = false;
                if let Some((opt_trs, _)) = overrides.option_overrides.get(&idx) {
                    for (opt, tr) in options.iter_mut().zip(opt_trs.iter()) {
                        if !tr.is_empty() {
                            opt.text = tr.clone();
                            changed = true;
                        }
                    }
                }
                if changed {
                    applied += 1;
                }
            }
            IrOp::ActpediaUnlock { message, .. } => {
                if let Some(tr) = overrides.text_overrides.get(&idx) {
                    if !tr.is_empty() {
                        *message = tr.clone();
                        applied += 1;
                    }
                }
            }
            IrOp::SetChapterTitle { title } => {
                if let Some(tr) = overrides.text_overrides.get(&idx) {
                    if !tr.is_empty() {
                        *title = tr.clone();
                        applied += 1;
                    }
                }
            }
            IrOp::ShowBanner { text } => {
                if let Some(tr) = overrides.text_overrides.get(&idx) {
                    if !tr.is_empty() {
                        *text = tr.clone();
                        applied += 1;
                    }
                }
            }
            IrOp::Portrait(PortraitOp::MotionPortrait {
                opcode: 803,
                operands:
                    ObjOperands::ToradoraTopicMenu {
                        title,
                        prompt,
                        options,
                        ..
                    },
                ..
            }) => {
                let mut changed = false;
                if let Some(tr) = overrides.text_overrides.get(&idx) {
                    if !tr.is_empty() {
                        *title = tr.clone();
                        changed = true;
                    }
                }
                if let Some((opt_trs, _)) = overrides.option_overrides.get(&idx) {
                    for (i, (opt, tr)) in options.iter_mut().zip(opt_trs.iter()).enumerate() {
                        if !tr.is_empty() {
                            opt.label = tr.clone();
                            if i == 0 {
                                *prompt = tr.clone();
                            }
                            changed = true;
                        }
                    }
                }
                if changed {
                    applied += 1;
                }
            }
            _ => {}
        }
    }
    applied
}

/// Locates an optional loose-file script translation JSON in the stacked override directories
/// (checking highest-priority directory first):
/// 1. `<override_dir>/<DISC_ID>/translations/<script_stem>.json` (both `NPJH-50568` and `NPJH50568`)
/// 2. `<override_dir>/translations/<script_stem>.json`
pub fn resolve_translation_override_file(
    override_dirs: &[PathBuf],
    disc_id: &str,
    script_stem: &str,
) -> Option<PathBuf> {
    let filename = format!("{script_stem}.json");
    let filename_low = filename.to_ascii_lowercase();
    let canonical = format_disc_id(disc_id);
    let compact = normalize_disc_id(disc_id);

    for dir in override_dirs.iter().rev() {
        let candidate_dirs = [
            dir.join(&canonical).join("translations"),
            dir.join(&compact).join("translations"),
            dir.join("translations"),
        ];
        for tdir in candidate_dirs {
            let direct = tdir.join(&filename);
            if direct.is_file() {
                return Some(direct);
            }
            if tdir.is_dir() {
                if let Ok(read_dir) = std::fs::read_dir(&tdir) {
                    for entry in read_dir.flatten() {
                        let p = entry.path();
                        if p.is_file()
                            && p.file_name()
                                .and_then(|s| s.to_str())
                                .is_some_and(|n| n.eq_ignore_ascii_case(&filename_low))
                        {
                            return Some(p);
                        }
                    }
                }
            }
        }
    }
    None
}

/// Validates inline ruby (`《base：reading》` and Toaru `¶base《reading》`), emphasis (`≪...≫`),
/// and extended angle tags (`<color=#RRGGBB>`, `<w=NNN>`, `<v=NNN>`) inside a translated string.
pub fn validate_inline_tags(text: &str) -> Vec<String> {
    let mut errors = Vec::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let (bidx, ch) = chars[i];
        match ch {
            '¶' => {
                // *Toaru Ensemble* `.ssb` ruby syntax: `¶base《reading》`
                let rest = &text[bidx + ch.len_utf8()..];
                if let Some(open_rel) = rest.find('《') {
                    let base = &rest[..open_rel];
                    let after_open = &rest[open_rel + '《'.len_utf8()..];
                    if let Some(close_rel) = after_open.find('》') {
                        let reading = &after_open[..close_rel];
                        if base.is_empty() || reading.is_empty() {
                            errors.push(format!(
                                "Toaru ruby tag ¶{base}《{reading}》 has empty base or reading"
                            ));
                        }
                        let after = bidx
                            + ch.len_utf8()
                            + open_rel
                            + '《'.len_utf8()
                            + close_rel
                            + '》'.len_utf8();
                        while i < chars.len() && chars[i].0 < after {
                            i += 1;
                        }
                        continue;
                    } else {
                        errors.push("unclosed Toaru ruby tag '¶...《' (missing '》')".into());
                    }
                }
            }
            '《' => {
                let rest = &text[bidx + ch.len_utf8()..];
                if let Some(close_rel) = rest.find('》') {
                    let inner = &rest[..close_rel];
                    if !inner.contains('：') && !inner.contains(':') {
                        errors.push(format!(
                            "ruby tag 《{inner}》 missing reading separator '：' or ':'"
                        ));
                    } else if let Some((base, read)) =
                        inner.split_once('：').or_else(|| inner.split_once(':'))
                    {
                        if base.is_empty() || read.is_empty() {
                            errors.push(format!("ruby tag 《{inner}》 has empty base or reading"));
                        }
                    }
                    let after = bidx + ch.len_utf8() + close_rel + '》'.len_utf8();
                    while i < chars.len() && chars[i].0 < after {
                        i += 1;
                    }
                    continue;
                } else {
                    errors.push("unclosed ruby tag '《' (missing '》')".into());
                }
            }
            '》' => {
                errors.push("unexpected closing ruby tag '》' without opening '《'".into());
            }
            '≪' => {
                let rest = &text[bidx + ch.len_utf8()..];
                if let Some(close_rel) = rest.find('≫') {
                    let after = bidx + ch.len_utf8() + close_rel + '≫'.len_utf8();
                    while i < chars.len() && chars[i].0 < after {
                        i += 1;
                    }
                    continue;
                } else {
                    errors.push("unclosed emphasis tag '≪' (missing '≫')".into());
                }
            }
            '≫' => {
                errors.push("unexpected closing emphasis tag '≫' without opening '≪'".into());
            }
            '<' => {
                let rest = &text[bidx + 1..];
                if let Some(close_rel) = rest.find('>') {
                    let inner = &rest[..close_rel];
                    if let Some((k, v)) = inner.split_once('=') {
                        let key = k.trim().to_ascii_lowercase();
                        let val = v.trim();
                        match key.as_str() {
                            "c" | "color" => {
                                let hex = val.trim_start_matches('#');
                                if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                                    errors.push(format!(
                                        "invalid color tag <{inner}> (expected #RRGGBB)"
                                    ));
                                }
                            }
                            "w" | "wait" | "pause" => {
                                if val.parse::<u32>().is_err() {
                                    errors.push(format!(
                                        "invalid pause tag <{inner}> (expected unsigned ms)"
                                    ));
                                }
                            }
                            "v" | "voice" if val.parse::<i32>().is_err() => {
                                errors.push(format!(
                                    "invalid voice tag <{inner}> (expected integer voice ID)"
                                ));
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    errors
}

/// Validation report for a single script translation JSON file against its target [`IrScript`].
#[derive(Debug, Clone, Default)]
pub struct ScriptTranslationCheck {
    pub total_translatable: usize,
    pub translated_entries: usize,
    pub ruby_entries_preserved: usize,
    pub errors: Vec<String>,
}

/// Validates a translation JSON string against a disc's real [`IrScript`], checking instruction
/// index bounds, instruction kind compatibility, choice option counts, and inline tag syntax.
pub fn verify_script_translation(ir: &IrScript, raw_json: &str) -> ScriptTranslationCheck {
    let mut check = ScriptTranslationCheck::default();
    let template = extract_translation_template(
        "CHECK",
        ir.script_id.unwrap_or(0),
        ir.name.as_deref().unwrap_or(""),
        ir,
    );
    check.total_translatable = template.entries.len();

    let overrides = match ScriptTranslationOverrides::from_json_str(raw_json) {
        Ok(o) => o,
        Err(err) => {
            check.errors.push(format!("JSON parse error: {err}"));
            return check;
        }
    };

    let mut seen_translated = std::collections::BTreeSet::new();

    for (&insn_idx, tr) in &overrides.text_overrides {
        let Some(expected) = template.entries.get(&insn_idx) else {
            check.errors.push(format!(
                "insn #{insn_idx}: not a translatable instruction in script"
            ));
            continue;
        };
        if matches!(
            expected.kind,
            TranslationEntryKind::Choice | TranslationEntryKind::JumpMenu
        ) {
            // Allowed only if newline-split matches option count
            let parts = tr.split('\n').count();
            if parts > expected.original_options.len() {
                check.errors.push(format!(
                    "insn #{insn_idx}: choice override has {parts} lines but script has {} options",
                    expected.original_options.len()
                ));
            }
        }
        for tag_err in validate_inline_tags(tr) {
            check.errors.push(format!("insn #{insn_idx}: {tag_err}"));
        }
        if !expected.ruby_tags.is_empty() && DialogueLine::parse(tr).has_ruby() {
            check.ruby_entries_preserved += 1;
        }
        seen_translated.insert(insn_idx);
    }

    for (&insn_idx, (opts, cancel)) in &overrides.option_overrides {
        let Some(expected) = template.entries.get(&insn_idx) else {
            check.errors.push(format!(
                "insn #{insn_idx}: not a translatable instruction in script"
            ));
            continue;
        };
        if !matches!(
            expected.kind,
            TranslationEntryKind::Choice
                | TranslationEntryKind::JumpMenu
                | TranslationEntryKind::TopicMenu
        ) {
            check.errors.push(format!(
                "insn #{insn_idx}: array options override applied to non-choice {:?}",
                expected.kind
            ));
            continue;
        }
        if opts.len() > expected.original_options.len() {
            check.errors.push(format!(
                "insn #{insn_idx}: {} translated options exceed script's {} options",
                opts.len(),
                expected.original_options.len()
            ));
        }
        for (oi, opt_text) in opts.iter().enumerate() {
            for tag_err in validate_inline_tags(opt_text) {
                check
                    .errors
                    .push(format!("insn #{insn_idx} option[{oi}]: {tag_err}"));
            }
        }
        if let Some(c) = cancel {
            if expected.original_cancel.is_none() {
                check.errors.push(format!(
                    "insn #{insn_idx}: cancel translation provided but script has no cancel option"
                ));
            }
            for tag_err in validate_inline_tags(c) {
                check
                    .errors
                    .push(format!("insn #{insn_idx} cancel: {tag_err}"));
            }
        }
        seen_translated.insert(insn_idx);
    }

    check.translated_entries = seen_translated.len();
    check
}

/// Locates the directory containing `*.json` script translation files given a user path
/// (accepting `<dir>` directly, `<dir>/<DISC_ID>/translations`, or `<dir>/translations`).
pub fn resolve_translation_dir(base: &Path, disc_id: &str) -> PathBuf {
    let canonical = format_disc_id(disc_id);
    let compact = normalize_disc_id(disc_id);
    for cand in [
        base.join(&canonical).join("translations"),
        base.join(&compact).join("translations"),
        base.join("translations"),
    ] {
        if cand.is_dir() {
            return cand;
        }
    }
    base.to_path_buf()
}

fn collect_ruby_tags(line: &DialogueLine) -> Vec<String> {
    line.segments
        .iter()
        .filter_map(|seg| match seg {
            TextSegment::Ruby { base, reading } => Some(format!("《{base}：{reading}》")),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogw_script::{build_synthetic_obj, ObjScript};
    use ogw_vfs::EngineGeneration;

    fn utf16_prefixed(s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut out = Vec::with_capacity(4 + units.len() * 2);
        out.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out
    }

    fn build_sample_ir() -> IrScript {
        let mut title = utf16_prefixed("プロローグ");
        title.extend_from_slice(&0u32.to_le_bytes());

        let mut msg = vec![0u8];
        msg.extend_from_slice(&(-1i16).to_le_bytes());
        msg.extend_from_slice(&(-1i16).to_le_bytes());
        msg.extend_from_slice(&utf16_prefixed(
            "桐乃「《人生相談：じんせいそうだん》があるの」",
        ));

        let mut choice = Vec::new();
        choice.extend_from_slice(&2u32.to_le_bytes());
        choice.extend_from_slice(&3u32.to_le_bytes());
        choice.extend_from_slice(&utf16_prefixed("話を聞く"));
        choice.extend_from_slice(&0u32.to_le_bytes());
        choice.extend_from_slice(&3u32.to_le_bytes());
        choice.extend_from_slice(&utf16_prefixed("断る"));
        choice.extend_from_slice(&0u32.to_le_bytes());

        let obj_bytes = build_synthetic_obj(
            "2012/01/01 00:00:00",
            &[(700, &title), (100, &msg), (103, &choice), (705, &[0u8; 4])],
        );
        let obj = ObjScript::parse(&obj_bytes, EngineGeneration::Gen2_1).unwrap();
        IrScript::lower(&obj, Some(1), Some("AKYO_0000A".into()))
    }

    #[test]
    fn dumps_applies_and_verifies_structured_and_flat_translation_overrides() {
        let mut ir = build_sample_ir();
        let mut tpl = extract_translation_template("NPJH-50568", 1, "AKYO_0000A", &ir);
        assert_eq!(tpl.entries.len(), 3);
        assert_eq!(
            tpl.entries[&1].ruby_tags,
            vec!["《人生相談：じんせいそうだん》".to_string()]
        );

        // Fill in English translations preserving ruby tags
        tpl.entries.get_mut(&0).unwrap().translation = Some("Prologue".into());
        tpl.entries.get_mut(&1).unwrap().translation =
            Some("Kirino「I have a 《life consultation：jinsei soudan》 for you.」".into());
        tpl.entries.get_mut(&2).unwrap().options = vec!["Listen to her".into(), "Refuse".into()];

        let json = serde_json::to_string_pretty(&tpl).unwrap();
        let check = verify_script_translation(&ir, &json);
        assert!(check.errors.is_empty(), "errors: {:?}", check.errors);
        assert_eq!(check.total_translatable, 3);
        assert_eq!(check.translated_entries, 3);
        assert_eq!(check.ruby_entries_preserved, 1);

        let overrides = ScriptTranslationOverrides::from_json_str(&json).unwrap();
        let applied = apply_translation_overrides(&mut ir, &overrides);
        assert_eq!(applied, 3);

        match &ir.instructions[0].op {
            IrOp::SetChapterTitle { title } => assert_eq!(title, "Prologue"),
            other => panic!("unexpected op: {other:?}"),
        }
        match &ir.instructions[1].op {
            IrOp::ShowDialogue { line, .. } => {
                assert_eq!(line.speaker_name.as_deref(), Some("Kirino"));
                assert!(line.has_ruby());
                assert!(line
                    .plain_text()
                    .contains("life consultation(jinsei soudan)"));
            }
            other => panic!("unexpected op: {other:?}"),
        }
        match &ir.instructions[2].op {
            IrOp::Choice { options, .. } => {
                assert_eq!(options[0].text, "Listen to her");
                assert_eq!(options[1].text, "Refuse");
            }
            other => panic!("unexpected op: {other:?}"),
        }

        // Also test flat map syntax + invalid ruby tag detection
        let bad_flat = r#"{ "1": "Unclosed 《ruby without colon》", "999": "Bad index" }"#;
        let bad_check = verify_script_translation(&build_sample_ir(), bad_flat);
        assert_eq!(bad_check.errors.len(), 2);
    }

    #[test]
    fn resolves_loose_translation_file_by_game_id_precedence() {
        let base = std::env::temp_dir().join(format!(
            "ogw_trans_override_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let low = base.join("low");
        let high = base.join("high");
        std::fs::create_dir_all(low.join("translations")).unwrap();
        std::fs::create_dir_all(high.join("NPJH-50568/translations")).unwrap();
        std::fs::write(low.join("translations/AKYO_0000A.json"), "{}").unwrap();
        std::fs::write(high.join("NPJH-50568/translations/AKYO_0000A.json"), "{}").unwrap();

        let found =
            resolve_translation_override_file(&[low, high.clone()], "NPJH50568", "AKYO_0000A");
        assert_eq!(
            found.as_deref(),
            Some(
                high.join("NPJH-50568/translations/AKYO_0000A.json")
                    .as_path()
            )
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn validates_toaru_ruby_and_translates_timed_choice_and_actpedia() {
        assert!(validate_inline_tags("これは¶空間移動《テレポート》だ").is_empty());
        assert!(!validate_inline_tags("¶《テレポート》").is_empty());
        assert!(!validate_inline_tags("¶空間移動《unclosed").is_empty());

        use ogw_script::{ChoiceOption, IrInstruction};
        let mut ir = IrScript {
            script_id: Some(0),
            name: Some("TEST".into()),
            generation: ogw_vfs::EngineGeneration::Gen2_2,
            compile_timestamp: String::new(),
            instructions: vec![
                IrInstruction {
                    source_index: 1,
                    opcode: 709,
                    op: IrOp::ActpediaUnlock {
                        ap_id: 1,
                        update_level: 1,
                        message: "九澄博士の情報が登録されました。".into(),
                    },
                },
                IrInstruction {
                    source_index: 2,
                    opcode: 1006,
                    op: IrOp::TimedChoice {
                        default_flag: -1,
                        timeout_ms: 6000,
                        options: vec![
                            ChoiceOption {
                                target_insn: 3,
                                text: "見に行く".into(),
                                condition: None,
                            },
                            ChoiceOption {
                                target_insn: 4,
                                text: "逃げる".into(),
                                condition: None,
                            },
                        ],
                    },
                },
            ],
        };

        let tpl = extract_translation_template("ULJM-06305", 0, "TEST", &ir);
        assert_eq!(tpl.entries.len(), 2);
        assert_eq!(tpl.entries[&1].kind, TranslationEntryKind::Banner);
        assert_eq!(tpl.entries[&2].kind, TranslationEntryKind::Choice);

        let patch = r#"{
            "1": "Hiroshi Kuzumi added to Actpedia.",
            "2": ["Go look", "Run away"]
        }"#;
        let check = verify_script_translation(&ir, patch);
        assert!(check.errors.is_empty());
        assert_eq!(check.translated_entries, 2);

        let ov = ScriptTranslationOverrides::from_json_str(patch).unwrap();
        let applied = apply_translation_overrides(&mut ir, &ov);
        assert_eq!(applied, 2);
        match &ir.instructions[0].op {
            IrOp::ActpediaUnlock { message, .. } => {
                assert_eq!(message, "Hiroshi Kuzumi added to Actpedia.");
            }
            _ => panic!("expected ActpediaUnlock"),
        }
        match &ir.instructions[1].op {
            IrOp::TimedChoice { options, .. } => {
                assert_eq!(options[0].text, "Go look");
                assert_eq!(options[1].text, "Run away");
            }
            _ => panic!("expected TimedChoice"),
        }
    }
}
