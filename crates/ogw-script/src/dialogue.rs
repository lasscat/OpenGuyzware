use serde::{Deserialize, Serialize};

/// A single parsed token inside a Guyzware dialogue string.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum TextSegment {
    /// Plain printable text run.
    Text(String),
    /// Explicit line break (`＿` U+FF3F, `_` U+005F, or `\n`).
    LineBreak,
    /// Inline ruby / furigana annotation (`《base：reading》`).
    Ruby { base: String, reading: String },
    /// Wait/pause control cue (inline or trailing auto-advance timer).
    Pause { ms: u32 },
    /// Voice synchronization marker inside text (when present).
    VoiceSync { voice_id: i32 },
    /// Text color change tag (when present in scripts or fan patches).
    Color { code: String },
    /// Highlighted UI/system emphasis tag (`≪...≫` or `【...】`).
    Tag { kind: String, content: String },
}

/// Structured representation of a parsed dialogue line.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DialogueLine {
    /// Optional inline speaker name extracted from `<Speaker>「...」` / `<Speaker>『...』` / `<Speaker>（...）`.
    pub speaker_name: Option<String>,
    /// Ordered sequence of text and inline control segments.
    pub segments: Vec<TextSegment>,
    /// Raw unmodified UTF-8 text decoded from the `.obj` UTF-16LE buffer.
    pub raw: String,
}

impl DialogueLine {
    /// Parses a Guyzware dialogue string into speaker prefix + structured inline control segments.
    ///
    /// Recognized inline control codes:
    /// - `＿` (U+FF3F) and `\n`: explicit line break (`_`, U+005F is treated as line break unless part of an ASCII identifier like `VL_WAKAME`).
    /// - `《base：reading》` (or `《base:reading》`): ruby / furigana annotation.
    /// - `≪text≫`: system highlight tag (used in `envpsp.dat` / system notices).
    /// - `<w=NNN>` / `<color=...>` / `<v=NNN>`: extended inline pause/color/voice-sync tags.
    pub fn parse(raw: &str) -> Self {
        let (speaker_name, body) = extract_speaker_prefix(raw);
        let segments = parse_segments(body);
        Self {
            speaker_name,
            segments,
            raw: raw.to_string(),
        }
    }

    /// Renders a clean plain-text representation (converting line breaks to `\n` and keeping ruby base text).
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        if let Some(ref spk) = self.speaker_name {
            out.push_str(spk);
        }
        for seg in &self.segments {
            match seg {
                TextSegment::Text(t) => out.push_str(t),
                TextSegment::LineBreak => out.push('\n'),
                TextSegment::Ruby { base, reading } => {
                    out.push_str(base);
                    out.push('(');
                    out.push_str(reading);
                    out.push(')');
                }
                TextSegment::Tag { content, .. } => out.push_str(content),
                TextSegment::Pause { .. }
                | TextSegment::VoiceSync { .. }
                | TextSegment::Color { .. } => {}
            }
        }
        out
    }

    /// Returns true if the line contains at least one ruby/furigana segment.
    pub fn has_ruby(&self) -> bool {
        self.segments
            .iter()
            .any(|s| matches!(s, TextSegment::Ruby { .. }))
    }
}

/// Extracts an optional leading speaker prefix like `桐乃「...」`, `きりりん「...」`, or `竜児（...）`.
/// Keeps the opening quotation mark inside the returned body so rendering preserves quotes.
fn extract_speaker_prefix(raw: &str) -> (Option<String>, &str) {
    let mut quote_pos = None;
    let mut char_count = 0usize;

    for (idx, ch) in raw.char_indices() {
        if matches!(ch, '「' | '『' | '（') {
            if idx > 0 && char_count <= 16 {
                quote_pos = Some(idx);
            }
            break;
        }
        // Stop scanning if we hit sentence punctuation or whitespace that disqualifies a speaker tag.
        if matches!(ch, '。' | '、' | '！' | '？' | '＿' | '\n' | '\r' | '《') {
            break;
        }
        char_count += 1;
        if char_count > 16 {
            break;
        }
    }

    if let Some(pos) = quote_pos {
        let prefix = raw[..pos].trim();
        if !prefix.is_empty() {
            return (Some(prefix.to_string()), &raw[pos..]);
        }
    }
    (None, raw)
}

