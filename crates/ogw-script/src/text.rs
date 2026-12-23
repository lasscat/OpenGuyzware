use encoding_rs::SHIFT_JIS;
use ogw_vfs::maybe_gunzip;
use serde::{Deserialize, Serialize};

use crate::error::{Result, ScriptError};

/// Decodes Shift-JIS (CP932) bytes to a clean UTF-8 Rust `String`.
pub fn decode_shift_jis(bytes: &[u8]) -> String {
    let (cow, _, _) = SHIFT_JIS.decode(bytes);
    cow.into_owned()
}

/// Decodes UTF-16LE bytes (stripping an optional BOM and trailing NULs) to a UTF-8 `String`.
pub fn decode_utf16le(bytes: &[u8]) -> Result<String> {
    let slice = if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        &bytes[2..]
    } else {
        bytes
    };
    let units: Vec<u16> = slice
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    let mut s = String::from_utf16_lossy(&units);
    while s.ends_with('\0') {
        s.pop();
    }
    Ok(s)
}

/// Decodes UTF-8 bytes (stripping optional UTF-8 BOM) to a UTF-8 `String`.
pub fn decode_utf8(bytes: &[u8]) -> String {
    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(slice).into_owned()
}

fn split_nonempty_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.trim_end_matches('\r').trim())
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// Savegame metadata block stored in `USRDIR/envpsp.dat`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SaveMetadata {
    pub disc_id: String,
    pub title: String,
    pub save_title: String,
    pub save_detail: String,
}

/// Multi-disc savegame metadata block present in Gen 2.1 `USRDIR/envpsp.dat`
/// (following the optional previous-game carry-over block).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MultiDiscSaveMetadata {
    pub disc1_id: String,
    pub disc2_id: String,
    pub active_disc_id: String,
    pub title: String,
    pub save_title: String,
    pub save_detail: String,
}

/// Parsed Gen 2.0 / 2.1 `PSP_GAME/USRDIR/envpsp.dat` environment & UI configuration file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvPspConfig {
    /// Header format/version word (`0x0001`).
    pub version: u16,
    /// Gen 2.1 multi-disc indicator bytes `(is_disc1, is_disc2)`, or `None` for Gen 2.0.
    pub disc_flags: Option<(u8, u8)>,
    /// Primary save block (game save in Gen 2.0; carry-over prequel save in Gen 2.1).
    pub primary_save: SaveMetadata,
    /// Secondary multi-disc save block (present in Gen 2.1 titles such as *Oreimo Tsuzuku*).
    pub multi_disc_save: Option<MultiDiscSaveMetadata>,
    /// Tag word preceding the install/media prompt strings (`5` in Gen 2.0, `7` in Gen 2.1).
    pub prompt_section_tag: u32,
    /// Install/media error and prompt UTF-16LE strings.
    pub install_messages: Vec<String>,
    /// Byte offset where the binary UI layout / screen configuration body begins.
    pub ui_body_offset: usize,
    /// Byte length of the binary UI configuration body.
    pub ui_body_len: usize,
    /// All length-prefixed UTF-16LE UI labels/references scanned from the binary UI body.
    pub ui_strings: Vec<String>,
}

impl EnvPspConfig {
    /// Returns the active disc's product ID (`NPJH50568`, `ULJS00358`, etc.).
    pub fn active_disc_id(&self) -> &str {
        self.multi_disc_save
            .as_ref()
            .map(|m| m.active_disc_id.as_str())
            .unwrap_or(&self.primary_save.disc_id)
    }

    /// Returns the active disc's game title.
    pub fn active_title(&self) -> &str {
        self.multi_disc_save
            .as_ref()
            .map(|m| m.title.as_str())
            .unwrap_or(&self.primary_save.title)
    }

    /// Parses `envpsp.dat` (supports both Gen 2.0 single-disc and Gen 2.1 multi-disc headers).
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 12 {
            return Err(ScriptError::InvalidConfig {
                file: "envpsp.dat",
                reason: "buffer shorter than 12 bytes".into(),
            });
        }

