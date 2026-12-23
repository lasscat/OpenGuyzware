use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};
use crate::gzip::maybe_gunzip;

pub const GPDA_MAGIC: &[u8; 4] = b"GPDA";

/// A single entry inside a Guyzware GPDA archive.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpdaEntry {
    /// Raw entry name as stored in the archive (may include trailing spaces in Gen 2.0).
    pub raw_name: String,
    /// Normalized name with trailing ASCII spaces trimmed.
    pub name: String,
    /// Byte offset relative to the start of THIS GPDA archive.
    pub offset: u32,
    /// Entry flags (0 in verified 32-bit PSP archives).
    pub flags: u32,
    /// Byte size of the entry payload.
    pub size: u32,
}

/// Parsed view of a GPDA container backed by an in-memory byte slice.
#[derive(Debug, Clone)]
pub struct GpdaArchive<'a> {
    data: &'a [u8],
    pub total_size: u32,
    pub reserved: u32,
    entries: Vec<GpdaEntry>,
}

impl<'a> GpdaArchive<'a> {
    /// Returns true if `data` starts with the `GPDA` magic header.
    pub fn is_gpda(data: &[u8]) -> bool {
        data.len() >= 16 && &data[0..4] == GPDA_MAGIC
    }

    /// Parses a 32-bit PSP `GPDA` archive from `data`.
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        if data.len() < 16 {
            return Err(VfsError::InvalidGpda("buffer shorter than 16 bytes".into()));
        }
        if &data[0..4] != GPDA_MAGIC {
            return Err(VfsError::InvalidGpda(format!(
                "expected GPDA magic, got {:02X?}",
                &data[0..4]
            )));
        }

        let total_size = u32::from_le_bytes(data[4..8].try_into().unwrap());
        let reserved = u32::from_le_bytes(data[8..12].try_into().unwrap());
        let count = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;

        let table_end = 16usize
            .checked_add(
                count
                    .checked_mul(16)
                    .ok_or_else(|| VfsError::InvalidGpda("entry table overflow".into()))?,
            )
            .ok_or_else(|| VfsError::InvalidGpda("entry table overflow".into()))?;
        if table_end > data.len() {
            return Err(VfsError::InvalidGpda(format!(
                "entry table ({table_end} bytes) exceeds archive size ({} bytes)",
                data.len()
            )));
        }

        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let base = 16 + i * 16;
            let offset = u32::from_le_bytes(data[base..base + 4].try_into().unwrap());
            let flags = u32::from_le_bytes(data[base + 4..base + 8].try_into().unwrap());
            let size = u32::from_le_bytes(data[base + 8..base + 12].try_into().unwrap());
            let name_offset =
                u32::from_le_bytes(data[base + 12..base + 16].try_into().unwrap()) as usize;

            let (raw_name, name) = if name_offset == 0 {
                // Multi-part sprite GPDAs (e.g. `image_charactor/*.gim`) store anonymous index-only
                // entries with `name_offset == 0`.
                (String::new(), format!("#{i}"))
            } else {
                if name_offset.saturating_add(4) > data.len() {
                    return Err(VfsError::InvalidGpda(format!(
                        "entry {i} name_offset 0x{name_offset:x} out of bounds"
                    )));
                }
                let name_len =
                    u32::from_le_bytes(data[name_offset..name_offset + 4].try_into().unwrap())
                        as usize;
                let name_end = name_offset
                    .checked_add(4)
                    .and_then(|v| v.checked_add(name_len))
                    .ok_or_else(|| VfsError::InvalidGpda("name_len overflow".into()))?;
                if name_end > data.len() {
                    return Err(VfsError::InvalidGpda(format!(
                        "entry {i} name slice [{name_offset}..{name_end}] out of bounds"
                    )));
                }
                let raw = String::from_utf8_lossy(&data[name_offset + 4..name_end]).into_owned();
                let clean = raw.trim_end_matches(' ').to_string();
                (raw, clean)
            };

            let data_end = (offset as usize)
                .checked_add(size as usize)
                .ok_or_else(|| VfsError::InvalidGpda("entry data range overflow".into()))?;
            if data_end > data.len() {
                return Err(VfsError::InvalidGpda(format!(
                    "entry {i} ({name:?}) payload [0x{offset:x}..0x{data_end:x}] exceeds buffer len 0x{:x}",
                    data.len()
                )));
            }

