use encoding_rs::SHIFT_JIS;
use ogw_vfs::maybe_gunzip;
use serde::{Deserialize, Serialize};

use crate::error::{MotionPortraitError, Result};
use crate::fmdl::FmdlModel;
use crate::fmot::FmotClip;
use crate::fskl::FsklSkeleton;

pub const FUNI_MAGIC: &[u8; 4] = b"FUNI";
pub const FUNI_VERSION: [u8; 4] = [0x01, 0x55, 0xD1, 0x3E];

/// Embedded asset type inside a Gen 2.0b `.funi` ("Union") 3D rig bundle.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum FuniEntryKind {
    Fmdl,
    Gim,
    Fskl,
    Fmot,
    Unknown(u8),
}

impl FuniEntryKind {
    pub fn from_raw(raw: u8) -> Self {
        match raw {
            0 => Self::Fmdl,
            1 => Self::Gim,
            2 => Self::Fskl,
            3 => Self::Fmot,
            other => Self::Unknown(other),
        }
    }
}

/// Directory record for one embedded asset inside a `.funi` bundle.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FuniEntry {
    pub index: usize,
    pub kind: FuniEntryKind,
    pub name: String,
    pub crc32: u32,
    pub rel_offset: u32,
    pub size: u32,
    /// Absolute payload start offset inside the decompressed `.funi` buffer.
    pub abs_offset: usize,
}

/// Movement group parsed from a `.funi` metadata table, indexing into `mot_refs`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FuniMovement {
    pub name: String,
    pub mot_ref_start: usize,
    pub mot_ref_count: usize,
}

/// Named motion reference inside a `.funi` metadata table mapping a localized/logical
/// motion label (e.g. Japanese movement clip name) onto an embedded `.fmot` entry index.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FuniMotionRef {
    pub name: String,
    pub entry_index: usize,
}

/// Named texture or model reference inside a `.funi` metadata table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FuniNamedRef {
    pub name: String,
    pub entry_index: usize,
}

/// Logical unit record (14 bytes) inside a `.funi` metadata table grouping parts, skeletons,
/// and movement ranges.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FuniUnit {
    pub name: String,
    pub part_start: usize,
    pub part_count: usize,
    pub skl_ref_start: usize,
    pub skl_ref_count: usize,
    pub mvm_start: usize,
    pub mvm_count: usize,
}

/// Logical part record (14 bytes) inside a `.funi` metadata table defining draw order, flags,
/// selectable model references, and selectable texture references.
///
/// The first entry in `mdl_ref_start..mdl_ref_start + mdl_ref_count` is the part's default
/// mesh (commonly `NoPoly` for default-hidden overlays such as half-blink lashes, tears, or
/// blush). When `tex_ref_start` is `Some(ts)` and `tex_ref_count > 0`, `texture_refs[ts]`
/// overrides the `.fmdl` material's baked default texture (e.g. binding transparent open-eye
/// double-lid shadow instead of an opaque closed-eyelid skin texture).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FuniPart {
    pub name: String,
    pub flags: u16,
    pub mdl_ref_start: usize,
    pub mdl_ref_count: usize,
    pub tex_ref_start: Option<usize>,
    pub tex_ref_count: usize,
}

/// Default visible part binding resolved from a `.funi` archive's `PARTS` / `MDL_REFS` /
/// `TEX_REFS` metadata tables in draw order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuniDefaultPartBinding {
    pub part_index: usize,
    pub part_name: String,
    pub flags: u16,
    pub model_entry_index: usize,
    pub texture_entry_index: Option<usize>,
}

/// Parsed Gen 2.0b (*Suzumiya Haruhi no Tsuisou*) `.funi` ("Union") 3D skinned rig bundle.
///
/// Verified across 171/171 `.funi` bundles (1,608 `FMDL` v2, 168 `FSKL`, 29,494 `FMOT`, 4,666 `GIM`).
#[derive(Debug, Clone)]
pub struct FuniArchive {
    pub version_bytes: [u8; 4],
    pub crc32: u32,
    pub unit_count: u16,
    pub part_count: u16,
    pub model_ref_count: u16,
    pub texture_ref_count: u16,
    pub skeleton_ref_count: u16,
    pub mvm_count: u16,
    pub motion_ref_count: u16,
    pub data_base: usize,
    pub entries: Vec<FuniEntry>,
    pub units: Vec<FuniUnit>,
    pub parts: Vec<FuniPart>,
    pub movements: Vec<FuniMovement>,
    pub motion_refs: Vec<FuniMotionRef>,
    pub model_refs: Vec<FuniNamedRef>,
    pub texture_refs: Vec<FuniNamedRef>,
    raw: Vec<u8>,
}

impl FuniArchive {
    pub fn is_funi(data: &[u8]) -> bool {
        data.len() >= 38 && &data[0..4] == FUNI_MAGIC
    }

