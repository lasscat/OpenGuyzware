use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};

const SECTOR_SIZE: u64 = 2048;

/// A contiguous byte extent inside an ISO9660 image (supports Level 3 multi-extent files).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct IsoExtent {
    /// Starting Logical Block Address of this extent.
    pub lba: u32,
    /// Size of this extent in bytes.
    pub size: u64,
}

/// Metadata for a single file inside an ISO9660 disc image or extracted UMD directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UmdFileEntry {
    /// Forward-slash path relative to UMD/disc root (e.g. `PSP_GAME/USRDIR/first.dat`).
    pub path: String,
    /// Total size in bytes (accumulated across all extents for multi-extent ISO9660 files).
    pub size: u64,
    /// First Logical Block Address (only present for ISO9660 images; kept for compatibility).
    pub lba: Option<u32>,
    /// Ordered ISO9660 extents composing this file (empty for host directory entries).
    #[serde(default)]
    pub extents: Vec<IsoExtent>,
}

const MAX_VOLUME_DESCRIPTORS: u64 = 64;

/// Pure-Rust streaming ISO9660 reader supporting PSP UMD and PS3 Blu-ray `.iso` images
/// (including Joliet SVD UTF-16BE names and ISO9660 Level 3 multi-extent files).
pub struct IsoReader<R: Read + Seek> {
    reader: R,
    volume_id: String,
    files: BTreeMap<String, UmdFileEntry>,
    /// Case-insensitive path lookup map (lowercase -> canonical path key).
    index_ci: BTreeMap<String, String>,
}

impl<R: Read + Seek> IsoReader<R> {
    pub fn open(mut reader: R) -> Result<Self> {
        let mut pvd_info: Option<(String, u32, u32)> = None;
        let mut joliet_root: Option<(u32, u32)> = None;

        let mut sector = 16u64;
        while sector < 16 + MAX_VOLUME_DESCRIPTORS {
            reader.seek(SeekFrom::Start(sector * SECTOR_SIZE))?;
            let mut vd = [0u8; 2048];
            match reader.read_exact(&mut vd) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof && pvd_info.is_some() => {
                    break;
                }
                Err(e) => return Err(e.into()),
            }

            if &vd[1..6] != b"CD001" {
                if pvd_info.is_some() {
                    // Minimal synthetic images may place the root directory directly at sector 17
                    // without a trailing Volume Descriptor Set Terminator.
                    break;
                }
                return Err(VfsError::InvalidIso(
                    "missing ISO9660 Primary Volume Descriptor (CD001) at sector 16".into(),
                ));
            }

            match vd[0] {
                1 if pvd_info.is_none() => {
                    let volume_id = String::from_utf8_lossy(&vd[40..72])
                        .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
                        .to_string();
                    let root_lba = u32::from_le_bytes(vd[158..162].try_into().unwrap());
                    let root_size = u32::from_le_bytes(vd[166..170].try_into().unwrap());
                    pvd_info = Some((volume_id, root_lba, root_size));
                }
                2 if joliet_root.is_none() && is_joliet_escape(&vd[88..91]) => {
                    let root_lba = u32::from_le_bytes(vd[158..162].try_into().unwrap());
                    let root_size = u32::from_le_bytes(vd[166..170].try_into().unwrap());
                    if root_size > 0 {
                        joliet_root = Some((root_lba, root_size));
                    }
                }
                255 => break,
                _ => {}
            }
            sector += 1;
        }

        let (volume_id, pvd_root_lba, pvd_root_size) = pvd_info.ok_or_else(|| {
            VfsError::InvalidIso(
                "missing ISO9660 Primary Volume Descriptor (CD001) at sector 16".into(),
            )
        })?;

        let (root_lba, root_size, is_joliet) = match joliet_root {
            Some((lba, size)) => (lba, size, true),
            None => (pvd_root_lba, pvd_root_size, false),
        };

