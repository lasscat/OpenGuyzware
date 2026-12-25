//! Clean-room format-generic parsers for Gen 3.0 (PS3 PhyreEngine) data tables:
//! - Motion mapping & blending (`motion.csv`, `motion_change_list.csv`, `motion_list.dat/*.csv`,
//!   `motion_complement.dat/*.csv`)
//! - Free Photo / Free View catalogs (`free_photo_costume.csv`, `free_photo_stage.csv`,
//!   `costume_data.csv`, `stage_data.csv`, `free_view_chara.csv`, `free_view_acc.csv`,
//!   `ENV_FREE_PHOTO_SESSION.DAT`)
//! - Social-feed (SNS) CSV tables & `ENV_SNS.DAT`
//! - Ending movie overlay keyframe scripts (`ending_movie_script.dat/*.csv`)

use ogw_vfs::maybe_gunzip;
use serde::{Deserialize, Serialize};

use crate::error::{Result, ScriptError};
use crate::text::decode_shift_jis;

fn read_u16_le(data: &[u8], pos: &mut usize, file: &'static str, field: &str) -> Result<u16> {
    if pos.saturating_add(2) > data.len() {
        return Err(ScriptError::InvalidConfig {
            file,
            reason: format!("EOF reading {field} at 0x{:x}", *pos),
        });
    }
    let v = u16::from_le_bytes([data[*pos], data[*pos + 1]]);
    *pos += 2;
    Ok(v)
}

fn read_i16_le(data: &[u8], pos: &mut usize, file: &'static str, field: &str) -> Result<i16> {
    Ok(read_u16_le(data, pos, file, field)? as i16)
}

fn read_u32_le(data: &[u8], pos: &mut usize, file: &'static str, field: &str) -> Result<u32> {
    if pos.saturating_add(4) > data.len() {
        return Err(ScriptError::InvalidConfig {
            file,
            reason: format!("EOF reading {field} at 0x{:x}", *pos),
        });
    }
    let v = u32::from_le_bytes(data[*pos..*pos + 4].try_into().unwrap());
    *pos += 4;
    Ok(v)
}

fn read_f32_le(data: &[u8], pos: &mut usize, file: &'static str, field: &str) -> Result<f32> {
    Ok(f32::from_bits(read_u32_le(data, pos, file, field)?))
}

fn read_utf16_str(data: &[u8], pos: &mut usize, file: &'static str, field: &str) -> Result<String> {
    let char_count = read_u32_le(data, pos, file, field)? as usize;
    let byte_len = char_count
        .checked_mul(2)
        .ok_or_else(|| ScriptError::InvalidConfig {
            file,
            reason: format!("overflow reading {field} char_count={char_count}"),
        })?;
    if pos.saturating_add(byte_len) > data.len() {
        return Err(ScriptError::InvalidConfig {
            file,
            reason: format!(
                "{field} length {char_count} ({byte_len} bytes) exceeds buffer at 0x{:x}",
                *pos
            ),
        });
    }
    let units: Vec<u16> = data[*pos..*pos + byte_len]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    *pos += byte_len;
    let mut s = String::from_utf16_lossy(&units);
    while s.ends_with('\0') {
        s.pop();
    }
    Ok(s)
}

fn split_csv_row(line: &str) -> Vec<&str> {
    let mut cols = Vec::new();
    let bytes = line.as_bytes();
    let mut start = 0usize;
    let mut in_quotes = false;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => in_quotes = !in_quotes,
            b',' if !in_quotes => {
                cols.push(&line[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    cols.push(&line[start..]);
    cols
}

fn clean_col(s: &str) -> &str {
    s.trim().trim_matches('"').trim()
}

fn parse_i32_col(cols: &[&str], idx: usize) -> i32 {
    cols.get(idx)
        .and_then(|s| clean_col(s).parse::<i32>().ok())
        .unwrap_or(0)
}

fn parse_u32_col(cols: &[&str], idx: usize) -> u32 {
    cols.get(idx)
        .and_then(|s| clean_col(s).parse::<u32>().ok())
        .unwrap_or(0)
}

fn parse_u8_col(cols: &[&str], idx: usize) -> u8 {
    cols.get(idx)
        .and_then(|s| clean_col(s).parse::<u8>().ok())
        .unwrap_or(0)
}

fn parse_u16_col(cols: &[&str], idx: usize) -> u16 {
    cols.get(idx)
        .and_then(|s| clean_col(s).parse::<u16>().ok())
        .unwrap_or(0)
}

fn parse_f32_col(cols: &[&str], idx: usize, default: f32) -> f32 {
    cols.get(idx)
        .and_then(|s| clean_col(s).parse::<f32>().ok())
        .unwrap_or(default)
}

fn decode_csv_text(data: &[u8]) -> Result<String> {
    let raw = maybe_gunzip(data)?;
    Ok(decode_shift_jis(&raw))
}

/// Strips inline `RUBY<base>RT<reading>/RUBY` furigana markup, keeping `<base>`.
pub fn strip_ruby_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("RUBY") {
        out.push_str(&rest[..start]);
        let after_ruby = &rest[start + 4..];
        let Some(end_rel) = after_ruby.find("/RUBY") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner = &after_ruby[..end_rel];
        if let Some(rt_pos) = inner.find("RT") {
            out.push_str(&inner[..rt_pos]);
        } else {
            out.push_str(inner);
        }
        rest = &after_ruby[end_rel + 5..];
    }
    out.push_str(rest);
    out
}

// === Motion Tables ===

/// Entry in Gen 3.0 `motion.csv` mapping a display label to a motion archive stem.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MotionArchiveEntry {
    pub label: String,
    pub archive_stem: String,
}

/// Parsed Gen 3.0 `motion.csv` archive index.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MotionArchiveCsv {
    pub entries: Vec<MotionArchiveEntry>,
}

impl MotionArchiveCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let text = decode_csv_text(data)?;
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r').trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
                continue;
            }
            let cols = split_csv_row(trimmed);
            if cols.len() < 2 {
                continue;
            }
            let label = clean_col(cols[0]).to_string();
            let archive_stem = clean_col(cols[1]).to_string();
            if !label.is_empty() && !archive_stem.is_empty() {
                entries.push(MotionArchiveEntry {
                    label,
                    archive_stem,
                });
            }
        }
        Ok(Self { entries })
    }
}

/// Entry in Gen 3.0 `motion_change_list.csv`: `costume_name, motion_bundle_stem`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MotionChangeEntry {
    pub costume_name: String,
    pub motion_bundle_stem: String,
}

/// Parsed Gen 3.0 `motion_change_list.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MotionChangeListCsv {
    pub entries: Vec<MotionChangeEntry>,
}