        let version = u16::from_le_bytes([data[0], data[1]]);
        if version != 1 {
            return Err(ScriptError::InvalidConfig {
                file: "envpsp.dat",
                reason: format!("unexpected header version {version} (expected 1)"),
            });
        }

        // Detect Gen 2.0 (u16 version + u32 len directly at offset 2) vs Gen 2.1
        // (u16 version + (u8 is_disc1, u8 is_disc2) + u32 len at offset 4).
        let (disc_flags, mut pos) = if looks_like_len_prefixed_utf16(data, 2) {
            (None, 2usize)
        } else if looks_like_len_prefixed_utf16(data, 4) {
            (Some((data[2], data[3])), 4usize)
        } else {
            return Err(ScriptError::InvalidConfig {
                file: "envpsp.dat",
                reason: "unable to locate initial UTF-16LE disc_id string at offset 2 or 4".into(),
            });
        };

        let disc_id = read_len_prefixed_utf16(data, &mut pos, "primary disc_id")?;
        let title = read_len_prefixed_utf16(data, &mut pos, "primary title")?;
        let save_title = read_len_prefixed_utf16(data, &mut pos, "primary save_title")?;
        let save_detail = read_len_prefixed_utf16(data, &mut pos, "primary save_detail")?;

        let primary_save = SaveMetadata {
            disc_id,
            title,
            save_title,
            save_detail,
        };

        let tag1 = read_u32_le(data, &mut pos, "section tag")?;

        // Gen 2.1 inserts a 6-string multi-disc save block followed by a second tag (`7`).
        let (multi_disc_save, prompt_section_tag) = if disc_flags.is_some() {
            let disc1_id = read_len_prefixed_utf16(data, &mut pos, "disc1_id")?;
            let disc2_id = read_len_prefixed_utf16(data, &mut pos, "disc2_id")?;
            let active_disc_id = read_len_prefixed_utf16(data, &mut pos, "active_disc_id")?;
            let md_title = read_len_prefixed_utf16(data, &mut pos, "multi_disc title")?;
            let md_save_title = read_len_prefixed_utf16(data, &mut pos, "multi_disc save_title")?;
            let md_save_detail = read_len_prefixed_utf16(data, &mut pos, "multi_disc save_detail")?;
            let tag2 = read_u32_le(data, &mut pos, "prompt section tag")?;
            (
                Some(MultiDiscSaveMetadata {
                    disc1_id,
                    disc2_id,
                    active_disc_id,
                    title: md_title,
                    save_title: md_save_title,
                    save_detail: md_save_detail,
                }),
                tag2,
            )
        } else {
            (None, tag1)
        };

        // Read the 3 install/media prompt UTF-16LE strings (when present).
        let mut install_messages = Vec::new();
        for _ in 0..3 {
            if looks_like_len_prefixed_utf16(data, pos) {
                let s = read_len_prefixed_utf16(data, &mut pos, "install message")?;
                install_messages.push(s);
            } else {
                break;
            }
        }

        let ui_body_offset = pos;
        let ui_body_len = data.len().saturating_sub(ui_body_offset);
        let ui_strings = scan_embedded_utf16_strings(&data[ui_body_offset..]);

        Ok(Self {
            version,
            disc_flags,
            primary_save,
            multi_disc_save,
            prompt_section_tag,
            install_messages,
            ui_body_offset,
            ui_body_len,
            ui_strings,
        })
    }
}

fn read_u32_le(data: &[u8], pos: &mut usize, field: &str) -> Result<u32> {
    if pos.saturating_add(4) > data.len() {
        return Err(ScriptError::InvalidConfig {
            file: "envpsp.dat",
            reason: format!("EOF reading {field} at offset 0x{:x}", *pos),
        });
    }
    let val = u32::from_le_bytes(data[*pos..*pos + 4].try_into().unwrap());
    *pos += 4;
    Ok(val)
}