            entries.push(GpdaEntry {
                raw_name,
                name,
                offset,
                flags,
                size,
            });
        }

        Ok(Self {
            data,
            total_size,
            reserved,
            entries,
        })
    }

    pub fn entries(&self) -> &[GpdaEntry] {
        &self.entries
    }

    /// Returns true if any entry has the Gen 2.0 trailing-space quirk (e.g. `"script.dat "`).
    pub fn has_trailing_spaces(&self) -> bool {
        self.entries.iter().any(|e| e.raw_name.ends_with(' '))
    }

    /// Returns true if container-style entries have dropped the `.dat` suffix (Gen 2.1).
    pub fn has_extensionless_entries(&self) -> bool {
        self.entries
            .iter()
            .any(|e| !e.name.contains('.') && !e.name.is_empty())
    }

    /// Returns raw payload bytes for the given entry index.
    pub fn entry_bytes(&self, index: usize) -> Result<&'a [u8]> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| VfsError::OutOfBounds(format!("entry index {index}")))?;
        let start = entry.offset as usize;
        let end = start + entry.size as usize;
        Ok(&self.data[start..end])
    }

    /// Looks up an entry by name, tolerating case differences, trailing spaces,
    /// and optional `.dat` or `.gz` suffix variations across Gen 1.1 / 2.0 / 2.1.
    pub fn find(&self, query: &str) -> Option<(usize, &GpdaEntry)> {
        let q = query.trim_end_matches(' ').to_ascii_lowercase();
        let q_no_dat = q.strip_suffix(".dat").unwrap_or(&q);

        // Pass 1: exact normalized match (case-insensitive)
        if let Some(found) = self
            .entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.name.to_ascii_lowercase() == q)
        {
            return Some(found);
        }

        // Pass 2: match ignoring `.dat` suffix differences (Gen 2.0 `script.dat` vs Gen 2.1 `script`)
        self.entries.iter().enumerate().find(|(_, e)| {
            let n = e.name.to_ascii_lowercase();
            let n_no_dat = n.strip_suffix(".dat").unwrap_or(&n);
            n_no_dat == q_no_dat
        })
    }

    /// Reads an entry payload by logical name and transparently gunzips if magic matches.
    pub fn read_decompressed(&self, query: &str) -> Result<Vec<u8>> {
        let (idx, _) = self
            .find(query)
            .ok_or_else(|| VfsError::NotFound(query.to_string()))?;
        let raw = self.entry_bytes(idx)?;
        Ok(maybe_gunzip(raw)?.into_owned())
    }

    /// Reads raw bytes for an entry by logical name.
    pub fn read_raw(&self, query: &str) -> Result<&'a [u8]> {
        let (idx, _) = self
            .find(query)
            .ok_or_else(|| VfsError::NotFound(query.to_string()))?;
        self.entry_bytes(idx)
    }

    /// Opens a child entry as a nested GPDA archive.
    pub fn open_nested(&self, query: &str) -> Result<GpdaArchive<'a>> {
        let raw = self.read_raw(query)?;
        GpdaArchive::parse(raw)
    }
}

/// Builds a valid synthetic GPDA archive in memory (used by unit tests and tooling).
pub fn build_synthetic_gpda(items: &[(&str, &[u8])]) -> Vec<u8> {
    let count = items.len();
    let table_end = 16 + count * 16;

    // Place filename strings immediately after the entry table.
    let mut name_blob = Vec::new();
    let mut name_offsets = Vec::with_capacity(count);
    for (name, _) in items {
        let off = table_end + name_blob.len();
        name_offsets.push(off as u32);
        name_blob.extend_from_slice(&(name.len() as u32).to_le_bytes());
        name_blob.extend_from_slice(name.as_bytes());
    }

    // Align payload start to 16 bytes for neatness.
    let mut data_start = table_end + name_blob.len();
    let rem = data_start % 16;
    if rem != 0 {
        data_start += 16 - rem;
    }

    let mut payload_blob = Vec::new();
    let mut data_offsets = Vec::with_capacity(count);
    for (_, bytes) in items {
        let off = data_start + payload_blob.len();
        data_offsets.push(off as u32);
        payload_blob.extend_from_slice(bytes);
        while payload_blob.len() % 16 != 0 {
            payload_blob.push(0);
        }
    }

    let total_size = (data_start + payload_blob.len()) as u32;
    let mut out = Vec::with_capacity(total_size as usize);
    out.extend_from_slice(GPDA_MAGIC);
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(count as u32).to_le_bytes());

    for i in 0..count {
        out.extend_from_slice(&data_offsets[i].to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(items[i].1.len() as u32).to_le_bytes());
        out.extend_from_slice(&name_offsets[i].to_le_bytes());
    }
    out.extend_from_slice(&name_blob);
    out.resize(data_start, 0);
    out.extend_from_slice(&payload_blob);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_and_trailing_space_gpda() {
        let inner = build_synthetic_gpda(&[("zz1.tmp", &[1, 0, 0, 0, 42, 0, 0, 0])]);
        let outer = build_synthetic_gpda(&[("script.dat ", &inner), ("logo", b"rawlogo")]);

        let gpda = GpdaArchive::parse(&outer).unwrap();
        assert_eq!(gpda.entries().len(), 2);
        assert!(gpda.has_trailing_spaces());
        assert!(gpda.has_extensionless_entries());

        // Cross-version lookup: "script" matches "script.dat "
        let nested = gpda.open_nested("script").unwrap();
        assert_eq!(
            nested.read_raw("zz1.tmp").unwrap(),
            &[1, 0, 0, 0, 42, 0, 0, 0]
        );
        // "logo.dat" matches "logo"
        assert_eq!(gpda.read_raw("logo.dat").unwrap(), b"rawlogo");
    }

    #[test]
    fn parses_anonymous_zero_name_offset_gpda() {
        // Minimal 1-entry GPDA with name_offset == 0 (used in character sprite bundles)
        let payload = b"MIG.00.1PSP\x00test";
        let mut raw = Vec::new();
        raw.extend_from_slice(GPDA_MAGIC);
        raw.extend_from_slice(&((32 + payload.len()) as u32).to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(&1u32.to_le_bytes());
        // Entry 0: offset=32, flags=0, size=payload.len(), name_offset=0
        raw.extend_from_slice(&32u32.to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(payload);

        let gpda = GpdaArchive::parse(&raw).unwrap();
        assert_eq!(gpda.entries().len(), 1);
        assert_eq!(gpda.entries()[0].name, "#0");
        assert_eq!(gpda.entry_bytes(0).unwrap(), payload);
    }
}
