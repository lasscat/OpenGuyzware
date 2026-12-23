use std::io::{Read, Seek, SeekFrom};

use serde::{Deserialize, Serialize};

use crate::error::{AudioError, Result};

/// Metadata for one audio stream inside a CRI `AFS` container.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AfsEntry {
    pub index: usize,
    pub offset: u32,
    pub size: u32,
    pub name: Option<String>,
}

/// Pure-Rust streaming reader for CRI Middleware `AFS\0` / `AFS ` audio banks
/// (used in Gen 1.x Guyzware titles such as *Toradora! Portable!*).
pub struct AfsReader<R: Read + Seek> {
    reader: R,
    entries: Vec<AfsEntry>,
    has_filename_table: bool,
}

impl<R: Read + Seek> AfsReader<R> {
    /// Opens an AFS container from any `Read + Seek` stream (including `UmdRangeReader`
    /// directly inside an `.iso` without loading the bank into RAM).
    pub fn open(mut reader: R) -> Result<Self> {
        let file_len = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(0))?;

        if file_len < 8 {
            return Err(AudioError::InvalidAfs("file shorter than 8 bytes".into()));
        }

        let mut hdr = [0u8; 8];
        reader.read_exact(&mut hdr)?;
        if &hdr[0..3] != b"AFS" || (hdr[3] != 0x00 && hdr[3] != 0x20) {
            return Err(AudioError::InvalidAfs(format!(
                "expected AFS magic, got {:02X?}",
                &hdr[0..4]
            )));
        }

        let count = u32::from_le_bytes(hdr[4..8].try_into().unwrap()) as usize;
        let table_bytes = count
            .checked_mul(8)
            .ok_or_else(|| AudioError::InvalidAfs("entry count overflow".into()))?;
        if 8u64.saturating_add(table_bytes as u64) > file_len {
            return Err(AudioError::InvalidAfs(format!(
                "AFS entry table ({count} entries) exceeds file size {file_len}"
            )));
        }

        let mut table = vec![0u8; table_bytes];
        reader.read_exact(&mut table)?;

        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let offset = u32::from_le_bytes(table[i * 8..i * 8 + 4].try_into().unwrap());
            let size = u32::from_le_bytes(table[i * 8 + 4..i * 8 + 8].try_into().unwrap());
            let end = u64::from(offset).saturating_add(u64::from(size));
            if end > file_len {
                return Err(AudioError::InvalidAfs(format!(
                    "entry {i} [0x{offset:x}..0x{end:x}] exceeds file size {file_len}"
                )));
            }
            entries.push(AfsEntry {
                index: i,
                offset,
                size,
                name: None,
            });
        }

        // Check optional filename directory pointer right after the entry table,
        // falling back to `first_entry_offset - 8` (AFS v1 convention).
        let mut fn_off = 0u32;
        let mut fn_size = 0u32;
        let after_table = 8u64 + table_bytes as u64;
        if after_table + 8 <= file_len {
            let mut ptr = [0u8; 8];
            reader.read_exact(&mut ptr)?;
            fn_off = u32::from_le_bytes(ptr[0..4].try_into().unwrap());
            fn_size = u32::from_le_bytes(ptr[4..8].try_into().unwrap());
        }
        if fn_off == 0 && !entries.is_empty() && entries[0].offset >= 16 {
            let alt_pos = u64::from(entries[0].offset) - 8;
            if alt_pos >= after_table && alt_pos + 8 <= file_len {
                reader.seek(SeekFrom::Start(alt_pos))?;
                let mut ptr = [0u8; 8];
                reader.read_exact(&mut ptr)?;
                fn_off = u32::from_le_bytes(ptr[0..4].try_into().unwrap());
                fn_size = u32::from_le_bytes(ptr[4..8].try_into().unwrap());
            }
        }

        let mut has_filename_table = false;
        let needed_fn_bytes = count.saturating_mul(48) as u64;
        if fn_off > 0
            && u64::from(fn_size) >= needed_fn_bytes
            && u64::from(fn_off).saturating_add(needed_fn_bytes) <= file_len
        {
            reader.seek(SeekFrom::Start(u64::from(fn_off)))?;
            let mut dir_buf = vec![0u8; needed_fn_bytes as usize];
            reader.read_exact(&mut dir_buf)?;
            for (i, entry) in entries.iter_mut().enumerate() {
                let rec = &dir_buf[i * 48..i * 48 + 32];
                let end = rec.iter().position(|&b| b == 0).unwrap_or(rec.len());
                let name = String::from_utf8_lossy(&rec[..end]).trim().to_string();
                if !name.is_empty() {
                    entry.name = Some(name);
                }
            }
            has_filename_table = true;
        }

        Ok(Self {
            reader,
            entries,
            has_filename_table,
        })
    }

    pub fn entries(&self) -> &[AfsEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn has_filename_table(&self) -> bool {
        self.has_filename_table
    }

    pub fn find_by_name(&self, query: &str) -> Option<usize> {
        let q = query.to_ascii_lowercase();
        self.entries.iter().position(|e| {
            e.name
                .as_deref()
                .is_some_and(|n| n.to_ascii_lowercase() == q)
        })
    }

    /// Reads the raw bytes for entry `index` directly from the underlying stream.
    pub fn read_entry(&mut self, index: usize) -> Result<Vec<u8>> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| AudioError::OutOfBounds(format!("AFS entry index {index}")))?;
        let mut buf = vec![0u8; entry.size as usize];
        self.reader.seek(SeekFrom::Start(u64::from(entry.offset)))?;
        self.reader.read_exact(&mut buf)?;
        Ok(buf)
    }

    /// Reads up to `max_bytes` from the start of entry `index` (fast header inspection).
    pub fn read_entry_prefix(&mut self, index: usize, max_bytes: usize) -> Result<Vec<u8>> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| AudioError::OutOfBounds(format!("AFS entry index {index}")))?;
        let len = (entry.size as usize).min(max_bytes);
        let mut buf = vec![0u8; len];
        self.reader.seek(SeekFrom::Start(u64::from(entry.offset)))?;
        self.reader.read_exact(&mut buf)?;
        Ok(buf)
    }
}