    /// Parses a raw or gzipped `.funi` bundle.
    pub fn parse(input: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(input)?.into_owned();
        if raw.len() < 38 {
            return Err(MotionPortraitError::InvalidMpBundle(format!(
                "FUNI buffer too short ({} bytes, need >= 38)",
                raw.len()
            )));
        }
        if &raw[0..4] != FUNI_MAGIC {
            return Err(MotionPortraitError::InvalidMpBundle(format!(
                "FUNI invalid magic {:?}",
                &raw[0..4]
            )));
        }
        let version_bytes: [u8; 4] = raw[4..8].try_into().unwrap();
        let crc32 = u32::from_le_bytes(raw[8..12].try_into().unwrap());
        let payload_size = u32::from_le_bytes(raw[12..16].try_into().unwrap()) as usize;
        if 16 + payload_size > raw.len() {
            return Err(MotionPortraitError::InvalidMpBundle(format!(
                "FUNI payload_size {payload_size} exceeds buffer len {}",
                raw.len()
            )));
        }

        let mut c = [0u16; 9];
        for (i, slot) in c.iter_mut().enumerate() {
            let o = 16 + i * 2;
            *slot = u16::from_le_bytes([raw[o], raw[o + 1]]);
        }
        let str_len = c[0] as usize;
        let entry_cnt = c[1] as usize;
        let unit_count = c[2];
        let part_count = c[3];
        let model_ref_count = c[4];
        let texture_ref_count = c[5];
        let skeleton_ref_count = c[6];
        let mvm_count = c[7];
        let motion_ref_count = c[8];

        let data_off_rel = u32::from_le_bytes(raw[34..38].try_into().unwrap()) as usize;
        let data_base = 16 + data_off_rel;

        let str_start = 38usize;
        let str_end = str_start + str_len;
        let dir_end = str_end + entry_cnt * 15;
        let meta_len = (unit_count as usize) * 14
            + (part_count as usize) * 14
            + (model_ref_count as usize) * 4
            + (texture_ref_count as usize) * 4
            + (skeleton_ref_count as usize) * 4
            + (mvm_count as usize) * 6
            + (motion_ref_count as usize) * 4;
        let expected_data_base = (dir_end + meta_len).div_ceil(4) * 4;

        if dir_end > raw.len() || data_base > raw.len() || expected_data_base != data_base {
            return Err(MotionPortraitError::InvalidMpBundle(format!(
                "FUNI layout mismatch: dir_end={dir_end}, expected_data_base={expected_data_base}, data_base={data_base}, len={}",
                raw.len()
            )));
        }

        let str_tbl = &raw[str_start..str_end];
        let mut entries = Vec::with_capacity(entry_cnt);
        for i in 0..entry_cnt {
            let base = str_end + i * 15;
            let kind = FuniEntryKind::from_raw(raw[base]);
            let name_off = u16::from_le_bytes([raw[base + 1], raw[base + 2]]) as usize;
            let ecrc = u32::from_le_bytes(raw[base + 3..base + 7].try_into().unwrap());
            let rel_offset = u32::from_le_bytes(raw[base + 7..base + 11].try_into().unwrap());
            let size = u32::from_le_bytes(raw[base + 11..base + 15].try_into().unwrap());
            let abs_offset = data_base + rel_offset as usize;
            if abs_offset + size as usize > raw.len() {
                return Err(MotionPortraitError::InvalidMpBundle(format!(
                    "FUNI entry {i} range [{abs_offset}..{}] overflows buffer ({})",
                    abs_offset + size as usize,
                    raw.len()
                )));
            }
            let name = read_sjis_cstr(str_tbl, name_off)?;
            entries.push(FuniEntry {
                index: i,
                kind,
                name,
                crc32: ecrc,
                rel_offset,
                size,
                abs_offset,
            });
        }

        // Parse Union metadata tables between `dir_end` and `data_base` so default part
        // visibility/textures and logical movement/motion names map directly onto entries.
        let mut meta_cur = dir_end;

        let mut units = Vec::with_capacity(unit_count as usize);
        for _ in 0..unit_count as usize {
            if meta_cur + 14 > data_base {
                break;
            }
            let name_off = u16::from_le_bytes([raw[meta_cur], raw[meta_cur + 1]]) as usize;
            let part_start = u16::from_le_bytes([raw[meta_cur + 2], raw[meta_cur + 3]]) as usize;
            let part_count_u = u16::from_le_bytes([raw[meta_cur + 4], raw[meta_cur + 5]]) as usize;
            let skl_ref_start = u16::from_le_bytes([raw[meta_cur + 6], raw[meta_cur + 7]]) as usize;
            let skl_ref_count = u16::from_le_bytes([raw[meta_cur + 8], raw[meta_cur + 9]]) as usize;
            let mvm_start = u16::from_le_bytes([raw[meta_cur + 10], raw[meta_cur + 11]]) as usize;
            let mvm_count_u = u16::from_le_bytes([raw[meta_cur + 12], raw[meta_cur + 13]]) as usize;
            meta_cur += 14;
            if let Ok(name) = read_sjis_cstr(str_tbl, name_off) {
                units.push(FuniUnit {
                    name,
                    part_start,
                    part_count: part_count_u,
                    skl_ref_start,
                    skl_ref_count,
                    mvm_start,
                    mvm_count: mvm_count_u,
                });
            }
        }

        let mut parts = Vec::with_capacity(part_count as usize);
        for _ in 0..part_count as usize {
            if meta_cur + 14 > data_base {
                break;
            }
            let name_off = u16::from_le_bytes([raw[meta_cur], raw[meta_cur + 1]]) as usize;
            let flags = u16::from_le_bytes([raw[meta_cur + 2], raw[meta_cur + 3]]);
            // bytes +4..+6 are reserved (0 across 171/171 retail archives)
            let mdl_ref_start = u16::from_le_bytes([raw[meta_cur + 6], raw[meta_cur + 7]]) as usize;
            let mdl_ref_count = u16::from_le_bytes([raw[meta_cur + 8], raw[meta_cur + 9]]) as usize;
            let tex_ref_raw = u16::from_le_bytes([raw[meta_cur + 10], raw[meta_cur + 11]]);
            let tex_ref_count =
                u16::from_le_bytes([raw[meta_cur + 12], raw[meta_cur + 13]]) as usize;
            meta_cur += 14;
            let tex_ref_start = (tex_ref_raw != 0x7FFF).then_some(tex_ref_raw as usize);
            if let Ok(name) = read_sjis_cstr(str_tbl, name_off) {
                parts.push(FuniPart {
                    name,
                    flags,
                    mdl_ref_start,
                    mdl_ref_count,
                    tex_ref_start,
                    tex_ref_count,
                });
            }
        }

        let mut model_refs = Vec::with_capacity(model_ref_count as usize);
        for _ in 0..model_ref_count as usize {
            if meta_cur + 4 > data_base {
                break;
            }
            let name_off = u16::from_le_bytes([raw[meta_cur], raw[meta_cur + 1]]) as usize;
            let entry_index = u16::from_le_bytes([raw[meta_cur + 2], raw[meta_cur + 3]]) as usize;
            meta_cur += 4;
            if let Ok(name) = read_sjis_cstr(str_tbl, name_off) {
                model_refs.push(FuniNamedRef { name, entry_index });
            }
        }

        let mut texture_refs = Vec::with_capacity(texture_ref_count as usize);
        for _ in 0..texture_ref_count as usize {
            if meta_cur + 4 > data_base {
                break;
            }
            let name_off = u16::from_le_bytes([raw[meta_cur], raw[meta_cur + 1]]) as usize;
            let entry_index = u16::from_le_bytes([raw[meta_cur + 2], raw[meta_cur + 3]]) as usize;
            meta_cur += 4;
            if let Ok(name) = read_sjis_cstr(str_tbl, name_off) {
                texture_refs.push(FuniNamedRef { name, entry_index });
            }
        }

        meta_cur += (skeleton_ref_count as usize) * 4;

        let mut movements = Vec::with_capacity(mvm_count as usize);
        for _ in 0..mvm_count as usize {
            if meta_cur + 6 > data_base {
                break;
            }
            let name_off = u16::from_le_bytes([raw[meta_cur], raw[meta_cur + 1]]) as usize;
            let mot_ref_start = u16::from_le_bytes([raw[meta_cur + 2], raw[meta_cur + 3]]) as usize;
            let mot_ref_count = u16::from_le_bytes([raw[meta_cur + 4], raw[meta_cur + 5]]) as usize;
            meta_cur += 6;
            if let Ok(name) = read_sjis_cstr(str_tbl, name_off) {
                movements.push(FuniMovement {
                    name,
                    mot_ref_start,
                    mot_ref_count,
                });
            }
        }

        let mut motion_refs = Vec::with_capacity(motion_ref_count as usize);
        for _ in 0..motion_ref_count as usize {
            if meta_cur + 4 > data_base {
                break;
            }
            let name_off = u16::from_le_bytes([raw[meta_cur], raw[meta_cur + 1]]) as usize;
            let entry_index = u16::from_le_bytes([raw[meta_cur + 2], raw[meta_cur + 3]]) as usize;
            meta_cur += 4;
            if let Ok(name) = read_sjis_cstr(str_tbl, name_off) {
                motion_refs.push(FuniMotionRef { name, entry_index });
            }
        }

        Ok(Self {
            version_bytes,
            crc32,
            unit_count,
            part_count,
            model_ref_count,
            texture_ref_count,
            skeleton_ref_count,
            mvm_count,
            motion_ref_count,
            data_base,
            entries,
            units,
            parts,
            movements,
            motion_refs,
            model_refs,
            texture_refs,
            raw,
        })
    }

