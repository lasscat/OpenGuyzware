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
    /// Optional 5th flag column present in *Ookami Kakushi*'s 6-column CSV (`col[5]`,
    /// matching `OP 708` `ALT_SCENE_MARK` 28/28).
    #[serde(default)]
    pub extra_flag: Option<u32>,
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
            let extra_flag = flags.get(4).map(|&v| v.max(0) as u32);
            entries.push(LoadScriptImageEntry {
                script_name: cols[0].trim().to_string(),
                flags,
                extra_flag,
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

/// Variable flag definition entry parsed from Gen 2.0c `first.dat/text.dat/vl_flg.txt.gz`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VlFlagEntry {
    /// Macro name (e.g. `"VL_KEYWORD_BEACHVOLLEY"`, `"VG_KEYWORD_BEACHVOLLEY"`).
    pub name: String,
    /// `true` if global (`?G*`), `false` if local (`?L*`).
    pub is_global: bool,
    /// Variable index (`9` for `?L9`, `40` for `?G40`).
    pub var_id: u32,
    /// Optional trailing `//` comment text.
    pub comment: Option<String>,
}

/// Parsed Gen 2.0c `first.dat/text.dat/vl_flg.txt.gz` Shift-JIS `#define` flag table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VlFlagTable {
    pub entries: Vec<VlFlagEntry>,
}

impl VlFlagTable {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with("//") {
                continue;
            }
            let (code_part, comment) = match trimmed.split_once("//") {
                Some((c, cmt)) => {
                    let cmt_trimmed = cmt.trim();
                    let opt = if cmt_trimmed.is_empty() {
                        None
                    } else {
                        Some(cmt_trimmed.to_string())
                    };
                    (c.trim(), opt)
                }
                None => (trimmed, None),
            };
            let rest = match code_part.strip_prefix("#define") {
                Some(r) => r.trim(),
                None => continue,
            };
            let mut parts = rest.split_whitespace();
            let name = match parts.next() {
                Some(n) => n.to_string(),
                None => continue,
            };
            let target = match parts.next() {
                Some(t) => t,
                None => continue,
            };
            let body = match target.strip_prefix('?') {
                Some(b) => b,
                None => continue,
            };
            let (is_global, num_str) =
                if let Some(s) = body.strip_prefix('G').or_else(|| body.strip_prefix('g')) {
                    (true, s)
                } else if let Some(s) = body.strip_prefix('L').or_else(|| body.strip_prefix('l')) {
                    (false, s)
                } else {
                    continue;
                };
            if let Ok(var_id) = num_str.parse::<u32>() {
                entries.push(VlFlagEntry {
                    name,
                    is_global,
                    var_id,
                    comment,
                });
            }
        }
        Ok(Self { entries })
    }

    pub fn find_by_name(&self, name: &str) -> Option<&VlFlagEntry> {
        self.entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
    }

    pub fn name_for(&self, is_global: bool, var_id: u32) -> Option<&str> {
        self.entries
            .iter()
            .find(|e| e.is_global == is_global && e.var_id == var_id)
            .map(|e| e.name.as_str())
    }
}

/// Map background/region definition (`SET_MAP`) from Gen 2.0c `image_map.dat/csv.dat/map*.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HaganaiMapDef {
    pub enabled: bool,
    pub name: String,
    pub image_name: String,
    pub crop_x: i32,
    pub crop_y: i32,
    pub width: i32,
    pub height: i32,
}

/// Interactive destination entry (`SET_PLACE`) from Gen 2.0c `image_map.dat/csv.dat/map*.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HaganaiMapPlace {
    pub enabled: bool,
    pub map_name: String,
    pub place_name: String,
    pub x: i32,
    pub y: i32,
    pub script_stem: String,
    pub chara_enabled: bool,
    pub chara_image: String,
    pub chara_crop_x: i32,
    pub chara_crop_y: i32,
    pub anim1: i32,
    pub anim2: i32,
    pub scale: f32,
    pub priority: i32,
    /// D-pad navigation target indices `[up, down, left, right]`.
    pub nav: [i32; 4],
}

/// Parsed Gen 2.0c `image_map.dat/csv.dat/map*.csv` interactive destination map table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HaganaiMapCsv {
    pub maps: Vec<HaganaiMapDef>,
    pub places: Vec<HaganaiMapPlace>,
    pub charas: Vec<String>,
    pub bgs: Vec<String>,
}

impl HaganaiMapCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut maps = Vec::new();
        let mut places = Vec::new();
        let mut charas = Vec::new();
        let mut bgs = Vec::new();

        for (idx, line) in text.lines().enumerate() {
            let trimmed = line.trim_end_matches('\r');
            if trimmed.is_empty() {
                continue;
            }
            let cols: Vec<&str> = trimmed.split(',').collect();
            if cols.len() < 3 {
                continue;
            }
            let enabled = match cols[0].trim() {
                "ON" => true,
                "OFF" => false,
                _ => continue,
            };
            let kind = cols[1].trim();
            match kind {
                "SET_MAP" => {
                    if cols.len() < 8 {
                        return Err(ScriptError::InvalidTable {
                            table: "map*.csv",
                            reason: format!("line {}: SET_MAP requires >=8 columns", idx + 1),
                        });
                    }
                    maps.push(HaganaiMapDef {
                        enabled,
                        name: cols[2].trim().to_string(),
                        image_name: cols[3].trim().to_string(),
                        crop_x: parse_i32_col(cols[4], "map*.csv", idx + 1)?,
                        crop_y: parse_i32_col(cols[5], "map*.csv", idx + 1)?,
                        width: parse_i32_col(cols[6], "map*.csv", idx + 1)?,
                        height: parse_i32_col(cols[7], "map*.csv", idx + 1)?,
                    });
                }
                "SET_PLACE" => {
                    if cols.len() < 19 {
                        return Err(ScriptError::InvalidTable {
                            table: "map*.csv",
                            reason: format!("line {}: SET_PLACE requires >=19 columns", idx + 1),
                        });
                    }
                    let scale =
                        cols[13]
                            .trim()
                            .parse::<f32>()
                            .map_err(|_| ScriptError::InvalidTable {
                                table: "map*.csv",
                                reason: format!("line {}: invalid float {:?}", idx + 1, cols[13]),
                            })?;
                    places.push(HaganaiMapPlace {
                        enabled,
                        map_name: cols[2].trim().to_string(),
                        place_name: cols[3].trim().to_string(),
                        x: parse_i32_col(cols[4], "map*.csv", idx + 1)?,
                        y: parse_i32_col(cols[5], "map*.csv", idx + 1)?,
                        script_stem: cols[6].trim().to_string(),
                        chara_enabled: parse_i32_col(cols[7], "map*.csv", idx + 1)? != 0,
                        chara_image: cols[8].trim().to_string(),
                        chara_crop_x: parse_i32_col(cols[9], "map*.csv", idx + 1)?,
                        chara_crop_y: parse_i32_col(cols[10], "map*.csv", idx + 1)?,
                        anim1: parse_i32_col(cols[11], "map*.csv", idx + 1)?,
                        anim2: parse_i32_col(cols[12], "map*.csv", idx + 1)?,
                        scale,
                        priority: parse_i32_col(cols[14], "map*.csv", idx + 1)?,
                        nav: [
                            parse_i32_col(cols[15], "map*.csv", idx + 1)?,
                            parse_i32_col(cols[16], "map*.csv", idx + 1)?,
                            parse_i32_col(cols[17], "map*.csv", idx + 1)?,
                            parse_i32_col(cols[18], "map*.csv", idx + 1)?,
                        ],
                    });
                }
                "SET_CHARA" => {
                    if enabled {
                        let name = cols[2].trim();
                        if !name.is_empty() {
                            charas.push(name.to_string());
                        }
                    }
                }
                "SET_BG" if enabled => {
                    let name = cols[2].trim();
                    if !name.is_empty() {
                        bgs.push(name.to_string());
                    }
                }
                _ => {}
            }
        }
        Ok(Self {
            maps,
            places,
            charas,
            bgs,
        })
    }

    /// Returns visible destinations after excluding any indices listed in `hide_flags` from `OP 1005`.
    pub fn visible_places(&self, hide_flags: &[u32]) -> Vec<(usize, &HaganaiMapPlace)> {
        self.places
            .iter()
            .enumerate()
            .filter(|(idx, p)| p.enabled && !hide_flags.contains(&(*idx as u32)))
            .collect()
    }
}