fn read_len_prefixed_utf16(data: &[u8], pos: &mut usize, field: &str) -> Result<String> {
    let char_count = read_u32_le(data, pos, field)? as usize;
    let byte_len = char_count
        .checked_mul(2)
        .ok_or_else(|| ScriptError::InvalidConfig {
            file: "envpsp.dat",
            reason: format!("overflow reading {field} char_count={char_count}"),
        })?;
    if pos.saturating_add(byte_len) > data.len() {
        return Err(ScriptError::InvalidConfig {
            file: "envpsp.dat",
            reason: format!(
                "{field} length {char_count} ({byte_len} bytes) exceeds buffer at 0x{:x}",
                *pos
            ),
        });
    }
    let s = decode_utf16le(&data[*pos..*pos + byte_len])?;
    *pos += byte_len;
    Ok(s)
}

fn looks_like_len_prefixed_utf16(data: &[u8], offset: usize) -> bool {
    if offset.saturating_add(6) > data.len() {
        return false;
    }
    let n = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
    if n == 0 || n > 200 {
        return false;
    }
    let end = match offset.checked_add(4 + n * 2) {
        Some(e) if e <= data.len() => e,
        _ => return false,
    };
    data[offset + 4..end]
        .as_chunks::<2>()
        .0
        .iter()
        .all(|&c| is_plausible_ui_utf16_unit(u16::from_le_bytes(c)))
}

fn is_plausible_ui_utf16_unit(u: u16) -> bool {
    matches!(
        u,
        0x000A
            | 0x000D
            | 0x0020..=0x007E
            | 0x00A9
            | 0x00AE
            | 0x2010..=0x203B
            | 0x2190..=0x21FF
            | 0x226A..=0x226B
            | 0x25A0..=0x26FF
            | 0x3000..=0x30FF
            | 0x4E00..=0x9FFF
            | 0xFF01..=0xFF65
    )
}

fn scan_embedded_utf16_strings(body: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= body.len() {
        let n = u32::from_le_bytes(body[pos..pos + 4].try_into().unwrap()) as usize;
        if (2..=200).contains(&n) && pos + 4 + n * 2 <= body.len() {
            let chunk = &body[pos + 4..pos + 4 + n * 2];
            if chunk
                .as_chunks::<2>()
                .0
                .iter()
                .all(|&c| is_plausible_ui_utf16_unit(u16::from_le_bytes(c)))
            {
                if let Ok(s) = decode_utf16le(chunk) {
                    out.push(s);
                    pos += 4 + n * 2;
                    continue;
                }
            }
        }
        pos += 2;
    }
    out
}

/// Parsed Gen 1.1 `USRDIR/1flist.dir` or `USRDIR/3flist.dir` path list.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FlistDir {
    pub paths: Vec<String>,
}

impl FlistDir {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_utf8(&raw);
        let paths = split_nonempty_lines(&text);
        if paths.is_empty() {
            return Err(ScriptError::InvalidConfig {
                file: "flist.dir",
                reason: "file list contains no entries".into(),
            });
        }
        Ok(Self { paths })
    }
}

/// Parsed `first.dat/text/utf8.txt.gz` (Gen 1.1 save metadata & disc IDs).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Utf8Table {
    pub lines: Vec<String>,
}

impl Utf8Table {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_utf8(&raw);
        Ok(Self {
            lines: split_nonempty_lines(&text),
        })
    }
}

/// Parsed `first.dat/text/utf16.txt.gz` (Gen 1.1 UTF-16LE system/UI string table).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Utf16Table {
    pub lines: Vec<String>,
}

impl Utf16Table {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_utf16le(&raw)?;
        Ok(Self {
            lines: split_nonempty_lines(&text),
        })
    }
}

/// Entry in `scriptlist.txt.gz` or `scriptname.txt(.gz)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScriptListEntry {
    /// 0-based script index matching `zz1.tmp`, `zz2.tmp`, `zz3.tmp`, and `OP 703` (`JumpScript`).
    pub script_id: usize,
    /// Raw line from the text table (e.g. `AASTARTPOINT.txt` or `STARTPOINT`).
    pub raw_name: String,
    /// Normalized stem without `.txt` / `.obj.gz` suffix (e.g. `AASTARTPOINT`, `_0000ESS1`).
    pub stem: String,
}

/// Parsed `first.dat/text/scriptname.txt(.gz)` or `scriptlist.txt.gz`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScriptList {
    pub entries: Vec<ScriptListEntry>,
}