    /// Resolves the default visible `(model, optional texture override)` binding for each part
    /// in `PARTS` draw order. Parts whose default model reference points to an empty/missing entry
    /// or a placeholder `NoPoly` mesh are omitted so expression overlays remain hidden by default.
    pub fn default_part_bindings(&self) -> Vec<FuniDefaultPartBinding> {
        let mut out = Vec::with_capacity(self.parts.len());
        for (part_index, part) in self.parts.iter().enumerate() {
            if part.mdl_ref_count == 0 {
                continue;
            }
            let Some(mref) = self.model_refs.get(part.mdl_ref_start) else {
                continue;
            };
            let Some(mentry) = self.entries.get(mref.entry_index) else {
                continue;
            };
            if mentry.size == 0
                || mentry.kind != FuniEntryKind::Fmdl
                || mentry.name.eq_ignore_ascii_case("nopoly")
            {
                continue;
            }
            let texture_entry_index = part
                .tex_ref_start
                .filter(|_| part.tex_ref_count > 0)
                .and_then(|ts| self.texture_refs.get(ts))
                .and_then(|tr| {
                    self.entries
                        .get(tr.entry_index)
                        .filter(|e| e.size > 0 && e.kind == FuniEntryKind::Gim)
                        .map(|_| tr.entry_index)
                });
            out.push(FuniDefaultPartBinding {
                part_index,
                part_name: part.name.clone(),
                flags: part.flags,
                model_entry_index: mref.entry_index,
                texture_entry_index,
            });
        }
        out
    }

    pub fn entry_bytes(&self, index: usize) -> Option<&[u8]> {
        let e = self.entries.get(index)?;
        Some(&self.raw[e.abs_offset..e.abs_offset + e.size as usize])
    }

    pub fn find_entry(&self, name: &str) -> Option<&FuniEntry> {
        let target = name.trim().to_ascii_lowercase();
        let target_stem = target
            .rsplit_once('.')
            .map(|(s, _)| s)
            .unwrap_or(target.as_str());
        self.entries.iter().find(|e| {
            let low = e.name.to_ascii_lowercase();
            let stem = low.rsplit_once('.').map(|(s, _)| s).unwrap_or(low.as_str());
            low == target || stem == target_stem
        })
    }

    pub fn entries_of_kind(&self, kind: FuniEntryKind) -> Vec<&FuniEntry> {
        self.entries.iter().filter(|e| e.kind == kind).collect()
    }

    /// Resolves an embedded `.fmot` entry by embedded filename/stem or by logical `mot_refs`
    /// name (optionally constrained to a movement group name when `movement_hint` is given).
    pub fn find_motion_entry(&self, name: &str, movement_hint: Option<&str>) -> Option<&FuniEntry> {
        let target = name.trim();
        if target.is_empty() {
            return None;
        }
        let target_low = target.to_ascii_lowercase();
        let target_stem = target_low
            .rsplit_once('.')
            .map(|(s, _)| s)
            .unwrap_or(target_low.as_str());

        let is_valid_fmot = |idx: usize| -> Option<&FuniEntry> {
            self.entries
                .get(idx)
                .filter(|e| e.size > 0 && e.kind == FuniEntryKind::Fmot)
        };

        // 1. Search within hinted movement group first (exact then substring)
        if let Some(hint) = movement_hint.map(str::trim).filter(|h| !h.is_empty()) {
            if let Some(mv) = self.movements.iter().find(|m| m.name == hint) {
                let end = mv
                    .mot_ref_start
                    .saturating_add(mv.mot_ref_count)
                    .min(self.motion_refs.len());
                if let Some(mr) = self.motion_refs[mv.mot_ref_start.min(end)..end]
                    .iter()
                    .find(|mr| mr.name == target)
                {
                    if let Some(e) = is_valid_fmot(mr.entry_index) {
                        return Some(e);
                    }
                }
            }
        }

        // 2. Exact match on `motion_refs` logical names
        if let Some(mr) = self.motion_refs.iter().find(|mr| mr.name == target) {
            if let Some(e) = is_valid_fmot(mr.entry_index) {
                return Some(e);
            }
        }

        // 3. Exact match on embedded `.fmot` filename/stem
        if let Some(e) = self.entries.iter().find(|e| {
            if e.size == 0 || e.kind != FuniEntryKind::Fmot {
                return false;
            }
            let low = e.name.to_ascii_lowercase();
            let stem = low.rsplit_once('.').map(|(s, _)| s).unwrap_or(low.as_str());
            low == target_low || stem == target_stem
        }) {
            return Some(e);
        }

        // 4. Substring fallback on `motion_refs` then embedded `.fmot` stems
        self.motion_refs
            .iter()
            .find(|mr| mr.name.contains(target))
            .and_then(|mr| is_valid_fmot(mr.entry_index))
            .or_else(|| {
                self.entries.iter().find(|e| {
                    if e.size == 0 || e.kind != FuniEntryKind::Fmot {
                        return false;
                    }
                    let low = e.name.to_ascii_lowercase();
                    let stem = low.rsplit_once('.').map(|(s, _)| s).unwrap_or(low.as_str());
                    stem.contains(target_stem)
                })
            })
    }