fn parse_i32_col(col: &str, table: &'static str, line_no: usize) -> Result<i32> {
    col.trim()
        .parse::<i32>()
        .map_err(|_| ScriptError::InvalidTable {
            table,
            reason: format!("line {line_no}: invalid integer {col:?}"),
        })
}

/// Parsed Gen 2.0c `image_map.dat/csv.dat/settings.txt`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HaganaiMapSettings {
    pub values: std::collections::BTreeMap<String, i32>,
}

impl HaganaiMapSettings {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut values = std::collections::BTreeMap::new();
        for (idx, line) in split_nonempty_lines(&text).into_iter().enumerate() {
            let (k, v) = line
                .split_once(',')
                .ok_or_else(|| ScriptError::InvalidTable {
                    table: "settings.txt",
                    reason: format!("line {}: expected key,value got {line:?}", idx + 1),
                })?;
            let val = parse_i32_col(v, "settings.txt", idx + 1)?;
            values.insert(k.trim().to_string(), val);
        }
        Ok(Self { values })
    }

    pub fn get(&self, key: &str) -> Option<i32> {
        self.values.get(key).copied()
    }
}

/// Single CG group entry in Gen 2.0c `omake.dat/omake_cg.dat/data.dat/AlbumList.txt`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HaganaiAlbumEntry {
    pub index: usize,
    pub title: String,
    /// Normalized 0-based `image_event.dat` indices (stored as `0, -1, -2, ...` on disc).
    pub event_image_ids: Vec<usize>,
    /// Normalized 0-based `comment.awb` commentary track IDs (stored as `0, -1, -2, ...` on disc).
    pub commentary_ids: Vec<usize>,
}

/// Parsed Gen 2.0c `AlbumList.txt` (Shift-JIS `#line`-prefixed CSV with negated IDs).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HaganaiAlbumList {
    pub entries: Vec<HaganaiAlbumEntry>,
}

impl HaganaiAlbumList {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty()
                || trimmed.starts_with('#')
                || trimmed.starts_with("\"#line")
                || trimmed.starts_with("//")
            {
                continue;
            }
            let cols: Vec<&str> = trimmed.split(',').collect();
            if cols.len() < 2 {
                continue;
            }
            let title = cols[0].trim().trim_matches('"').trim().to_string();
            if title.is_empty() {
                continue;
            }
            let cg_end = 6.min(cols.len());
            let mut event_image_ids = Vec::new();
            for c in &cols[1..cg_end] {
                if let Ok(v) = c.trim().parse::<i32>() {
                    event_image_ids.push(v.unsigned_abs() as usize);
                }
            }
            let mut commentary_ids = Vec::new();
            if cg_end < cols.len() {
                for c in &cols[cg_end..] {
                    if let Ok(v) = c.trim().parse::<i32>() {
                        commentary_ids.push(v.unsigned_abs() as usize);
                    }
                }
            }
            if event_image_ids.is_empty() {
                continue;
            }
            let index = entries.len();
            entries.push(HaganaiAlbumEntry {
                index,
                title,
                event_image_ids,
                commentary_ids,
            });
        }
        Ok(Self { entries })
    }
}

// --- Ookami Kakushi (Gen 1.1b) Table Parsers ---

/// Parsed *Ookami Kakushi* `first.dat/text.dat/ap.dat.gz` (79-entry Shift-JIS GPDA).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OokamiActpedia {
    pub entries: Vec<String>,
}

impl OokamiActpedia {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let gpda = ogw_vfs::GpdaArchive::parse(&raw)?;
        let mut entries = Vec::with_capacity(gpda.entries().len());
        for i in 0..gpda.entries().len() {
            let bytes = gpda.entry_bytes(i)?;
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            entries.push(decode_shift_jis(&bytes[..end]));
        }
        Ok(Self { entries })
    }
}

/// Parsed *Ookami Kakushi* `first.dat/text.dat/apmap.dat.gz` (11 progressive flowchart snapshots).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OokamiActpediaMap {
    pub snapshots: Vec<String>,
}

impl OokamiActpediaMap {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let gpda = ogw_vfs::GpdaArchive::parse(&raw)?;
        let mut snapshots = Vec::with_capacity(gpda.entries().len());
        for i in 0..gpda.entries().len() {
            let bytes = gpda.entry_bytes(i)?;
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            snapshots.push(decode_shift_jis(&bytes[..end]));
        }
        Ok(Self { snapshots })
    }
}

/// Parsed *Ookami Kakushi* `first.dat/text.dat/actpedia.txt.gz` (Shift-JIS box-drawing layout).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OokamiActpediaLayout {
    pub lines: Vec<String>,
    pub node_ids: Vec<(String, String, String)>,
}

impl OokamiActpediaLayout {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut lines = Vec::new();
        let mut node_ids = Vec::new();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            lines.push(line.to_string());
            for cell in line.split('\t') {
                let parts: Vec<&str> = cell.split(',').collect();
                if parts.len() == 3 && parts[2].starts_with("AP") {
                    node_ids.push((
                        parts[0].to_string(),
                        parts[1].to_string(),
                        parts[2].to_string(),
                    ));
                }
            }
        }
        Ok(Self { lines, node_ids })
    }
}

/// Parsed *Ookami Kakushi* `first.dat/text.dat/actpedialinklist.txt.gz` (79 cross-ref rows).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OokamiActpediaLinks {
    pub links: Vec<Vec<u32>>,
}

impl OokamiActpediaLinks {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_utf8(&raw);
        let mut links = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r').trim();
            if trimmed.is_empty() {
                links.push(Vec::new());
                continue;
            }
            let ids: Vec<u32> = trimmed
                .split(',')
                .filter_map(|p| p.trim().parse::<u32>().ok())
                .collect();
            links.push(ids);
        }
        Ok(Self { links })
    }
}

/// Parsed *Ookami Kakushi* `first.dat/text.dat/albumlist.txt.gz` (81 CG slots).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OokamiAlbumList {
    pub slots: Vec<Vec<u32>>,
}

impl OokamiAlbumList {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_utf8(&raw);
        let mut slots = Vec::new();
        for line in split_nonempty_lines(&text) {
            let ids: Vec<u32> = line
                .split(',')
                .filter_map(|p| p.trim().parse::<u32>().ok())
                .collect();
            slots.push(ids);
        }
        Ok(Self { slots })
    }
}

// --- Henneko (Gen 2.2) Table Parsers ---

/// Entry in *Henneko* `first.dat/text.dat/Name.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoNameEntry {
    pub id: u32,
    pub image_name: String,
    pub display_name: String,
}

/// Parsed *Henneko* `first.dat/text.dat/Name.csv` (89 `ON` character rows).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoNameTable {
    pub entries: Vec<HennekoNameEntry>,
}

impl HennekoNameTable {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut entries = Vec::new();
        for line in text.lines() {
            let cols: Vec<&str> = line.trim_end_matches('\r').split(',').collect();
            if cols.len() >= 4 && cols[0].trim() == "ON" {
                if let Ok(id) = cols[1].trim().parse::<u32>() {
                    entries.push(HennekoNameEntry {
                        id,
                        image_name: cols[2].trim().to_string(),
                        display_name: cols[3].trim().to_string(),
                    });
                }
            }
        }
        Ok(Self { entries })
    }
}

/// Entry in *Henneko* `first.dat/text.dat/chara_face.txt`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoCharaFaceEntry {
    pub id: u32,
    pub body_name: String,
    pub face_count: u32,
    pub start_offset: u32,
}

/// Parsed *Henneko* `first.dat/text.dat/chara_face.txt` (181 body-to-face rows).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoCharaFaceTable {
    pub entries: Vec<HennekoCharaFaceEntry>,
}

impl HennekoCharaFaceTable {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut entries = Vec::new();
        for line in split_nonempty_lines(&text) {
            let cols: Vec<&str> = line.split(',').collect();
            if cols.len() >= 4 {
                if let (Ok(id), Ok(face_count), Ok(start_offset)) = (
                    cols[0].trim().parse::<u32>(),
                    cols[2].trim().parse::<u32>(),
                    cols[3].trim().parse::<u32>(),
                ) {
                    entries.push(HennekoCharaFaceEntry {
                        id,
                        body_name: cols[1].trim().to_string(),
                        face_count,
                        start_offset,
                    });
                }
            }
        }
        Ok(Self { entries })
    }
}

