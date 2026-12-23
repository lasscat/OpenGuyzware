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
}