    pub fn parse_fmdl(&self, index: usize) -> Result<FmdlModel> {
        let bytes = self.entry_bytes(index).ok_or_else(|| {
            MotionPortraitError::InvalidFmdl(format!("FUNI entry {index} out of range"))
        })?;
        FmdlModel::parse(bytes)
    }

    pub fn parse_fskl(&self, index: usize) -> Result<FsklSkeleton> {
        let bytes = self.entry_bytes(index).ok_or_else(|| {
            MotionPortraitError::InvalidFskl(format!("FUNI entry {index} out of range"))
        })?;
        FsklSkeleton::parse(bytes)
    }

    pub fn parse_fmot(&self, index: usize) -> Result<FmotClip> {
        let bytes = self.entry_bytes(index).ok_or_else(|| {
            MotionPortraitError::InvalidFmot(format!("FUNI entry {index} out of range"))
        })?;
        FmotClip::parse(bytes)
    }
}

/// Logical actor binding parsed from Gen 2.0b `union.dat/*_union.dat/Actor.csv`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnionActorBinding {
    pub actor_id: String,
    pub funi_name: String,
    pub fields: Vec<String>,
}

/// Parsed Gen 2.0b `Actor.csv` or `Scene.csv` Shift-JIS binding table.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UnionBindingTable {
    pub rows: Vec<UnionActorBinding>,
}

impl UnionBindingTable {
    pub fn parse(input: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(input)?;
        let (decoded, _, _) = SHIFT_JIS.decode(&raw);
        let mut rows = Vec::new();
        for line in decoded.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
                continue;
            }
            let fields: Vec<String> = trimmed.split(',').map(|s| s.trim().to_string()).collect();
            if fields.is_empty() || fields[0].is_empty() {
                continue;
            }
            let (actor_id, funi_name) = if fields[0].eq_ignore_ascii_case("ON") && fields.len() >= 4
            {
                let directive = fields[1].as_str();
                if matches!(directive, "ACTOR" | "SCENE" | "UNIT") {
                    (fields[2].clone(), fields[3].clone())
                } else {
                    (fields[1].clone(), fields[2].clone())
                }
            } else {
                (
                    fields[0].clone(),
                    fields.get(1).cloned().unwrap_or_default(),
                )
            };
            if actor_id.is_empty() {
                continue;
            }
            rows.push(UnionActorBinding {
                actor_id,
                funi_name,
                fields,
            });
        }
        Ok(Self { rows })
    }

    pub fn find_actor(&self, actor_id: &str) -> Option<&UnionActorBinding> {
        let target = actor_id.trim();
        self.rows
            .iter()
            .find(|r| r.actor_id.eq_ignore_ascii_case(target))
    }
}

/// One `(movement_name, motion_name)` track directive under an `ON,ACTION` block in `Actor.csv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnionActionMotion {
    pub movement_name: String,
    pub motion_name: String,
}

/// Parsed declarative `Actor.csv` action & expression table used by Gen 2.0b `.funi` rigs.
#[derive(Debug, Clone, Default)]
pub struct UnionActorActionTable {
    /// Lowercase `actor_id` -> `action_name` -> ordered `(movement, motion)` directives.
    actions: std::collections::HashMap<
        String,
        std::collections::HashMap<String, Vec<UnionActionMotion>>,
    >,
    /// Lowercase `actor_id` -> known `ON,BLINK` / `ON,TALK` expression names.
    expressions: std::collections::HashMap<String, std::collections::HashSet<String>>,
}