/// Entry in *Henneko* `first.dat/text.dat/ManpMap.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoManpuRow {
    pub facing: String,
    pub chara_id: u32,
    pub side: u32,
    pub offsets: Vec<(i32, i32)>,
}

/// Parsed *Henneko* `first.dat/text.dat/ManpMap.csv` (emoticon anchor coordinates).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoManpuMap {
    pub rows: Vec<HennekoManpuRow>,
}

impl HennekoManpuMap {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut rows = Vec::new();
        for line in text.lines() {
            let cols: Vec<&str> = line.trim_end_matches('\r').split(',').collect();
            if cols.len() >= 6 && cols[0].trim() == "ON" {
                let chara_id = cols[2].trim().parse::<u32>().unwrap_or(0);
                let side = cols[3].trim().parse::<u32>().unwrap_or(0);
                let mut offsets = Vec::new();
                let mut i = 4usize;
                while i + 1 < cols.len() {
                    let x = cols[i].trim().parse::<i32>().unwrap_or(0);
                    let y = cols[i + 1].trim().parse::<i32>().unwrap_or(0);
                    offsets.push((x, y));
                    i += 2;
                }
                rows.push(HennekoManpuRow {
                    facing: cols[1].trim().to_string(),
                    chara_id,
                    side,
                    offsets,
                });
            }
        }
        Ok(Self { rows })
    }
}

/// Parsed *Henneko* `first.dat/text.dat/CharaLinqData.txt` (accessory overlay CSV).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoCharaLinq {
    pub rows: Vec<Vec<String>>,
}

impl HennekoCharaLinq {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let rows = text
            .lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.split(',').map(|c| c.trim().to_string()).collect())
            .collect();
        Ok(Self { rows })
    }
}

/// Parsed *Henneko* `first.dat/text.dat/flowchart_data_c00..c06.csv` (`ON` rows).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoFlowchartCsv {
    pub rows: Vec<Vec<String>>,
}

impl HennekoFlowchartCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut rows = Vec::new();
        for line in text.lines() {
            let cols: Vec<String> = line
                .trim_end_matches('\r')
                .split(',')
                .map(|c| c.trim().to_string())
                .collect();
            if cols.first().map(String::as_str) == Some("ON") {
                rows.push(cols);
            }
        }
        Ok(Self { rows })
    }
}

/// Single CG group entry in *Henneko* `cginfo.dat/AlbumList.txt`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoAlbumEntry {
    pub index: usize,
    pub title: String,
    pub group: u32,
    pub event_image_ids: Vec<usize>,
    pub commentary_ids: Vec<usize>,
}

/// Parsed *Henneko* `cginfo.dat/AlbumList.txt` (80 entries; parenthesized `(N)` IDs).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoAlbumList {
    pub entries: Vec<HennekoAlbumEntry>,
}

impl HennekoAlbumList {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty()
                || trimmed.starts_with('#')
                || trimmed.starts_with("\"#line")
                || trimmed.starts_with("//")
            {
                continue;
            }
            let cols: Vec<&str> = trimmed.split(',').collect();
            if cols.len() < 3 {
                continue;
            }
            let title = cols[0].trim().trim_matches('"').trim().to_string();
            if title.is_empty() {
                continue;
            }
            let group = cols[1].trim().trim_matches('"').parse::<u32>().unwrap_or(0);
            let parse_paren_id = |s: &str| -> Option<usize> {
                let t = s.trim().trim_matches(|c| c == '(' || c == ')' || c == '"');
                if t.is_empty() {
                    None
                } else {
                    t.parse::<i32>().ok().map(|v| v.unsigned_abs() as usize)
                }
            };
            let cg_end = cols.len().saturating_sub(1).max(2);
            let mut event_image_ids = Vec::new();
            for c in &cols[2..cg_end] {
                if let Some(id) = parse_paren_id(c) {
                    event_image_ids.push(id);
                }
            }
            let mut commentary_ids = Vec::new();
            if let Some(last) = cols.last() {
                if let Some(id) = parse_paren_id(last) {
                    commentary_ids.push(id);
                }
            }
            if event_image_ids.is_empty() {
                continue;
            }
            entries.push(HennekoAlbumEntry {
                index: entries.len(),
                title,
                group,
                event_image_ids,
                commentary_ids,
            });
        }
        Ok(Self { entries })
    }
}

/// Entry in *Henneko* `map_select.dat/.../sharing_data.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoMapPlace {
    pub data_id: u32,
    pub image_id: u32,
    pub name: String,
}

/// Parsed *Henneko* `sharing_data.csv` (58 places).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoMapSelectCsv {
    pub places: Vec<HennekoMapPlace>,
}

impl HennekoMapSelectCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut places = Vec::new();
        for line in text.lines() {
            let cols: Vec<&str> = line.trim_end_matches('\r').split(',').collect();
            if cols.len() >= 5 && cols[0].trim() == "ON" && cols[1].trim() == "SET" {
                if let (Ok(data_id), Ok(image_id)) =
                    (cols[2].trim().parse::<u32>(), cols[3].trim().parse::<u32>())
                {
                    places.push(HennekoMapPlace {
                        data_id,
                        image_id,
                        name: cols[4].trim().to_string(),
                    });
                }
            }
        }
        Ok(Self { places })
    }
}

/// Entry in *Henneko* `omake.dat/.../nekogami_data.csv` (Stony Cat wish shop).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoNekogamiWish {
    pub id: u32,
    pub kind: u32,
    pub unlock_type: i32,
    pub unlock_value: i32,
    pub cost: u32,
    pub name: String,
    pub description: String,
}

/// Parsed *Henneko* `nekogami_data.csv` (34 wishes).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoNekogamiCsv {
    pub wishes: Vec<HennekoNekogamiWish>,
}

impl HennekoNekogamiCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut wishes = Vec::new();
        for line in text.lines() {
            let cols: Vec<&str> = line.trim_end_matches('\r').split(',').collect();
            if cols.len() >= 8 && cols[0].trim() == "ON" {
                if let (Ok(id), Ok(kind), Ok(unlock_type), Ok(unlock_value), Ok(cost)) = (
                    cols[1].trim().parse::<u32>(),
                    cols[2].trim().parse::<u32>(),
                    cols[3].trim().parse::<i32>(),
                    cols[4].trim().parse::<i32>(),
                    cols[5].trim().parse::<u32>(),
                ) {
                    wishes.push(HennekoNekogamiWish {
                        id,
                        kind,
                        unlock_type,
                        unlock_value,
                        cost,
                        name: cols[6].trim().to_string(),
                        description: cols[7].trim().to_string(),
                    });
                }
            }
        }
        Ok(Self { wishes })
    }
}

// --- Gen 3.0 (PS3 PhyreEngine) Metadata & Table Parsers ---

/// Entry in Gen 3.0 `scene_list.csv`:
/// `ON, index, chara_label, date_str, title, description, type_flag, script_filename, scene_id`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SceneListEntry {
    pub index: u32,
    pub chara_label: String,
    pub date_str: String,
    pub title: String,
    pub description: String,
    pub type_flag: i32,
    pub script_filename: String,
    pub scene_id: String,
}

/// Parsed Gen 3.0 `scene_list.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SceneListCsv {
    pub entries: Vec<SceneListEntry>,
}

impl SceneListCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r').trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
                continue;
            }
            let cols: Vec<&str> = trimmed.split(',').collect();
            if cols.len() < 9 || cols[0].trim() != "ON" {
                continue;
            }
            let index = cols[1].trim().parse::<u32>().unwrap_or(0);
            let type_flag = cols[6].trim().parse::<i32>().unwrap_or(0);
            entries.push(SceneListEntry {
                index,
                chara_label: cols[2].trim().trim_matches('"').to_string(),
                date_str: cols[3].trim().trim_matches('"').to_string(),
                title: cols[4].trim().trim_matches('"').to_string(),
                description: cols[5].trim().trim_matches('"').to_string(),
                type_flag,
                script_filename: cols[7].trim().trim_matches('"').to_string(),
                scene_id: cols[8].trim().trim_matches('"').to_string(),
            });
        }
        Ok(Self { entries })
    }

    pub fn find_by_scene_id(&self, scene_id: &str) -> Option<&SceneListEntry> {
        self.entries
            .iter()
            .find(|e| e.scene_id.eq_ignore_ascii_case(scene_id.trim()))
    }
}