impl ScriptList {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let entries = split_nonempty_lines(&text)
            .into_iter()
            .enumerate()
            .map(|(script_id, raw_name)| {
                let stem = raw_name
                    .strip_suffix(".txt")
                    .or_else(|| raw_name.strip_suffix(".TXT"))
                    .or_else(|| raw_name.strip_suffix(".obj.gz"))
                    .or_else(|| raw_name.strip_suffix(".obj"))
                    .unwrap_or(&raw_name)
                    .to_string();
                ScriptListEntry {
                    script_id,
                    raw_name,
                    stem,
                }
            })
            .collect();
        Ok(Self { entries })
    }

    /// Looks up a script entry by flexible query (case-insensitive stem, optional leading `_`,
    /// optional `000script` prefix, optional `.txt`/`.obj.gz` suffix, or numeric `script_id`).
    pub fn find(&self, query: &str) -> Option<&ScriptListEntry> {
        if let Ok(id) = query.trim().parse::<usize>() {
            if let Some(entry) = self.entries.get(id) {
                return Some(entry);
            }
        }
        let q = normalize_script_query(query);
        if let Some(exact) = self
            .entries
            .iter()
            .find(|e| e.stem.to_ascii_lowercase() == q)
        {
            return Some(exact);
        }
        let q_no_us = q.trim_start_matches('_');
        self.entries
            .iter()
            .find(|e| e.stem.to_ascii_lowercase().trim_start_matches('_') == q_no_us)
    }
}

fn normalize_script_query(query: &str) -> String {
    let mut s = query
        .trim()
        .rsplit('/')
        .next()
        .unwrap_or(query)
        .to_ascii_lowercase();
    for suffix in [".obj.gz", ".dat.gz", ".obj", ".txt", ".gz"] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.to_string();
        }
    }
    if let Some(stripped) = s.strip_prefix("000script") {
        s = stripped.to_string();
    }
    s
}

/// Entry in `first.dat/text/charaname.txt.gz` (Gen 1.1 Shift-JIS): `name,x,y,w,h,`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharaNameEntry {
    pub index: usize,
    pub name: String,
    pub atlas_rect: [i32; 4],
}

/// Parsed `first.dat/text/charaname.txt.gz`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharaNameTable {
    pub entries: Vec<CharaNameEntry>,
}

impl CharaNameTable {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut entries = Vec::new();
        for (idx, line) in split_nonempty_lines(&text).into_iter().enumerate() {
            let cols: Vec<&str> = line.split(',').collect();
            if cols.len() < 5 {
                return Err(ScriptError::InvalidTable {
                    table: "charaname.txt",
                    reason: format!("line {}: expected >=5 CSV fields, got {line:?}", idx + 1),
                });
            }
            let rect = parse_rect_4(&cols[1..5], "charaname.txt", idx + 1)?;
            entries.push(CharaNameEntry {
                index: idx,
                name: cols[0].trim().to_string(),
                atlas_rect: rect,
            });
        }
        Ok(Self { entries })
    }
}

/// Entry in `first.dat/text/placename.txt.gz` (Gen 1.1 Shift-JIS): `bg_id,name,x,y,w,h,`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlaceNameEntry {
    pub bg_id: String,
    pub name: String,
    pub atlas_rect: [i32; 4],
}

/// Parsed `first.dat/text/placename.txt.gz`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlaceNameTable {
    pub entries: Vec<PlaceNameEntry>,
}

impl PlaceNameTable {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut entries = Vec::new();
        for (idx, line) in split_nonempty_lines(&text).into_iter().enumerate() {
            let cols: Vec<&str> = line.split(',').collect();
            if cols.len() < 6 {
                return Err(ScriptError::InvalidTable {
                    table: "placename.txt",
                    reason: format!("line {}: expected >=6 CSV fields, got {line:?}", idx + 1),
                });
            }
            let rect = parse_rect_4(&cols[2..6], "placename.txt", idx + 1)?;
            entries.push(PlaceNameEntry {
                bg_id: cols[0].trim().to_string(),
                name: cols[1].trim().to_string(),
                atlas_rect: rect,
            });
        }
        Ok(Self { entries })
    }
}