impl MotionChangeListCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let text = decode_csv_text(data)?;
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r').trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
                continue;
            }
            let cols = split_csv_row(trimmed);
            if cols.len() < 2 {
                continue;
            }
            let costume_name = clean_col(cols[0]).to_string();
            let motion_bundle_stem = clean_col(cols[1]).to_string();
            if !costume_name.is_empty() && !motion_bundle_stem.is_empty() {
                entries.push(MotionChangeEntry {
                    costume_name,
                    motion_bundle_stem,
                });
            }
        }
        Ok(Self { entries })
    }

    pub fn find_bundle(&self, costume_name: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|e| e.costume_name == costume_name)
            .map(|e| e.motion_bundle_stem.as_str())
    }
}

/// Classification of a motion entry in `motion_list.dat/*.csv`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum MotionKind {
    /// Looping idle pose (`OP 1007` flag `0`).
    Idle,
    /// One-shot gesture / reaction (`OP 1007` flag `1`).
    Behave,
}

impl MotionKind {
    pub fn is_looping(self) -> bool {
        matches!(self, Self::Idle)
    }
}

/// Entry in Gen 3.0 `motion_list.dat/*.csv`: `ON, motion_name, IDLE|BEHAVE, clip_stem`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MotionListEntry {
    pub motion_name: String,
    pub kind: MotionKind,
    pub clip_stem: String,
}

/// Parsed Gen 3.0 `motion_list.dat/*.csv` table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MotionListCsv {
    pub entries: Vec<MotionListEntry>,
}

impl MotionListCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let text = decode_csv_text(data)?;
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r');
            if trimmed.trim().is_empty() {
                continue;
            }
            let cols = split_csv_row(trimmed);
            if cols.len() < 4 || !clean_col(cols[0]).eq_ignore_ascii_case("ON") {
                continue;
            }
            let motion_name = clean_col(cols[1]).to_string();
            let kind = match clean_col(cols[2]).to_ascii_uppercase().as_str() {
                "IDLE" => MotionKind::Idle,
                "BEHAVE" => MotionKind::Behave,
                _ => continue,
            };
            let clip_stem = clean_col(cols[3]).to_string();
            if !motion_name.is_empty() && !clip_stem.is_empty() {
                entries.push(MotionListEntry {
                    motion_name,
                    kind,
                    clip_stem,
                });
            }
        }
        Ok(Self { entries })
    }

    pub fn find(&self, motion_name: &str) -> Option<&MotionListEntry> {
        self.entries
            .iter()
            .find(|e| e.motion_name.eq_ignore_ascii_case(motion_name))
    }
}

/// Easing curve selector stored in `motion_complement.dat/*.csv`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum MotionEasing {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    Other(u8),
}

impl MotionEasing {
    pub fn from_code(code: u8) -> Self {
        match code {
            0 => Self::Linear,
            1 => Self::EaseIn,
            2 => Self::EaseOut,
            3 => Self::EaseInOut,
            other => Self::Other(other),
        }
    }

    /// Evaluates the normalized easing curve for `t` clamped to `[0.0, 1.0]`.
    pub fn evaluate(self, t: f32) -> f32 {
        let u = t.clamp(0.0, 1.0);
        match self {
            Self::EaseIn => u * u,
            Self::EaseOut => 1.0 - (1.0 - u) * (1.0 - u),
            Self::EaseInOut => u * u * (3.0 - 2.0 * u),
            Self::Linear | Self::Other(_) => u,
        }
    }
}

/// Transition blend step entry parsed from Gen 3.0 `motion_complement.dat/*.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MotionComplementEntry {
    pub from_motion: String,
    pub to_motion: String,
    pub clip_stem: String,
    /// `true` when the complement clip plays in reverse (`reverse_flag == 2`).
    pub reverse: bool,
    pub reverse_flag: u8,
    pub blend_ms: u32,
    pub easing: MotionEasing,
}

/// Parsed Gen 3.0 `motion_complement.dat/*.csv` transition blend table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MotionComplementCsv {
    pub entries: Vec<MotionComplementEntry>,
}

impl MotionComplementCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let text = decode_csv_text(data)?;
        let mut entries = Vec::new();
        let mut current_pair: Option<(String, String)> = None;

        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r');
            if trimmed.trim().is_empty() {
                continue;
            }
            let cols = split_csv_row(trimmed);
            if cols.len() < 4 {
                continue;
            }
            let marker = clean_col(cols[0]).to_ascii_uppercase();
            if marker != "OM" && marker != "ON" {
                continue;
            }
            let kind = clean_col(cols[1]).to_ascii_uppercase();
            match kind.as_str() {
                "MOTION" => {
                    let from_m = clean_col(cols[2]).to_string();
                    let to_m = clean_col(cols[3]).to_string();
                    current_pair = Some((from_m, to_m));
                }
                "COMPLEMENT" => {
                    let Some((ref from_m, ref to_m)) = current_pair else {
                        continue;
                    };
                    let clip_stem = clean_col(cols[2]).to_string();
                    let reverse_flag = parse_u8_col(&cols, 3);
                    let blend_ms = parse_u32_col(&cols, 4);
                    let easing = MotionEasing::from_code(parse_u8_col(&cols, 5));
                    entries.push(MotionComplementEntry {
                        from_motion: from_m.clone(),
                        to_motion: to_m.clone(),
                        clip_stem,
                        reverse: reverse_flag == 2,
                        reverse_flag,
                        blend_ms,
                        easing,
                    });
                }
                _ => {}
            }
        }
        Ok(Self { entries })
    }

    pub fn find_transition(
        &self,
        from_motion: &str,
        to_motion: &str,
    ) -> Vec<&MotionComplementEntry> {
        self.entries
            .iter()
            .filter(|e| {
                e.from_motion.eq_ignore_ascii_case(from_motion)
                    && e.to_motion.eq_ignore_ascii_case(to_motion)
            })
            .collect()
    }
}

// === Free Photo & Free View Tables ===

/// Entry in Gen 3.0 `free_photo_costume.csv` (`ON, COSTUME, ...`, 33 columns).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FreePhotoCostumeEntry {
    pub heroine_name: String,
    pub costume_name: String,
    pub call_name: String,
    /// Per-stage allow flags (`true` when permitted on that stage index).
    pub stage_allowed: Vec<bool>,
}

/// Parsed Gen 3.0 `free_photo_costume.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FreePhotoCostumeCsv {
    pub entries: Vec<FreePhotoCostumeEntry>,
}