        let mut files = BTreeMap::new();
        let mut index_ci = BTreeMap::new();
        Self::walk_dir(
            &mut reader,
            root_lba,
            root_size,
            "",
            is_joliet,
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
        is_joliet: bool,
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
            let is_special = name_bytes == [0x00]
                || name_bytes == [0x01]
                || (is_joliet && (name_bytes == [0x00, 0x00] || name_bytes == [0x00, 0x01]));
            if !is_special {
                let raw_name = if is_joliet {
                    let units: Vec<u16> = name_bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| u16::from_be_bytes(*c))
                        .collect();
                    String::from_utf16_lossy(&units)
                } else {
                    String::from_utf8_lossy(name_bytes).into_owned()
                };
                let clean_name = raw_name.split(';').next().unwrap_or(&raw_name);
                let path = if prefix.is_empty() {
                    clean_name.to_string()
                } else {
                    format!("{prefix}/{clean_name}")
                };

                let is_dir = (flags & 0x02) != 0;
                if is_dir {
                    Self::walk_dir(reader, ext_lba, ext_len, &path, is_joliet, files, index_ci)?;
                } else {
                    let extent = IsoExtent {
                        lba: ext_lba,
                        size: u64::from(ext_len),
                    };
                    let key_ci = path.to_ascii_lowercase();
                    // ISO9660 Level 3 multi-extent: records with `flags & 0x80` are followed by
                    // subsequent directory records sharing the same path. Append and accumulate size.
                    let existing_key = index_ci.get(&key_ci).cloned();
                    if let Some(existing_key) = existing_key {
                        if let Some(entry) = files.get_mut(&existing_key) {
                            if entry.extents.is_empty() {
                                if let Some(first_lba) = entry.lba {
                                    entry.extents.push(IsoExtent {
                                        lba: first_lba,
                                        size: entry.size,
                                    });
                                }
                            }
                            entry.extents.push(extent);
                            entry.size = entry.size.saturating_add(extent.size);
                        }
                    } else {
                        let _is_multi_extent = (flags & 0x80) != 0;
                        index_ci.insert(key_ci, path.clone());
                        files.insert(
                            path.clone(),
                            UmdFileEntry {
                                path,
                                size: extent.size,
                                lba: Some(extent.lba),
                                extents: vec![extent],
                            },
                        );
                    }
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
        let end = offset
            .checked_add(len as u64)
            .ok_or_else(|| VfsError::OutOfBounds("range overflow".into()))?;
        if end > entry.size {
            return Err(VfsError::OutOfBounds(format!(
                "{}: requested [{}..{}] exceeds file size {}",
                entry.path, offset, end, entry.size
            )));
        }

        if len == 0 {
            return Ok(Vec::new());
        }

        if entry.extents.len() <= 1 {
            let lba = entry
                .extents
                .first()
                .map(|e| e.lba)
                .or(entry.lba)
                .ok_or_else(|| VfsError::InvalidIso("entry missing LBA".into()))?;
            let abs = u64::from(lba) * SECTOR_SIZE + offset;
            self.reader.seek(SeekFrom::Start(abs))?;
            let mut buf = vec![0u8; len];
            self.reader.read_exact(&mut buf)?;
            return Ok(buf);
        }

        let segments = slice_iso_extents(&entry, offset, len as u64)?;
        let mut buf = vec![0u8; len];
        let mut written = 0usize;
        for (abs, seg_len) in segments {
            let seg_len_usize = seg_len as usize;
            self.reader.seek(SeekFrom::Start(abs))?;
            self.reader
                .read_exact(&mut buf[written..written + seg_len_usize])?;
            written += seg_len_usize;
        }
        Ok(buf)
    }
}

fn is_joliet_escape(esc: &[u8]) -> bool {
    matches!(esc, b"%/@" | b"%/C" | b"%/E")
}

/// Maps logical byte range `[offset..offset+len)` of an ISO entry into `(abs_iso_offset, seg_len)`
/// segments spanning one or more `IsoExtent`s.
fn slice_iso_extents(entry: &UmdFileEntry, offset: u64, len: u64) -> Result<Vec<(u64, u64)>> {
    let end = offset
        .checked_add(len)
        .ok_or_else(|| VfsError::OutOfBounds("range overflow".into()))?;
    if end > entry.size {
        return Err(VfsError::OutOfBounds(format!(
            "{}: requested [{}..{}] exceeds file size {}",
            entry.path, offset, end, entry.size
        )));
    }
    if len == 0 {
        return Ok(Vec::new());
    }

    let fallback;
    let extents: &[IsoExtent] = if !entry.extents.is_empty() {
        &entry.extents
    } else {
        let lba = entry
            .lba
            .ok_or_else(|| VfsError::InvalidIso("entry missing LBA".into()))?;
        fallback = [IsoExtent {
            lba,
            size: entry.size,
        }];
        &fallback
    };

    let mut segments = Vec::new();
    let mut ext_start = 0u64;
    let mut covered = 0u64;
    for ext in extents {
        let ext_end = ext_start.saturating_add(ext.size);
        if ext_end > offset && ext_start < end {
            let ov_start = offset.max(ext_start);
            let ov_end = end.min(ext_end);
            let seg_len = ov_end - ov_start;
            let abs = u64::from(ext.lba) * SECTOR_SIZE + (ov_start - ext_start);
            segments.push((abs, seg_len));
            covered += seg_len;
        }
        ext_start = ext_end;
        if ext_start >= end {
            break;
        }
    }

    if covered != len {
        return Err(VfsError::InvalidIso(format!(
            "{}: extents cover {covered} of {len} requested bytes",
            entry.path
        )));
    }
    Ok(segments)
}

enum RangeLayout {
    Single {
        base: u64,
    },
    Multi {
        /// Ordered `(abs_file_offset, seg_len)` slices covering `[0..len)`.
        segments: Vec<(u64, u64)>,
        needs_seek: bool,
    },
}

/// Bounded `Read + Seek` view over a byte range inside an ISO9660 file (including multi-extent
/// Level 3 files) or extracted host file.
///
/// Allows streaming large archives (`resource.dat`, `INSDIR/RES.DAT`, `.afs`, `.awb`, `.pmf`)
/// directly from disc without loading the whole file into RAM.
pub struct UmdRangeReader {
    file: File,
    layout: RangeLayout,
    len: u64,
    pos: u64,
}

impl UmdRangeReader {
    pub fn new(mut file: File, base: u64, len: u64) -> Result<Self> {
        file.seek(SeekFrom::Start(base))?;
        Ok(Self {
            file,
            layout: RangeLayout::Single { base },
            len,
            pos: 0,
        })
    }