fn parse_rect_4(cols: &[&str], table: &'static str, line_no: usize) -> Result<[i32; 4]> {
    let mut rect = [0i32; 4];
    for (i, c) in cols.iter().take(4).enumerate() {
        rect[i] = c
            .trim()
            .parse::<i32>()
            .map_err(|_| ScriptError::InvalidTable {
                table,
                reason: format!("line {line_no}: invalid integer {c:?}"),
            })?;
    }
    Ok(rect)
}

/// Parsed `first.dat/text/selist.txt(.gz)` (sound effect filename table).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeList {
    pub entries: Vec<String>,
}

impl SeList {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_utf8(&raw);
        Ok(Self {
            entries: split_nonempty_lines(&text),
        })
    }

    pub fn get(&self, se_id: usize) -> Option<&str> {
        self.entries.get(se_id).map(String::as_str)
    }
}

/// Entry in `first.dat/text/loadscriptimage.csv(.gz)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoadScriptImageEntry {
    pub script_name: String,
    pub flags: Vec<i32>,
}

/// Parsed `first.dat/text/loadscriptimage.csv(.gz)` preload flag table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoadScriptImageTable {
    pub entries: Vec<LoadScriptImageEntry>,
}

impl LoadScriptImageTable {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_utf8(&raw);
        let mut entries = Vec::new();
        for (idx, line) in split_nonempty_lines(&text).into_iter().enumerate() {
            let cols: Vec<&str> = line.split(',').collect();
            if cols.len() < 2 {
                return Err(ScriptError::InvalidTable {
                    table: "loadscriptimage.csv",
                    reason: format!("line {}: expected >=2 CSV columns, got {line:?}", idx + 1),
                });
            }
            let mut flags = Vec::with_capacity(cols.len() - 1);
            for col in &cols[1..] {
                let t = col.trim();
                if t.is_empty() {
                    continue;
                }
                let v = t.parse::<i32>().map_err(|_| ScriptError::InvalidTable {
                    table: "loadscriptimage.csv",
                    reason: format!("line {}: invalid flag integer {t:?}", idx + 1),
                })?;
                flags.push(v);
            }
            entries.push(LoadScriptImageEntry {
                script_name: cols[0].trim().to_string(),
                flags,
            });
        }
        Ok(Self { entries })
    }
}

/// Entry in Gen 1.1 `first.dat/text/ItemList.csv.gz` (Shift-JIS).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ItemListEntry {
    pub index: usize,
    pub name: String,
    pub description: String,
}

/// Parsed `first.dat/text/ItemList.csv.gz`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ItemListTable {
    pub entries: Vec<ItemListEntry>,
}

