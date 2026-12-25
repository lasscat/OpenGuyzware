use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use flate2::read::DeflateDecoder;
use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};

const EOCD_SIG: u32 = 0x0605_4B50;
const ZIP64_EOCD_LOCATOR_SIG: u32 = 0x0706_4B50;
const ZIP64_EOCD_SIG: u32 = 0x0606_4B50;
const CD_ENTRY_SIG: u32 = 0x0201_4B50;
const LOCAL_HEADER_SIG: u32 = 0x0403_4B50;

const METHOD_STORED: u16 = 0;
const METHOD_DEFLATED: u16 = 8;

/// Single entry indexed from a `.zip` archive's Central Directory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ZipEntry {
    /// Sanitized forward-slash relative path inside the ZIP archive.
    pub name: String,
    pub compression_method: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
    pub is_dir: bool,
}

/// Pure-Rust streaming `.zip` archive reader supporting Stored (`0`), Deflate (`8`),
/// and ZIP64 records with strict CRC-32 verification and path-traversal sanitization.
pub struct ZipArchive<R: Read + Seek> {
    reader: R,
    entries: Vec<ZipEntry>,
    index_ci: BTreeMap<String, usize>,
}

impl ZipArchive<BufReader<File>> {
    /// Opens a `.zip` file on disk for streaming inspection and extraction.
    pub fn open_file(path: impl AsRef<Path>) -> Result<Self> {
        let file = File::open(path)?;
        Self::open(BufReader::new(file))
    }
}