fn parse_segments(input: &str) -> Vec<TextSegment> {
    let mut segments = Vec::new();
    let mut buf = String::new();
    let chars: Vec<(usize, char)> = input.char_indices().collect();
    let mut i = 0usize;

    let flush_buf = |buf: &mut String, segments: &mut Vec<TextSegment>| {
        if !buf.is_empty() {
            segments.push(TextSegment::Text(std::mem::take(buf)));
        }
    };

    while i < chars.len() {
        let (byte_idx, ch) = chars[i];

        // 1. Explicit full-width underscore or newline line break
        if ch == '＿' || ch == '\n' {
            flush_buf(&mut buf, &mut segments);
            segments.push(TextSegment::LineBreak);
            i += 1;
            continue;
        }
        if ch == '\r' {
            i += 1;
            continue;
        }

        // 2. Half-width underscore: line break unless sandwiched between ASCII alphanumerics
        // (so identifiers like `VL_TAKASU_STICK` or `OIP_OP` stay intact while `...。_インストール...` splits).
        if ch == '_' {
            let prev_ascii_alnum = i > 0 && chars[i - 1].1.is_ascii_alphanumeric();
            let next_ascii_alnum = i + 1 < chars.len() && chars[i + 1].1.is_ascii_alphanumeric();
            if !(prev_ascii_alnum && next_ascii_alnum) {
                flush_buf(&mut buf, &mut segments);
                segments.push(TextSegment::LineBreak);
                i += 1;
                continue;
            }
        }

        // 3. Ruby / furigana: `《base：reading》` or `《base:reading》`
        if ch == '《' {
            if let Some(close_rel) = input[byte_idx + ch.len_utf8()..].find('》') {
                let inner_start = byte_idx + ch.len_utf8();
                let inner_end = inner_start + close_rel;
                let inner = &input[inner_start..inner_end];
                if let Some((base, reading)) =
                    inner.split_once('：').or_else(|| inner.split_once(':'))
                {
                    flush_buf(&mut buf, &mut segments);
                    segments.push(TextSegment::Ruby {
                        base: base.to_string(),
                        reading: reading.to_string(),
                    });
                    let after_close = inner_end + '》'.len_utf8();
                    while i < chars.len() && chars[i].0 < after_close {
                        i += 1;
                    }
                    continue;
                }
            }
        }

        // 4. Emphasis / UI tags: `≪...≫`
        if ch == '≪' {
            if let Some(close_rel) = input[byte_idx + ch.len_utf8()..].find('≫') {
                let inner_start = byte_idx + ch.len_utf8();
                let inner_end = inner_start + close_rel;
                let inner = &input[inner_start..inner_end];
                flush_buf(&mut buf, &mut segments);
                segments.push(TextSegment::Tag {
                    kind: "emphasis".to_string(),
                    content: inner.to_string(),
                });
                let after_close = inner_end + '≫'.len_utf8();
                while i < chars.len() && chars[i].0 < after_close {
                    i += 1;
                }
                continue;
            }
        }

        // 5. Optional extended inline control tags `<w=500>`, `<color=#RRGGBB>`, `<v=123>`
        if ch == '<' {
            if let Some(close_rel) = input[byte_idx + 1..].find('>') {
                let inner = &input[byte_idx + 1..byte_idx + 1 + close_rel];
                if let Some(seg) = parse_angle_tag(inner) {
                    flush_buf(&mut buf, &mut segments);
                    segments.push(seg);
                    let after_close = byte_idx + 1 + close_rel + 1;
                    while i < chars.len() && chars[i].0 < after_close {
                        i += 1;
                    }
                    continue;
                }
            }
        }

        buf.push(ch);
        i += 1;
    }

    flush_buf(&mut buf, &mut segments);
    segments
}

fn parse_angle_tag(inner: &str) -> Option<TextSegment> {
    let (k, v) = inner.split_once('=')?;
    match k.trim().to_ascii_lowercase().as_str() {
        "w" | "wait" | "pause" => v
            .trim()
            .parse::<u32>()
            .ok()
            .map(|ms| TextSegment::Pause { ms }),
        "c" | "color" => Some(TextSegment::Color {
            code: v.trim().to_string(),
        }),
        "v" | "voice" => v
            .trim()
            .parse::<i32>()
            .ok()
            .map(|voice_id| TextSegment::VoiceSync { voice_id }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_speaker_ruby_and_line_breaks() {
        let line = DialogueLine::parse("きりりん「ようこそ《稀人：まれびと》よ＿次へ」");
        assert_eq!(line.speaker_name.as_deref(), Some("きりりん"));
        assert!(line.has_ruby());
        assert_eq!(
            line.segments,
            vec![
                TextSegment::Text("「ようこそ".into()),
                TextSegment::Ruby {
                    base: "稀人".into(),
                    reading: "まれびと".into(),
                },
                TextSegment::Text("よ".into()),
                TextSegment::LineBreak,
                TextSegment::Text("次へ」".into()),
            ]
        );
        assert_eq!(
            line.plain_text(),
            "きりりん「ようこそ稀人(まれびと)よ\n次へ」"
        );
    }

    #[test]
    fn preserves_ascii_underscores_but_splits_ui_underscores() {
        let id_line = DialogueLine::parse("VL_TAKASU_STICK ＯＮ");
        assert_eq!(id_line.speaker_name, None);
        assert_eq!(
            id_line.segments,
            vec![TextSegment::Text("VL_TAKASU_STICK ＯＮ".into())]
        );

        let ui_line = DialogueLine::parse("設定を≪OFF≫に_変更しました<w=250><color=#FF0000>");
        assert_eq!(
            ui_line.segments,
            vec![
                TextSegment::Text("設定を".into()),
                TextSegment::Tag {
                    kind: "emphasis".into(),
                    content: "OFF".into(),
                },
                TextSegment::Text("に".into()),
                TextSegment::LineBreak,
                TextSegment::Text("変更しました".into()),
                TextSegment::Pause { ms: 250 },
                TextSegment::Color {
                    code: "#FF0000".into(),
                },
            ]
        );
    }
}
