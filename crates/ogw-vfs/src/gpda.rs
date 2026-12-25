use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};
use crate::gzip::maybe_gunzip;

pub const GPDA_MAGIC: &[u8; 4] = b"GPDA";
pub const GPDA64_MAGIC: &[u8; 8] = b"GPDA64BY";

/// A single entry inside a Guyzware GPDA (32-bit PSP or 64-bit PS3 `GPDA64BY`) archive.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpdaEntry {
    /// Raw entry name as stored in the archive (may include trailing spaces in Gen 2.0).
    pub raw_name: String,
    /// Normalized name with trailing ASCII spaces trimmed.
    pub name: String,
    /// Byte offset relative to the start of THIS GPDA archive.
    pub offset: u64,
    /// Entry flags (0 in verified 32-bit PSP archives; may be non-zero in `GPDA64BY`).
    pub flags: u64,
    /// Byte size of the entry payload.
    pub size: u64,
}

/// Parsed view of a GPDA container backed by an in-memory byte slice.
#[derive(Debug, Clone)]
pub struct GpdaArchive<'a> {
    data: &'a [u8],
    pub total_size: u64,
    pub reserved: u32,
    pub is_64bit: bool,
    entries: Vec<GpdaEntry>,
}

impl<'a> GpdaArchive<'a> {
    /// Returns true if `data` starts with either the 32-bit `GPDA` or 64-bit `GPDA64BY` magic header.
    pub fn is_gpda(data: &[u8]) -> bool {
        if data.len() >= 8 && &data[0..8] == GPDA64_MAGIC {
            data.len() >= 24
        } else {
            data.len() >= 16 && &data[0..4] == GPDA_MAGIC
        }
    }