impl<R: Read + Seek> ZipArchive<R> {
    /// Parses the Central Directory of a ZIP stream without reading entry payloads into RAM.
    pub fn open(mut reader: R) -> Result<Self> {
        let file_len = reader.seek(SeekFrom::End(0))?;
        if file_len < 22 {
            return Err(VfsError::InvalidZip(
                "file smaller than 22-byte EOCD".into(),
            ));
        }

        // Locate EOCD signature within the last 65557 bytes (22-byte EOCD + max 65535 comment).
        let search_len = file_len.min(65557) as usize;
        let search_start = file_len - search_len as u64;
        reader.seek(SeekFrom::Start(search_start))?;
        let mut tail = vec![0u8; search_len];
        reader.read_exact(&mut tail)?;

        let eocd_rel = find_eocd_offset(&tail).ok_or_else(|| {
            VfsError::InvalidZip("missing End of Central Directory signature".into())
        })?;
        let eocd_abs = search_start + eocd_rel as u64;
        let eocd = &tail[eocd_rel..];

        let mut total_entries = u64::from(read_u16_le(eocd, 10)?);
        let mut cd_size = u64::from(read_u32_le(eocd, 12)?);
        let mut cd_offset = u64::from(read_u32_le(eocd, 16)?);

        // Support ZIP64 when EOCD fields carry sentinel 0xFFFF / 0xFFFFFFFF values.
        if (total_entries == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF)
            && eocd_abs >= 20
        {
            reader.seek(SeekFrom::Start(eocd_abs - 20))?;
            let mut loc = [0u8; 20];
            reader.read_exact(&mut loc)?;
            if read_u32_le(&loc, 0)? == ZIP64_EOCD_LOCATOR_SIG {
                let z64_off = read_u64_le(&loc, 8)?;
                if z64_off + 56 > file_len {
                    return Err(VfsError::InvalidZip(
                        "ZIP64 EOCD offset out of bounds".into(),
                    ));
                }
                reader.seek(SeekFrom::Start(z64_off))?;
                let mut z64 = [0u8; 56];
                reader.read_exact(&mut z64)?;
                if read_u32_le(&z64, 0)? != ZIP64_EOCD_SIG {
                    return Err(VfsError::InvalidZip("invalid ZIP64 EOCD signature".into()));
                }
                total_entries = read_u64_le(&z64, 32)?;
                cd_size = read_u64_le(&z64, 40)?;
                cd_offset = read_u64_le(&z64, 48)?;
            }
        }

        if cd_offset
            .checked_add(cd_size)
            .is_none_or(|end| end > file_len)
        {
            return Err(VfsError::InvalidZip(format!(
                "Central Directory [0x{cd_offset:x}..+0x{cd_size:x}] exceeds archive size {file_len}"
            )));
        }
        if cd_size > 128 * 1024 * 1024 {
            return Err(VfsError::InvalidZip(
                "Central Directory exceeds 128 MiB safety limit".into(),
            ));
        }

        reader.seek(SeekFrom::Start(cd_offset))?;
        let mut cd_buf = vec![0u8; cd_size as usize];
        reader.read_exact(&mut cd_buf)?;

        let mut entries = Vec::with_capacity((total_entries as usize).min(65536));
        let mut index_ci = BTreeMap::new();
        let mut pos = 0usize;

        while pos < cd_buf.len() {
            if pos + 46 > cd_buf.len() {
                return Err(VfsError::InvalidZip(
                    "truncated Central Directory header".into(),
                ));
            }
            if read_u32_le(&cd_buf, pos)? != CD_ENTRY_SIG {
                return Err(VfsError::InvalidZip(format!(
                    "bad Central Directory entry signature at offset {pos}"
                )));
            }
            let flags = read_u16_le(&cd_buf, pos + 8)?;
            let method = read_u16_le(&cd_buf, pos + 10)?;
            let crc32 = read_u32_le(&cd_buf, pos + 16)?;
            let mut comp_size = u64::from(read_u32_le(&cd_buf, pos + 20)?);
            let mut uncomp_size = u64::from(read_u32_le(&cd_buf, pos + 24)?);
            let name_len = read_u16_le(&cd_buf, pos + 28)? as usize;
            let extra_len = read_u16_le(&cd_buf, pos + 30)? as usize;
            let comment_len = read_u16_le(&cd_buf, pos + 32)? as usize;
            let mut local_offset = u64::from(read_u32_le(&cd_buf, pos + 42)?);

            let name_start = pos + 46;
            let extra_start = name_start + name_len;
            let next_pos = extra_start + extra_len + comment_len;
            if next_pos > cd_buf.len() {
                return Err(VfsError::InvalidZip(
                    "Central Directory entry fields overflow buffer".into(),
                ));
            }

            let raw_name = &cd_buf[name_start..extra_start];
            let decoded_name = decode_zip_name(raw_name, (flags & 0x0800) != 0);
            let is_dir = decoded_name.ends_with('/');

            // Parse ZIP64 extra field (header ID 0x0001) if needed.
            if comp_size == 0xFFFF_FFFF || uncomp_size == 0xFFFF_FFFF || local_offset == 0xFFFF_FFFF
            {
                parse_zip64_extra(
                    &cd_buf[extra_start..extra_start + extra_len],
                    &mut uncomp_size,
                    &mut comp_size,
                    &mut local_offset,
                );
            }

            if let Some(clean_name) = sanitize_zip_entry_path(&decoded_name) {
                let idx = entries.len();
                index_ci.insert(clean_name.to_ascii_lowercase(), idx);
                entries.push(ZipEntry {
                    name: clean_name,
                    compression_method: method,
                    crc32,
                    compressed_size: comp_size,
                    uncompressed_size: uncomp_size,
                    local_header_offset: local_offset,
                    is_dir,
                });
            }

            pos = next_pos;
        }

        Ok(Self {
            reader,
            entries,
            index_ci,
        })
    }

    pub fn entries(&self) -> &[ZipEntry] {
        &self.entries
    }

    pub fn find(&self, name: &str) -> Option<&ZipEntry> {
        let key = name
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        self.index_ci.get(&key).and_then(|&i| self.entries.get(i))
    }