    pub fn new_multi(mut file: File, segments: Vec<(u64, u64)>) -> Result<Self> {
        if segments.len() == 1 {
            let (base, len) = segments[0];
            return Self::new(file, base, len);
        }
        let len: u64 = segments.iter().map(|&(_, s)| s).sum();
        if let Some(&(first_abs, _)) = segments.first() {
            file.seek(SeekFrom::Start(first_abs))?;
        }
        Ok(Self {
            file,
            layout: RangeLayout::Multi {
                segments,
                needs_seek: false,
            },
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
        if remaining == 0 || buf.is_empty() {
            return Ok(0);
        }

        match &mut self.layout {
            RangeLayout::Single { .. } => {
                let to_read = (buf.len() as u64).min(remaining) as usize;
                let n = self.file.read(&mut buf[..to_read])?;
                self.pos += n as u64;
                Ok(n)
            }
            RangeLayout::Multi {
                segments,
                needs_seek,
            } => {
                let mut total = 0usize;
                while total < buf.len() && self.pos < self.len {
                    let mut seg_start = 0u64;
                    let mut found = None;
                    for &(abs, seg_len) in segments.iter() {
                        let seg_end = seg_start + seg_len;
                        if self.pos < seg_end {
                            found = Some((abs, seg_start, seg_end));
                            break;
                        }
                        seg_start = seg_end;
                    }
                    let Some((abs, seg_start, seg_end)) = found else {
                        break;
                    };
                    let off_in_seg = self.pos - seg_start;
                    if *needs_seek || (off_in_seg == 0 && total > 0) {
                        self.file.seek(SeekFrom::Start(abs + off_in_seg))?;
                        *needs_seek = false;
                    }
                    let seg_rem = seg_end - self.pos;
                    let want = ((buf.len() - total) as u64).min(seg_rem) as usize;
                    let n = self.file.read(&mut buf[total..total + want])?;
                    if n == 0 {
                        break;
                    }
                    self.pos += n as u64;
                    total += n;
                    if self.pos == seg_end && self.pos < self.len {
                        *needs_seek = true;
                    }
                }
                Ok(total)
            }
        }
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
        match &mut self.layout {
            RangeLayout::Single { base } => {
                let abs = base.checked_add(new_pos).ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "absolute offset overflow",
                    )
                })?;
                self.file.seek(SeekFrom::Start(abs))?;
            }
            RangeLayout::Multi { needs_seek, .. } => {
                *needs_seek = true;
            }
        }
        self.pos = new_pos;
        Ok(new_pos)
    }
}

