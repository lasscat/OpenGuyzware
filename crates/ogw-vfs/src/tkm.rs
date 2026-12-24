use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};

pub const TKM_MAGIC: &[u8; 4] = b"TKM\0";

/// Metadata for a single entry inside a `TKM\0` archive (`MAP_PARTS.dat`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TkmEntry {
    pub index: usize,
    pub name: String,
    pub offset: usize,
    pub size: usize,
}

/// Pure-Rust reader for Guyzware/Toaru `TKM\0` archives (e.g. `MAP_PARTS.dat`).
///
/// Header layout (20 bytes):
/// - `0x00..0x04`: `b"TKM\0"`
/// - `0x04..0x08`: `count: u32le`
/// - `0x08..0x0C`: `names_off: u32le` (comma-separated ASCII filename table)
/// - `0x0C..0x10`: `sizes_off: u32le` (`u32le[count]`)
/// - `0x10..0x14`: `offsets_off: u32le` (`u32le[count]` absolute byte offsets)
#[derive(Debug, Clone)]
pub struct TkmArchive<'a> {
    data: &'a [u8],
    entries: Vec<TkmEntry>,
}

impl<'a> TkmArchive<'a> {
    /// Parses a `TKM\0` archive from `data`.
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        if data.len() < 20 {
            return Err(VfsError::InvalidTkm("buffer shorter than 20 bytes".into()));
        }
        if &data[0..4] != TKM_MAGIC {
            return Err(VfsError::InvalidTkm(format!(
                "expected TKM\\0 magic, got {:02X?}",
                &data[0..4]
            )));
        }
        let count = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
        let names_off = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
        let sizes_off = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
        let offsets_off = u32::from_le_bytes(data[16..20].try_into().unwrap()) as usize;

        if names_off > sizes_off || sizes_off > data.len() {
            return Err(VfsError::InvalidTkm(format!(
                "invalid name table range [0x{names_off:x}..0x{sizes_off:x}] (len=0x{:x})",
                data.len()
            )));
        }
        let table_bytes = count
            .checked_mul(4)
            .ok_or_else(|| VfsError::InvalidTkm("table size overflow".into()))?;
        let sizes_end = sizes_off
            .checked_add(table_bytes)
            .ok_or_else(|| VfsError::InvalidTkm("size table overflow".into()))?;
        let offsets_end = offsets_off
            .checked_add(table_bytes)
            .ok_or_else(|| VfsError::InvalidTkm("offset table overflow".into()))?;
        if sizes_end > data.len() {
            return Err(VfsError::InvalidTkm(format!(
                "size table end 0x{sizes_end:x} exceeds buffer len 0x{:x}",
                data.len()
            )));
        }
        if offsets_end > data.len() {
            return Err(VfsError::InvalidTkm(format!(
                "offset table end 0x{offsets_end:x} exceeds buffer len 0x{:x}",
                data.len()
            )));
        }

        let names_raw = &data[names_off..sizes_off];
        let names_end = names_raw
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(names_raw.len());
        let names_str = String::from_utf8_lossy(&names_raw[..names_end]);
        let names: Vec<String> = names_str
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let soff = sizes_off + i * 4;
            let ooff = offsets_off + i * 4;
            let size = u32::from_le_bytes(data[soff..soff + 4].try_into().unwrap()) as usize;
            let offset = u32::from_le_bytes(data[ooff..ooff + 4].try_into().unwrap()) as usize;
            let end = offset
                .checked_add(size)
                .ok_or_else(|| VfsError::InvalidTkm("entry offset overflow".into()))?;
            if end > data.len() {
                return Err(VfsError::InvalidTkm(format!(
                    "entry {i} [0x{offset:x}..0x{end:x}] exceeds buffer len 0x{:x}",
                    data.len()
                )));
            }
            let name = names.get(i).cloned().unwrap_or_else(|| format!("#{i}"));
            entries.push(TkmEntry {
                index: i,
                name,
                offset,
                size,
            });
        }

        Ok(Self { data, entries })
    }

    pub fn entries(&self) -> &[TkmEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entry_bytes(&self, index: usize) -> Result<&'a [u8]> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| VfsError::OutOfBounds(format!("TKM entry index {index}")))?;
        Ok(&self.data[entry.offset..entry.offset + entry.size])
    }

    pub fn find(&self, query: &str) -> Option<(usize, &TkmEntry)> {
        let q = query.to_ascii_lowercase();
        self.entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.name.to_ascii_lowercase() == q)
    }

    pub fn read_entry(&self, query: &str) -> Result<&'a [u8]> {
        let (idx, _) = self
            .find(query)
            .ok_or_else(|| VfsError::NotFound(query.to_string()))?;
        self.entry_bytes(idx)
    }
}

/// Builds a synthetic `TKM\0` archive in memory (for unit tests).
pub fn build_synthetic_tkm(items: &[(&str, &[u8])]) -> Vec<u8> {
    let names_joined = items
        .iter()
        .map(|(n, _)| *n)
        .collect::<Vec<_>>()
        .join(",");
    let names_off = 0x20usize;
    let mut names_bytes = names_joined.into_bytes();
    names_bytes.push(0);
    let sizes_off = (names_off + names_bytes.len()).div_ceil(16) * 16;
    let offsets_off = (sizes_off + items.len() * 4).div_ceil(16) * 16;
    let data_off = (offsets_off + items.len() * 4).div_ceil(16) * 16;

    let total_data: usize = items.iter().map(|(_, b)| b.len()).sum();
    let mut out = vec![0u8; data_off + total_data];
    out[0..4].copy_from_slice(TKM_MAGIC);
    out[4..8].copy_from_slice(&(items.len() as u32).to_le_bytes());
    out[8..12].copy_from_slice(&(names_off as u32).to_le_bytes());
    out[12..16].copy_from_slice(&(sizes_off as u32).to_le_bytes());
    out[16..20].copy_from_slice(&(offsets_off as u32).to_le_bytes());
    out[names_off..names_off + names_bytes.len()].copy_from_slice(&names_bytes);

    let mut cursor = data_off;
    for (i, (_, bytes)) in items.iter().enumerate() {
        let soff = sizes_off + i * 4;
        let ooff = offsets_off + i * 4;
        out[soff..soff + 4].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        out[ooff..ooff + 4].copy_from_slice(&(cursor as u32).to_le_bytes());
        out[cursor..cursor + bytes.len()].copy_from_slice(bytes);
        cursor += bytes.len();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_tkm_archive() {
        let tkm_bytes = build_synthetic_tkm(&[
            ("common_tutorial.gim", b"GIM_TUT"),
            ("map_bg_icon_001.gim", b"GIM_ICON_001"),
        ]);
        let tkm = TkmArchive::parse(&tkm_bytes).unwrap();
        assert_eq!(tkm.len(), 2);
        assert_eq!(tkm.read_entry("common_tutorial.gim").unwrap(), b"GIM_TUT");
        assert_eq!(
            tkm.read_entry("MAP_BG_ICON_001.GIM").unwrap(),
            b"GIM_ICON_001"
        );
    }
}