impl ItemListTable {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut entries = Vec::new();
        for (idx, line) in split_nonempty_lines(&text).into_iter().enumerate() {
            let (name, desc) = line.split_once(',').unwrap_or((&line, ""));
            entries.push(ItemListEntry {
                index: idx,
                name: name.trim().to_string(),
                description: desc.trim().to_string(),
            });
        }
        Ok(Self { entries })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_utf16_str(buf: &mut Vec<u8>, s: &str) {
        let units: Vec<u16> = s.encode_utf16().collect();
        buf.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            buf.extend_from_slice(&u.to_le_bytes());
        }
    }

    #[test]
    fn parses_synthetic_envpsp_gen20_and_gen21() {
        // Gen 2.0 single-disc envpsp.dat
        let mut g20 = Vec::new();
        g20.extend_from_slice(&1u16.to_le_bytes());
        push_utf16_str(&mut g20, "ULJS00358");
        push_utf16_str(&mut g20, "Test Title");
        push_utf16_str(&mut g20, "セーブデータ");
        push_utf16_str(&mut g20, "Save Detail");
        g20.extend_from_slice(&5u32.to_le_bytes());
        push_utf16_str(&mut g20, "No media");
        push_utf16_str(&mut g20, "Bad install");
        push_utf16_str(&mut g20, "Press button");
        g20.extend_from_slice(&[0u8; 8]);
        push_utf16_str(&mut g20, "決定");

        let cfg20 = EnvPspConfig::parse(&g20).unwrap();
        assert_eq!(cfg20.version, 1);
        assert_eq!(cfg20.disc_flags, None);
        assert_eq!(cfg20.active_disc_id(), "ULJS00358");
        assert_eq!(cfg20.install_messages.len(), 3);
        assert!(cfg20.ui_strings.iter().any(|s| s == "決定"));

        // Gen 2.1 multi-disc envpsp.dat
        let mut g21 = Vec::new();
        g21.extend_from_slice(&1u16.to_le_bytes());
        g21.extend_from_slice(&[0u8, 1u8]); // Disc 2
        push_utf16_str(&mut g21, "ULJS00358");
        push_utf16_str(&mut g21, "Prequel");
        push_utf16_str(&mut g21, "Save");
        push_utf16_str(&mut g21, "Prequel Save");
        g21.extend_from_slice(&5u32.to_le_bytes());
        push_utf16_str(&mut g21, "NPJH50568");
        push_utf16_str(&mut g21, "NPJH50569");
        push_utf16_str(&mut g21, "NPJH50569");
        push_utf16_str(&mut g21, "Sequel Disc 2");
        push_utf16_str(&mut g21, "Save");
        push_utf16_str(&mut g21, "Sequel Save");
        g21.extend_from_slice(&7u32.to_le_bytes());
        push_utf16_str(&mut g21, "Msg1");
        push_utf16_str(&mut g21, "Msg2");
        push_utf16_str(&mut g21, "Msg3");

        let cfg21 = EnvPspConfig::parse(&g21).unwrap();
        assert_eq!(cfg21.disc_flags, Some((0, 1)));
        assert_eq!(cfg21.active_disc_id(), "NPJH50569");
        assert_eq!(cfg21.active_title(), "Sequel Disc 2");
        assert_eq!(cfg21.prompt_section_tag, 7);
    }

    #[test]
    fn parses_synthetic_text_tables_and_encodings() {
        let flist =
            FlistDir::parse(b"disc0:/PSP_GAME/USRDIR/bgm.afs\r\ndisc0:/se.afs\r\n").unwrap();
        assert_eq!(flist.paths.len(), 2);

        let (sjis_bytes, _, _) = SHIFT_JIS.encode("竜児,0,0,60,32,\r\n大河,120,0,60,32,\r\n");
        let charas = CharaNameTable::parse(&sjis_bytes).unwrap();
        assert_eq!(charas.entries.len(), 2);
        assert_eq!(charas.entries[0].name, "竜児");
        assert_eq!(charas.entries[1].atlas_rect, [120, 0, 60, 32]);

        let (place_sjis, _, _) = SHIFT_JIS.encode("BG007,２年Ｃ組教室,360,150,120,30,\r\n");
        let places = PlaceNameTable::parse(&place_sjis).unwrap();
        assert_eq!(places.entries[0].bg_id, "BG007");
        assert_eq!(places.entries[0].name, "２年Ｃ組教室");

        let scripts = ScriptList::parse(b"AASTARTPOINT.txt\r\nAKYO_0000A.txt\r\n").unwrap();
        assert_eq!(
            scripts
                .find("000scriptAASTARTPOINT.obj.gz")
                .unwrap()
                .script_id,
            0
        );
        assert_eq!(scripts.find("1").unwrap().stem, "AKYO_0000A");

        let selist = SeList::parse(b"SAY_003.hca\r\nSE000.hca\r\n").unwrap();
        assert_eq!(selist.get(1), Some("SE000.hca"));

        let lsi = LoadScriptImageTable::parse(b"AASTARTPOINT.txt,0,0,0,1\r\n").unwrap();
        assert_eq!(lsi.entries[0].flags, vec![0, 0, 0, 1]);

        let utf16_sample: Vec<u8> = "はじめから\r\nつづきから\r\n"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let u16t = Utf16Table::parse(&utf16_sample).unwrap();
        assert_eq!(u16t.lines, vec!["はじめから", "つづきから"]);
    }
}
