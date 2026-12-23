use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};

const SECTOR_SIZE: u64 = 2048;

/// Metadata for a single file inside an ISO9660 disc image or extracted UMD directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UmdFileEntry {
    /// Forward-slash path relative to UMD root (e.g. `PSP_GAME/USRDIR/first.dat`).
    pub path: String,
    /// Size in bytes.
    pub size: u64,
    /// Logical Block Address (only present for ISO9660 images).
    pub lba: Option<u32>,
}

/// Pure-Rust streaming ISO9660 reader tailored for Sony PSP UMD `.iso` images.
pub struct IsoReader<R: Read + Seek> {
    reader: R,
    volume_id: String,
    files: BTreeMap<String, UmdFileEntry>,
    /// Case-insensitive path lookup map (lowercase -> canonical path key).
    index_ci: BTreeMap<String, String>,
}

impl<R: Read + Seek> IsoReader<R> {
    pub fn open(mut reader: R) -> Result<Self> {
        reader.seek(SeekFrom::Start(16 * SECTOR_SIZE))?;
        let mut pvd = [0u8; 2048];
        reader.read_exact(&mut pvd)?;

        if pvd[0] != 1 || &pvd[1..6] != b"CD001" {
            return Err(VfsError::InvalidIso(
                "missing ISO9660 Primary Volume Descriptor (CD001) at sector 16".into(),
            ));
        }

        let volume_id = String::from_utf8_lossy(&pvd[40..72])
            .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
            .to_string();
        let root_lba = u32::from_le_bytes(pvd[158..162].try_into().unwrap());
        let root_size = u32::from_le_bytes(pvd[166..170].try_into().unwrap());

        let mut files = BTreeMap::new();
        let mut index_ci = BTreeMap::new();
        Self::walk_dir(
            &mut reader,
            root_lba,
            root_size,
            "",
            &mut files,
            &mut index_ci,
        )?;

        Ok(Self {
            reader,
            volume_id,
            files,
            index_ci,
        })
    }

    fn walk_dir(
        reader: &mut R,
        lba: u32,
        length: u32,
        prefix: &str,
        files: &mut BTreeMap<String, UmdFileEntry>,
        index_ci: &mut BTreeMap<String, String>,
    ) -> Result<()> {
        let mut dir_buf = vec![0u8; length as usize];
        reader.seek(SeekFrom::Start(u64::from(lba) * SECTOR_SIZE))?;
        reader.read_exact(&mut dir_buf)?;

        let mut pos = 0usize;
        while pos < dir_buf.len() {
            let rec_len = dir_buf[pos] as usize;
            if rec_len == 0 {
                // Skip padding to next 2048-byte sector boundary
                pos = ((pos / 2048) + 1) * 2048;
                continue;
            }
            if pos + rec_len > dir_buf.len() || rec_len < 34 {
                return Err(VfsError::InvalidIso(format!(
                    "corrupt directory record at offset {pos} (rec_len={rec_len})"
                )));
            }

            let ext_lba = u32::from_le_bytes(dir_buf[pos + 2..pos + 6].try_into().unwrap());
            let ext_len = u32::from_le_bytes(dir_buf[pos + 10..pos + 14].try_into().unwrap());
            let flags = dir_buf[pos + 25];
            let name_len = dir_buf[pos + 32] as usize;
            if 33 + name_len > rec_len {
                return Err(VfsError::InvalidIso(
                    "directory name overflows record".into(),
                ));
            }
            let name_bytes = &dir_buf[pos + 33..pos + 33 + name_len];
            if name_bytes != [0x00] && name_bytes != [0x01] {
                let raw_name = String::from_utf8_lossy(name_bytes);
                let clean_name = raw_name.split(';').next().unwrap_or(&raw_name);
                let path = if prefix.is_empty() {
                    clean_name.to_string()
                } else {
                    format!("{prefix}/{clean_name}")
                };

                let is_dir = (flags & 0x02) != 0;
                if is_dir {
                    Self::walk_dir(reader, ext_lba, ext_len, &path, files, index_ci)?;
                } else {
                    let key_ci = path.to_ascii_lowercase();
                    index_ci.insert(key_ci, path.clone());
                    files.insert(
                        path.clone(),
                        UmdFileEntry {
                            path,
                            size: u64::from(ext_len),
                            lba: Some(ext_lba),
                        },
                    );
                }
            }
            pos += rec_len;
        }
        Ok(())
    }