    /// Parses a 32-bit `GPDA` or 64-bit `GPDA64BY` archive from `data`.
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        if data.len() >= 8 && &data[0..8] == GPDA64_MAGIC {
            return Self::parse_64(data);
        }
        Self::parse_32(data)
    }

    fn parse_64(data: &'a [u8]) -> Result<Self> {
        if data.len() < 24 {
            return Err(VfsError::InvalidGpda(
                "GPDA64BY buffer shorter than 24 bytes".into(),
            ));
        }

        let total_size = u64::from_le_bytes(data[8..16].try_into().unwrap());
        let reserved = u32::from_le_bytes(data[16..20].try_into().unwrap());
        let count = u32::from_le_bytes(data[20..24].try_into().unwrap()) as usize;

        let table_end = 24usize
            .checked_add(
                count
                    .checked_mul(32)
                    .ok_or_else(|| VfsError::InvalidGpda("GPDA64BY entry table overflow".into()))?,
            )
            .ok_or_else(|| VfsError::InvalidGpda("GPDA64BY entry table overflow".into()))?;
        if table_end > data.len() {
            return Err(VfsError::InvalidGpda(format!(
                "GPDA64BY entry table ({table_end} bytes) exceeds archive size ({} bytes)",
                data.len()
            )));
        }

        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let base = 24 + i * 32;
            let offset = u64::from_le_bytes(data[base..base + 8].try_into().unwrap());
            let flags = u64::from_le_bytes(data[base + 8..base + 16].try_into().unwrap());
            let size = u64::from_le_bytes(data[base + 16..base + 24].try_into().unwrap());
            let name_offset = u64::from_le_bytes(data[base + 24..base + 32].try_into().unwrap());

            let (raw_name, name) = if name_offset == 0 {
                (String::new(), format!("#{i}"))
            } else {
                let name_off = usize::try_from(name_offset).map_err(|_| {
                    VfsError::InvalidGpda(format!(
                        "entry {i} name_offset 0x{name_offset:x} overflows usize"
                    ))
                })?;
                read_gpda_name(data, i, name_off)?
            };

            let data_end = offset
                .checked_add(size)
                .ok_or_else(|| VfsError::InvalidGpda("entry data range overflow".into()))?;
            if data_end > data.len() as u64 {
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
            is_64bit: true,
            entries,
        })
    }

    fn parse_32(data: &'a [u8]) -> Result<Self> {
        if data.len() < 16 {
            return Err(VfsError::InvalidGpda("buffer shorter than 16 bytes".into()));
        }
        if &data[0..4] != GPDA_MAGIC {
            return Err(VfsError::InvalidGpda(format!(
                "expected GPDA magic, got {:02X?}",
                &data[0..4]
            )));
        }

        let total_size = u64::from(u32::from_le_bytes(data[4..8].try_into().unwrap()));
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
            let offset = u64::from(u32::from_le_bytes(data[base..base + 4].try_into().unwrap()));
            let flags = u64::from(u32::from_le_bytes(
                data[base + 4..base + 8].try_into().unwrap(),
            ));
            let size = u64::from(u32::from_le_bytes(
                data[base + 8..base + 12].try_into().unwrap(),
            ));
            let name_offset =
                u32::from_le_bytes(data[base + 12..base + 16].try_into().unwrap()) as usize;

            let (raw_name, name) = if name_offset == 0 {
                // Multi-part sprite GPDAs (e.g. `image_charactor/*.gim`) store anonymous index-only
                // entries with `name_offset == 0`.
                (String::new(), format!("#{i}"))
            } else {
                read_gpda_name(data, i, name_offset)?
            };

            let data_end = offset
                .checked_add(size)
                .ok_or_else(|| VfsError::InvalidGpda("entry data range overflow".into()))?;
            if data_end > data.len() as u64 {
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
            is_64bit: false,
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
        let start = usize::try_from(entry.offset)
            .map_err(|_| VfsError::OutOfBounds(format!("entry offset {}", entry.offset)))?;
        let size = usize::try_from(entry.size)
            .map_err(|_| VfsError::OutOfBounds(format!("entry size {}", entry.size)))?;
        let end = start
            .checked_add(size)
            .ok_or_else(|| VfsError::OutOfBounds(format!("entry index {index}")))?;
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

fn read_gpda_name(data: &[u8], i: usize, name_offset: usize) -> Result<(String, String)> {
    if name_offset.saturating_add(4) > data.len() {
        return Err(VfsError::InvalidGpda(format!(
            "entry {i} name_offset 0x{name_offset:x} out of bounds"
        )));
    }
    let name_len =
        u32::from_le_bytes(data[name_offset..name_offset + 4].try_into().unwrap()) as usize;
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
    Ok((raw, clean))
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

/// Builds a valid synthetic 64-bit `GPDA64BY` archive in memory (used by unit tests and tooling).
///
/// Each item is `(name, payload_bytes, flags)`. Empty `name` produces an anonymous `name_offset == 0` entry.
pub fn build_synthetic_gpda64(items: &[(&str, &[u8], u64)]) -> Vec<u8> {
    let count = items.len();
    let table_end = 24 + count * 32;

    let mut name_blob = Vec::new();
    let mut name_offsets = Vec::with_capacity(count);
    for (name, _, _) in items {
        if name.is_empty() {
            name_offsets.push(0u64);
        } else {
            let off = table_end + name_blob.len();
            name_offsets.push(off as u64);
            name_blob.extend_from_slice(&(name.len() as u32).to_le_bytes());
            name_blob.extend_from_slice(name.as_bytes());
        }
    }

    let mut data_start = table_end + name_blob.len();
    let rem = data_start % 16;
    if rem != 0 {
        data_start += 16 - rem;
    }

    let mut payload_blob = Vec::new();
    let mut data_offsets = Vec::with_capacity(count);
    for (_, bytes, _) in items {
        let off = data_start + payload_blob.len();
        data_offsets.push(off as u64);
        payload_blob.extend_from_slice(bytes);
        while payload_blob.len() % 16 != 0 {
            payload_blob.push(0);
        }
    }

    let total_size = (data_start + payload_blob.len()) as u64;
    let mut out = Vec::with_capacity(total_size as usize);
    out.extend_from_slice(GPDA64_MAGIC);
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(count as u32).to_le_bytes());

    for (i, (_, bytes, flags)) in items.iter().enumerate() {
        out.extend_from_slice(&data_offsets[i].to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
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
        assert!(!gpda.is_64bit);
        assert_eq!(gpda.entry_bytes(0).unwrap(), payload);
    }

    #[test]
    fn parses_synthetic_gpda64_named_anonymous_and_flags() {
        let seekmap = b"resource.dat 0 4096 0 0 0 \r\n";
        let anon_payload = b"ANON_DATA_64";
        let raw = build_synthetic_gpda64(&[
            ("seekmap.dat ", seekmap, 0x0001_0002_0003_0004),
            ("", anon_payload, 0),
        ]);

        assert!(GpdaArchive::is_gpda(&raw));
        // Truncated GPDA64BY header (16..23 bytes) must not falsely match 32-bit GPDA magic.
        assert!(!GpdaArchive::is_gpda(&raw[..20]));

        let gpda = GpdaArchive::parse(&raw).unwrap();
        assert!(gpda.is_64bit);
        assert_eq!(gpda.total_size, raw.len() as u64);
        assert_eq!(gpda.entries().len(), 2);
        assert!(gpda.has_trailing_spaces());
        assert_eq!(gpda.entries()[0].name, "seekmap.dat");
        assert_eq!(gpda.entries()[0].flags, 0x0001_0002_0003_0004);
        assert_eq!(gpda.read_raw("seekmap").unwrap(), seekmap);
        assert_eq!(gpda.entries()[1].name, "#1");
        assert_eq!(gpda.entry_bytes(1).unwrap(), anon_payload);
    }
}