/// Entry in Gen 3.0 `EventList_01..05.csv`:
/// `enabled, year, month, day, script_stem, tag`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventListEntry {
    pub enabled: bool,
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub script_stem: String,
    pub tag: String,
}

/// Parsed Gen 3.0 `EventList_01..05.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventListCsv {
    pub entries: Vec<EventListEntry>,
}

impl EventListCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r').trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
                continue;
            }
            let cols: Vec<&str> = trimmed.split(',').collect();
            if cols.len() < 6 {
                continue;
            }
            let enabled = match cols[0].trim().to_ascii_uppercase().as_str() {
                "ON" | "1" | "TRUE" => true,
                "OFF" | "0" | "FALSE" => false,
                _ => continue,
            };
            let (Ok(year), Ok(month), Ok(day)) = (
                cols[1].trim().parse::<u32>(),
                cols[2].trim().parse::<u32>(),
                cols[3].trim().parse::<u32>(),
            ) else {
                continue;
            };
            entries.push(EventListEntry {
                enabled,
                year,
                month,
                day,
                script_stem: cols[4].trim().trim_matches('"').to_string(),
                tag: cols[5].trim().trim_matches('"').to_string(),
            });
        }
        Ok(Self { entries })
    }
}

/// Entry in Gen 3.0 `model.csv`: `costume_name, model_bundle_stem`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelCsvEntry {
    pub costume_name: String,
    pub model_bundle_stem: String,
}

/// Parsed Gen 3.0 `model.csv` mapping costume names to 3D `.phyre` bundle stems.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelCsv {
    pub entries: Vec<ModelCsvEntry>,
}

impl ModelCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = decode_shift_jis(&raw);
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r').trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
                continue;
            }
            let Some((costume, bundle)) = trimmed.split_once(',') else {
                continue;
            };
            let costume_name = costume.trim().trim_matches('"').to_string();
            let model_bundle_stem = bundle
                .split(',')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('"')
                .to_string();
            if costume_name.is_empty() || model_bundle_stem.is_empty() {
                continue;
            }
            entries.push(ModelCsvEntry {
                costume_name,
                model_bundle_stem,
            });
        }
        Ok(Self { entries })
    }

    pub fn find_bundle(&self, costume_name: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|e| e.costume_name == costume_name)
            .map(|e| e.model_bundle_stem.as_str())
    }
}

/// Single CG group in Gen 3.0 binary `ENV_EXTRA_CGLIST.DAT`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvExtraCgGroup {
    pub title: String,
    pub cg_names: Vec<String>,
}

/// Parsed Gen 3.0 binary `ENV_EXTRA_CGLIST.DAT`:
/// `[u32 count][utf16 title][utf16 cg_name × (count - 1)]` groups containing `.dds.phyre` entries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvExtraCgList {
    pub groups: Vec<EnvExtraCgGroup>,
}

impl EnvExtraCgList {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut groups = Vec::new();
        let mut pos = 0usize;
        while pos + 8 <= data.len() {
            let count = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
            if (2..=128).contains(&count) {
                let mut cursor = pos + 4;
                let mut strings = Vec::with_capacity(count);
                let mut ok = true;
                for _ in 0..count {
                    if !looks_like_len_prefixed_utf16(data, cursor) {
                        ok = false;
                        break;
                    }
                    let Ok(s) = read_len_prefixed_utf16(data, &mut cursor, "ENV_EXTRA_CGLIST")
                    else {
                        ok = false;
                        break;
                    };
                    strings.push(s);
                }
                if ok
                    && strings.len() == count
                    && strings[1..]
                        .iter()
                        .any(|s| s.to_ascii_lowercase().contains(".dds.phyre"))
                {
                    let title = strings.remove(0);
                    groups.push(EnvExtraCgGroup {
                        title,
                        cg_names: strings,
                    });
                    pos = cursor;
                    continue;
                }
            }
            pos += 1;
        }
        Ok(Self { groups })
    }
}

/// Entry in Gen 3.0 binary `ENV_EXTRA_MUSIC.DAT`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EnvExtraMusicEntry {
    pub title: String,
    pub duration: String,
    pub track_id: i32,
    pub unlock_flag: i32,
    pub volume_scale: f32,
}

/// Parsed Gen 3.0 binary `ENV_EXTRA_MUSIC.DAT`:
/// `u32 count` at offset `0x0039`, followed by `count` records
/// `(utf16 title, utf16 duration, i32 track_id, i32 unlock_flag, f32 volume_scale)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EnvExtraMusic {
    pub entries: Vec<EnvExtraMusicEntry>,
}

impl EnvExtraMusic {
    pub const COUNT_OFFSET: usize = 0x0039;

    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < Self::COUNT_OFFSET + 4 {
            return Err(ScriptError::InvalidConfig {
                file: "ENV_EXTRA_MUSIC.DAT",
                reason: "buffer shorter than 0x003d bytes".into(),
            });
        }
        let mut pos = Self::COUNT_OFFSET;
        let count = read_u32_le(data, &mut pos, "music count")? as usize;
        if count > 10_000 {
            return Err(ScriptError::InvalidConfig {
                file: "ENV_EXTRA_MUSIC.DAT",
                reason: format!("implausible track count {count}"),
            });
        }
        let mut entries = Vec::with_capacity(count);
        for idx in 0..count {
            let title = read_len_prefixed_utf16(data, &mut pos, "music title")?;
            let duration = read_len_prefixed_utf16(data, &mut pos, "music duration")?;
            if pos + 12 > data.len() {
                return Err(ScriptError::InvalidConfig {
                    file: "ENV_EXTRA_MUSIC.DAT",
                    reason: format!("EOF reading track #{idx} metadata at 0x{pos:x}"),
                });
            }
            let track_id = read_u32_le(data, &mut pos, "track_id")? as i32;
            let unlock_flag = read_u32_le(data, &mut pos, "unlock_flag")? as i32;
            let volume_scale = f32::from_bits(read_u32_le(data, &mut pos, "volume_scale")?);
            entries.push(EnvExtraMusicEntry {
                title,
                duration,
                track_id,
                unlock_flag,
                volume_scale,
            });
        }
        Ok(Self { entries })
    }
}

/// Entry in Gen 3.0 binary `ENV_EXTRA_THEATER.DAT`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvExtraTheaterEntry {
    pub filename: String,
    pub title: String,
    pub thumbnail: String,
}

/// Parsed Gen 3.0 binary `ENV_EXTRA_THEATER.DAT` movie gallery table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvExtraTheater {
    pub entries: Vec<EnvExtraTheaterEntry>,
}

impl EnvExtraTheater {
    pub fn parse(data: &[u8]) -> Result<Self> {
        // Byte-stepped scan handles unaligned UTF-16LE records cleanly.
        let mut strings: Vec<String> = Vec::new();
        let mut pos = 0usize;
        while pos + 8 <= data.len() {
            if looks_like_len_prefixed_utf16(data, pos) {
                let mut cursor = pos;
                if let Ok(s) = read_len_prefixed_utf16(data, &mut cursor, "ENV_EXTRA_THEATER") {
                    strings.push(s);
                    pos = cursor;
                    continue;
                }
            }
            pos += 1;
        }

        let mut entries = Vec::new();
        let mut i = 0usize;
        while i < strings.len() {
            if strings[i].to_ascii_lowercase().ends_with(".usm") {
                let filename = strings[i].clone();
                let mut title = String::new();
                let mut thumbnail = String::new();
                let mut j = i + 1;
                while j < strings.len() && j <= i + 4 {
                    let s = &strings[j];
                    let low = s.to_ascii_lowercase();
                    if low.ends_with(".usm") {
                        break;
                    } else if low.ends_with(".dds.phyre") {
                        if thumbnail.is_empty() {
                            thumbnail = s.clone();
                        }
                    } else if title.is_empty() {
                        title = s.clone();
                    }
                    j += 1;
                }
                entries.push(EnvExtraTheaterEntry {
                    filename,
                    title,
                    thumbnail,
                });
                i = j;
                continue;
            }
            i += 1;
        }
        Ok(Self { entries })
    }
}