    pub fn volume_id(&self) -> &str {
        &self.volume_id
    }

    pub fn entries(&self) -> impl Iterator<Item = &UmdFileEntry> {
        self.files.values()
    }

    pub fn find(&self, path: &str) -> Option<&UmdFileEntry> {
        let norm = normalize_umd_path(path);
        self.index_ci
            .get(&norm)
            .and_then(|canon| self.files.get(canon))
    }

    pub fn read_file(&mut self, path: &str) -> Result<Vec<u8>> {
        let entry = self
            .find(path)
            .ok_or_else(|| VfsError::NotFound(path.to_string()))?
            .clone();
        self.read_range(&entry.path, 0, entry.size as usize)
    }

    pub fn read_range(&mut self, path: &str, offset: u64, len: usize) -> Result<Vec<u8>> {
        let entry = self
            .find(path)
            .ok_or_else(|| VfsError::NotFound(path.to_string()))?
            .clone();
        let lba = entry
            .lba
            .ok_or_else(|| VfsError::InvalidIso("entry missing LBA".into()))?;
        let end = offset
            .checked_add(len as u64)
            .ok_or_else(|| VfsError::OutOfBounds("range overflow".into()))?;
        if end > entry.size {
            return Err(VfsError::OutOfBounds(format!(
                "{}: requested [{}..{}] exceeds file size {}",
                entry.path, offset, end, entry.size
            )));
        }

        let abs = u64::from(lba) * SECTOR_SIZE + offset;
        self.reader.seek(SeekFrom::Start(abs))?;
        let mut buf = vec![0u8; len];
        self.reader.read_exact(&mut buf)?;
        Ok(buf)
    }
}

/// Bounded `Read + Seek` view over a byte range inside an ISO9660 file or extracted host file.
///
/// Allows streaming large archives (`resource.dat`, `INSDIR/RES.DAT`, `.afs`, `.awb`, `.pmf`)
/// directly from disc without loading the whole file into RAM.
pub struct UmdRangeReader {
    file: File,
    base: u64,
    len: u64,
    pos: u64,
}

impl UmdRangeReader {
    pub fn new(mut file: File, base: u64, len: u64) -> Result<Self> {
        file.seek(SeekFrom::Start(base))?;
        Ok(Self {
            file,
            base,
            len,
            pos: 0,
        })
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Read for UmdRangeReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let remaining = self.len.saturating_sub(self.pos);
        if remaining == 0 {
            return Ok(0);
        }
        let to_read = (buf.len() as u64).min(remaining) as usize;
        let n = self.file.read(&mut buf[..to_read])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for UmdRangeReader {
    fn seek(&mut self, style: SeekFrom) -> std::io::Result<u64> {
        let target: i128 = match style {
            SeekFrom::Start(off) => i128::from(off),
            SeekFrom::End(off) => i128::from(self.len) + i128::from(off),
            SeekFrom::Current(off) => i128::from(self.pos) + i128::from(off),
        };
        if target < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "cannot seek before start of UMD range",
            ));
        }
        let new_pos = u64::try_from(target).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek offset overflow")
        })?;
        let abs = self.base.checked_add(new_pos).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "absolute offset overflow")
        })?;
        self.file.seek(SeekFrom::Start(abs))?;
        self.pos = new_pos;
        Ok(new_pos)
    }
}

/// Unified UMD source supporting both raw `.iso` files and extracted UMD directories.
pub enum UmdSource {
    Iso {
        path: PathBuf,
        reader: IsoReader<File>,
    },
    Directory {
        root: PathBuf,
        files: BTreeMap<String, UmdFileEntry>,
        index_ci: BTreeMap<String, String>,
    },
}