impl UnionActorActionTable {
    /// Merges one Shift-JIS (raw or gzipped) `Actor.csv` buffer into this lookup table.
    pub fn merge_csv(&mut self, input: &[u8]) -> Result<()> {
        let raw = maybe_gunzip(input)?;
        let (decoded, _, _) = SHIFT_JIS.decode(&raw);
        let mut current_actor: Option<String> = None;
        let mut current_action: Option<String> = None;

        for line in decoded.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
                continue;
            }
            let fields: Vec<&str> = trimmed.split(',').map(str::trim).collect();
            if fields.len() < 3 || !fields[0].eq_ignore_ascii_case("ON") {
                continue;
            }
            match fields[1].to_ascii_uppercase().as_str() {
                "ACTOR" => {
                    let id = fields[2].to_ascii_lowercase();
                    current_actor = (!id.is_empty()).then_some(id);
                    current_action = None;
                }
                "ACTION" => {
                    if let Some(ref actor) = current_actor {
                        let name = fields[2].to_string();
                        if !name.is_empty() {
                            self.actions
                                .entry(actor.clone())
                                .or_default()
                                .entry(name.clone())
                                .or_default();
                            current_action = Some(name);
                        }
                    }
                }
                "MOTION" if fields.len() >= 5 => {
                    if let (Some(ref actor), Some(ref action)) = (&current_actor, &current_action) {
                        let movement_name = fields[3].to_string();
                        let motion_name = fields[4].to_string();
                        if !motion_name.is_empty() {
                            self.actions
                                .entry(actor.clone())
                                .or_default()
                                .entry(action.clone())
                                .or_default()
                                .push(UnionActionMotion {
                                    movement_name,
                                    motion_name,
                                });
                        }
                    }
                }
                "BLINK" | "TALK" => {
                    if let Some(ref actor) = current_actor {
                        let name = fields[2].to_string();
                        if !name.is_empty() {
                            self.expressions
                                .entry(actor.clone())
                                .or_default()
                                .insert(name);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.actions.is_empty() && self.expressions.is_empty()
    }

    /// Returns `(movement, motion)` pairs declared for `(actor_id, action_name)`.
    /// Falls back through particle `を` removal, hiragana dakuten normalization, prefix/verb
    /// matching, and sibling actor blocks sharing the same character suffix (e.g. `MG_M_NAGA`
    /// -> `MG_K_NAGA`).
    pub fn action_motions(&self, actor_id: &str, action_name: &str) -> &[UnionActionMotion] {
        let key = actor_id.trim().to_ascii_lowercase();
        let act = action_name.trim();
        if act.is_empty() {
            return &[];
        }
        if let Some(map) = self.actions.get(&key) {
            if let Some(found) = lookup_action_in_map(map, act) {
                return found;
            }
        }
        for (_, map) in self.sibling_action_maps(&key) {
            if let Some(found) = lookup_action_in_map(map, act) {
                return found;
            }
        }
        // Compound `VERB_POSE` fallback: match another action with same `_POSE` whose verb
        // contains `VERB` (or vice versa), then same `VERB_` prefix, then base `POSE` action.
        if let Some((verb, pose)) = act.split_once('_') {
            let verb_n = normalize_action_key(verb);
            let pose_n = normalize_action_key(pose);
            if let Some(map) = self.actions.get(&key) {
                if let Some(found) = lookup_compound_action(map, &verb_n, &pose_n, pose) {
                    return found;
                }
            }
            for (_, map) in self.sibling_action_maps(&key) {
                if let Some(found) = lookup_compound_action(map, &verb_n, &pose_n, pose) {
                    return found;
                }
            }
            if let Some(map) = self.actions.get(&key) {
                if let Some(found) = lookup_action_in_map(map, pose) {
                    return found;
                }
            }
            for (_, map) in self.sibling_action_maps(&key) {
                if let Some(found) = lookup_action_in_map(map, pose) {
                    return found;
                }
            }
        }
        &[]
    }

    /// Returns candidate `(movement, motion)` directive lists ordered by match specificity for
    /// `(actor_id, action_name)`. Callers checking against a specific `.funi` archive should walk
    /// these in order so an earlier actor-specific match that lacks a clip can fall through to a
    /// sibling costume match whose clips exist in the bundle.
    pub fn action_motion_candidates<'a>(
        &'a self,
        actor_id: &str,
        action_name: &str,
    ) -> Vec<&'a [UnionActionMotion]> {
        let key = actor_id.trim().to_ascii_lowercase();
        let act = action_name.trim();
        if act.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut push_unique = |slice: &'a [UnionActionMotion]| {
            if !slice.is_empty()
                && !out
                    .iter()
                    .any(|s: &&[UnionActionMotion]| std::ptr::eq(*s, slice))
            {
                out.push(slice);
            }
        };
        if let Some(map) = self.actions.get(&key) {
            if let Some(found) = lookup_action_in_map(map, act) {
                push_unique(found);
            }
        }
        for (_, map) in self.sibling_action_maps(&key) {
            if let Some(found) = lookup_action_in_map(map, act) {
                push_unique(found);
            }
        }
        if let Some((verb, pose)) = act.split_once('_') {
            let verb_n = normalize_action_key(verb);
            let pose_n = normalize_action_key(pose);
            if let Some(map) = self.actions.get(&key) {
                if let Some(found) = lookup_compound_action(map, &verb_n, &pose_n, pose) {
                    push_unique(found);
                }
            }
            for (_, map) in self.sibling_action_maps(&key) {
                if let Some(found) = lookup_compound_action(map, &verb_n, &pose_n, pose) {
                    push_unique(found);
                }
            }
            if let Some(map) = self.actions.get(&key) {
                if let Some(found) = lookup_action_in_map(map, pose) {
                    push_unique(found);
                }
            }
            for (_, map) in self.sibling_action_maps(&key) {
                if let Some(found) = lookup_action_in_map(map, pose) {
                    push_unique(found);
                }
            }
        }
        out
    }

    /// Returns `true` when `name` is a declared `ON,BLINK` / `ON,TALK` expression on `actor_id`
    /// or on a sibling actor sharing the same character suffix (stripping optional 2-digit index
    /// prefixes like `"01"`).
    pub fn has_expression(&self, actor_id: &str, expr_name: &str) -> bool {
        let key = actor_id.trim().to_ascii_lowercase();
        let target = expr_name.trim();
        if target.is_empty() {
            return false;
        }
        let matches_set = |set: &std::collections::HashSet<String>| {
            set.contains(target)
                || set.iter().any(|e| {
                    let stripped = e.trim_start_matches(|c: char| c.is_ascii_digit());
                    stripped == target || e.contains(target)
                })
        };
        if self.expressions.get(&key).is_some_and(matches_set) {
            return true;
        }
        if let Some(suffix) = actor_character_suffix(&key) {
            return self
                .expressions
                .iter()
                .any(|(k, set)| k != &key && k.ends_with(suffix) && matches_set(set));
        }
        false
    }

    fn sibling_action_maps<'a>(
        &'a self,
        actor_key: &str,
    ) -> Vec<(
        &'a str,
        &'a std::collections::HashMap<String, Vec<UnionActionMotion>>,
    )> {
        let Some(suffix) = actor_character_suffix(actor_key) else {
            return Vec::new();
        };
        let mut siblings: Vec<_> = self
            .actions
            .iter()
            .filter(|(k, _)| k.as_str() != actor_key && k.ends_with(suffix))
            .map(|(k, v)| (k.as_str(), v))
            .collect();
        siblings.sort_by_key(|(k, _)| *k);
        siblings
    }
}

fn actor_character_suffix(actor_key: &str) -> Option<&str> {
    let idx = actor_key.rfind('_')?;
    let suffix = &actor_key[idx..];
    (suffix.len() >= 4).then_some(suffix)
}