enum UmdBackend {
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

/// Unified UMD source supporting both raw `.iso` files and extracted UMD directories,
/// with optional non-destructive UMD-level file overlays (e.g. patched `first.dat`,
/// `RES.DAT`, `resource.dat`, `SCRIPT.cpk`, or Gen 1.0 loose `data/` files).
pub struct UmdSource {
    backend: UmdBackend,
    /// Stacked UMD-level overlay files (`normalized_ci_rel_path -> (UmdFileEntry, host_path)`).
    overlay_files: BTreeMap<String, (UmdFileEntry, PathBuf)>,
}

impl UmdSource {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let backend = if path.is_dir() {
            let mut files = BTreeMap::new();
            let mut index_ci = BTreeMap::new();
            walk_host_dir(path, path, &mut files, &mut index_ci)?;
            UmdBackend::Directory {
                root: path.to_path_buf(),
                files,
                index_ci,
            }
        } else {
            let file = File::open(path)?;
            UmdBackend::Iso {
                path: path.to_path_buf(),
                reader: IsoReader::open(file)?,
            }
        };
        Ok(Self {
            backend,
            overlay_files: BTreeMap::new(),
        })
    }

    /// Opens a `.iso` or extracted UMD directory with stacked UMD-level overlay directories
    /// applied on top (later directories shadow earlier ones and the base disc).
    pub fn open_with_overlays(path: impl AsRef<Path>, overlay_dirs: &[PathBuf]) -> Result<Self> {
        let mut src = Self::open(path)?;
        for dir in overlay_dirs {
            src.push_umd_overlay(dir)?;
        }
        Ok(src)
    }

    /// Layers a UMD-root overlay directory (containing `PSP_GAME/...`, `PS3_GAME/...`, etc.)
    /// on top of the base disc without modifying the underlying `.iso` or folder.
    pub fn push_umd_overlay(&mut self, dir: impl AsRef<Path>) -> Result<()> {
        let root = dir.as_ref();
        if !root.is_dir() {
            return Ok(());
        }
        let mut files = BTreeMap::new();
        let mut index_ci = BTreeMap::new();
        walk_host_dir(root, root, &mut files, &mut index_ci)?;
        for (key_ci, canon_rel) in index_ci {
            if let Some(entry) = files.remove(&canon_rel) {
                let host_path = root.join(&entry.path);
                self.overlay_files.insert(key_ci, (entry, host_path));
            }
        }
        Ok(())
    }

    /// Returns the number of UMD-level files currently shadowed/added by overlays.
    pub fn umd_overlay_file_count(&self) -> usize {
        self.overlay_files.len()
    }

    pub fn source_path(&self) -> &Path {
        match &self.backend {
            UmdBackend::Iso { path, .. } => path.as_path(),
            UmdBackend::Directory { root, .. } => root.as_path(),
        }
    }