impl UmdSource {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if path.is_dir() {
            let mut files = BTreeMap::new();
            let mut index_ci = BTreeMap::new();
            walk_host_dir(path, path, &mut files, &mut index_ci)?;
            Ok(Self::Directory {
                root: path.to_path_buf(),
                files,
                index_ci,
            })
        } else {
            let file = File::open(path)?;
            Ok(Self::Iso {
                path: path.to_path_buf(),
                reader: IsoReader::open(file)?,
            })
        }
    }

    pub fn source_path(&self) -> &Path {
        match self {
            Self::Iso { path, .. } => path.as_path(),
            Self::Directory { root, .. } => root.as_path(),
        }
    }

    pub fn list_files(&self) -> Vec<UmdFileEntry> {
        match self {
            Self::Iso { reader, .. } => reader.entries().cloned().collect(),
            Self::Directory { files, .. } => files.values().cloned().collect(),
        }
    }

    pub fn find(&self, path: &str) -> Option<&UmdFileEntry> {
        match self {
            Self::Iso { reader, .. } => reader.find(path),
            Self::Directory {
                files, index_ci, ..
            } => {
                let norm = normalize_umd_path(path);
                index_ci.get(&norm).and_then(|canon| files.get(canon))
            }
        }
    }

    pub fn exists(&self, path: &str) -> bool {
        self.find(path).is_some()
    }

    /// Opens an independent bounded `Read + Seek` handle for a file inside the UMD.
    pub fn open_file_reader(&self, path: &str) -> Result<UmdRangeReader> {
        let entry = self
            .find(path)
            .ok_or_else(|| VfsError::NotFound(path.to_string()))?;
        self.open_range_reader(&entry.path, 0, entry.size)
    }

    /// Opens an independent bounded `Read + Seek` handle for a sub-range `[offset..offset+len)`
    /// of a file inside the UMD without loading the surrounding file into RAM.
    pub fn open_range_reader(&self, path: &str, offset: u64, len: u64) -> Result<UmdRangeReader> {
        match self {
            Self::Iso {
                path: iso_path,
                reader,
            } => {
                let entry = reader
                    .find(path)
                    .ok_or_else(|| VfsError::NotFound(path.to_string()))?;
                let lba = entry
                    .lba
                    .ok_or_else(|| VfsError::InvalidIso("entry missing LBA".into()))?;
                let end = offset
                    .checked_add(len)
                    .ok_or_else(|| VfsError::OutOfBounds("range overflow".into()))?;
                if end > entry.size {
                    return Err(VfsError::OutOfBounds(format!(
                        "{}: requested [{}..{}] exceeds file size {}",
                        entry.path, offset, end, entry.size
                    )));
                }
                let abs = u64::from(lba) * SECTOR_SIZE + offset;
                let file = File::open(iso_path)?;
                UmdRangeReader::new(file, abs, len)
            }
            Self::Directory {
                root,
                files,
                index_ci,
            } => {
                let norm = normalize_umd_path(path);
                let entry = index_ci
                    .get(&norm)
                    .and_then(|canon| files.get(canon))
                    .ok_or_else(|| VfsError::NotFound(path.to_string()))?;
                let end = offset
                    .checked_add(len)
                    .ok_or_else(|| VfsError::OutOfBounds("range overflow".into()))?;
                if end > entry.size {
                    return Err(VfsError::OutOfBounds(format!(
                        "{}: requested [{}..{}] exceeds file size {}",
                        entry.path, offset, end, entry.size
                    )));
                }
                let file = File::open(root.join(&entry.path))?;
                UmdRangeReader::new(file, offset, len)
            }
        }
    }

    pub fn read_file(&mut self, path: &str) -> Result<Vec<u8>> {
        match self {
            Self::Iso { reader, .. } => reader.read_file(path),
            Self::Directory {
                root,
                files,
                index_ci,
            } => {
                let norm = normalize_umd_path(path);
                let entry = index_ci
                    .get(&norm)
                    .and_then(|canon| files.get(canon))
                    .ok_or_else(|| VfsError::NotFound(path.to_string()))?;
                let full = root.join(&entry.path);
                Ok(std::fs::read(full)?)
            }
        }
    }

    pub fn read_range(&mut self, path: &str, offset: u64, len: usize) -> Result<Vec<u8>> {
        match self {
            Self::Iso { reader, .. } => reader.read_range(path, offset, len),
            Self::Directory {
                root,
                files,
                index_ci,
            } => {
                let norm = normalize_umd_path(path);
                let entry = index_ci
                    .get(&norm)
                    .and_then(|canon| files.get(canon))
                    .ok_or_else(|| VfsError::NotFound(path.to_string()))?;
                let end = offset
                    .checked_add(len as u64)
                    .ok_or_else(|| VfsError::OutOfBounds("range overflow".into()))?;
                if end > entry.size {
                    return Err(VfsError::OutOfBounds(format!(
                        "{}: requested [{}..{}] exceeds file size {}",
                        entry.path, offset, end, entry.size
                    )));
                }
                let mut f = File::open(root.join(&entry.path))?;
                f.seek(SeekFrom::Start(offset))?;
                let mut buf = vec![0u8; len];
                f.read_exact(&mut buf)?;
                Ok(buf)
            }
        }
    }
}