// --- Gen 1.1 Town-Map Hub Definition CSV Parser (`_<stem>.csv`) ---

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TownMapZoneLink {
    pub dest_zone: String,
    pub spawn_x: i32,
    pub spawn_y: i32,
    pub facing_deg: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TownMapZone {
    pub name: String,
    pub geo_id: String,
    pub day_bg: String,
    pub day_fg: String,
    pub evening_bg: String,
    pub evening_fg: String,
    pub night_bg: String,
    pub night_fg: String,
    pub map_pos: (i32, i32),
    pub map_inner_pos: (i32, i32),
    /// `[left, right, down, up]` adjacent zone links.
    pub links: [Option<TownMapZoneLink>; 4],
}

impl TownMapZone {
    /// Selects `(bg, fg)` for `time_of_day` (0 = day, 1 = evening, 2 = night).
    /// If the selected bg is empty or `"ZONE0"` (case-insensitive), falls back
    /// to the first slot among day/evening/night with a valid bg.
    pub fn bg_fg_for_time(&self, time_of_day: u8) -> (&str, &str) {
        let is_valid = |bg: &str| {
            let t = bg.trim();
            !t.is_empty() && !t.eq_ignore_ascii_case("ZONE0")
        };
        let slots = [
            (self.day_bg.as_str(), self.day_fg.as_str()),
            (self.evening_bg.as_str(), self.evening_fg.as_str()),
            (self.night_bg.as_str(), self.night_fg.as_str()),
        ];
        let primary = slots.get(time_of_day as usize).copied().unwrap_or(slots[0]);
        if is_valid(primary.0) {
            return primary;
        }
        slots
            .iter()
            .copied()
            .find(|(bg, _)| is_valid(bg))
            .unwrap_or(primary)
    }

    /// Converts a zone image identifier (e.g. `"ZONE30_AB"`) into a lowercase
    /// GIM asset stem (e.g. `Some("map30_ab")`), returning `None` for empty
    /// strings or `"ZONE0"` (case-insensitive).
    pub fn zone_image_to_gim_stem(zone_img: &str) -> Option<String> {
        let trimmed = zone_img.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("ZONE0") {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("zone") {
            Some(format!("map{rest}"))
        } else {
            Some(lower)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TownMapChara {
    pub name: String,
    pub data_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TownMapEventActor {
    pub chara_name: String,
    pub motion: String,
    pub x: i32,
    pub y: i32,
    pub facing_deg: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TownMapEffect {
    Exit {
        script_stem: String,
    },
    Scene {
        scene_name: String,
    },
    EventToggle {
        event_name: String,
        enabled: bool,
    },
    Jump {
        zone: String,
        x: i32,
        y: i32,
        facing_deg: i32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TownMapEvent {
    pub name: String,
    pub zone: String,
    pub x: i32,
    pub y: i32,
    pub radius: i32,
    pub auto_trigger: bool,
    pub initial_enabled: bool,
    pub persistent: bool,
    pub image: String,
    pub actor: Option<TownMapEventActor>,
    pub effects: Vec<TownMapEffect>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TownMapScene {
    pub name: String,
    pub zone: String,
    pub actors: Vec<(String, String)>,
    pub effects: Vec<TownMapEffect>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TownMapInit {
    pub time_of_day: u8,
    pub player_chara: String,
    pub zone: String,
    pub x: i32,
    pub y: i32,
    pub facing_deg: i32,
    pub followers: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TownMapCsv {
    pub zones: Vec<TownMapZone>,
    pub charas: Vec<TownMapChara>,
    pub events: Vec<TownMapEvent>,
    pub scenes: Vec<TownMapScene>,
    pub init: Option<TownMapInit>,
}

#[derive(Clone, Copy)]
enum TownMapEffectTarget {
    Event(usize),
    Scene(usize),
}

fn decode_shift_jis_or_utf8(bytes: &[u8]) -> String {
    if let Some(stripped) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return decode_utf8(stripped);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    decode_shift_jis(bytes)
}

fn parse_rfc4180_row(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    let mut at_field_start = true;

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(ch);
            }
        } else if at_field_start && ch == '"' {
            in_quotes = true;
            at_field_start = false;
        } else if ch == ',' {
            fields.push(std::mem::take(&mut cur));
            at_field_start = true;
        } else {
            cur.push(ch);
            at_field_start = false;
        }
    }
    fields.push(cur);
    fields
}

fn town_col(cols: &[String], idx: usize) -> &str {
    cols.get(idx).map(|s| s.trim()).unwrap_or("")
}

fn parse_town_i32(s: Option<&str>) -> i32 {
    s.and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0)
}

fn parse_town_bool(s: &str) -> bool {
    s.trim().parse::<i32>().unwrap_or(0) != 0
}

fn parse_town_pair_str(s: &str) -> (String, String) {
    match s.split_once(',') {
        Some((a, b)) => (a.trim().to_string(), b.trim().to_string()),
        None => (s.trim().to_string(), String::new()),
    }
}

fn parse_town_pair_i32(s: &str) -> (i32, i32) {
    let mut it = s.split(',');
    (parse_town_i32(it.next()), parse_town_i32(it.next()))
}

fn parse_town_zone_link(s: &str) -> Option<TownMapZoneLink> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut it = trimmed.split(',');
    let dest_zone = it.next().unwrap_or("").trim();
    if dest_zone.is_empty() {
        return None;
    }
    Some(TownMapZoneLink {
        dest_zone: dest_zone.to_string(),
        spawn_x: parse_town_i32(it.next()),
        spawn_y: parse_town_i32(it.next()),
        facing_deg: parse_town_i32(it.next()),
    })
}

fn parse_town_event_actor(s: &str) -> Option<TownMapEventActor> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut it = trimmed.split(',');
    let chara_name = it.next().unwrap_or("").trim();
    if chara_name.is_empty() {
        return None;
    }
    Some(TownMapEventActor {
        chara_name: chara_name.to_string(),
        motion: it.next().unwrap_or("").trim().to_string(),
        x: parse_town_i32(it.next()),
        y: parse_town_i32(it.next()),
        facing_deg: parse_town_i32(it.next()),
    })
}

impl TownMapCsv {
    /// Parses a Shift-JIS (CP932) or UTF-8 RFC-4180 Gen 1.1 town-map hub CSV (`_<stem>.csv`).
    pub fn parse(raw: &[u8]) -> Self {
        let text = decode_shift_jis_or_utf8(raw);
        let mut zones = Vec::new();
        let mut charas = Vec::new();
        let mut events: Vec<TownMapEvent> = Vec::new();
        let mut scenes: Vec<TownMapScene> = Vec::new();
        let mut init = None;
        let mut last_target: Option<TownMapEffectTarget> = None;

        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            let cols = parse_rfc4180_row(line);
            if !town_col(&cols, 0).eq_ignore_ascii_case("ON") {
                continue;
            }
            let record_type = town_col(&cols, 1);
            if record_type.is_empty() {
                continue;
            }
            match record_type.to_ascii_uppercase().as_str() {
                "ZONE" => {
                    let name = town_col(&cols, 2);
                    if name.is_empty() {
                        continue;
                    }
                    let (day_bg, day_fg) = parse_town_pair_str(town_col(&cols, 4));
                    let (evening_bg, evening_fg) = parse_town_pair_str(town_col(&cols, 5));
                    let (night_bg, night_fg) = parse_town_pair_str(town_col(&cols, 6));
                    zones.push(TownMapZone {
                        name: name.to_string(),
                        geo_id: town_col(&cols, 3).to_string(),
                        day_bg,
                        day_fg,
                        evening_bg,
                        evening_fg,
                        night_bg,
                        night_fg,
                        map_pos: parse_town_pair_i32(town_col(&cols, 7)),
                        map_inner_pos: parse_town_pair_i32(town_col(&cols, 8)),
                        links: [
                            parse_town_zone_link(town_col(&cols, 9)),
                            parse_town_zone_link(town_col(&cols, 10)),
                            parse_town_zone_link(town_col(&cols, 11)),
                            parse_town_zone_link(town_col(&cols, 12)),
                        ],
                    });
                }
                "CHARA" => {
                    let name = town_col(&cols, 2);
                    if name.is_empty() {
                        continue;
                    }
                    charas.push(TownMapChara {
                        name: name.to_string(),
                        data_name: town_col(&cols, 3).to_string(),
                    });
                }
                "EVENT" => {
                    let name = town_col(&cols, 2);
                    if name.is_empty() {
                        continue;
                    }
                    let mut loc = town_col(&cols, 3).split(',');
                    let zone = loc.next().unwrap_or("").trim().to_string();
                    let x = parse_town_i32(loc.next());
                    let y = parse_town_i32(loc.next());
                    let radius = parse_town_i32(loc.next());
                    let idx = events.len();
                    events.push(TownMapEvent {
                        name: name.to_string(),
                        zone,
                        x,
                        y,
                        radius,
                        auto_trigger: parse_town_bool(town_col(&cols, 4)),
                        initial_enabled: parse_town_bool(town_col(&cols, 5)),
                        persistent: parse_town_bool(town_col(&cols, 6)),
                        image: town_col(&cols, 7).to_string(),
                        actor: parse_town_event_actor(town_col(&cols, 8)),
                        effects: Vec::new(),
                    });
                    last_target = Some(TownMapEffectTarget::Event(idx));
                }
                "SCENE" => {
                    let name = town_col(&cols, 2);
                    if name.is_empty() {
                        continue;
                    }
                    let mut actors = Vec::new();
                    for field in cols.iter().skip(4) {
                        let trimmed = field.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        if let Some((chara, motion)) = trimmed.split_once(',') {
                            let chara = chara.trim();
                            let motion = motion.trim();
                            if !chara.is_empty() {
                                actors.push((chara.to_string(), motion.to_string()));
                            }
                        }
                    }
                    let idx = scenes.len();
                    scenes.push(TownMapScene {
                        name: name.to_string(),
                        zone: town_col(&cols, 3).to_string(),
                        actors,
                        effects: Vec::new(),
                    });
                    last_target = Some(TownMapEffectTarget::Scene(idx));
                }
                "EFFECT" => {
                    let kind = town_col(&cols, 2).to_ascii_uppercase();
                    let param = town_col(&cols, 3);
                    let effect = match kind.as_str() {
                        "EXIT" => {
                            let stem = param.split(',').next().unwrap_or("").trim();
                            if stem.is_empty() {
                                None
                            } else {
                                Some(TownMapEffect::Exit {
                                    script_stem: stem.to_string(),
                                })
                            }
                        }
                        "SCENE" => {
                            let scene_name = param.trim();
                            if scene_name.is_empty() {
                                None
                            } else {
                                Some(TownMapEffect::Scene {
                                    scene_name: scene_name.to_string(),
                                })
                            }
                        }
                        "EVENT" => {
                            let mut it = param.split(',');
                            let event_name = it.next().unwrap_or("").trim();
                            if event_name.is_empty() {
                                None
                            } else {
                                let enabled = parse_town_bool(it.next().unwrap_or("0"));
                                Some(TownMapEffect::EventToggle {
                                    event_name: event_name.to_string(),
                                    enabled,
                                })
                            }
                        }
                        "JUMP" => {
                            let mut it = param.split(',');
                            let zone = it.next().unwrap_or("").trim();
                            if zone.is_empty() {
                                None
                            } else {
                                Some(TownMapEffect::Jump {
                                    zone: zone.to_string(),
                                    x: parse_town_i32(it.next()),
                                    y: parse_town_i32(it.next()),
                                    facing_deg: parse_town_i32(it.next()),
                                })
                            }
                        }
                        _ => None,
                    };
                    if let Some(effect) = effect {
                        match last_target {
                            Some(TownMapEffectTarget::Event(idx)) => {
                                events[idx].effects.push(effect);
                            }
                            Some(TownMapEffectTarget::Scene(idx)) => {
                                scenes[idx].effects.push(effect);
                            }
                            None => {}
                        }
                    }
                }
                "INIT" => {
                    let time_of_day = town_col(&cols, 2).parse::<u8>().unwrap_or(0);
                    let mut p = town_col(&cols, 3).split(',');
                    let player_chara = p.next().unwrap_or("").trim().to_string();
                    let zone = p.next().unwrap_or("").trim().to_string();
                    let x = parse_town_i32(p.next());
                    let y = parse_town_i32(p.next());
                    let facing_deg = parse_town_i32(p.next());
                    let followers = town_col(&cols, 4)
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                    init = Some(TownMapInit {
                        time_of_day,
                        player_chara,
                        zone,
                        x,
                        y,
                        facing_deg,
                        followers,
                    });
                }
                _ => {}
            }
        }

        Self {
            zones,
            charas,
            events,
            scenes,
            init,
        }
    }

    pub fn zone(&self, name: &str) -> Option<&TownMapZone> {
        self.zones.iter().find(|z| z.name == name)
    }

    pub fn scene(&self, name: &str) -> Option<&TownMapScene> {
        self.scenes.iter().find(|s| s.name == name)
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

    #[test]
    fn parses_haganai_vl_flg_map_csv_settings_and_album_list() {
        let (vl_bytes, _, _) = SHIFT_JIS.encode(
            "// comment\r\n#define VL_KEYWORD_BEACHVOLLEY ?L9 //ビーチバレー\r\n#define VG_KEYWORD_BEACHVOLLEY ?G40 //ビーチバレー\r\n#define VL_TOMO_CHECK ?L997 //あるある評価\r\n",
        );
        let vl = VlFlagTable::parse(&vl_bytes).unwrap();
        assert_eq!(vl.entries.len(), 3);
        let e = vl.find_by_name("VL_KEYWORD_BEACHVOLLEY").unwrap();
        assert!(!e.is_global);
        assert_eq!(e.var_id, 9);
        assert_eq!(e.comment.as_deref(), Some("ビーチバレー"));
        assert_eq!(vl.name_for(true, 40), Some("VG_KEYWORD_BEACHVOLLEY"));
        assert_eq!(vl.name_for(false, 997), Some("VL_TOMO_CHECK"));

        let (map_bytes, _, _) = SHIFT_JIS.encode(
            ",マップ定義,名前,配置画像,X,Y,W,H\r\n\
             ON,SET_MAP,無人島,mujin_hiru,0,0,480,272\r\n\
             ON,SET_PLACE,無人島,波打ち際,355,210,_0021yoz0,1,yozo_03,52,80,2,2,0.8,0,1,2,2,1\r\n\
             ON,SET_PLACE,無人島,海,400,135,_0021sen0,1,sena_02,55,80,2,1,0.8,0,2,0,0,2\r\n\
             ON,SET_CHARA,yozo_03\r\n\
             ON,SET_BG,bg\r\n",
        );
        let map = HaganaiMapCsv::parse(&map_bytes).unwrap();
        assert_eq!(map.maps.len(), 1);
        assert_eq!(map.maps[0].image_name, "mujin_hiru");
        assert_eq!(map.places.len(), 2);
        assert_eq!(map.places[0].script_stem, "_0021yoz0");
        assert!((map.places[0].scale - 0.8).abs() < 1e-5);
        assert_eq!(map.places[0].nav, [1, 2, 2, 1]);
        let vis = map.visible_places(&[0]);
        assert_eq!(vis.len(), 1);
        assert_eq!(vis[0].1.place_name, "海");
        assert_eq!(map.charas, vec!["yozo_03"]);
        assert_eq!(map.bgs, vec!["bg"]);

        let settings = HaganaiMapSettings::parse(b"SET_MAP, 3\r\nSET_PLACE, 3\r\n").unwrap();
        assert_eq!(settings.get("SET_MAP"), Some(3));
        assert_eq!(settings.get("SET_PLACE"), Some(3));

        let (album_bytes, _, _) = SHIFT_JIS.encode(
            "\"#line 1 \"\"temp2.txt\"\"\"\r\n\
             \"#line 3 \"\"temp2.txt\"\"\",,,,,,,,,,,,\r\n\
             隣人部活動中,0,-1,,,,0,,,,,,\r\n\
             合宿だ！,-2,,,,,-1,,,,,,\r\n",
        );
        let album = HaganaiAlbumList::parse(&album_bytes).unwrap();
        assert_eq!(album.entries.len(), 2);
        assert_eq!(album.entries[0].title, "隣人部活動中");
        assert_eq!(album.entries[0].event_image_ids, vec![0, 1]);
        assert_eq!(album.entries[0].commentary_ids, vec![0]);
        assert_eq!(album.entries[1].event_image_ids, vec![2]);
        assert_eq!(album.entries[1].commentary_ids, vec![1]);
    }

    #[test]
    fn parses_ookami_and_henneko_tables() {
        let lsi6 = LoadScriptImageTable::parse(b"A_AA01A.txt,0,0,1,1,1\r\n").unwrap();
        assert_eq!(lsi6.entries[0].extra_flag, Some(1));

        let (ap_entry, _, _) = SHIFT_JIS.encode("START:\r\n九澄博士");
        let ap_gpda = ogw_vfs::build_synthetic_gpda(&[("", &ap_entry)]);
        let ap = OokamiActpedia::parse(&ap_gpda).unwrap();
        assert_eq!(ap.entries.len(), 1);
        let apm = OokamiActpediaMap::parse(&ap_gpda).unwrap();
        assert_eq!(apm.snapshots.len(), 1);

        let (layout_sjis, _, _) = SHIFT_JIS.encode("\t人,九澄博士,AP01\t\r\n");
        let layout = OokamiActpediaLayout::parse(&layout_sjis).unwrap();
        assert_eq!(layout.node_ids.len(), 1);
        assert_eq!(layout.node_ids[0].2, "AP01");

        let links = OokamiActpediaLinks::parse(b"32, 25, 72, \r\n").unwrap();
        assert_eq!(links.links[0], vec![32, 25, 72]);

        let ok_album = OokamiAlbumList::parse(b"143\r\n4,5,6\r\n").unwrap();
        assert_eq!(ok_album.slots, vec![vec![143], vec![4, 5, 6]]);

        let (name_sjis, _, _) = SHIFT_JIS.encode("ON,0,CN_00,横寺\r\n");
        let hname = HennekoNameTable::parse(&name_sjis).unwrap();
        assert_eq!(hname.entries[0].display_name, "横寺");

        let hface = HennekoCharaFaceTable::parse(b"0,AZUM_2C,19,0\r\n").unwrap();
        assert_eq!(hface.entries[0].face_count, 19);

        let hmanpu = HennekoManpuMap::parse(b"ON,C,175,0,10,-20\r\n").unwrap();
        assert_eq!(hmanpu.rows[0].offsets, vec![(10, -20)]);

        let (linq_sjis, _, _) = SHIFT_JIS.encode(",0,耳\r\n");
        let hlinq = HennekoCharaLinq::parse(&linq_sjis).unwrap();
        assert_eq!(hlinq.rows[0][2], "耳");

        let (fc_sjis, _, _) = SHIFT_JIS.encode("ON,TIME_ZONE,0,朝\r\n");
        let hfc = HennekoFlowchartCsv::parse(&fc_sjis).unwrap();
        assert_eq!(hfc.rows.len(), 1);

        let (ha_sjis, _, _) = SHIFT_JIS.encode("\"イベント０１\",\"0\",(0),(1),,,(0)\r\n");
        let halbum = HennekoAlbumList::parse(&ha_sjis).unwrap();
        assert_eq!(halbum.entries[0].event_image_ids, vec![0, 1]);
        assert_eq!(halbum.entries[0].commentary_ids, vec![0]);

        let (ms_sjis, _, _) = SHIFT_JIS.encode("ON,SET,0,0,梓のクラス\r\n");
        let hms = HennekoMapSelectCsv::parse(&ms_sjis).unwrap();
        assert_eq!(hms.places[0].name, "梓のクラス");

        let (nk_sjis, _, _) = SHIFT_JIS.encode("ON,17,0,-1,-1,200,色変更,説明\r\n");
        let hnk = HennekoNekogamiCsv::parse(&nk_sjis).unwrap();
        assert_eq!(hnk.wishes[0].unlock_type, -1);
        assert_eq!(hnk.wishes[0].cost, 200);
    }

    #[test]
    fn parses_gen30_csvs_and_env_extra_tables() {
        let (scene_sjis, _, _) = SHIFT_JIS.encode(
            "ON,0,桐乃,2013/01/01,オープニング,説明文,1,OP000.txt,SC_001\r\nOFF,1,x,y,z,w,0,a.txt,SC_002\r\n",
        );
        let scenes = SceneListCsv::parse(&scene_sjis).unwrap();
        assert_eq!(scenes.entries.len(), 1);
        assert_eq!(scenes.entries[0].chara_label, "桐乃");
        assert_eq!(
            scenes.find_by_scene_id("SC_001").unwrap().script_filename,
            "OP000.txt"
        );

        let ev_csv =
            EventListCsv::parse(b"ON,2013,4,10,EV_001,TAG_A\r\nOFF,2013,4,11,EV_002,TAG_B\r\n")
                .unwrap();
        assert_eq!(ev_csv.entries.len(), 2);
        assert!(ev_csv.entries[0].enabled);
        assert!(!ev_csv.entries[1].enabled);
        assert_eq!(ev_csv.entries[0].script_stem, "EV_001");

        let (model_sjis, _, _) = SHIFT_JIS.encode("制服,kirino_uniform\r\n私服,kirino_casual\r\n");
        let models = ModelCsv::parse(&model_sjis).unwrap();
        assert_eq!(models.find_bundle("私服"), Some("kirino_casual"));

        let mut cg_bin = vec![0u8; 7]; // intentionally unaligned header padding
        cg_bin.extend_from_slice(&3u32.to_le_bytes());
        push_utf16_str(&mut cg_bin, "ＣＧタイトル");
        push_utf16_str(&mut cg_bin, "ev001a.dds.phyre");
        push_utf16_str(&mut cg_bin, "ev001b.dds.phyre");
        let cg_list = EnvExtraCgList::parse(&cg_bin).unwrap();
        assert_eq!(cg_list.groups.len(), 1);
        assert_eq!(cg_list.groups[0].title, "ＣＧタイトル");
        assert_eq!(
            cg_list.groups[0].cg_names,
            vec!["ev001a.dds.phyre", "ev001b.dds.phyre"]
        );

        let mut music_bin = vec![0u8; EnvExtraMusic::COUNT_OFFSET];
        music_bin.extend_from_slice(&2u32.to_le_bytes());
        push_utf16_str(&mut music_bin, "メインテーマ");
        push_utf16_str(&mut music_bin, "02:30");
        music_bin.extend_from_slice(&1i32.to_le_bytes());
        music_bin.extend_from_slice(&1i32.to_le_bytes());
        music_bin.extend_from_slice(&0.85f32.to_bits().to_le_bytes());
        push_utf16_str(&mut music_bin, "日常");
        push_utf16_str(&mut music_bin, "01:45");
        music_bin.extend_from_slice(&2i32.to_le_bytes());
        music_bin.extend_from_slice(&0i32.to_le_bytes());
        music_bin.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
        let music = EnvExtraMusic::parse(&music_bin).unwrap();
        assert_eq!(music.entries.len(), 2);
        assert_eq!(music.entries[0].title, "メインテーマ");
        assert_eq!(music.entries[0].track_id, 1);
        assert!((music.entries[0].volume_scale - 0.85).abs() < 1e-5);
        assert_eq!(music.entries[1].unlock_flag, 0);

        let mut theater_bin = vec![0u8; 5]; // unaligned padding
        push_utf16_str(&mut theater_bin, "op.usm");
        push_utf16_str(&mut theater_bin, "オープニング");
        push_utf16_str(&mut theater_bin, "th_op.dds.phyre");
        push_utf16_str(&mut theater_bin, "ed.usm");
        push_utf16_str(&mut theater_bin, "エンディング");
        push_utf16_str(&mut theater_bin, "th_ed.dds.phyre");
        let theater = EnvExtraTheater::parse(&theater_bin).unwrap();
        assert_eq!(theater.entries.len(), 2);
        assert_eq!(theater.entries[0].filename, "op.usm");
        assert_eq!(theater.entries[0].title, "オープニング");
        assert_eq!(theater.entries[0].thumbnail, "th_op.dds.phyre");
        assert_eq!(theater.entries[1].filename, "ed.usm");
    }

    #[test]
    fn parses_town_map_csv_shift_jis_and_utf8() {
        let csv_text = "\
,コメント行,説明,,,,,,,,,,,\r\n\
ON,,,,,,,,,,,,\r\n\
on,ZONE,郊外,GEO10G,\"ZONE10_AB,ZONE10_AF\",\"ZONE0,ZONE0\",\"ZONE0,ZONE0\",\"380,8\",\"75,20\",,,\"学校閉,440,135,290\",\r\n\
ON,ZONE,夜のみ,GEO20G,\"ZONE0,ZONE0\",\"ZONE0,ZONE0\",\"ZONE20_CB,ZONE20_CF\",\"10,20\",\"30,40\",\"郊外,100,200,90\",,,\r\n\
ON,ZONE,空背景,GEO00G,\"ZONE0,ZONE0\",\"\",\"ZONE0,ZONE0\",\"0,0\",\"0,0\",,,,\r\n\
ON,CHARA,さくら,Sakura00,,,,,,,,,\r\n\
ON,EFFECT,EXIT,\"ignored_orphan,0,0,0\",,,,,,,,,\r\n\
ON,EVENT,遷移時発生,\"住宅街1,300,22,480\",1,1,0,,,,,,\r\n\
ON,EFFECT,SCENE,トリガー,,,,,,,,,\r\n\
ON,EVENT,北村,\"住宅街1,300,22,48\",0,1,0,,\"北村,0011ktm0,300,22,0\",,,,\r\n\
ON,EFFECT,EVENT,\"0035tig0_3,1\",,,,,,,,,\r\n\
ON,EFFECT,JUMP,\"学校内1,240,80,75\",,,,,,,,,\r\n\
ON,EVENT,学校内へ,\"学校開,260,60,48\",0,1,1,EVENT2A,,,,,\r\n\
ON,SCENE,トリガー,住宅街1,\"竜児,0011koh0_R\",\"幸太,0011koh0_K\",,,,,,,\r\n\
ON,EFFECT,EXIT,\"0011koh0,0,0,0\",,,,,,,,,\r\n\
ON,EFFECT,EVENT,\"flag_off,0\",,,,,,,,,\r\n\
ON,INIT,0,\"竜児,住宅街1,375,101,0\",\"大河,亜美\",,,,,,,,\r\n\
OFF,CHARA,無効キャラ,Disabled00,,,,,,,,,\r\n\
ON,CHARA,\"引用\"\"名\",Quote00,,,,,,,,,\r\n";

        let (sjis_bytes, _, _) = SHIFT_JIS.encode(csv_text);
        let parsed_sjis = TownMapCsv::parse(&sjis_bytes);
        let parsed_utf8 = TownMapCsv::parse(csv_text.as_bytes());
        assert_eq!(parsed_sjis, parsed_utf8);

        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice(csv_text.as_bytes());
        assert_eq!(TownMapCsv::parse(&utf8_bom), parsed_utf8);

        let map = parsed_sjis;
        assert_eq!(map.zones.len(), 3);
        let z0 = map.zone("郊外").unwrap();
        assert_eq!(z0.geo_id, "GEO10G");
        assert_eq!(z0.day_bg, "ZONE10_AB");
        assert_eq!(z0.day_fg, "ZONE10_AF");
        assert_eq!(z0.evening_bg, "ZONE0");
        assert_eq!(z0.map_pos, (380, 8));
        assert_eq!(z0.map_inner_pos, (75, 20));
        assert_eq!(
            z0.links,
            [
                None,
                None,
                Some(TownMapZoneLink {
                    dest_zone: "学校閉".into(),
                    spawn_x: 440,
                    spawn_y: 135,
                    facing_deg: 290,
                }),
                None,
            ]
        );
        // bg_fg_for_time fallback checks
        assert_eq!(z0.bg_fg_for_time(0), ("ZONE10_AB", "ZONE10_AF"));
        assert_eq!(z0.bg_fg_for_time(1), ("ZONE10_AB", "ZONE10_AF"));
        assert_eq!(z0.bg_fg_for_time(2), ("ZONE10_AB", "ZONE10_AF"));

        let z1 = map.zone("夜のみ").unwrap();
        assert_eq!(z1.bg_fg_for_time(0), ("ZONE20_CB", "ZONE20_CF"));
        assert_eq!(z1.bg_fg_for_time(1), ("ZONE20_CB", "ZONE20_CF"));
        assert_eq!(z1.bg_fg_for_time(2), ("ZONE20_CB", "ZONE20_CF"));
        assert_eq!(
            z1.links[0],
            Some(TownMapZoneLink {
                dest_zone: "郊外".into(),
                spawn_x: 100,
                spawn_y: 200,
                facing_deg: 90,
            })
        );

        let z2 = map.zone("空背景").unwrap();
        assert_eq!(z2.bg_fg_for_time(1), ("", ""));

        assert_eq!(
            TownMapZone::zone_image_to_gim_stem("ZONE30_AB"),
            Some("map30_ab".into())
        );
        assert_eq!(
            TownMapZone::zone_image_to_gim_stem(" zone10_af "),
            Some("map10_af".into())
        );
        assert_eq!(TownMapZone::zone_image_to_gim_stem("ZONE0"), None);
        assert_eq!(TownMapZone::zone_image_to_gim_stem("zone0"), None);
        assert_eq!(TownMapZone::zone_image_to_gim_stem("   "), None);
        assert_eq!(
            TownMapZone::zone_image_to_gim_stem("CUSTOM_BG"),
            Some("custom_bg".into())
        );

        // Chara entries (ignores OFF row, unescapes RFC-4180 quotes)
        assert_eq!(
            map.charas,
            vec![
                TownMapChara {
                    name: "さくら".into(),
                    data_name: "Sakura00".into(),
                },
                TownMapChara {
                    name: "引用\"名".into(),
                    data_name: "Quote00".into(),
                },
            ]
        );

        // Event entries & EFFECT attachment
        assert_eq!(map.events.len(), 3);
        let ev0 = &map.events[0];
        assert_eq!(ev0.name, "遷移時発生");
        assert_eq!(ev0.zone, "住宅街1");
        assert_eq!((ev0.x, ev0.y, ev0.radius), (300, 22, 480));
        assert!(ev0.auto_trigger);
        assert!(ev0.initial_enabled);
        assert!(!ev0.persistent);
        assert!(ev0.image.is_empty());
        assert_eq!(ev0.actor, None);
        assert_eq!(
            ev0.effects,
            vec![TownMapEffect::Scene {
                scene_name: "トリガー".into(),
            }]
        );

        let ev1 = &map.events[1];
        assert_eq!(ev1.name, "北村");
        assert!(!ev1.auto_trigger);
        assert!(ev1.initial_enabled);
        assert!(!ev1.persistent);
        assert_eq!(
            ev1.actor,
            Some(TownMapEventActor {
                chara_name: "北村".into(),
                motion: "0011ktm0".into(),
                x: 300,
                y: 22,
                facing_deg: 0,
            })
        );
        assert_eq!(
            ev1.effects,
            vec![
                TownMapEffect::EventToggle {
                    event_name: "0035tig0_3".into(),
                    enabled: true,
                },
                TownMapEffect::Jump {
                    zone: "学校内1".into(),
                    x: 240,
                    y: 80,
                    facing_deg: 75,
                },
            ]
        );

        let ev2 = &map.events[2];
        assert_eq!(ev2.name, "学校内へ");
        assert!(ev2.persistent);
        assert_eq!(ev2.image, "EVENT2A");
        assert!(ev2.effects.is_empty());

        // Scene entry & EFFECT attachment
        assert_eq!(map.scenes.len(), 1);
        let sc = map.scene("トリガー").unwrap();
        assert_eq!(sc.zone, "住宅街1");
        assert_eq!(
            sc.actors,
            vec![
                ("竜児".into(), "0011koh0_R".into()),
                ("幸太".into(), "0011koh0_K".into()),
            ]
        );
        assert_eq!(
            sc.effects,
            vec![
                TownMapEffect::Exit {
                    script_stem: "0011koh0".into(),
                },
                TownMapEffect::EventToggle {
                    event_name: "flag_off".into(),
                    enabled: false,
                },
            ]
        );
        assert!(map.scene("存在しない").is_none());
        assert!(map.zone("存在しない").is_none());

        // Init entry
        assert_eq!(
            map.init,
            Some(TownMapInit {
                time_of_day: 0,
                player_chara: "竜児".into(),
                zone: "住宅街1".into(),
                x: 375,
                y: 101,
                facing_deg: 0,
                followers: vec!["大河".into(), "亜美".into()],
            })
        );
    }
}
