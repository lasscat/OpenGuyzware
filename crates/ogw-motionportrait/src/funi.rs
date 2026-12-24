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

        // Parse Union metadata tables between `dir_end` and `data_base` so logical
        // movement/motion/model/texture names map directly onto embedded entry indices.
        let mut meta_cur = dir_end;
        meta_cur += (unit_count as usize) * 14 + (part_count as usize) * 14;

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
            movements,
            motion_refs,
            model_refs,
            texture_refs,
            raw,
        })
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
    /// Falls back to matching with Japanese particle `を` stripped when a script name and
    /// `Actor.csv` key differ only by that particle (e.g. `肩をすくませため息_通常` vs
    /// `肩すくませため息_通常`).
    pub fn action_motions(&self, actor_id: &str, action_name: &str) -> &[UnionActionMotion] {
        let key = actor_id.trim().to_ascii_lowercase();
        let act = action_name.trim();
        let Some(map) = self.actions.get(&key) else {
            return &[];
        };
        if let Some(exact) = map.get(act) {
            return exact.as_slice();
        }
        let norm = act.replace('を', "");
        map.iter()
            .find(|(k, _)| k.replace('を', "") == norm)
            .map(|(_, v)| v.as_slice())
            .unwrap_or(&[])
    }

    /// Returns `true` when `name` is a declared `ON,BLINK` / `ON,TALK` expression (or prefix
    /// match stripping a 2-digit index prefix like `"01"`).
    pub fn has_expression(&self, actor_id: &str, expr_name: &str) -> bool {
        let key = actor_id.trim().to_ascii_lowercase();
        let target = expr_name.trim();
        if target.is_empty() {
            return false;
        }
        let Some(set) = self.expressions.get(&key) else {
            return false;
        };
        set.contains(target)
            || set.iter().any(|e| {
                let stripped = e.trim_start_matches(|c: char| c.is_ascii_digit());
                stripped == target || e.contains(target)
            })
    }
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
}