impl FreePhotoCostumeCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let text = decode_csv_text(data)?;
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r');
            if trimmed.trim().is_empty() {
                continue;
            }
            let cols = split_csv_row(trimmed);
            if cols.len() < 5
                || !clean_col(cols[0]).eq_ignore_ascii_case("ON")
                || !clean_col(cols[1]).eq_ignore_ascii_case("COSTUME")
            {
                continue;
            }
            let stage_allowed = cols[5..]
                .iter()
                .map(|c| clean_col(c).parse::<i32>().unwrap_or(0) != 0)
                .collect();
            entries.push(FreePhotoCostumeEntry {
                heroine_name: clean_col(cols[2]).to_string(),
                costume_name: clean_col(cols[3]).to_string(),
                call_name: clean_col(cols[4]).to_string(),
                stage_allowed,
            });
        }
        Ok(Self { entries })
    }
}

/// Entry in Gen 3.0 `free_photo_stage.csv` (`ON, STAGE, display_name, call_name`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FreePhotoStageEntry {
    pub display_name: String,
    pub call_name: String,
}

/// Parsed Gen 3.0 `free_photo_stage.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FreePhotoStageCsv {
    pub entries: Vec<FreePhotoStageEntry>,
}

impl FreePhotoStageCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let text = decode_csv_text(data)?;
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r');
            if trimmed.trim().is_empty() {
                continue;
            }
            let cols = split_csv_row(trimmed);
            if cols.len() < 4
                || !clean_col(cols[0]).eq_ignore_ascii_case("ON")
                || !clean_col(cols[1]).eq_ignore_ascii_case("STAGE")
            {
                continue;
            }
            entries.push(FreePhotoStageEntry {
                display_name: clean_col(cols[2]).to_string(),
                call_name: clean_col(cols[3]).to_string(),
            });
        }
        Ok(Self { entries })
    }
}

/// Indexed entry in Gen 3.0 `photo_data.dat/{costume_data,stage_data}.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PhotoIndexEntry {
    pub kind: String,
    pub index: u32,
    pub name: String,
    pub extra: Vec<String>,
}

/// Parsed Gen 3.0 `photo_data.dat/{costume_data,stage_data}.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PhotoIndexCsv {
    pub entries: Vec<PhotoIndexEntry>,
}

impl PhotoIndexCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let text = decode_csv_text(data)?;
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r');
            if trimmed.trim().is_empty() {
                continue;
            }
            let cols = split_csv_row(trimmed);
            if cols.len() < 4 || !clean_col(cols[0]).eq_ignore_ascii_case("ON") {
                continue;
            }
            let extra = cols[4..]
                .iter()
                .map(|c| clean_col(c).to_string())
                .filter(|s| !s.is_empty())
                .collect();
            entries.push(PhotoIndexEntry {
                kind: clean_col(cols[1]).to_string(),
                index: parse_u32_col(&cols, 2),
                name: clean_col(cols[3]).to_string(),
                extra,
            });
        }
        Ok(Self { entries })
    }
}

/// Entry in Gen 3.0 `free_view_chara.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FreeViewCharaEntry {
    pub label: String,
    pub thumbnail: String,
    pub rect: [i32; 4],
    pub tex_size: [i32; 2],
}

/// Parsed Gen 3.0 `free_view_chara.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FreeViewCharaCsv {
    pub entries: Vec<FreeViewCharaEntry>,
}

impl FreeViewCharaCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let text = decode_csv_text(data)?;
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r').trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
                continue;
            }
            let cols = split_csv_row(trimmed);
            if cols.len() < 2 {
                continue;
            }
            let label = clean_col(cols[0]).to_string();
            let thumbnail = clean_col(cols[1]).to_string();
            if label.is_empty() || thumbnail.is_empty() {
                continue;
            }
            entries.push(FreeViewCharaEntry {
                label,
                thumbnail,
                rect: [
                    parse_i32_col(&cols, 2),
                    parse_i32_col(&cols, 3),
                    parse_i32_col(&cols, 4),
                    parse_i32_col(&cols, 5),
                ],
                tex_size: [parse_i32_col(&cols, 6), parse_i32_col(&cols, 7)],
            });
        }
        Ok(Self { entries })
    }
}

/// Entry in Gen 3.0 `free_view_acc.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FreeViewAccEntry {
    pub label: String,
    pub thumbnail: String,
}

/// Parsed Gen 3.0 `free_view_acc.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FreeViewAccCsv {
    pub entries: Vec<FreeViewAccEntry>,
}

impl FreeViewAccCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let text = decode_csv_text(data)?;
        let mut entries = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r').trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
                continue;
            }
            let cols = split_csv_row(trimmed);
            if cols.len() < 2 {
                continue;
            }
            let label = clean_col(cols[0]).to_string();
            let thumbnail = clean_col(cols[1]).to_string();
            if !label.is_empty() && !thumbnail.is_empty() {
                entries.push(FreeViewAccEntry { label, thumbnail });
            }
        }
        Ok(Self { entries })
    }
}

/// Per-character defaults stored in `ENV_FREE_PHOTO_SESSION.DAT`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FreePhotoHeroineDefault {
    pub default_costumes: Vec<String>,
    pub pair_count: u32,
    pub camera_a: i16,
    pub y_offset: i16,
    pub screen_bounds: [i16; 4],
    pub bg_thumbnails: Vec<String>,
    pub default_accessory: String,
}

/// Stage entry stored in `ENV_FREE_PHOTO_SESSION.DAT`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FreePhotoStageEntryBin {
    pub display_label: String,
    pub bg_texture: String,
}

/// Parsed Gen 3.0 binary `ENV_FREE_PHOTO_SESSION.DAT`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvFreePhotoSession {
    pub version: u16,
    pub heroine_count: u32,
    pub total_costume_count: u32,
    pub defaults: Vec<FreePhotoHeroineDefault>,
    pub stages: Vec<FreePhotoStageEntryBin>,
    pub costume_label_groups: Vec<Vec<String>>,
    pub empty_message: String,
}

impl EnvFreePhotoSession {
    const FILE: &'static str = "ENV_FREE_PHOTO_SESSION.DAT";
    pub const DEFAULTS_OFFSET: usize = 0x0630;

    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < Self::DEFAULTS_OFFSET + 4 {
            return Err(ScriptError::InvalidConfig {
                file: Self::FILE,
                reason: "buffer shorter than defaults section offset 0x0630".into(),
            });
        }
        let version = u16::from_le_bytes([data[0], data[1]]);
        let mut hpos = 2usize;
        let heroine_count = read_u32_le(data, &mut hpos, Self::FILE, "heroine_count")?;
        let total_costume_count = read_u32_le(data, &mut hpos, Self::FILE, "total_costume_count")?;