    /// Reads an entry's decompressed payload into memory (up to `max_bytes`), verifying CRC-32.
    pub fn read_entry_capped(&mut self, entry: &ZipEntry, max_bytes: u64) -> Result<Vec<u8>> {
        if entry.is_dir {
            return Ok(Vec::new());
        }
        if entry.uncompressed_size > max_bytes {
            return Err(VfsError::InvalidZip(format!(
                "{}: uncompressed size {} exceeds limit {}",
                entry.name, entry.uncompressed_size, max_bytes
            )));
        }
        let mut out = Vec::with_capacity(entry.uncompressed_size as usize);
        self.extract_entry_to_writer(entry, &mut out, Some(max_bytes))?;
        Ok(out)
    }

    /// Streams an entry's decompressed payload directly into `writer` with constant memory,
    /// verifying CRC-32 and optional `max_bytes` cap.
    pub fn extract_entry_to_writer<W: Write>(
        &mut self,
        entry: &ZipEntry,
        writer: &mut W,
        max_bytes: Option<u64>,
    ) -> Result<u64> {
        if entry.is_dir {
            return Ok(0);
        }
        self.reader
            .seek(SeekFrom::Start(entry.local_header_offset))?;
        let mut lh = [0u8; 30];
        self.reader.read_exact(&mut lh)?;
        if read_u32_le(&lh, 0)? != LOCAL_HEADER_SIG {
            return Err(VfsError::InvalidZip(format!(
                "{}: bad local file header signature at 0x{:x}",
                entry.name, entry.local_header_offset
            )));
        }
        let flags = read_u16_le(&lh, 6)?;
        if (flags & 0x0001) != 0 {
            return Err(VfsError::InvalidZip(format!(
                "{}: encrypted ZIP entries are not supported",
                entry.name
            )));
        }
        let name_len = u64::from(read_u16_le(&lh, 26)?);
        let extra_len = u64::from(read_u16_le(&lh, 28)?);
        let data_offset = entry
            .local_header_offset
            .checked_add(30 + name_len + extra_len)
            .ok_or_else(|| VfsError::InvalidZip("local data offset overflow".into()))?;
        self.reader.seek(SeekFrom::Start(data_offset))?;

        let limited = (&mut self.reader).take(entry.compressed_size);
        let mut hasher = crc32fast::Hasher::new();
        let mut written = 0u64;
        let mut buf = vec![0u8; 64 * 1024];

        match entry.compression_method {
            METHOD_STORED => {
                let mut src = limited;
                loop {
                    let n = src.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    written = written.saturating_add(n as u64);
                    if let Some(limit) = max_bytes {
                        if written > limit {
                            return Err(VfsError::InvalidZip(format!(
                                "{}: decompressed stream exceeded {limit} bytes",
                                entry.name
                            )));
                        }
                    }
                    hasher.update(&buf[..n]);
                    writer.write_all(&buf[..n])?;
                }
            }
            METHOD_DEFLATED => {
                let mut dec = DeflateDecoder::new(limited);
                loop {
                    let n = dec.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    written = written.saturating_add(n as u64);
                    if let Some(limit) = max_bytes {
                        if written > limit {
                            return Err(VfsError::InvalidZip(format!(
                                "{}: decompressed stream exceeded {limit} bytes",
                                entry.name
                            )));
                        }
                    }
                    hasher.update(&buf[..n]);
                    writer.write_all(&buf[..n])?;
                }
            }
            other => {
                return Err(VfsError::InvalidZip(format!(
                    "{}: unsupported ZIP compression method {other} (only Stored=0 and Deflate=8 supported)",
                    entry.name
                )));
            }
        }

        let actual_crc = hasher.finalize();
        if actual_crc != entry.crc32 {
            return Err(VfsError::CrcMismatch {
                path: entry.name.clone(),
                expected: entry.crc32,
                actual: actual_crc,
            });
        }
        Ok(written)
    }