fn strip_hiragana_dakuten(c: char) -> char {
    match c {
        'が' => 'か',
        'ぎ' => 'き',
        'ぐ' => 'く',
        'げ' => 'け',
        'ご' => 'こ',
        'ざ' => 'さ',
        'じ' => 'し',
        'ず' => 'す',
        'ぜ' => 'せ',
        'ぞ' => 'そ',
        'だ' => 'た',
        'ぢ' => 'ち',
        'づ' => 'つ',
        'で' => 'て',
        'ど' => 'と',
        'ば' | 'ぱ' => 'は',
        'び' | 'ぴ' => 'ひ',
        'ぶ' | 'ぷ' => 'ふ',
        'べ' | 'ぺ' => 'へ',
        'ぼ' | 'ぽ' => 'ほ',
        other => other,
    }
}

fn normalize_action_key(s: &str) -> String {
    s.chars()
        .filter(|&c| c != 'を')
        .map(strip_hiragana_dakuten)
        .collect()
}

fn lookup_action_in_map<'a>(
    map: &'a std::collections::HashMap<String, Vec<UnionActionMotion>>,
    act: &str,
) -> Option<&'a [UnionActionMotion]> {
    if let Some(exact) = map.get(act) {
        return Some(exact.as_slice());
    }
    let no_wo = act.replace('を', "");
    if let Some((_, v)) = map.iter().find(|(k, _)| k.replace('を', "") == no_wo) {
        return Some(v.as_slice());
    }
    let norm = normalize_action_key(act);
    if let Some((_, v)) = map.iter().find(|(k, _)| normalize_action_key(k) == norm) {
        return Some(v.as_slice());
    }
    // Truncated pose suffix (e.g. `foo_お姫様` -> `foo_お姫様ポーズ`)
    if let Some((_, v)) = map
        .iter()
        .find(|(k, _)| k.starts_with(act) || normalize_action_key(k).starts_with(&norm))
    {
        return Some(v.as_slice());
    }
    None
}

fn lookup_compound_action<'a>(
    map: &'a std::collections::HashMap<String, Vec<UnionActionMotion>>,
    verb_norm: &str,
    pose_norm: &str,
    raw_pose: &str,
) -> Option<&'a [UnionActionMotion]> {
    // 1. Same `_POSE` with matching/containing verb (`否定_不安` -> `固い否定_不安`)
    if let Some((_, v)) = map.iter().find(|(k, _)| {
        if let Some((kv, kp)) = k.split_once('_') {
            let kpn = normalize_action_key(kp);
            let kvn = normalize_action_key(kv);
            (kp == raw_pose || kpn == pose_norm)
                && !verb_norm.is_empty()
                && (kvn.contains(verb_norm) || verb_norm.contains(kvn.as_str()))
        } else {
            false
        }
    }) {
        return Some(v.as_slice());
    }
    // 2. Same `VERB_` prefix with alternate base pose (`首かしげ_普通` -> `首かしげ_通常`)
    if !verb_norm.is_empty() {
        if let Some((_, v)) = map.iter().find(|(k, _)| {
            k.split_once('_')
                .is_some_and(|(kv, _)| normalize_action_key(kv) == verb_norm)
        }) {
            return Some(v.as_slice());
        }
    }
    None
}

fn read_sjis_cstr(pool: &[u8], offset: usize) -> Result<String> {
    if offset >= pool.len() {
        return Err(MotionPortraitError::InvalidMpBundle(format!(
            "FUNI string offset 0x{offset:x} out of range ({})",
            pool.len()
        )));
    }
    let slice = &pool[offset..];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    let (decoded, _, _) = SHIFT_JIS.decode(&slice[..end]);
    Ok(decoded.into_owned())
}