        let mut pos = Self::DEFAULTS_OFFSET;
        let def_count = read_u32_le(data, &mut pos, Self::FILE, "defaults count")? as usize;
        let mut defaults = Vec::with_capacity(def_count.min(64));
        for _ in 0..def_count {
            let dc = read_u32_le(data, &mut pos, Self::FILE, "default_costume_count")? as usize;
            let mut default_costumes = Vec::with_capacity(dc.min(64));
            for _ in 0..dc {
                default_costumes.push(read_utf16_str(data, &mut pos, Self::FILE, "costume")?);
            }
            let pair_count = read_u32_le(data, &mut pos, Self::FILE, "pair_count")?;
            let camera_a = read_i16_le(data, &mut pos, Self::FILE, "camera_a")?;
            let y_offset = read_i16_le(data, &mut pos, Self::FILE, "y_offset")?;
            let screen_bounds = [
                read_i16_le(data, &mut pos, Self::FILE, "bound0")?,
                read_i16_le(data, &mut pos, Self::FILE, "bound1")?,
                read_i16_le(data, &mut pos, Self::FILE, "bound2")?,
                read_i16_le(data, &mut pos, Self::FILE, "bound3")?,
            ];
            let bg_count = read_u32_le(data, &mut pos, Self::FILE, "bg_thumb_count")? as usize;
            let mut bg_thumbnails = Vec::with_capacity(bg_count.min(64));
            for _ in 0..bg_count {
                bg_thumbnails.push(read_utf16_str(data, &mut pos, Self::FILE, "bg_thumb")?);
            }
            let default_accessory =
                read_utf16_str(data, &mut pos, Self::FILE, "default_accessory")?;
            defaults.push(FreePhotoHeroineDefault {
                default_costumes,
                pair_count,
                camera_a,
                y_offset,
                screen_bounds,
                bg_thumbnails,
                default_accessory,
            });
        }

        let stage_count = read_u32_le(data, &mut pos, Self::FILE, "stage_count")? as usize;
        let mut stages = Vec::with_capacity(stage_count.min(256));
        for _ in 0..stage_count {
            let display_label = read_utf16_str(data, &mut pos, Self::FILE, "stage_label")?;
            let bg_texture = read_utf16_str(data, &mut pos, Self::FILE, "stage_texture")?;
            stages.push(FreePhotoStageEntryBin {
                display_label,
                bg_texture,
            });
        }

        let group_count = read_u32_le(data, &mut pos, Self::FILE, "costume_group_count")? as usize;
        let mut costume_label_groups = Vec::with_capacity(group_count.min(64));
        for _ in 0..group_count {
            let n = read_u32_le(data, &mut pos, Self::FILE, "group_size")? as usize;
            let mut labels = Vec::with_capacity(n.min(256));
            for _ in 0..n {
                labels.push(read_utf16_str(data, &mut pos, Self::FILE, "costume_label")?);
            }
            costume_label_groups.push(labels);
        }

        let empty_message = if pos + 4 <= data.len() {
            read_utf16_str(data, &mut pos, Self::FILE, "empty_message")?
        } else {
            String::new()
        };

        Ok(Self {
            version,
            heroine_count,
            total_costume_count,
            defaults,
            stages,
            costume_label_groups,
            empty_message,
        })
    }
}

// === SNS Tables & ENV_SNS.DAT ===

/// Record kind stored in `col[1]` of Gen 3.0 `sns.dat` CSV tables.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SnsRecordKind {
    Select,
    Good,
    Stick,
    Through,
    Chat,
    Photo,
    Bad,
    Table,
    CTable,
}

impl SnsRecordKind {
    pub fn parse_token(s: &str) -> Option<Self> {
        match clean_col(s).to_ascii_uppercase().as_str() {
            "SELECT" => Some(Self::Select),
            "GOOD" => Some(Self::Good),
            "STICK" => Some(Self::Stick),
            "THROUGH" => Some(Self::Through),
            "CHAT" => Some(Self::Chat),
            "PHOTO" => Some(Self::Photo),
            "BAD" => Some(Self::Bad),
            "TABLE" => Some(Self::Table),
            "C_TABLE" => Some(Self::CTable),
            _ => None,
        }
    }
}

/// Post or reply row (`SELECT`/`GOOD`/`STICK`/`THROUGH`/`CHAT`/`PHOTO`/`BAD`) in SNS CSV tables.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnsPostEntry {
    pub kind: SnsRecordKind,
    /// Root thread ID (monthly tweets) or linked event script stem (`i_bevent`, `k_saevent`, `m_exevent`).
    pub thread_id: String,
    pub speaker_code: String,
    pub icon_expr_id: u16,
    pub body_text: String,
    pub extra_tags: Vec<String>,
}

/// Monthly tweet scheduling row (`TABLE`) in `sns_tweet_h_tweet_table.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnsScheduleEntry {
    pub thread_id: String,
    pub slot_or_priority: i32,
    pub flag_a: i32,
    pub flag_b: i32,
    pub month: u8,
    pub reserved: i32,
}

/// Event trigger row (`C_TABLE`) in `sns_tweet_j_bevent_table.csv` / `sns_tweet_l_saevent_table.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnsEventTriggerEntry {
    pub event_script_stem: String,
    pub param: i32,
    pub start_month: u8,
    pub start_day: u8,
    pub end_month: u8,
    pub end_day: u8,
    pub reserved: i32,
    pub condition_expr: Option<String>,
    pub unlock_hint: Option<String>,
}

/// Parsed Gen 3.0 `sns.dat` CSV table (supports monthly posts, schedules, and event triggers).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SnsTweetCsv {
    pub posts: Vec<SnsPostEntry>,
    pub schedules: Vec<SnsScheduleEntry>,
    pub event_triggers: Vec<SnsEventTriggerEntry>,
}

impl SnsTweetCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let text = decode_csv_text(data)?;
        let mut out = Self::default();
        let mut active_thread = String::new();

        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r');
            if trimmed.trim().is_empty() {
                continue;
            }
            let cols = split_csv_row(trimmed);
            if cols.len() < 3 || !clean_col(cols[0]).eq_ignore_ascii_case("ON") {
                continue;
            }
            let Some(kind) = SnsRecordKind::parse_token(cols[1]) else {
                continue;
            };
            match kind {
                SnsRecordKind::Table => {
                    if cols.len() < 7 {
                        continue;
                    }
                    out.schedules.push(SnsScheduleEntry {
                        thread_id: clean_col(cols[2]).to_string(),
                        slot_or_priority: parse_i32_col(&cols, 3),
                        flag_a: parse_i32_col(&cols, 4),
                        flag_b: parse_i32_col(&cols, 5),
                        month: parse_u8_col(&cols, 6),
                        reserved: parse_i32_col(&cols, 7),
                    });
                }
                SnsRecordKind::CTable => {
                    if cols.len() < 8 {
                        continue;
                    }
                    let condition_expr = cols
                        .get(9)
                        .map(|s| clean_col(s))
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let unlock_hint = cols
                        .get(10)
                        .map(|s| clean_col(s))
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    out.event_triggers.push(SnsEventTriggerEntry {
                        event_script_stem: clean_col(cols[2]).to_string(),
                        param: parse_i32_col(&cols, 3),
                        start_month: parse_u8_col(&cols, 4),
                        start_day: parse_u8_col(&cols, 5),
                        end_month: parse_u8_col(&cols, 6),
                        end_day: parse_u8_col(&cols, 7),
                        reserved: parse_i32_col(&cols, 8),
                        condition_expr,
                        unlock_hint,
                    });
                }
                post_kind => {
                    if cols.len() < 6 {
                        continue;
                    }
                    let id_col = clean_col(cols[2]);
                    let thread_id = if !id_col.is_empty() {
                        active_thread = id_col.to_string();
                        active_thread.clone()
                    } else {
                        active_thread.clone()
                    };
                    let extra_tags = cols[6..]
                        .iter()
                        .map(|c| clean_col(c).to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    out.posts.push(SnsPostEntry {
                        kind: post_kind,
                        thread_id,
                        speaker_code: clean_col(cols[3]).to_string(),
                        icon_expr_id: parse_u16_col(&cols, 4),
                        body_text: clean_col(cols[5]).to_string(),
                        extra_tags,
                    });
                }
            }
        }
        Ok(out)
    }
}