/// Builds a valid synthetic CRI `AFS\0` archive with a 48-byte filename directory (for unit tests).
pub fn build_synthetic_afs(items: &[(&str, &[u8])]) -> Vec<u8> {
    let count = items.len();
    let header_raw = 8 + count * 8 + 8;
    let data_start = align_up(header_raw, 2048);

    let mut offsets = Vec::with_capacity(count);
    let mut payload = Vec::new();
    for (_, bytes) in items {
        offsets.push((data_start + payload.len()) as u32);
        payload.extend_from_slice(bytes);
        while payload.len() % 2048 != 0 {
            payload.push(0);
        }
    }

    let fn_off = (data_start + payload.len()) as u32;
    let fn_size = (count * 48) as u32;

    let mut out = Vec::with_capacity(fn_off as usize + fn_size as usize);
    out.extend_from_slice(b"AFS\0");
    out.extend_from_slice(&(count as u32).to_le_bytes());
    for (i, (_, bytes)) in items.iter().enumerate() {
        out.extend_from_slice(&offsets[i].to_le_bytes());
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    }
    out.extend_from_slice(&fn_off.to_le_bytes());
    out.extend_from_slice(&fn_size.to_le_bytes());
    out.resize(data_start, 0);
    out.extend_from_slice(&payload);

    for (name, bytes) in items {
        let mut rec = [0u8; 48];
        let nb = name.as_bytes();
        let nlen = nb.len().min(31);
        rec[..nlen].copy_from_slice(&nb[..nlen]);
        rec[44..48].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&rec);
    }
    out
}

fn align_up(v: usize, align: usize) -> usize {
    v.div_ceil(align) * align
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn reads_synthetic_afs_with_filenames() {
        let blob = build_synthetic_afs(&[("BGM001.adx", b"ADX_DATA_1"), ("se000.adx", b"SE2")]);
        let mut afs = AfsReader::open(Cursor::new(blob)).unwrap();
        assert_eq!(afs.len(), 2);
        assert!(afs.has_filename_table());
        assert_eq!(afs.find_by_name("bgm001.adx"), Some(0));
        assert_eq!(afs.read_entry(0).unwrap(), b"ADX_DATA_1");
        assert_eq!(afs.read_entry(1).unwrap(), b"SE2");
    }
}