    /// Streams an entry to a file path on disk (creating parent directories as needed).
    pub fn extract_entry_to_file(&mut self, entry: &ZipEntry, dest: &Path) -> Result<u64> {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = File::create(dest)?;
        let n = self.extract_entry_to_writer(entry, &mut file, None)?;
        file.flush()?;
        Ok(n)
    }
}

/// Quick magic check (`PK\x03\x04` or `PK\x05\x06`) for ZIP archives.
pub fn is_zip(data: &[u8]) -> bool {
    data.len() >= 4 && (&data[0..4] == b"PK\x03\x04" || &data[0..4] == b"PK\x05\x06")
}

/// Sanitizes an archive member path, stripping leading slashes/backslashes and rejecting any
/// `..` parent traversal or drive prefixes.
pub fn sanitize_zip_entry_path(raw: &str) -> Option<String> {
    let normalized = raw.replace('\\', "/");
    let mut clean = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(part) => {
                let s = part.to_string_lossy();
                if s.is_empty() || s.contains('\0') {
                    return None;
                }
                clean.push(part);
            }
            Component::CurDir | Component::RootDir => {}
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        return None;
    }
    Some(clean.to_string_lossy().replace('\\', "/"))
}

fn find_eocd_offset(tail: &[u8]) -> Option<usize> {
    if tail.len() < 22 {
        return None;
    }
    let mut i = tail.len() - 22;
    loop {
        if u32::from_le_bytes(tail[i..i + 4].try_into().unwrap()) == EOCD_SIG {
            let comment_len = u16::from_le_bytes(tail[i + 20..i + 22].try_into().unwrap()) as usize;
            if i + 22 + comment_len == tail.len() {
                return Some(i);
            }
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }
    None
}

fn decode_zip_name(raw: &[u8], utf8_flag: bool) -> String {
    if utf8_flag {
        return String::from_utf8_lossy(raw).into_owned();
    }
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    // Preserve readable ASCII bytes and fallback cleanly for non-UTF8 legacy CP437/SJIS names.
    String::from_utf8_lossy(raw).into_owned()
}

fn parse_zip64_extra(
    extra: &[u8],
    uncomp_size: &mut u64,
    comp_size: &mut u64,
    local_offset: &mut u64,
) {
    let mut pos = 0usize;
    while pos + 4 <= extra.len() {
        let id = u16::from_le_bytes([extra[pos], extra[pos + 1]]);
        let len = u16::from_le_bytes([extra[pos + 2], extra[pos + 3]]) as usize;
        pos += 4;
        if pos + len > extra.len() {
            break;
        }
        if id == 0x0001 {
            let field = &extra[pos..pos + len];
            let mut fp = 0usize;
            if *uncomp_size == 0xFFFF_FFFF && fp + 8 <= field.len() {
                *uncomp_size = u64::from_le_bytes(field[fp..fp + 8].try_into().unwrap());
                fp += 8;
            }
            if *comp_size == 0xFFFF_FFFF && fp + 8 <= field.len() {
                *comp_size = u64::from_le_bytes(field[fp..fp + 8].try_into().unwrap());
                fp += 8;
            }
            if *local_offset == 0xFFFF_FFFF && fp + 8 <= field.len() {
                *local_offset = u64::from_le_bytes(field[fp..fp + 8].try_into().unwrap());
            }
            break;
        }
        pos += len;
    }
}

fn read_u16_le(buf: &[u8], off: usize) -> Result<u16> {
    if off + 2 > buf.len() {
        return Err(VfsError::InvalidZip(format!("unexpected EOF at 0x{off:x}")));
    }
    Ok(u16::from_le_bytes(buf[off..off + 2].try_into().unwrap()))
}

fn read_u32_le(buf: &[u8], off: usize) -> Result<u32> {
    if off + 4 > buf.len() {
        return Err(VfsError::InvalidZip(format!("unexpected EOF at 0x{off:x}")));
    }
    Ok(u32::from_le_bytes(buf[off..off + 4].try_into().unwrap()))
}

fn read_u64_le(buf: &[u8], off: usize) -> Result<u64> {
    if off + 8 > buf.len() {
        return Err(VfsError::InvalidZip(format!("unexpected EOF at 0x{off:x}")));
    }
    Ok(u64::from_le_bytes(buf[off..off + 8].try_into().unwrap()))
}

/// Builds a valid synthetic `.zip` byte buffer (`(name, payload, deflate)`) for unit/integration tests.
pub fn build_synthetic_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
    use flate2::write::DeflateEncoder;
    use flate2::Compression;

    let mut out = Vec::new();
    let mut cd = Vec::new();

    for &(name, payload, deflate) in entries {
        let local_offset = out.len() as u32;
        let crc = crc32fast::hash(payload);
        let (method, compressed): (u16, Vec<u8>) = if deflate {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(payload).unwrap();
            (METHOD_DEFLATED, enc.finish().unwrap())
        } else {
            (METHOD_STORED, payload.to_vec())
        };
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len() as u16;
        let comp_len = compressed.len() as u32;
        let uncomp_len = payload.len() as u32;

        // Local File Header
        out.extend_from_slice(&LOCAL_HEADER_SIG.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // time + date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&comp_len.to_le_bytes());
        out.extend_from_slice(&uncomp_len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&compressed);

        // Central Directory Header
        cd.extend_from_slice(&CD_ENTRY_SIG.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes()); // version made by
        cd.extend_from_slice(&20u16.to_le_bytes()); // version needed
        cd.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        cd.extend_from_slice(&method.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes()); // time + date
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&comp_len.to_le_bytes());
        cd.extend_from_slice(&uncomp_len.to_le_bytes());
        cd.extend_from_slice(&name_len.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // extra len
        cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0u16.to_le_bytes()); // disk start
        cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        cd.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        cd.extend_from_slice(&local_offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = cd.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&cd);

    // EOCD
    out.extend_from_slice(&EOCD_SIG.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk number
    out.extend_from_slice(&0u16.to_le_bytes()); // cd start disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn reads_stored_and_deflated_entries_and_rejects_traversal() {
        let zip_bytes = build_synthetic_zip(&[
            ("Patch/README.txt", b"Translated by Community Team\n", false),
            (
                "Patch/translations/SCENE01.json",
                br#"{"0":"Hello, world! Hello, world! Hello, world!"}"#,
                true,
            ),
            ("../evil.txt", b"blocked", false),
        ]);
        assert!(is_zip(&zip_bytes));

        let mut arc = ZipArchive::open(Cursor::new(zip_bytes)).unwrap();
        // Path traversal entry is sanitized out completely.
        assert_eq!(arc.entries().len(), 2);
        assert!(arc.find("../evil.txt").is_none());

        let readme = arc.find("patch/readme.txt").unwrap().clone();
        assert_eq!(
            arc.read_entry_capped(&readme, 1024).unwrap(),
            b"Translated by Community Team\n"
        );

        let tr = arc.find("Patch/translations/SCENE01.json").unwrap().clone();
        assert_eq!(
            arc.read_entry_capped(&tr, 1024).unwrap(),
            br#"{"0":"Hello, world! Hello, world! Hello, world!"}"#
        );
    }

    #[test]
    fn detects_crc_corruption() {
        let mut zip_bytes = build_synthetic_zip(&[("a.bin", b"1234567890", false)]);
        // Flip one byte in stored payload (starts right after 30 + 5 = 35 bytes).
        zip_bytes[35] ^= 0xFF;
        let mut arc = ZipArchive::open(Cursor::new(zip_bytes)).unwrap();
        let entry = arc.find("a.bin").unwrap().clone();
        assert!(matches!(
            arc.read_entry_capped(&entry, 1024),
            Err(VfsError::CrcMismatch { .. })
        ));
    }
}