/// Account entry stored in `ENV_SNS.DAT`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnsAccountEntry {
    pub enabled: bool,
    pub display_name: String,
}

/// Level threshold & multiplier entry stored in `ENV_SNS.DAT`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SnsLevelEntry {
    pub xp_threshold: u32,
    pub score_multiplier: f32,
}

/// Parsed Gen 3.0 binary `ENV_SNS.DAT`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EnvSnsData {
    pub version: u16,
    pub accounts: Vec<SnsAccountEntry>,
    pub params: [u32; 3],
    pub levels: Vec<SnsLevelEntry>,
    pub ui_strings: Vec<String>,
}

impl EnvSnsData {
    const FILE: &'static str = "ENV_SNS.DAT";

    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 22 {
            return Err(ScriptError::InvalidConfig {
                file: Self::FILE,
                reason: "buffer shorter than 22 bytes".into(),
            });
        }
        let version = u16::from_le_bytes([data[0], data[1]]);
        let mut pos = 2usize;
        let account_count = read_u32_le(data, &mut pos, Self::FILE, "account_count")? as usize;
        if account_count > 1024 {
            return Err(ScriptError::InvalidConfig {
                file: Self::FILE,
                reason: format!("implausible account_count {account_count}"),
            });
        }
        let mut accounts = Vec::with_capacity(account_count);
        for _ in 0..account_count {
            let enabled = read_u32_le(data, &mut pos, Self::FILE, "account_enabled")? != 0;
            let display_name = read_utf16_str(data, &mut pos, Self::FILE, "account_name")?;
            accounts.push(SnsAccountEntry {
                enabled,
                display_name,
            });
        }

        let params = [
            read_u32_le(data, &mut pos, Self::FILE, "param0")?,
            read_u32_le(data, &mut pos, Self::FILE, "param1")?,
            read_u32_le(data, &mut pos, Self::FILE, "param2")?,
        ];
        let level_count = read_u32_le(data, &mut pos, Self::FILE, "level_count")? as usize;
        if level_count > 512 {
            return Err(ScriptError::InvalidConfig {
                file: Self::FILE,
                reason: format!("implausible level_count {level_count}"),
            });
        }
        let mut levels = Vec::with_capacity(level_count);
        for _ in 0..level_count {
            let xp_threshold = read_u32_le(data, &mut pos, Self::FILE, "xp_threshold")?;
            let score_multiplier = read_f32_le(data, &mut pos, Self::FILE, "score_multiplier")?;
            levels.push(SnsLevelEntry {
                xp_threshold,
                score_multiplier,
            });
        }

        let ui_strings = scan_utf16_templates(&data[pos..]);

        Ok(Self {
            version,
            accounts,
            params,
            levels,
            ui_strings,
        })
    }

    /// Returns the matching level index and entry for the given XP value.
    pub fn level_for_xp(&self, xp: u32) -> Option<(usize, &SnsLevelEntry)> {
        self.levels
            .iter()
            .enumerate()
            .rev()
            .find(|(_, entry)| xp >= entry.xp_threshold)
    }
}

fn scan_utf16_templates(body: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= body.len() {
        let n = u32::from_le_bytes(body[pos..pos + 4].try_into().unwrap()) as usize;
        if (1..=256).contains(&n) && pos + 4 + n * 2 <= body.len() {
            let chunk = &body[pos + 4..pos + 4 + n * 2];
            let valid = chunk.as_chunks::<2>().0.iter().all(|&c| {
                let u = u16::from_le_bytes(c);
                matches!(
                    u,
                    0x000A
                        | 0x000D
                        | 0x0020..=0x007E
                        | 0x2010..=0x203B
                        | 0x2190..=0x21FF
                        | 0x25A0..=0x26FF
                        | 0x3000..=0x30FF
                        | 0x4E00..=0x9FFF
                        | 0xFF01..=0xFF65
                )
            });
            if valid {
                let units: Vec<u16> = chunk
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&c| u16::from_le_bytes(c))
                    .collect();
                out.push(String::from_utf16_lossy(&units));
                pos += 4 + n * 2;
                continue;
            }
        }
        pos += 2;
    }
    out
}

// === Ending Movie Slideshow Keyframe Script ===

/// Command parsed from Gen 3.0 `ending_movie_script.dat/*.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum MovieOverlayCommand {
    Layer {
        t0_ms: u32,
        t1_ms: u32,
        img_idx: u32,
        draw_layer: i32,
        img_layer: i32,
        z: f32,
    },
    Alpha {
        t0_ms: u32,
        t1_ms: u32,
        img_idx: u32,
        a0: f32,
        a1: f32,
    },
    Position {
        t0_ms: u32,
        t1_ms: u32,
        img_idx: u32,
        anchor: u8,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
    },
    Scale {
        t0_ms: u32,
        t1_ms: u32,
        img_idx: u32,
        sx0: f32,
        sy0: f32,
        sx1: f32,
        sy1: f32,
    },
    Rotate {
        t0_ms: u32,
        t1_ms: u32,
        img_idx: u32,
        /// Start angle in tenths of a degree (`3600` = `360.0°`).
        deg0_x10: f32,
        /// End angle in tenths of a degree (`3600` = `360.0°`).
        deg1_x10: f32,
    },
    AddAlpha {
        t0_ms: u32,
        t1_ms: u32,
        img_idx: u32,
        da: f32,
    },
    AddPosition {
        t0_ms: u32,
        t1_ms: u32,
        img_idx: u32,
        anchor: u8,
        dx: f32,
        dy: f32,
    },
    AddScale {
        t0_ms: u32,
        t1_ms: u32,
        img_idx: u32,
        dsx: f32,
        dsy: f32,
    },
    AddRotate {
        t0_ms: u32,
        t1_ms: u32,
        img_idx: u32,
        ddeg_x10: f32,
    },
}

