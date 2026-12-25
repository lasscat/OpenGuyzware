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

/// Extracts an optional leading speaker prefix like `桐乃「...」`, `きりりん「...」`, `竜児（...）`,
/// or community fan-translation styles (`Kirino「...」`, `Kirino: "..."`).
/// Keeps the opening quotation mark inside the returned body so rendering preserves quotes.
fn extract_speaker_prefix(raw: &str) -> (Option<String>, &str) {
    let mut quote_pos = None;
    let mut quote_ch = '\0';
    let mut char_count = 0usize;
    let mut has_ascii_alpha = false;

    for (idx, ch) in raw.char_indices() {
        if matches!(ch, '「' | '『' | '（') {
            let max_len = if ch == '『' {
                6
            } else if has_ascii_alpha {
                28
            } else {
                16
            };
            if idx > 0 && char_count <= max_len {
                quote_pos = Some(idx);
                quote_ch = ch;
            }
            break;
        }
        // Support English fan-translation `Speaker: "..."` / `Speaker: “...”` / `Speaker: 「...」`
        if ch == ':' && idx > 0 && char_count <= 24 && has_ascii_alpha {
            let after_colon = &raw[idx + 1..];
            let trimmed_start = after_colon.trim_start_matches([' ', '\t']);
            if trimmed_start.starts_with('"')
                || trimmed_start.starts_with('“')
                || trimmed_start.starts_with('「')
                || trimmed_start.starts_with('『')
            {
                let prefix = raw[..idx].trim();
                let valid_speaker = !prefix.is_empty()
                    && prefix.chars().next().is_some_and(|c| c.is_alphanumeric())
                    && !prefix
                        .chars()
                        .any(|c| matches!(c, '.' | ',' | '!' | '?' | ';' | '"' | '“'));
                if valid_speaker {
                    return (Some(prefix.to_string()), trimmed_start);
                }
            }
            break;
        }
        // Stop scanning if we hit sentence punctuation, control tags, or line breaks that disqualify a speaker tag.
        if matches!(
            ch,
            '。' | '、' | '！' | '？' | '＿' | '\n' | '\r' | '《' | '≪' | '¶'
        ) || (has_ascii_alpha && matches!(ch, '.' | '!' | '?' | ',' | ';'))
        {
            break;
        }
        if ch.is_ascii_alphabetic() {
            has_ascii_alpha = true;
        }
        char_count += 1;
        if char_count > 28 {
            break;
        }
    }

    if let Some(pos) = quote_pos {
        let prefix = raw[..pos].trim();
        // Guard against narrative clauses before `『...』` (e.g. `彼女は『...』` or `俺たち『...』`).
        let looks_like_clause_before_double_quote = quote_ch == '『'
            && prefix.chars().any(|c| {
                matches!(
                    c,
                    'を' | 'が' | 'は' | 'に' | 'で' | 'と' | 'も' | 'の' | 'へ' | 'や' | 'て'
                )
            });
        if !prefix.is_empty() && !looks_like_clause_before_double_quote {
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

        // 3. Toaru Ensemble ruby / furigana: `¶base《reading》`
        if ch == '¶' {
            if let Some((base, reading, consumed_bytes)) = parse_toaru_ruby(&input[byte_idx..]) {
                flush_buf(&mut buf, &mut segments);
                segments.push(TextSegment::Ruby { base, reading });
                let after_close = byte_idx + consumed_bytes;
                while i < chars.len() && chars[i].0 < after_close {
                    i += 1;
                }
                continue;
            }
        }

        // 4. PS3 Gen 3.0 inline ruby markup: `《RUBY》base《RT》reading《/RUBY》`
        // (U+300A / U+300B; also tolerates optional attributes like `《RT COLOR=#FFFFFF》`).
        if ch == '《' {
            if let Some((base, reading, consumed_bytes)) = parse_ps3_ruby(&input[byte_idx..]) {
                flush_buf(&mut buf, &mut segments);
                segments.push(TextSegment::Ruby { base, reading });
                let after_close = byte_idx + consumed_bytes;
                while i < chars.len() && chars[i].0 < after_close {
                    i += 1;
                }
                continue;
            }
        }

        // 5. Ruby / furigana: `《base：reading》` or `《base:reading》`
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

        // 4. Haganai inline ruby markup: `≪RUBY≫base≪RT COLOR=#FFFFFF≫reading≪/RUBY≫`
        // (supports plain `≪RT≫` or any `≪RT ...≫` attributes, case-insensitive).
        if ch == '≪' {
            let rest = &input[byte_idx..];
            if let Some(ruby_end_rel) = parse_haganai_ruby(rest) {
                let (base, reading, consumed_bytes) = ruby_end_rel;
                flush_buf(&mut buf, &mut segments);
                segments.push(TextSegment::Ruby { base, reading });
                let after_close = byte_idx + consumed_bytes;
                while i < chars.len() && chars[i].0 < after_close {
                    i += 1;
                }
                continue;
            }
        }

        // 5. Emphasis / UI tags: `≪...≫`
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

fn parse_toaru_ruby(s: &str) -> Option<(String, String, usize)> {
    const MARKER: &str = "¶";
    if !s.starts_with(MARKER) {
        return None;
    }
    let after_marker = &s[MARKER.len()..];
    let open_rel = after_marker.find('《')?;
    let base = &after_marker[..open_rel];
    // Reject implausibly long or multiline base spans so stray `¶` stays plain text.
    if base.is_empty()
        || base.chars().count() > 24
        || base.contains('\n')
        || base.contains('》')
        || base.contains('¶')
    {
        return None;
    }
    let after_open = &after_marker[open_rel + '《'.len_utf8()..];
    let close_rel = after_open.find('》')?;
    let reading = &after_open[..close_rel];
    if reading.is_empty() || reading.contains(':') || reading.contains('：') {
        return None;
    }
    let consumed = MARKER.len() + open_rel + '《'.len_utf8() + close_rel + '》'.len_utf8();
    Some((base.to_string(), reading.to_string(), consumed))
}

/// Strips trailing *Toaru Ensemble* wait markers (`▼` page/click wait, `◆` forced wait)
/// without mutating Gen 1.0–2.1 `DialogueLine::parse` semantics.
pub fn strip_toaru_wait_markers(raw: &str) -> (&str, Option<char>) {
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    if let Some(rest) = trimmed.strip_suffix('▼') {
        (rest, Some('▼'))
    } else if let Some(rest) = trimmed.strip_suffix('◆') {
        (rest, Some('◆'))
    } else {
        (raw, None)
    }
}

fn parse_ps3_ruby(s: &str) -> Option<(String, String, usize)> {
    const OPEN: &str = "《RUBY》";
    const CLOSE: &str = "《/RUBY》";
    if !s.starts_with(OPEN) {
        return None;
    }
    let after_open = &s[OPEN.len()..];
    let close_rel = after_open.find(CLOSE)?;
    let inner = &after_open[..close_rel];
    let rt_start = inner.find("《RT")?;
    let rt_tail = &inner[rt_start..];
    let rt_end_rel = rt_tail.find('》')?;
    let rt_header = &rt_tail["《RT".len()..rt_end_rel];
    if !rt_header.is_empty() && !rt_header.starts_with(' ') && !rt_header.starts_with('\t') {
        return None;
    }
    let base = &inner[..rt_start];
    let reading = &rt_tail[rt_end_rel + '》'.len_utf8()..];
    let consumed = OPEN.len() + close_rel + CLOSE.len();
    Some((base.to_string(), reading.to_string(), consumed))
}

fn parse_haganai_ruby(s: &str) -> Option<(String, String, usize)> {
    const OPEN: &str = "≪RUBY≫";
    const CLOSE: &str = "≪/RUBY≫";
    if !s.starts_with(OPEN) {
        return None;
    }
    let after_open = &s[OPEN.len()..];
    let close_rel = after_open.find(CLOSE)?;
    let inner = &after_open[..close_rel];
    // Locate `≪RT≫` or `≪RT ...≫` inside inner
    let rt_start = inner.find("≪RT")?;
    let rt_tail = &inner[rt_start..];
    let rt_end_rel = rt_tail.find('≫')?;
    // Ensure the tag is exactly `≪RT≫` or `≪RT <attrs>≫` (not `≪RTFOO≫`).
    let rt_header = &rt_tail["≪RT".len()..rt_end_rel];
    if !rt_header.is_empty() && !rt_header.starts_with(' ') && !rt_header.starts_with('\t') {
        return None;
    }
    let base = &inner[..rt_start];
    let reading = &rt_tail[rt_end_rel + '≫'.len_utf8()..];
    let consumed = OPEN.len() + close_rel + CLOSE.len();
    Some((base.to_string(), reading.to_string(), consumed))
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

    #[test]
    fn parses_haganai_inline_ruby_markup() {
        let line = DialogueLine::parse(
            "そんな楽園を俺たち『≪RUBY≫隣人部≪RT COLOR=#FFFFFF≫りんじんぶ≪/RUBY≫』と≪RUBY≫無知蒙昧≪RT COLOR=#FF8800≫むちもうまい≪/RUBY≫と≪RUBY≫漢字≪RT≫かんじ≪/RUBY≫",
        );
        assert!(line.has_ruby());
        assert_eq!(line.speaker_name, None);
        assert_eq!(
            line.segments,
            vec![
                TextSegment::Text("そんな楽園を俺たち『".into()),
                TextSegment::Ruby {
                    base: "隣人部".into(),
                    reading: "りんじんぶ".into(),
                },
                TextSegment::Text("』と".into()),
                TextSegment::Ruby {
                    base: "無知蒙昧".into(),
                    reading: "むちもうまい".into(),
                },
                TextSegment::Text("と".into()),
                TextSegment::Ruby {
                    base: "漢字".into(),
                    reading: "かんじ".into(),
                },
            ]
        );
        assert_eq!(
            line.plain_text(),
            "そんな楽園を俺たち『隣人部(りんじんぶ)』と無知蒙昧(むちもうまい)と漢字(かんじ)"
        );
    }

    #[test]
    fn speaker_prefix_stops_at_tags_and_rejects_prose_before_double_quotes() {
        // Inline emphasis tag `≪...≫` before quote must not become a speaker prefix.
        let emp = DialogueLine::parse("≪注意≫「テスト」");
        assert_eq!(emp.speaker_name, None);
        // Toaru ruby marker `¶` before quote must not become a speaker prefix.
        let ruby = DialogueLine::parse("¶単語《たんご》「テスト」");
        assert_eq!(ruby.speaker_name, None);
        // Narrative prose with punctuation or particle before `『` is not a speaker.
        let prose_particle = DialogueLine::parse("彼は『テスト』と言った");
        assert_eq!(prose_particle.speaker_name, None);
        let prose_long = DialogueLine::parse("あいうえおかきく『テスト』");
        assert_eq!(prose_long.speaker_name, None);
        // Short clean speaker tag before `『` still parses cleanly.
        let valid_double = DialogueLine::parse("主人公『了解』");
        assert_eq!(valid_double.speaker_name.as_deref(), Some("主人公"));
    }

    #[test]
    fn parses_toaru_ruby_and_strips_wait_markers() {
        let (body, marker) =
            strip_toaru_wait_markers("「ここはわたくしの¶接吻《ベーゼ》で現実に――」▼");
        assert_eq!(marker, Some('▼'));
        let line = DialogueLine::parse(body);
        assert!(line.has_ruby());
        assert_eq!(
            line.segments,
            vec![
                TextSegment::Text("「ここはわたくしの".into()),
                TextSegment::Ruby {
                    base: "接吻".into(),
                    reading: "ベーゼ".into(),
                },
                TextSegment::Text("で現実に――」".into()),
            ]
        );
        assert_eq!(strip_toaru_wait_markers("次へ◆"), ("次へ", Some('◆')));
        assert_eq!(strip_toaru_wait_markers("通常"), ("通常", None));
    }

    #[test]
    fn parses_ps3_double_angle_ruby_markup() {
        let line = DialogueLine::parse(
            "桐乃「《RUBY》妹《RT》いもうと《/RUBY》と《RUBY》人生相談《RT》じんせいそうだん《/RUBY》よ！」",
        );
        assert_eq!(line.speaker_name.as_deref(), Some("桐乃"));
        assert!(line.has_ruby());
        assert_eq!(
            line.segments,
            vec![
                TextSegment::Text("「".into()),
                TextSegment::Ruby {
                    base: "妹".into(),
                    reading: "いもうと".into(),
                },
                TextSegment::Text("と".into()),
                TextSegment::Ruby {
                    base: "人生相談".into(),
                    reading: "じんせいそうだん".into(),
                },
                TextSegment::Text("よ！」".into()),
            ]
        );
        assert_eq!(
            line.plain_text(),
            "桐乃「妹(いもうと)と人生相談(じんせいそうだん)よ！」"
        );
    }

    #[test]
    fn parses_english_fan_translation_speaker_prefixes() {
        let bracket = DialogueLine::parse("Kyousuke's Mother「Dinner is ready!」");
        assert_eq!(bracket.speaker_name.as_deref(), Some("Kyousuke's Mother"));
        assert_eq!(
            bracket.segments,
            vec![TextSegment::Text("「Dinner is ready!」".into())]
        );

        let colon = DialogueLine::parse("Kirino: \"I have a life consultation for you.\"");
        assert_eq!(colon.speaker_name.as_deref(), Some("Kirino"));
        assert_eq!(
            colon.segments,
            vec![TextSegment::Text(
                "\"I have a life consultation for you.\"".into()
            )]
        );

        // Prose sentences with punctuation before quotes are never misidentified as speakers.
        let narration = DialogueLine::parse("He looked at me. \"What are you doing?\"");
        assert_eq!(narration.speaker_name, None);
    }
}
