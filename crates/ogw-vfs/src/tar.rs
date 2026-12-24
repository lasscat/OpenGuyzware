use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};

const BLOCK_SIZE: usize = 512;

/// Metadata for a single file entry inside a POSIX ustar `.tar` archive.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TarEntry {
    pub index: usize,
    pub name: String,
    pub size: u64,
    pub mode: u32,
    pub type_flag: u8,
    pub data_offset: usize,
}

/// Pure-Rust POSIX ustar `.tar` archive reader backed by an in-memory slice.
#[derive(Debug, Clone)]
pub struct TarArchive<'a> {
    data: &'a [u8],
    entries: Vec<TarEntry>,
}

impl<'a> TarArchive<'a> {
    /// Parses a POSIX ustar `.tar` archive from `data`.
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        let mut entries = Vec::new();
        let mut pos = 0usize;
        let mut pending_long_name: Option<String> = None;

        while pos + BLOCK_SIZE <= data.len() {
            let hdr = &data[pos..pos + BLOCK_SIZE];
            if hdr.iter().all(|&b| b == 0) {
                break;
            }

            let name_field = read_cstr(&hdr[0..100]);
            let mode = parse_octal(&hdr[100..108]).unwrap_or(0) as u32;
            let size = parse_octal(&hdr[124..136])
                .ok_or_else(|| VfsError::InvalidTar(format!("invalid octal size at 0x{pos:x}")))?;
            let type_flag = hdr[156];
            let magic = &hdr[257..263];
            let prefix = if magic.starts_with(b"ustar") {
                read_cstr(&hdr[345..500])
            } else {
                String::new()
            };

            let data_offset = pos + BLOCK_SIZE;
            let size_usize = usize::try_from(size)
                .map_err(|_| VfsError::InvalidTar("entry size overflow".into()))?;
            let data_end = data_offset
                .checked_add(size_usize)
                .ok_or_else(|| VfsError::InvalidTar("entry offset overflow".into()))?;
            if data_end > data.len() {
                return Err(VfsError::InvalidTar(format!(
                    "entry {name_field:?} [0x{data_offset:x}..0x{data_end:x}] exceeds buffer len 0x{:x}",
                    data.len()
                )));
            }

            let padded_size = size_usize.div_ceil(BLOCK_SIZE) * BLOCK_SIZE;
            pos = data_offset
                .checked_add(padded_size)
                .ok_or_else(|| VfsError::InvalidTar("block advance overflow".into()))?;

            if type_flag == b'L' {
                // GNU long filename record.
                let raw = &data[data_offset..data_end];
                pending_long_name = Some(read_cstr(raw));
                continue;
            }

            let name = if let Some(long) = pending_long_name.take() {
                long
            } else if !prefix.is_empty() {
                format!("{prefix}/{name_field}")
            } else {
                name_field
            };

            // Include regular files (0 or '0').
            if type_flag == 0 || type_flag == b'0' {
                entries.push(TarEntry {
                    index: entries.len(),
                    name,
                    size,
                    mode,
                    type_flag,
                    data_offset,
                });
            }
        }

        Ok(Self { data, entries })
    }

    pub fn entries(&self) -> &[TarEntry] {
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
            .ok_or_else(|| VfsError::OutOfBounds(format!("TAR entry index {index}")))?;
        Ok(&self.data[entry.data_offset..entry.data_offset + entry.size as usize])
    }

    pub fn find(&self, query: &str) -> Option<(usize, &TarEntry)> {
        let q = query.replace('\\', "/").to_ascii_lowercase();
        let q_base = q.rsplit('/').next().unwrap_or(&q);
        self.entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.name.replace('\\', "/").to_ascii_lowercase() == q)
            .or_else(|| {
                self.entries.iter().enumerate().find(|(_, e)| {
                    e.name
                        .replace('\\', "/")
                        .rsplit('/')
                        .next()
                        .unwrap_or(&e.name)
                        .to_ascii_lowercase()
                        == q_base
                })
            })
    }

    pub fn read_entry(&self, query: &str) -> Result<&'a [u8]> {
        let (idx, _) = self
            .find(query)
            .ok_or_else(|| VfsError::NotFound(query.to_string()))?;
        self.entry_bytes(idx)
    }
}

fn read_cstr(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn parse_octal(bytes: &[u8]) -> Option<u64> {
    let s = bytes
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| b as char)
        .collect::<String>();
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(trimmed, 8).ok()
}

/// Builds a synthetic POSIX ustar `.tar` archive in memory (for unit tests).
pub fn build_synthetic_tar(items: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, bytes) in items {
        let mut hdr = [0u8; BLOCK_SIZE];
        let nb = name.as_bytes();
        let nlen = nb.len().min(100);
        hdr[..nlen].copy_from_slice(&nb[..nlen]);
        hdr[100..108].copy_from_slice(b"0000644\0");
        hdr[108..116].copy_from_slice(b"0000000\0");
        hdr[116..124].copy_from_slice(b"0000000\0");
        let sz_str = format!("{:011o}\0", bytes.len());
        hdr[124..136].copy_from_slice(sz_str.as_bytes());
        hdr[136..148].copy_from_slice(b"00000000000\0");
        hdr[148..156].copy_from_slice(b"        ");
        hdr[156] = b'0';
        hdr[257..263].copy_from_slice(b"ustar\0");
        hdr[263..265].copy_from_slice(b"00");
        let chksum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
        let chk_str = format!("{chksum:06o}\0 ");
        hdr[148..156].copy_from_slice(chk_str.as_bytes());

        out.extend_from_slice(&hdr);
        out.extend_from_slice(bytes);
        let pad = (BLOCK_SIZE - (bytes.len() % BLOCK_SIZE)) % BLOCK_SIZE;
        out.resize(out.len() + pad, 0);
    }
    // Two trailing zero blocks mark end-of-archive.
    out.resize(out.len() + BLOCK_SIZE * 2, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_ustar_archive() {
        let tar_bytes = build_synthetic_tar(&[
            ("title_bg.gim", b"MIG.00.1PSP_BG"),
            ("FONT/test.fnt", b"RAW_FONT_DATA"),
        ]);
        let tar = TarArchive::parse(&tar_bytes).unwrap();
        assert_eq!(tar.len(), 2);
        assert_eq!(tar.read_entry("TITLE_BG.GIM").unwrap(), b"MIG.00.1PSP_BG");
        assert_eq!(tar.read_entry("test.fnt").unwrap(), b"RAW_FONT_DATA");
    }
}