fn normalize_umd_path(path: &str) -> String {
    path.replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase()
}

fn walk_host_dir(
    root: &Path,
    dir: &Path,
    files: &mut BTreeMap<String, UmdFileEntry>,
    index_ci: &mut BTreeMap<String, String>,
) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        let meta = entry.metadata()?;
        if meta.is_dir() {
            walk_host_dir(root, &p, files, index_ci)?;
        } else if meta.is_file() {
            let rel = p
                .strip_prefix(root)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            let key_ci = rel.to_ascii_lowercase();
            index_ci.insert(key_ci, rel.clone());
            files.insert(
                rel.clone(),
                UmdFileEntry {
                    path: rel,
                    size: meta.len(),
                    lba: None,
                },
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn build_iso_dir_record(lba: u32, size: u32, is_dir: bool, name: &[u8]) -> Vec<u8> {
        let mut rec_len = 33 + name.len();
        if rec_len % 2 == 1 {
            rec_len += 1;
        }
        let mut rec = vec![0u8; rec_len];
        rec[0] = rec_len as u8;
        rec[2..6].copy_from_slice(&lba.to_le_bytes());
        rec[6..10].copy_from_slice(&lba.to_be_bytes());
        rec[10..14].copy_from_slice(&size.to_le_bytes());
        rec[14..18].copy_from_slice(&size.to_be_bytes());
        rec[25] = if is_dir { 0x02 } else { 0x00 };
        rec[32] = name.len() as u8;
        rec[33..33 + name.len()].copy_from_slice(name);
        rec
    }

    #[test]
    fn reads_synthetic_iso9660_file_and_range() {
        // Sectors: 0..16 zero, 16 PVD, 17 root dir, 18 file payload
        let mut iso = vec![0u8; 19 * 2048];

        // PVD at sector 16
        let pvd = &mut iso[16 * 2048..17 * 2048];
        pvd[0] = 1;
        pvd[1..6].copy_from_slice(b"CD001");
        pvd[40..47].copy_from_slice(b"OGWTEST");
        let root_rec = build_iso_dir_record(17, 2048, true, &[0x00]);
        pvd[156..156 + root_rec.len()].copy_from_slice(&root_rec);

        // Root dir at sector 17
        let file_payload = b"ULJS-00358|0A9F105BF7185E5F|0001|G             |";
        let mut dir = Vec::new();
        dir.extend_from_slice(&build_iso_dir_record(17, 2048, true, &[0x00]));
        dir.extend_from_slice(&build_iso_dir_record(17, 2048, true, &[0x01]));
        dir.extend_from_slice(&build_iso_dir_record(
            18,
            file_payload.len() as u32,
            false,
            b"UMD_DATA.BIN;1",
        ));
        iso[17 * 2048..17 * 2048 + dir.len()].copy_from_slice(&dir);

        // File payload at sector 18
        iso[18 * 2048..18 * 2048 + file_payload.len()].copy_from_slice(file_payload);

        let mut reader = IsoReader::open(Cursor::new(iso)).unwrap();
        assert_eq!(reader.volume_id(), "OGWTEST");
        assert_eq!(
            reader.read_file("umd_data.bin").unwrap(),
            file_payload.to_vec()
        );
        assert_eq!(
            reader.read_range("/UMD_DATA.BIN", 0, 10).unwrap(),
            b"ULJS-00358"
        );
    }
}