/// Evaluated transform state for one active slideshow layer at timestamp `time_ms`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MovieOverlayLayerState {
    pub img_idx: u32,
    /// `0` = behind `@ALP`-masked video, `1` = in front of video.
    pub draw_layer: i32,
    pub img_layer: i32,
    pub z: f32,
    /// Opacity `[0.0..=255.0]`.
    pub alpha: f32,
    /// 3×3 anchor grid index (`4` = center).
    pub anchor: u8,
    pub x: f32,
    pub y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    /// Rotation angle in degrees.
    pub rotation_deg: f32,
}

/// Parsed Gen 3.0 `ending_movie_script.dat/*.csv` compositing keyframe timeline.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct MovieOverlayScriptCsv {
    pub commands: Vec<MovieOverlayCommand>,
}

impl MovieOverlayScriptCsv {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let text = decode_csv_text(data)?;
        let mut commands = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_end_matches('\r');
            if trimmed.trim().is_empty() {
                continue;
            }
            let cols = split_csv_row(trimmed);
            if cols.len() < 5 || !clean_col(cols[0]).eq_ignore_ascii_case("ON") {
                continue;
            }
            let t0_ms = parse_u32_col(&cols, 2);
            let t1_ms = parse_u32_col(&cols, 3);
            let img_idx = parse_u32_col(&cols, 4);
            let cmd = match clean_col(cols[1]).to_ascii_uppercase().as_str() {
                "LAYER" => MovieOverlayCommand::Layer {
                    t0_ms,
                    t1_ms,
                    img_idx,
                    draw_layer: parse_i32_col(&cols, 5),
                    img_layer: parse_i32_col(&cols, 6),
                    z: parse_f32_col(&cols, 7, 0.0),
                },
                "ALPHA" => MovieOverlayCommand::Alpha {
                    t0_ms,
                    t1_ms,
                    img_idx,
                    a0: parse_f32_col(&cols, 5, 255.0),
                    a1: parse_f32_col(&cols, 6, 255.0),
                },
                "POSITION" => MovieOverlayCommand::Position {
                    t0_ms,
                    t1_ms,
                    img_idx,
                    anchor: parse_u8_col(&cols, 5),
                    x0: parse_f32_col(&cols, 6, 640.0),
                    y0: parse_f32_col(&cols, 7, 360.0),
                    x1: parse_f32_col(&cols, 8, 640.0),
                    y1: parse_f32_col(&cols, 9, 360.0),
                },
                "SCALE" => MovieOverlayCommand::Scale {
                    t0_ms,
                    t1_ms,
                    img_idx,
                    sx0: parse_f32_col(&cols, 5, 1.0),
                    sy0: parse_f32_col(&cols, 6, 1.0),
                    sx1: parse_f32_col(&cols, 7, 1.0),
                    sy1: parse_f32_col(&cols, 8, 1.0),
                },
                "ROTATE" => MovieOverlayCommand::Rotate {
                    t0_ms,
                    t1_ms,
                    img_idx,
                    deg0_x10: parse_f32_col(&cols, 5, 0.0),
                    deg1_x10: parse_f32_col(&cols, 6, 0.0),
                },
                "ADD_ALPHA" => MovieOverlayCommand::AddAlpha {
                    t0_ms,
                    t1_ms,
                    img_idx,
                    da: parse_f32_col(&cols, 5, 0.0),
                },
                "ADD_POSITION" => MovieOverlayCommand::AddPosition {
                    t0_ms,
                    t1_ms,
                    img_idx,
                    anchor: parse_u8_col(&cols, 5),
                    dx: parse_f32_col(&cols, 6, 0.0),
                    dy: parse_f32_col(&cols, 7, 0.0),
                },
                "ADD_SCALE" => MovieOverlayCommand::AddScale {
                    t0_ms,
                    t1_ms,
                    img_idx,
                    dsx: parse_f32_col(&cols, 5, 0.0),
                    dsy: parse_f32_col(&cols, 6, 0.0),
                },
                "ADD_ROTATE" => MovieOverlayCommand::AddRotate {
                    t0_ms,
                    t1_ms,
                    img_idx,
                    ddeg_x10: parse_f32_col(&cols, 5, 0.0),
                },
                _ => continue,
            };
            commands.push(cmd);
        }
        Ok(Self { commands })
    }

    /// Evaluates all active overlay layers at `time_ms`, sorted by `(draw_layer, z, img_layer)`.
    pub fn evaluate_at(&self, time_ms: u32) -> Vec<MovieOverlayLayerState> {
        let mut active: Vec<MovieOverlayLayerState> = Vec::new();
        for cmd in &self.commands {
            if let MovieOverlayCommand::Layer {
                t0_ms,
                t1_ms,
                img_idx,
                draw_layer,
                img_layer,
                z,
            } = *cmd
            {
                if time_ms >= t0_ms && time_ms <= t1_ms {
                    active.push(MovieOverlayLayerState {
                        img_idx,
                        draw_layer,
                        img_layer,
                        z,
                        alpha: 255.0,
                        anchor: 4,
                        x: 640.0,
                        y: 360.0,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        rotation_deg: 0.0,
                    });
                }
            }
        }

        for layer in &mut active {
            for cmd in &self.commands {
                match *cmd {
                    MovieOverlayCommand::Alpha {
                        t0_ms,
                        t1_ms,
                        img_idx,
                        a0,
                        a1,
                    } if img_idx == layer.img_idx && time_ms >= t0_ms => {
                        layer.alpha = lerp_keyframe(time_ms, t0_ms, t1_ms, a0, a1);
                    }
                    MovieOverlayCommand::Position {
                        t0_ms,
                        t1_ms,
                        img_idx,
                        anchor,
                        x0,
                        y0,
                        x1,
                        y1,
                    } if img_idx == layer.img_idx && time_ms >= t0_ms => {
                        layer.anchor = anchor;
                        layer.x = lerp_keyframe(time_ms, t0_ms, t1_ms, x0, x1);
                        layer.y = lerp_keyframe(time_ms, t0_ms, t1_ms, y0, y1);
                    }
                    MovieOverlayCommand::Scale {
                        t0_ms,
                        t1_ms,
                        img_idx,
                        sx0,
                        sy0,
                        sx1,
                        sy1,
                    } if img_idx == layer.img_idx && time_ms >= t0_ms => {
                        layer.scale_x = lerp_keyframe(time_ms, t0_ms, t1_ms, sx0, sx1);
                        layer.scale_y = lerp_keyframe(time_ms, t0_ms, t1_ms, sy0, sy1);
                    }
                    MovieOverlayCommand::Rotate {
                        t0_ms,
                        t1_ms,
                        img_idx,
                        deg0_x10,
                        deg1_x10,
                    } if img_idx == layer.img_idx && time_ms >= t0_ms => {
                        layer.rotation_deg =
                            lerp_keyframe(time_ms, t0_ms, t1_ms, deg0_x10, deg1_x10) / 10.0;
                    }
                    MovieOverlayCommand::AddAlpha {
                        t0_ms,
                        t1_ms,
                        img_idx,
                        da,
                    } if img_idx == layer.img_idx && time_ms >= t0_ms => {
                        layer.alpha = (layer.alpha + lerp_progress(time_ms, t0_ms, t1_ms) * da)
                            .clamp(0.0, 255.0);
                    }
                    MovieOverlayCommand::AddPosition {
                        t0_ms,
                        t1_ms,
                        img_idx,
                        anchor,
                        dx,
                        dy,
                    } if img_idx == layer.img_idx && time_ms >= t0_ms => {
                        let p = lerp_progress(time_ms, t0_ms, t1_ms);
                        layer.anchor = anchor;
                        layer.x += p * dx;
                        layer.y += p * dy;
                    }
                    MovieOverlayCommand::AddScale {
                        t0_ms,
                        t1_ms,
                        img_idx,
                        dsx,
                        dsy,
                    } if img_idx == layer.img_idx && time_ms >= t0_ms => {
                        let p = lerp_progress(time_ms, t0_ms, t1_ms);
                        layer.scale_x += p * dsx;
                        layer.scale_y += p * dsy;
                    }
                    MovieOverlayCommand::AddRotate {
                        t0_ms,
                        t1_ms,
                        img_idx,
                        ddeg_x10,
                    } if img_idx == layer.img_idx && time_ms >= t0_ms => {
                        layer.rotation_deg +=
                            lerp_progress(time_ms, t0_ms, t1_ms) * ddeg_x10 / 10.0;
                    }
                    _ => {}
                }
            }
            layer.alpha = layer.alpha.clamp(0.0, 255.0);
        }

        active.sort_by(|a, b| {
            a.draw_layer
                .cmp(&b.draw_layer)
                .then_with(|| a.z.total_cmp(&b.z))
                .then_with(|| a.img_layer.cmp(&b.img_layer))
        });
        active
    }
}