/// Builds a valid synthetic `.funi` bundle containing arbitrary embedded entries (for unit tests).
pub fn build_synthetic_funi(entries: &[(FuniEntryKind, &str, &[u8])]) -> Vec<u8> {
    let mut str_tbl = Vec::new();
    let mut name_offs = Vec::with_capacity(entries.len());
    for &(_, name, _) in entries {
        name_offs.push(str_tbl.len() as u16);
        str_tbl.extend_from_slice(name.as_bytes());
        str_tbl.push(0);
    }

    let dir_end = 38 + str_tbl.len() + entries.len() * 15;
    let data_base = dir_end.div_ceil(4) * 4;
    let mut data_blob = Vec::new();
    let mut rel_offs = Vec::with_capacity(entries.len());
    let mut sizes = Vec::with_capacity(entries.len());

    for &(_, _, payload) in entries {
        while data_blob.len() % 4 != 0 {
            data_blob.push(0);
        }
        rel_offs.push(data_blob.len() as u32);
        data_blob.extend_from_slice(payload);
        let pad = (4 - (payload.len() % 4)) % 4;
        data_blob.extend(std::iter::repeat_n(0u8, pad));
        sizes.push(payload.len() as u32);
    }

    let total_len = data_base + data_blob.len();
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(FUNI_MAGIC);
    out.extend_from_slice(&FUNI_VERSION);
    out.extend_from_slice(&0u32.to_le_bytes()); // crc32
    out.extend_from_slice(&((total_len - 16) as u32).to_le_bytes());
    let counts: [u16; 9] = [
        str_tbl.len() as u16,
        entries.len() as u16,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ];
    for c in counts {
        out.extend_from_slice(&c.to_le_bytes());
    }
    out.extend_from_slice(&((data_base - 16) as u32).to_le_bytes());
    out.extend_from_slice(&str_tbl);
    for (i, &(kind, _, _)) in entries.iter().enumerate() {
        let raw_kind = match kind {
            FuniEntryKind::Fmdl => 0u8,
            FuniEntryKind::Gim => 1u8,
            FuniEntryKind::Fskl => 2u8,
            FuniEntryKind::Fmot => 3u8,
            FuniEntryKind::Unknown(v) => v,
        };
        out.push(raw_kind);
        out.extend_from_slice(&name_offs[i].to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&rel_offs[i].to_le_bytes());
        out.extend_from_slice(&sizes[i].to_le_bytes());
    }
    out.resize(data_base, 0);
    out.extend_from_slice(&data_blob);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fmdl::build_synthetic_fmdl;
    use crate::fmot::build_synthetic_fmot;
    use crate::fskl::build_synthetic_fskl;

    #[test]
    fn parses_synthetic_funi_with_aligned_fskl_and_fmot() {
        let skl = build_synthetic_fskl();
        let mot = build_synthetic_fmot("Face", 30);
        let mdl = build_synthetic_fmdl("haruhi_face", "Face");

        let funi_bytes = build_synthetic_funi(&[
            (FuniEntryKind::Fskl, "BASIC.fskl", &skl),
            (FuniEntryKind::Fmdl, "haruhi_body.fmdl", &mdl),
            (FuniEntryKind::Fmot, "idle.fmot", &mot),
        ]);

        let arc = FuniArchive::parse(&funi_bytes).unwrap();
        assert_eq!(arc.entries.len(), 3);
        let parsed_skl = arc.parse_fskl(0).unwrap();
        assert_eq!(parsed_skl.bones.len(), 5);
        let parsed_mot = arc.parse_fmot(2).unwrap();
        assert_eq!(parsed_mot.frame_count, 30);
    }

    #[test]
    fn parses_union_actor_csv() {
        let csv = b"MG_ASAH,Union_ASAH,0,1\r\nMG_HARU,Union_HARU,0,1\r\n";
        let tbl = UnionBindingTable::parse(csv).unwrap();
        assert_eq!(tbl.rows.len(), 2);
        assert_eq!(tbl.find_actor("MG_ASAH").unwrap().funi_name, "Union_ASAH");
    }

    #[test]
    fn parses_union_actor_action_csv_and_resolves_funi_mot_refs() {
        let csv = concat!(
            "ON,ACTOR,MG_TEST,UnitTest\r\n",
            "ON,ACTION,IdleAction,IDLE,120\r\n",
            "ON,MOTION,0,Body,ClipIdle,1\r\n",
            "ON,BLINK,01Smile\r\n",
        );
        let mut actions = UnionActorActionTable::default();
        actions.merge_csv(csv.as_bytes()).unwrap();
        let mots = actions.action_motions("MG_TEST", "IdleAction");
        assert_eq!(mots.len(), 1);
        assert_eq!(mots[0].movement_name, "Body");
        assert_eq!(mots[0].motion_name, "ClipIdle");
        assert!(actions.has_expression("MG_TEST", "Smile"));
        assert!(!actions.has_expression("MG_TEST", "MissingExpr"));

        // Build a synthetic `.funi` containing one movement and one `mot_ref` pointing to entry 0
        let mot = build_synthetic_fmot("Face", 30);
        let mut str_tbl = Vec::new();
        let mut push_s = |s: &str| -> u16 {
            let off = str_tbl.len() as u16;
            str_tbl.extend_from_slice(s.as_bytes());
            str_tbl.push(0);
            off
        };
        let entry_name_off = push_s("idle_clip.fmot");
        let mvm_name_off = push_s("Body");
        let ref_name_off = push_s("ClipIdle");
        let dir_end = 38 + str_tbl.len() + 15;
        let data_base = (dir_end + 6 + 4).div_ceil(4) * 4;
        let total_len = data_base + mot.len();
        let mut raw = Vec::with_capacity(total_len);
        raw.extend_from_slice(FUNI_MAGIC);
        raw.extend_from_slice(&FUNI_VERSION);
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(&((total_len - 16) as u32).to_le_bytes());
        for c in [str_tbl.len() as u16, 1, 0, 0, 0, 0, 0, 1, 1] {
            raw.extend_from_slice(&c.to_le_bytes());
        }
        raw.extend_from_slice(&((data_base - 16) as u32).to_le_bytes());
        raw.extend_from_slice(&str_tbl);
        raw.push(3); // Fmot
        raw.extend_from_slice(&entry_name_off.to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(&(mot.len() as u32).to_le_bytes());
        // movement (6B)
        raw.extend_from_slice(&mvm_name_off.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.extend_from_slice(&1u16.to_le_bytes());
        // mot_ref (4B)
        raw.extend_from_slice(&ref_name_off.to_le_bytes());
        raw.extend_from_slice(&0u16.to_le_bytes());
        raw.resize(data_base, 0);
        raw.extend_from_slice(&mot);

        let arc = FuniArchive::parse(&raw).unwrap();
        assert_eq!(arc.movements.len(), 1);
        assert_eq!(arc.motion_refs.len(), 1);
        let found = arc
            .find_motion_entry(&mots[0].motion_name, Some(&mots[0].movement_name))
            .expect("resolves logical motion name via mot_refs");
        assert_eq!(found.name, "idle_clip.fmot");

        // Verify particle-stripped fallback matches action names differing by `を`
        let csv_jp = "ON,ACTOR,MG_DEMO,Unit\r\nON,ACTION,ActionBase,BEHAVE,120\r\nON,MOTION,0,Body,Idle,1\r\n";
        let (sjis_jp, _, _) = SHIFT_JIS.encode(csv_jp);
        actions.merge_csv(&sjis_jp).unwrap();
        assert_eq!(actions.action_motions("MG_DEMO", "ActionをBase").len(), 1);
    }

    #[test]
    fn parses_funi_units_parts_default_bindings_and_hides_nopoly() {
        let mdl_face = build_synthetic_fmdl("baked_face", "Face");
        let mdl_lid = build_synthetic_fmdl("baked_closed_lid", "Face");
        let mdl_nopoly = build_synthetic_fmdl("unused", "Face");
        let tex_open_lid = b"MIG.OPEN";
        let entries: &[(FuniEntryKind, &str, &[u8])] = &[
            (FuniEntryKind::Fmdl, "Char_Face", &mdl_face),
            (FuniEntryKind::Fmdl, "Char_Mabuta", &mdl_lid),
            (FuniEntryKind::Fmdl, "NoPoly", &mdl_nopoly),
            (FuniEntryKind::Gim, "Char_Hutaeshadow", tex_open_lid),
        ];

        let mut str_tbl = Vec::new();
        let mut push_s = |s: &str| -> u16 {
            let off = str_tbl.len() as u16;
            str_tbl.extend_from_slice(s.as_bytes());
            str_tbl.push(0);
            off
        };
        let entry_name_offs: Vec<u16> = entries.iter().map(|&(_, n, _)| push_s(n)).collect();
        let unit_name_off = push_s("UnitMain");
        let p0_name = push_s("Face");
        let p1_name = push_s("Lid");
        let p2_name = push_s("HalfLash");
        let def_name = push_s("default");

        let dir_end = 38 + str_tbl.len() + entries.len() * 15;
        let meta_len = 14 + 3 * 14 + 4 * 4 + 4;
        let data_base = (dir_end + meta_len).div_ceil(4) * 4;
        let mut data_blob = Vec::new();
        let mut rel_offs = Vec::new();
        let mut sizes = Vec::new();
        for &(_, _, payload) in entries {
            while data_blob.len() % 4 != 0 {
                data_blob.push(0);
            }
            rel_offs.push(data_blob.len() as u32);
            data_blob.extend_from_slice(payload);
            sizes.push(payload.len() as u32);
        }

        let total_len = data_base + data_blob.len();
        let mut raw = Vec::with_capacity(total_len);
        raw.extend_from_slice(FUNI_MAGIC);
        raw.extend_from_slice(&FUNI_VERSION);
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(&((total_len - 16) as u32).to_le_bytes());
        for c in [
            str_tbl.len() as u16,
            entries.len() as u16,
            1, // units
            3, // parts
            4, // model_refs
            1, // texture_refs
            0,
            0,
            0,
        ] {
            raw.extend_from_slice(&c.to_le_bytes());
        }
        raw.extend_from_slice(&((data_base - 16) as u32).to_le_bytes());
        raw.extend_from_slice(&str_tbl);
        for (i, &(kind, _, _)) in entries.iter().enumerate() {
            let rk = match kind {
                FuniEntryKind::Fmdl => 0u8,
                FuniEntryKind::Gim => 1u8,
                FuniEntryKind::Fskl => 2u8,
                FuniEntryKind::Fmot => 3u8,
                FuniEntryKind::Unknown(v) => v,
            };
            raw.push(rk);
            raw.extend_from_slice(&entry_name_offs[i].to_le_bytes());
            raw.extend_from_slice(&0u32.to_le_bytes());
            raw.extend_from_slice(&rel_offs[i].to_le_bytes());
            raw.extend_from_slice(&sizes[i].to_le_bytes());
        }
        // 1 unit (14B)
        for v in [unit_name_off, 0, 3, 0, 1, 0, 0] {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        // 3 parts (14B each): Face (no tex_ref), Lid (tex_ref[0]), HalfLash (default NoPoly)
        for vals in [
            [p0_name, 0x1291, 0, 0, 1, 0x7FFF, 0],
            [p1_name, 0x0291, 0, 1, 2, 0, 1],
            [p2_name, 0x12B1, 0, 3, 1, 0x7FFF, 0],
        ] {
            for v in vals {
                raw.extend_from_slice(&v.to_le_bytes());
            }
        }
        // 4 model_refs: [0]=Face, [1]=Lid, [2]=NoPoly, [3]=NoPoly
        for ei in [0u16, 1, 2, 2] {
            raw.extend_from_slice(&def_name.to_le_bytes());
            raw.extend_from_slice(&ei.to_le_bytes());
        }
        // 1 texture_ref: [0]=entry 3
        raw.extend_from_slice(&def_name.to_le_bytes());
        raw.extend_from_slice(&3u16.to_le_bytes());
        raw.resize(data_base, 0);
        raw.extend_from_slice(&data_blob);

        let arc = FuniArchive::parse(&raw).unwrap();
        assert_eq!(arc.units.len(), 1);
        assert_eq!(arc.units[0].part_count, 3);
        assert_eq!(arc.parts.len(), 3);
        let bindings = arc.default_part_bindings();
        assert_eq!(
            bindings.len(),
            2,
            "HalfLash defaulting to NoPoly must be omitted"
        );
        assert_eq!(bindings[0].model_entry_index, 0);
        assert_eq!(bindings[0].texture_entry_index, None);
        assert_eq!(bindings[1].model_entry_index, 1);
        assert_eq!(bindings[1].texture_entry_index, Some(3));
    }

    #[test]
    fn action_table_supports_dakuten_sibling_compound_and_prefix_fallbacks() {
        let csv = concat!(
            "ON,ACTOR,MG_K_TEST,UnitK\r\n",
            "ON,ACTION,深呼吸_吸う,IDLE,90\r\n",
            "ON,MOTION,0,全体,BreathIn,1\r\n",
            "ON,ACTION,首を傾げる_通常,BEHAVE,60\r\n",
            "ON,MOTION,0,全体,TiltHead,1\r\n",
            "ON,BLINK,困る\r\n",
            "ON,ACTOR,MG_M_TEST,UnitM\r\n",
            "ON,ACTION,固い否定_不安,BEHAVE,90\r\n",
            "ON,MOTION,0,全体,FirmNo,1\r\n",
            "ON,ACTION,首かしげ_通常,BEHAVE,60\r\n",
            "ON,MOTION,0,全体,TiltCasual,1\r\n",
            "ON,ACTION,見つめる_お姫様ポーズ,IDLE,120\r\n",
            "ON,MOTION,0,全体,GazePrincess,1\r\n",
        );
        let (sjis, _, _) = SHIFT_JIS.encode(csv);
        let mut tbl = UnionActorActionTable::default();
        tbl.merge_csv(&sjis).unwrap();

        // Sibling costume fallback
        assert_eq!(
            tbl.action_motions("MG_M_TEST", "深呼吸_吸う")[0].motion_name,
            "BreathIn"
        );
        // Dakuten normalization (`傾ける` -> `傾げる`)
        assert_eq!(
            tbl.action_motions("MG_M_TEST", "首を傾ける_通常")[0].motion_name,
            "TiltHead"
        );
        // Compound VERB_POSE fallback (`否定_不安` -> `固い否定_不安`)
        assert_eq!(
            tbl.action_motions("MG_M_TEST", "否定_不安")[0].motion_name,
            "FirmNo"
        );
        // Same-verb alternate pose fallback (`首かしげ_普通` -> `首かしげ_通常`)
        assert_eq!(
            tbl.action_motions("MG_M_TEST", "首かしげ_普通")[0].motion_name,
            "TiltCasual"
        );
        // Truncated suffix prefix match
        assert_eq!(
            tbl.action_motions("MG_M_TEST", "見つめる_お姫様")[0].motion_name,
            "GazePrincess"
        );
        // Sibling expression lookup
        assert!(tbl.has_expression("MG_M_TEST", "困る"));
    }
}