    pub fn list_files(&self) -> Vec<UmdFileEntry> {
        if self.overlay_files.is_empty() {
            return match &self.backend {
                UmdBackend::Iso { reader, .. } => reader.entries().cloned().collect(),
                UmdBackend::Directory { files, .. } => files.values().cloned().collect(),
            };
        }
        let mut merged: BTreeMap<String, UmdFileEntry> = BTreeMap::new();
        match &self.backend {
            UmdBackend::Iso { reader, .. } => {
                for e in reader.entries() {
                    merged.insert(normalize_umd_path(&e.path), e.clone());
                }
            }
            UmdBackend::Directory { files, .. } => {
                for e in files.values() {
                    merged.insert(normalize_umd_path(&e.path), e.clone());
                }
            }
        }
        for (key_ci, (ov_entry, _)) in &self.overlay_files {
            merged.insert(key_ci.clone(), ov_entry.clone());
        }
        let mut out: Vec<UmdFileEntry> = merged.into_values().collect();
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    pub fn find(&self, path: &str) -> Option<&UmdFileEntry> {
        let norm = normalize_umd_path(path);
        if let Some((entry, _)) = self.overlay_files.get(&norm) {
            return Some(entry);
        }
        match &self.backend {
            UmdBackend::Iso { reader, .. } => reader.find(path),
            UmdBackend::Directory {
                files, index_ci, ..
            } => index_ci.get(&norm).and_then(|canon| files.get(canon)),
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
        let norm = normalize_umd_path(path);
        if let Some((entry, host_path)) = self.overlay_files.get(&norm) {
            let end = offset
                .checked_add(len)
                .ok_or_else(|| VfsError::OutOfBounds("range overflow".into()))?;
            if end > entry.size {
                return Err(VfsError::OutOfBounds(format!(
                    "{}: requested [{}..{}] exceeds file size {}",
                    entry.path, offset, end, entry.size
                )));
            }
            let file = File::open(host_path)?;
            return UmdRangeReader::new(file, offset, len);
        }

        match &self.backend {
            UmdBackend::Iso {
                path: iso_path,
                reader,
            } => {
                let entry = reader
                    .find(path)
                    .ok_or_else(|| VfsError::NotFound(path.to_string()))?;
                let segments = slice_iso_extents(entry, offset, len)?;
                let file = File::open(iso_path)?;
                if segments.len() == 1 {
                    let (abs, seg_len) = segments[0];
                    UmdRangeReader::new(file, abs, seg_len)
                } else {
                    UmdRangeReader::new_multi(file, segments)
                }
            }
            UmdBackend::Directory {
                root,
                files,
                index_ci,
            } => {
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
        let norm = normalize_umd_path(path);
        if let Some((_, host_path)) = self.overlay_files.get(&norm) {
            return Ok(std::fs::read(host_path)?);
        }
        match &mut self.backend {
            UmdBackend::Iso { reader, .. } => reader.read_file(path),
            UmdBackend::Directory {
                root,
                files,
                index_ci,
            } => {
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
        let norm = normalize_umd_path(path);
        if let Some((entry, host_path)) = self.overlay_files.get(&norm) {
            let end = offset
                .checked_add(len as u64)
                .ok_or_else(|| VfsError::OutOfBounds("range overflow".into()))?;
            if end > entry.size {
                return Err(VfsError::OutOfBounds(format!(
                    "{}: requested [{}..{}] exceeds file size {}",
                    entry.path, offset, end, entry.size
                )));
            }
            let mut f = File::open(host_path)?;
            f.seek(SeekFrom::Start(offset))?;
            let mut buf = vec![0u8; len];
            f.read_exact(&mut buf)?;
            return Ok(buf);
        }
        match &mut self.backend {
            UmdBackend::Iso { reader, .. } => reader.read_range(path, offset, len),
            UmdBackend::Directory {
                root,
                files,
                index_ci,
            } => {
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
                    extents: Vec::new(),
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

    fn encode_utf16be(s: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(s.len() * 2);
        for u in s.encode_utf16() {
            out.extend_from_slice(&u.to_be_bytes());
        }
        out
    }

    fn build_iso_dir_record_with_flags(lba: u32, size: u32, flags: u8, name: &[u8]) -> Vec<u8> {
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
        rec[25] = flags;
        rec[32] = name.len() as u8;
        rec[33..33 + name.len()].copy_from_slice(name);
        rec
    }

    #[test]
    fn reads_joliet_svd_and_multi_extent_file_across_range_reader() {
        // Sectors: 0..16 zero, 16 PVD, 17 Joliet SVD, 18 terminator,
        // 19 PVD root, 20 Joliet root, 21..22 extent 1 (3000 bytes), 23..24 extent 2 (2500 bytes)
        let mut iso = vec![0u8; 25 * 2048];

        // PVD at sector 16
        let pvd = &mut iso[16 * 2048..17 * 2048];
        pvd[0] = 1;
        pvd[1..6].copy_from_slice(b"CD001");
        pvd[40..47].copy_from_slice(b"PS3TEST");
        let pvd_root = build_iso_dir_record_with_flags(19, 2048, 0x02, &[0x00]);
        pvd[156..156 + pvd_root.len()].copy_from_slice(&pvd_root);

        // Joliet SVD (UCS-2 Level 3: %/E) at sector 17
        let svd = &mut iso[17 * 2048..18 * 2048];
        svd[0] = 2;
        svd[1..6].copy_from_slice(b"CD001");
        svd[88..91].copy_from_slice(b"%/E");
        let joliet_root = build_iso_dir_record_with_flags(20, 2048, 0x02, &[0x00]);
        svd[156..156 + joliet_root.len()].copy_from_slice(&joliet_root);

        // Terminator at sector 18
        let term = &mut iso[18 * 2048..19 * 2048];
        term[0] = 255;
        term[1..6].copy_from_slice(b"CD001");

        // Joliet root dir at sector 20 with a 2-extent file named "RESOURCE.DAT;1"
        let jname = encode_utf16be("RESOURCE.DAT;1");
        let mut dir = Vec::new();
        dir.extend_from_slice(&build_iso_dir_record_with_flags(20, 2048, 0x02, &[0x00]));
        dir.extend_from_slice(&build_iso_dir_record_with_flags(20, 2048, 0x02, &[0x01]));
        dir.extend_from_slice(&build_iso_dir_record_with_flags(21, 3000, 0x80, &jname));
        dir.extend_from_slice(&build_iso_dir_record_with_flags(23, 2500, 0x00, &jname));
        iso[20 * 2048..20 * 2048 + dir.len()].copy_from_slice(&dir);

        // Fill deterministic payload across non-contiguous extents
        let mut expected = vec![0u8; 5500];
        for (i, b) in expected.iter_mut().enumerate() {
            *b = ((i * 37 + 13) & 0xFF) as u8;
        }
        iso[21 * 2048..21 * 2048 + 3000].copy_from_slice(&expected[..3000]);
        iso[23 * 2048..23 * 2048 + 2500].copy_from_slice(&expected[3000..]);

        // Test IsoReader in-memory
        let mut reader = IsoReader::open(Cursor::new(&iso)).unwrap();
        assert_eq!(reader.volume_id(), "PS3TEST");
        let entry = reader.find("resource.dat").unwrap();
        assert_eq!(entry.size, 5500);
        assert_eq!(entry.lba, Some(21));
        assert_eq!(
            entry.extents,
            vec![
                IsoExtent {
                    lba: 21,
                    size: 3000
                },
                IsoExtent {
                    lba: 23,
                    size: 2500
                },
            ]
        );
        assert_eq!(reader.read_file("RESOURCE.DAT").unwrap(), expected);
        // Range strictly crossing the extent boundary [2900..3200)
        assert_eq!(
            reader.read_range("RESOURCE.DAT", 2900, 300).unwrap(),
            &expected[2900..3200]
        );

        // Test UmdSource::open_range_reader + Seek across multi-extent boundary on disk
        let tmp = std::env::temp_dir().join(format!(
            "ogw_multi_extent_test_{}_{}.iso",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&tmp, &iso).unwrap();
        let src = UmdSource::open(&tmp).unwrap();
        let mut rr = src.open_range_reader("RESOURCE.DAT", 2800, 600).unwrap();
        assert_eq!(rr.len(), 600);
        let mut whole = Vec::new();
        rr.read_to_end(&mut whole).unwrap();
        assert_eq!(whole, &expected[2800..3400]);

        // Seek backwards across boundary and read again
        rr.seek(SeekFrom::Start(150)).unwrap();
        let mut slice = [0u8; 150];
        rr.read_exact(&mut slice).unwrap();
        assert_eq!(&slice, &expected[2950..3100]);

        // Seek from end
        rr.seek(SeekFrom::End(-100)).unwrap();
        let mut tail = [0u8; 100];
        rr.read_exact(&mut tail).unwrap();
        assert_eq!(&tail, &expected[3300..3400]);

        let _ = std::fs::remove_file(&tmp);
    }
}