#[inline]
fn lerp_progress(time_ms: u32, t0_ms: u32, t1_ms: u32) -> f32 {
    if t1_ms <= t0_ms || time_ms >= t1_ms {
        1.0
    } else {
        (time_ms - t0_ms) as f32 / (t1_ms - t0_ms) as f32
    }
}

#[inline]
fn lerp_keyframe(time_ms: u32, t0_ms: u32, t1_ms: u32, v0: f32, v1: f32) -> f32 {
    let p = lerp_progress(time_ms, t0_ms, t1_ms);
    v0 + (v1 - v0) * p
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::SHIFT_JIS;

    fn sjis(s: &str) -> Vec<u8> {
        let (cow, _, _) = SHIFT_JIS.encode(s);
        cow.into_owned()
    }

    fn push_u16_str(buf: &mut Vec<u8>, s: &str) {
        let units: Vec<u16> = s.encode_utf16().collect();
        buf.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            buf.extend_from_slice(&u.to_le_bytes());
        }
    }

    #[test]
    fn parses_motion_tables_and_easing() {
        let arch = MotionArchiveCsv::parse(&sjis("HeroA,adv_a,\r\nHeroB,pvss_b,\r\n")).unwrap();
        assert_eq!(arch.entries.len(), 2);
        assert_eq!(arch.entries[1].archive_stem, "pvss_b");

        let chg =
            MotionChangeListCsv::parse(&sjis("CostumeA,ADV_A_TEST_A\r\nCostumeB,ADV_B_TEST_B\r\n"))
                .unwrap();
        assert_eq!(chg.find_bundle("CostumeB"), Some("ADV_B_TEST_B"));

        let list = MotionListCsv::parse(&sjis(
            ",header,type,stem,\r\n\
             ON,ACT_IDLE_1,IDLE,ACT_IDLE_1_a,\r\n\
             ON,ACT_WAVE_1,BEHAVE,ACT_WAVE_1_a,\r\n",
        ))
        .unwrap();
        assert_eq!(list.entries.len(), 2);
        assert_eq!(list.find("act_idle_1").unwrap().kind, MotionKind::Idle);
        assert!(list.find("ACT_IDLE_1").unwrap().kind.is_looping());
        assert!(!list.find("ACT_WAVE_1").unwrap().kind.is_looping());

        let comp = MotionComplementCsv::parse(&sjis(
            ",MOTION,FROM,TO\r\n\
             OM,MOTION,ACT_A,ACT_B\r\n\
             OM,COMPLEMENT,ACT_EX,2,500,3\r\n\
             OM,COMPLEMENT,ACT_B,,150,0\r\n",
        ))
        .unwrap();
        let tr = comp.find_transition("ACT_A", "ACT_B");
        assert_eq!(tr.len(), 2);
        assert!(tr[0].reverse);
        assert_eq!(tr[0].blend_ms, 500);
        assert_eq!(tr[0].easing, MotionEasing::EaseInOut);
        assert!(!tr[1].reverse);
        assert_eq!(tr[1].blend_ms, 150);
        assert!((MotionEasing::EaseInOut.evaluate(0.5) - 0.5).abs() < 1e-6);
        assert!((MotionEasing::EaseIn.evaluate(0.5) - 0.25).abs() < 1e-6);
        assert!((MotionEasing::EaseOut.evaluate(0.5) - 0.75).abs() < 1e-6);
    }

    #[test]
    fn parses_free_photo_and_free_view_tables() {
        let costume_csv = FreePhotoCostumeCsv::parse(&sjis(
            "ON,COSTUME,HeroA,OutfitA,CALL_A,1,0,1\r\n\
             OFF,COSTUME,HeroA,Hidden,CALL_H,0,0,0\r\n",
        ))
        .unwrap();
        assert_eq!(costume_csv.entries.len(), 1);
        assert_eq!(
            costume_csv.entries[0].stage_allowed,
            vec![true, false, true]
        );

        let stage_csv = FreePhotoStageCsv::parse(&sjis(
            "ON,STAGE,RoomA,ST_ROOM_A\r\nON,STAGE,ParkB,ST_PARK_B\r\n",
        ))
        .unwrap();
        assert_eq!(stage_csv.entries.len(), 2);
        assert_eq!(stage_csv.entries[1].call_name, "ST_PARK_B");

        let idx_csv = PhotoIndexCsv::parse(&sjis("ON,COSTUME,0,SuitA,tag1\r\n")).unwrap();
        assert_eq!(idx_csv.entries[0].index, 0);
        assert_eq!(idx_csv.entries[0].extra, vec!["tag1"]);

        let view_chara =
            FreeViewCharaCsv::parse(&sjis("OutfitA,thumb_a.dds.phyre,0,0,320,360,320,360\r\n"))
                .unwrap();
        assert_eq!(view_chara.entries[0].rect, [0, 0, 320, 360]);
        assert_eq!(view_chara.entries[0].tex_size, [320, 360]);

        let view_acc = FreeViewAccCsv::parse(&sjis("Headset,acc_hs.dds.phyre\r\n")).unwrap();
        assert_eq!(view_acc.entries[0].thumbnail, "acc_hs.dds.phyre");

        // Synthetic ENV_FREE_PHOTO_SESSION.DAT
        let mut bin = vec![0u8; EnvFreePhotoSession::DEFAULTS_OFFSET];
        bin[0..2].copy_from_slice(&1u16.to_le_bytes());
        bin[2..6].copy_from_slice(&1u32.to_le_bytes());
        bin[6..10].copy_from_slice(&3u32.to_le_bytes());
        bin.extend_from_slice(&1u32.to_le_bytes()); // defaults count
        bin.extend_from_slice(&1u32.to_le_bytes()); // default costume count
        push_u16_str(&mut bin, "DefaultOutfit");
        bin.extend_from_slice(&2u32.to_le_bytes()); // pair_count
        bin.extend_from_slice(&30i16.to_le_bytes());
        bin.extend_from_slice(&12i16.to_le_bytes());
        for b in [-1000i16, -130, 12, 1400] {
            bin.extend_from_slice(&b.to_le_bytes());
        }
        bin.extend_from_slice(&1u32.to_le_bytes()); // bg count
        push_u16_str(&mut bin, "BG001.dds.phyre");
        push_u16_str(&mut bin, "DefaultAcc");
        bin.extend_from_slice(&1u32.to_le_bytes()); // stage count
        push_u16_str(&mut bin, "Stage One");
        push_u16_str(&mut bin, "stage001.dds.phyre");
        bin.extend_from_slice(&1u32.to_le_bytes()); // costume groups
        bin.extend_from_slice(&2u32.to_le_bytes());
        push_u16_str(&mut bin, "OutfitA");
        push_u16_str(&mut bin, "OutfitB");
        push_u16_str(&mut bin, "Empty");

        let parsed = EnvFreePhotoSession::parse(&bin).unwrap();
        assert_eq!(parsed.heroine_count, 1);
        assert_eq!(parsed.total_costume_count, 3);
        assert_eq!(parsed.defaults[0].y_offset, 12);
        assert_eq!(parsed.defaults[0].screen_bounds, [-1000, -130, 12, 1400]);
        assert_eq!(parsed.stages[0].bg_texture, "stage001.dds.phyre");
        assert_eq!(parsed.costume_label_groups[0].len(), 2);
        assert_eq!(parsed.empty_message, "Empty");
    }

    #[test]
    fn parses_sns_tables_ruby_and_env_sns() {
        assert_eq!(strip_ruby_tags("A RUBYBaseRTRead/RUBY B"), "A Base B");
        assert_eq!(strip_ruby_tags("Plain text"), "Plain text");

        let csv = SnsTweetCsv::parse(&sjis(
            "ON,SELECT,TH_01,SPK,2,\"Hello, RUBYWorldRTsekai/RUBY\",t1\r\n\
             ON,GOOD,,SPK2,3,Reply text,t2\r\n\
             ON,TABLE,TH_01,1,0,1,8,0\r\n\
             ON,C_TABLE,EV_01,100,8,12,8,18,0,VL_PARAM >= 10,Hint label\r\n",
        ))
        .unwrap();
        assert_eq!(csv.posts.len(), 2);
        assert_eq!(csv.posts[0].kind, SnsRecordKind::Select);
        assert_eq!(csv.posts[0].thread_id, "TH_01");
        assert_eq!(csv.posts[1].thread_id, "TH_01");
        assert_eq!(strip_ruby_tags(&csv.posts[0].body_text), "Hello, World");
        assert_eq!(csv.schedules[0].month, 8);
        assert_eq!(
            csv.event_triggers[0].condition_expr.as_deref(),
            Some("VL_PARAM >= 10")
        );
        assert_eq!(
            csv.event_triggers[0].unlock_hint.as_deref(),
            Some("Hint label")
        );

        let mut bin = Vec::new();
        bin.extend_from_slice(&1u16.to_le_bytes());
        bin.extend_from_slice(&2u32.to_le_bytes()); // accounts
        bin.extend_from_slice(&1u32.to_le_bytes());
        push_u16_str(&mut bin, "UserOne");
        bin.extend_from_slice(&0u32.to_le_bytes());
        push_u16_str(&mut bin, "UserTwo");
        for p in [2u32, 10, 20] {
            bin.extend_from_slice(&p.to_le_bytes());
        }
        bin.extend_from_slice(&2u32.to_le_bytes()); // levels
        bin.extend_from_slice(&0u32.to_le_bytes());
        bin.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
        bin.extend_from_slice(&10u32.to_le_bytes());
        bin.extend_from_slice(&1.2f32.to_bits().to_le_bytes());
        push_u16_str(&mut bin, "Level %d");

        let env = EnvSnsData::parse(&bin).unwrap();
        assert_eq!(env.accounts.len(), 2);
        assert!(env.accounts[0].enabled);
        assert!(!env.accounts[1].enabled);
        assert_eq!(env.levels.len(), 2);
        assert_eq!(env.level_for_xp(5).unwrap().0, 0);
        assert_eq!(env.level_for_xp(15).unwrap().0, 1);
        assert!(env.ui_strings.iter().any(|s| s == "Level %d"));
    }

    #[test]
    fn parses_and_evaluates_movie_overlay_keyframes() {
        let script = MovieOverlayScriptCsv::parse(&sjis(
            "ON,LAYER,1000,2000,0,0,0,1.5\r\n\
             ON,ALPHA,1000,2000,0,0,255\r\n\
             ON,POSITION,1000,2000,0,4,100,200,300,400\r\n\
             ON,SCALE,1000,2000,0,1.0,1.0,2.0,1.5\r\n\
             ON,ROTATE,1000,2000,0,0,3600\r\n",
        ))
        .unwrap();
        assert!(script.evaluate_at(500).is_empty());
        let mid = script.evaluate_at(1500);
        assert_eq!(mid.len(), 1);
        let l = &mid[0];
        assert!((l.alpha - 127.5).abs() < 1e-3);
        assert!((l.x - 200.0).abs() < 1e-3);
        assert!((l.y - 300.0).abs() < 1e-3);
        assert!((l.scale_x - 1.5).abs() < 1e-3);
        assert!((l.scale_y - 1.25).abs() < 1e-3);
        assert!((l.rotation_deg - 180.0).abs() < 1e-3);
    }
}
