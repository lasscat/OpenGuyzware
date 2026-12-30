use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::write::DeflateEncoder;
use flate2::Compression;

use crate::error::{Result, VfsError};
use crate::zip_reader::sanitize_zip_entry_path;

const EOCD_SIG: u32 = 0x0605_4B50;
const CD_ENTRY_SIG: u32 = 0x0201_4B50;
const LOCAL_HEADER_SIG: u32 = 0x0403_4B50;

const METHOD_STORED: u16 = 0;
const METHOD_DEFLATED: u16 = 8;
const UTF8_FLAG: u16 = 0x0800;
const VERSION_NEEDED: u16 = 20;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Compression method requested when adding a file to [`ZipWriter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ZipCompression {
    Stored,
    #[default]
    Deflated,
}

struct PendingEntry {
    name: String,
    crc32: u32,
    method: u16,
    compressed: Vec<u8>,
    uncompressed_len: u32,
}

/// Pure-Rust `.zip` archive writer supporting Stored (`0`) and raw Deflate (`8`) entries.
///
/// Entry paths are sanitized with [`sanitize_zip_entry_path`], and absolute paths, trailing
/// directory slashes, parent traversals, and case-insensitive duplicate paths are rejected.
#[derive(Default)]
pub struct ZipWriter {
    entries: Vec<PendingEntry>,
    seen_ci: BTreeSet<String>,
}

impl ZipWriter {
    /// Creates an empty ZIP archive writer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a file entry to the archive.
    ///
    /// When [`ZipCompression::Deflated`] is requested and the deflated payload is not strictly
    /// smaller than the raw bytes (for example, PNGs or empty files), the entry is automatically
    /// stored uncompressed instead.
    pub fn add_file(&mut self, path: &str, data: &[u8], compression: ZipCompression) -> Result<()> {
        if path.starts_with('/') || path.starts_with('\\') {
            return Err(VfsError::InvalidZip(format!(
                "ZIP entry path must be relative: {path:?}"
            )));
        }
        if path.ends_with('/') || path.ends_with('\\') {
            return Err(VfsError::InvalidZip(format!(
                "ZIP file entry path cannot end with a slash: {path:?}"
            )));
        }
        let clean = sanitize_zip_entry_path(path).ok_or_else(|| {
            VfsError::InvalidZip(format!("invalid or unsafe ZIP entry path: {path:?}"))
        })?;
        if clean.len() > u16::MAX as usize {
            return Err(VfsError::InvalidZip(format!(
                "ZIP entry path exceeds 65535 bytes: {clean:?}"
            )));
        }
        let key = clean.to_ascii_lowercase();
        if self.seen_ci.contains(&key) {
            return Err(VfsError::InvalidZip(format!(
                "duplicate ZIP entry path: {clean:?}"
            )));
        }

        let uncompressed_len = u32::try_from(data.len()).map_err(|_| {
            VfsError::InvalidZip(format!(
                "{clean}: uncompressed size {} exceeds u32::MAX",
                data.len()
            ))
        })?;
        let crc32 = crc32fast::hash(data);

        let (method, compressed) = match compression {
            ZipCompression::Stored => (METHOD_STORED, data.to_vec()),
            ZipCompression::Deflated => {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(data)?;
                let deflated = enc.finish()?;
                if deflated.len() < data.len() {
                    (METHOD_DEFLATED, deflated)
                } else {
                    (METHOD_STORED, data.to_vec())
                }
            }
        };

        self.seen_ci.insert(key);
        self.entries.push(PendingEntry {
            name: clean,
            crc32,
            method,
            compressed,
            uncompressed_len,
        });
        Ok(())
    }

    /// Finalizes the archive into an in-memory `.zip` byte buffer.
    pub fn finish(self) -> Result<Vec<u8>> {
        let count = u16::try_from(self.entries.len()).map_err(|_| {
            VfsError::InvalidZip(format!(
                "ZIP entry count {} exceeds u16::MAX (65535)",
                self.entries.len()
            ))
        })?;

        let mut out = Vec::new();
        let mut cd = Vec::new();

        for entry in &self.entries {
            let local_offset = u32::try_from(out.len()).map_err(|_| {
                VfsError::InvalidZip("ZIP local header offset exceeds u32::MAX".into())
            })?;
            let name_bytes = entry.name.as_bytes();
            let name_len = u16::try_from(name_bytes.len()).map_err(|_| {
                VfsError::InvalidZip(format!("ZIP entry name exceeds u16::MAX: {:?}", entry.name))
            })?;
            let comp_len = u32::try_from(entry.compressed.len()).map_err(|_| {
                VfsError::InvalidZip(format!("{}: compressed size exceeds u32::MAX", entry.name))
            })?;

            // Local File Header
            out.extend_from_slice(&LOCAL_HEADER_SIG.to_le_bytes());
            out.extend_from_slice(&VERSION_NEEDED.to_le_bytes());
            out.extend_from_slice(&UTF8_FLAG.to_le_bytes());
            out.extend_from_slice(&entry.method.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes()); // mod time + date
            out.extend_from_slice(&entry.crc32.to_le_bytes());
            out.extend_from_slice(&comp_len.to_le_bytes());
            out.extend_from_slice(&entry.uncompressed_len.to_le_bytes());
            out.extend_from_slice(&name_len.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&entry.compressed);

            // Central Directory Header
            cd.extend_from_slice(&CD_ENTRY_SIG.to_le_bytes());
            cd.extend_from_slice(&VERSION_NEEDED.to_le_bytes()); // version made by
            cd.extend_from_slice(&VERSION_NEEDED.to_le_bytes()); // version needed
            cd.extend_from_slice(&UTF8_FLAG.to_le_bytes());
            cd.extend_from_slice(&entry.method.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes()); // mod time + date
            cd.extend_from_slice(&entry.crc32.to_le_bytes());
            cd.extend_from_slice(&comp_len.to_le_bytes());
            cd.extend_from_slice(&entry.uncompressed_len.to_le_bytes());
            cd.extend_from_slice(&name_len.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes()); // extra len
            cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
            cd.extend_from_slice(&0u16.to_le_bytes()); // disk start
            cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            cd.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            cd.extend_from_slice(&local_offset.to_le_bytes());
            cd.extend_from_slice(name_bytes);
        }

        let cd_offset = u32::try_from(out.len()).map_err(|_| {
            VfsError::InvalidZip("ZIP Central Directory offset exceeds u32::MAX".into())
        })?;
        let cd_size = u32::try_from(cd.len()).map_err(|_| {
            VfsError::InvalidZip("ZIP Central Directory size exceeds u32::MAX".into())
        })?;

        out.extend_from_slice(&cd);

        // End of Central Directory Record
        out.extend_from_slice(&EOCD_SIG.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // disk number
        out.extend_from_slice(&0u16.to_le_bytes()); // cd start disk
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // comment len

        Ok(out)
    }

    /// Finalizes the archive and writes it atomically via a temporary file in `path`'s parent
    /// directory followed by a rename.
    pub fn write_to_path(self, path: &Path) -> Result<()> {
        let bytes = self.finish()?;
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy())
            .ok_or_else(|| VfsError::InvalidZip("output path has no file name".into()))?;
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        std::fs::create_dir_all(parent)?;

        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

        let write_result = (|| -> Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            file.write_all(&bytes)?;
            file.flush()?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(err) = write_result {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }

        if let Err(err) = std::fs::rename(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zip_reader::{is_zip, ZipArchive};
    use std::io::Cursor;

    #[test]
    fn round_trips_stored_deflated_nested_and_empty_entries() {
        let text = b"Hello save export! Hello save export! Hello save export! Hello save export!";
        let stored_data = b"PNG-header-placeholder";
        let empty: &[u8] = &[];

        let mut writer = ZipWriter::new();
        writer
            .add_file(
                "ULJS00358DATA00/PARAM.SFO",
                stored_data,
                ZipCompression::Stored,
            )
            .unwrap();
        writer
            .add_file(
                "ULJS00358DATA00/sub/DATA.BIN",
                text,
                ZipCompression::Deflated,
            )
            .unwrap();
        writer
            .add_file("empty.txt", empty, ZipCompression::Deflated)
            .unwrap();
        writer
            .add_file("nested\\win\\sep.bin", b"abc", ZipCompression::Stored)
            .unwrap();

        let bytes = writer.finish().unwrap();
        assert!(is_zip(&bytes));

        let mut arc = ZipArchive::open(Cursor::new(bytes)).unwrap();
        assert_eq!(arc.entries().len(), 4);

        let e_sfo = arc.find("ULJS00358DATA00/PARAM.SFO").unwrap().clone();
        assert_eq!(e_sfo.compression_method, METHOD_STORED);
        assert_eq!(arc.read_entry_capped(&e_sfo, 1024).unwrap(), stored_data);

        let e_data = arc.find("ULJS00358DATA00/sub/DATA.BIN").unwrap().clone();
        assert_eq!(e_data.compression_method, METHOD_DEFLATED);
        assert!(e_data.compressed_size < e_data.uncompressed_size);
        assert_eq!(arc.read_entry_capped(&e_data, 1024).unwrap(), text);

        let e_empty = arc.find("empty.txt").unwrap().clone();
        assert_eq!(e_empty.compression_method, METHOD_STORED);
        assert_eq!(arc.read_entry_capped(&e_empty, 1024).unwrap(), empty);

        let e_sep = arc.find("nested/win/sep.bin").unwrap().clone();
        assert_eq!(arc.read_entry_capped(&e_sep, 1024).unwrap(), b"abc");
    }

    #[test]
    fn falls_back_to_stored_when_incompressible() {
        // Pseudo-random bytes via xorshift32 do not compress under Deflate.
        let mut state: u32 = 0x1234_5678;
        let data: Vec<u8> = (0..1024)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                (state & 0xFF) as u8
            })
            .collect();

        let mut writer = ZipWriter::new();
        writer
            .add_file("random.bin", &data, ZipCompression::Deflated)
            .unwrap();
        let zip_bytes = writer.finish().unwrap();

        let mut arc = ZipArchive::open(Cursor::new(zip_bytes)).unwrap();
        let entry = arc.find("random.bin").unwrap().clone();
        assert_eq!(entry.compression_method, METHOD_STORED);
        assert_eq!(entry.compressed_size, data.len() as u64);
        assert_eq!(arc.read_entry_capped(&entry, 4096).unwrap(), data);
    }

    #[test]
    fn rejects_traversal_absolute_empty_and_duplicate_entries() {
        let mut writer = ZipWriter::new();
        assert!(matches!(
            writer.add_file("../evil.txt", b"x", ZipCompression::Stored),
            Err(VfsError::InvalidZip(_))
        ));
        assert!(matches!(
            writer.add_file("a/../../evil.txt", b"x", ZipCompression::Stored),
            Err(VfsError::InvalidZip(_))
        ));
        assert!(matches!(
            writer.add_file("/abs/path.txt", b"x", ZipCompression::Stored),
            Err(VfsError::InvalidZip(_))
        ));
        assert!(matches!(
            writer.add_file("\\abs\\path.txt", b"x", ZipCompression::Stored),
            Err(VfsError::InvalidZip(_))
        ));
        assert!(matches!(
            writer.add_file("", b"x", ZipCompression::Stored),
            Err(VfsError::InvalidZip(_))
        ));
        assert!(matches!(
            writer.add_file("dir/", b"", ZipCompression::Stored),
            Err(VfsError::InvalidZip(_))
        ));

        writer
            .add_file("save/DATA.BIN", b"first", ZipCompression::Stored)
            .unwrap();
        assert!(matches!(
            writer.add_file("save/DATA.BIN", b"dup", ZipCompression::Stored),
            Err(VfsError::InvalidZip(_))
        ));
        assert!(matches!(
            writer.add_file("SAVE/data.bin", b"case-dup", ZipCompression::Stored),
            Err(VfsError::InvalidZip(_))
        ));
    }

    #[test]
    fn write_to_path_writes_atomically() {
        let dir = std::env::temp_dir().join(format!("ogw_zip_writer_test_{}", std::process::id()));
        let out_path = dir.join("nested").join("export.zip");
        let _ = std::fs::remove_dir_all(&dir);

        let mut writer = ZipWriter::new();
        writer
            .add_file("manifest.json", br#"{"ok":true}"#, ZipCompression::Deflated)
            .unwrap();
        writer.write_to_path(&out_path).unwrap();

        let mut arc = ZipArchive::open_file(&out_path).unwrap();
        let entry = arc.find("manifest.json").unwrap().clone();
        assert_eq!(
            arc.read_entry_capped(&entry, 1024).unwrap(),
            br#"{"ok":true}"#
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
