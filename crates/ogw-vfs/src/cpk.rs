use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, SeekFrom};

use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};
use crate::iso::UmdSource;

pub const CPK_MAGIC: &[u8; 4] = b"CPK ";
pub const TOC_MAGIC: &[u8; 4] = b"TOC ";
pub const ETOC_MAGIC: &[u8; 4] = b"ETOC";
pub const GTOC_MAGIC: &[u8; 4] = b"GTOC";
pub const ITOC_MAGIC: &[u8; 4] = b"ITOC";
pub const UTF_MAGIC: &[u8; 4] = b"@UTF";
pub const CRILAYLA_MAGIC: &[u8; 8] = b"CRILAYLA";

/// Typed cell value from a CRI `@UTF` binary table.
#[derive(Debug, Clone, PartialEq)]
pub enum UtfValue {
    U8(u8),
    I8(i8),
    U16(u16),
    I16(i16),
    U32(u32),
    I32(i32),
    U64(u64),
    I64(i64),
    F32(f32),
    Str(String),
    Data(Vec<u8>),
    Null,
}

impl UtfValue {
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::U8(v) => Some(u64::from(*v)),
            Self::U16(v) => Some(u64::from(*v)),
            Self::U32(v) => Some(u64::from(*v)),
            Self::U64(v) => Some(*v),
            Self::I8(v) if *v >= 0 => Some(*v as u64),
            Self::I16(v) if *v >= 0 => Some(*v as u64),
            Self::I32(v) if *v >= 0 => Some(*v as u64),
            Self::I64(v) if *v >= 0 => Some(*v as u64),
            _ => None,
        }
    }

    pub fn as_u32(&self) -> Option<u32> {
        self.as_u64().and_then(|v| u32::try_from(v).ok())
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_data(&self) -> Option<&[u8]> {
        match self {
            Self::Data(d) => Some(d.as_slice()),
            _ => None,
        }
    }
}

/// Parsed CRI `@UTF` binary table.
#[derive(Debug, Clone)]
pub struct UtfTable {
    pub name: String,
    pub rows: Vec<BTreeMap<String, UtfValue>>,
}

impl UtfTable {
    /// Parses a raw `@UTF` table (automatically handling CRI's standard XOR obfuscation if needed).
    pub fn parse(raw: &[u8]) -> Result<Self> {
        let buf = decrypt_utf_if_needed(raw)?;
        if buf.len() < 8 {
            return Err(VfsError::InvalidCpk(
                "@UTF buffer shorter than 8 bytes".into(),
            ));
        }
        let table_size = u32::from_be_bytes(buf[4..8].try_into().unwrap()) as usize;
        let end = 8usize
            .checked_add(table_size)
            .ok_or_else(|| VfsError::InvalidCpk("@UTF table_size overflow".into()))?;
        if end > buf.len() || table_size < 24 {
            return Err(VfsError::InvalidCpk(format!(
                "@UTF table_size {table_size} out of bounds (buf len {})",
                buf.len()
            )));
        }
        let t = &buf[8..end];
        let rows_off = u32::from_be_bytes(t[0..4].try_into().unwrap()) as usize;
        let strings_off = u32::from_be_bytes(t[4..8].try_into().unwrap()) as usize;
        let data_off = u32::from_be_bytes(t[8..12].try_into().unwrap()) as usize;
        let name_off = u32::from_be_bytes(t[12..16].try_into().unwrap()) as usize;
        let num_cols = u16::from_be_bytes(t[16..18].try_into().unwrap()) as usize;
        let row_len = u16::from_be_bytes(t[18..20].try_into().unwrap()) as usize;
        let num_rows = u32::from_be_bytes(t[20..24].try_into().unwrap()) as usize;

        let read_str = |off: usize| -> Result<String> {
            let start = strings_off
                .checked_add(off)
                .ok_or_else(|| VfsError::InvalidCpk("@UTF string offset overflow".into()))?;
            if start >= t.len() {
                return Err(VfsError::InvalidCpk(format!(
                    "@UTF string offset {start} out of bounds ({})",
                    t.len()
                )));
            }
            let nul = t[start..]
                .iter()
                .position(|&b| b == 0)
                .map(|p| start + p)
                .unwrap_or(t.len());
            Ok(String::from_utf8_lossy(&t[start..nul]).into_owned())
        };

        let read_val = |pos: &mut usize, ctype: u8| -> Result<UtfValue> {
            let p = *pos;
            let check = |n: usize| -> Result<()> {
                if p.saturating_add(n) > t.len() {
                    Err(VfsError::InvalidCpk(format!(
                        "@UTF field at {p} (+{n}) out of bounds ({})",
                        t.len()
                    )))
                } else {
                    Ok(())
                }
            };
            let v = match ctype {
                0x00 => {
                    check(1)?;
                    *pos += 1;
                    UtfValue::U8(t[p])
                }
                0x01 => {
                    check(1)?;
                    *pos += 1;
                    UtfValue::I8(t[p] as i8)
                }
                0x02 => {
                    check(2)?;
                    *pos += 2;
                    UtfValue::U16(u16::from_be_bytes(t[p..p + 2].try_into().unwrap()))
                }
                0x03 => {
                    check(2)?;
                    *pos += 2;
                    UtfValue::I16(i16::from_be_bytes(t[p..p + 2].try_into().unwrap()))
                }
                0x04 => {
                    check(4)?;
                    *pos += 4;
                    UtfValue::U32(u32::from_be_bytes(t[p..p + 4].try_into().unwrap()))
                }
                0x05 => {
                    check(4)?;
                    *pos += 4;
                    UtfValue::I32(i32::from_be_bytes(t[p..p + 4].try_into().unwrap()))
                }
                0x06 => {
                    check(8)?;
                    *pos += 8;
                    UtfValue::U64(u64::from_be_bytes(t[p..p + 8].try_into().unwrap()))
                }
                0x07 => {
                    check(8)?;
                    *pos += 8;
                    UtfValue::I64(i64::from_be_bytes(t[p..p + 8].try_into().unwrap()))
                }
                0x08 => {
                    check(4)?;
                    *pos += 4;
                    UtfValue::F32(f32::from_be_bytes(t[p..p + 4].try_into().unwrap()))
                }
                0x0A => {
                    check(4)?;
                    *pos += 4;
                    let off = u32::from_be_bytes(t[p..p + 4].try_into().unwrap()) as usize;
                    UtfValue::Str(read_str(off)?)
                }
                0x0B => {
                    check(8)?;
                    *pos += 8;
                    let off = u32::from_be_bytes(t[p..p + 4].try_into().unwrap()) as usize;
                    let sz = u32::from_be_bytes(t[p + 4..p + 8].try_into().unwrap()) as usize;
                    let ds = data_off
                        .checked_add(off)
                        .ok_or_else(|| VfsError::InvalidCpk("@UTF data offset overflow".into()))?;
                    let de = ds
                        .checked_add(sz)
                        .ok_or_else(|| VfsError::InvalidCpk("@UTF data size overflow".into()))?;
                    if de > t.len() {
                        return Err(VfsError::InvalidCpk(format!(
                            "@UTF data blob [{ds}..{de}] out of bounds ({})",
                            t.len()
                        )));
                    }
                    UtfValue::Data(t[ds..de].to_vec())
                }
                other => {
                    return Err(VfsError::InvalidCpk(format!(
                        "unknown @UTF column type 0x{other:02x}"
                    )));
                }
            };
            Ok(v)
        };

        let table_name = if strings_off + name_off < t.len() {
            read_str(name_off)?
        } else {
            String::new()
        };

        let mut cols = Vec::with_capacity(num_cols);
        let mut pos = 24usize;
        for _ in 0..num_cols {
            if pos.saturating_add(5) > t.len() {
                return Err(VfsError::InvalidCpk(
                    "@UTF column header out of bounds".into(),
                ));
            }
            let flags = t[pos];
            pos += 1;
            let col_name_off = u32::from_be_bytes(t[pos..pos + 4].try_into().unwrap()) as usize;
            pos += 4;
            let col_name = read_str(col_name_off)?;
            let storage = flags & 0xF0;
            let ctype = flags & 0x0F;
            let const_val = if storage == 0x30 {
                Some(read_val(&mut pos, ctype)?)
            } else {
                None
            };
            cols.push((col_name, storage, ctype, const_val));
        }

        let mut rows = Vec::with_capacity(num_rows);
        for r in 0..num_rows {
            let mut rp = rows_off
                .checked_add(r.saturating_mul(row_len))
                .ok_or_else(|| VfsError::InvalidCpk("@UTF row offset overflow".into()))?;
            let mut row = BTreeMap::new();
            for (col_name, storage, ctype, cval) in &cols {
                let val = match *storage {
                    0x10 => UtfValue::Null,
                    0x30 => cval.clone().unwrap_or(UtfValue::Null),
                    0x50 => read_val(&mut rp, *ctype)?,
                    _ => UtfValue::Null,
                };
                row.insert(col_name.clone(), val);
            }
            rows.push(row);
        }

        Ok(Self {
            name: table_name,
            rows,
        })
    }

    pub fn first_row(&self) -> Option<&BTreeMap<String, UtfValue>> {
        self.rows.first()
    }
}

fn decrypt_utf_if_needed(raw: &[u8]) -> Result<Cow<'_, [u8]>> {
    if raw.len() < 4 {
        return Err(VfsError::InvalidCpk(
            "@UTF buffer shorter than 4 bytes".into(),
        ));
    }
    if &raw[0..4] == UTF_MAGIC {
        return Ok(Cow::Borrowed(raw));
    }
    let mut dec = raw.to_vec();
    let mut key: u32 = 0x0000_655F;
    for b in &mut dec {
        *b ^= (key & 0xFF) as u8;
        key = key.wrapping_mul(0x0000_4115);
    }
    if &dec[0..4] == UTF_MAGIC {
        Ok(Cow::Owned(dec))
    } else {
        Err(VfsError::InvalidCpk(format!(
            "expected @UTF magic, got {:02X?}",
            &raw[0..4]
        )))
    }
}

/// Returns true if `data` starts with the `CRILAYLA` compression magic.
pub fn is_crilayla(data: &[u8]) -> bool {
    data.len() >= 16 && &data[0..8] == CRILAYLA_MAGIC
}

/// Decompresses a CRI `CRILAYLA`-compressed buffer.
///
/// Format:
/// - `0x00..0x08`: `b"CRILAYLA"`
/// - `0x08..0x0C`: `uncompressed_size` (`u32le`, excluding the `0x100`-byte prefix)
/// - `0x0C..0x10`: `compressed_size` (`u32le`, byte length of bitstream starting at `0x10`)
/// - `0x10..0x10 + compressed_size`: backward MSB-first bit-stream LZ77 payload
/// - `0x10 + compressed_size..0x10 + compressed_size + 0x100`: raw prefix copied to `out[0..0x100]`
pub fn decompress_crilayla(data: &[u8]) -> Result<Vec<u8>> {
    if data.len() < 0x110 {
        return Err(VfsError::InvalidCrilayla(format!(
            "buffer too short ({} bytes, minimum 272)",
            data.len()
        )));
    }
    if &data[0..8] != CRILAYLA_MAGIC {
        return Err(VfsError::InvalidCrilayla(format!(
            "expected CRILAYLA magic, got {:02X?}",
            &data[0..8]
        )));
    }

    let uncompressed_size = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    let compressed_size = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
    let header_off = 0x10usize
        .checked_add(compressed_size)
        .ok_or_else(|| VfsError::InvalidCrilayla("compressed_size overflow".into()))?;
    let required_len = header_off
        .checked_add(0x100)
        .ok_or_else(|| VfsError::InvalidCrilayla("input size overflow".into()))?;
    if required_len > data.len() {
        return Err(VfsError::InvalidCrilayla(format!(
            "input truncated: need {required_len} bytes, have {}",
            data.len()
        )));
    }

    let total_out = uncompressed_size
        .checked_add(0x100)
        .ok_or_else(|| VfsError::InvalidCrilayla("uncompressed_size overflow".into()))?;
    let mut out = vec![0u8; total_out];
    out[..0x100].copy_from_slice(&data[header_off..header_off + 0x100]);

    if uncompressed_size == 0 {
        return Ok(out);
    }

    let mut input_pos: isize = header_off as isize - 1;
    let mut bit_pool: u32 = 0;
    let mut bits_left: u32 = 0;

    let read_bits =
        |n: u32, input_pos: &mut isize, bit_pool: &mut u32, bits_left: &mut u32| -> Result<u32> {
            let mut result: u32 = 0;
            let mut remaining = n;
            while remaining > 0 {
                if *bits_left == 0 {
                    if *input_pos < 0x10 {
                        return Err(VfsError::InvalidCrilayla(
                            "unexpected end of backward bitstream".into(),
                        ));
                    }
                    *bit_pool = u32::from(data[*input_pos as usize]);
                    *input_pos -= 1;
                    *bits_left = 8;
                }
                let take = remaining.min(*bits_left);
                let shift = *bits_left - take;
                let mask = (1u32 << take) - 1;
                let chunk = (*bit_pool >> shift) & mask;
                result = (result << take) | chunk;
                *bits_left -= take;
                remaining -= take;
            }
            Ok(result)
        };

    let output_end = total_out - 1;
    let mut bytes_output = 0usize;
    let vle_lens = [2u32, 3, 5, 8];

    while bytes_output < uncompressed_size {
        let flag = read_bits(1, &mut input_pos, &mut bit_pool, &mut bits_left)?;
        if flag == 0 {
            let byte = read_bits(8, &mut input_pos, &mut bit_pool, &mut bits_left)? as u8;
            out[output_end - bytes_output] = byte;
            bytes_output += 1;
        } else {
            let backref_offset =
                read_bits(13, &mut input_pos, &mut bit_pool, &mut bits_left)? as usize;
            let distance = backref_offset + 3;
            let mut ref_len = 3usize;
            let mut done = false;
            for &bits in &vle_lens {
                let val = read_bits(bits, &mut input_pos, &mut bit_pool, &mut bits_left)?;
                ref_len += val as usize;
                if val != (1u32 << bits) - 1 {
                    done = true;
                    break;
                }
            }
            if !done {
                loop {
                    let val = read_bits(8, &mut input_pos, &mut bit_pool, &mut bits_left)?;
                    ref_len += val as usize;
                    if val != 255 {
                        break;
                    }
                }
            }
            for _ in 0..ref_len {
                if bytes_output >= uncompressed_size {
                    return Err(VfsError::InvalidCrilayla(
                        "LZ77 back-reference exceeds uncompressed_size".into(),
                    ));
                }
                let dst = output_end - bytes_output;
                let src = dst
                    .checked_add(distance)
                    .ok_or_else(|| VfsError::InvalidCrilayla("back-reference overflow".into()))?;
                if src >= total_out {
                    return Err(VfsError::InvalidCrilayla(format!(
                        "back-reference src {src} out of bounds (total_out={total_out}, dst={dst}, distance={distance})"
                    )));
                }
                out[dst] = out[src];
                bytes_output += 1;
            }
        }
    }

    Ok(out)
}

/// Metadata for a single file inside a CRI `CPK ` archive.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CpkEntry {
    pub index: usize,
    pub dir_name: String,
    pub file_name: String,
    /// Normalized forward-slash path (`dir_name/file_name` or just `file_name` if `dir_name` is empty).
    pub full_path: String,
    /// Stored byte size in the CPK archive.
    pub file_size: u64,
    /// Decompressed byte size (`== file_size` when uncompressed).
    pub extract_size: u64,
    /// Absolute byte offset from the start of the CPK archive file.
    pub file_offset: u64,
    /// Optional entry ID from `TOC`/`ITOC`/`GTOC`.
    pub id: Option<u32>,
    /// Optional `UserString` from `TOC`.
    pub user_string: Option<String>,
    /// Optional group name from `GTOC` (`CpkMode=3`).
    pub group: Option<String>,
}

/// Parsed index of a CRI `CPK ` v7.1 archive.
///
/// Stores only parsed header and table metadata so large archives (e.g. 300 MB `STRM.cpk`)
/// can be opened via [`CpkArchive::open_from_umd`] and streamed entry-by-entry without
/// loading the full archive into RAM.
#[derive(Debug, Clone)]
pub struct CpkArchive {
    umd_path: Option<String>,
    pub file_len: u64,
    pub cpk_mode: u32,
    pub align: u32,
    pub files_count: u32,
    pub base_offset: u64,
    pub toc_offset: Option<u64>,
    pub etoc_offset: Option<u64>,
    pub gtoc_offset: Option<u64>,
    pub itoc_offset: Option<u64>,
    pub content_offset: Option<u64>,
    pub header_table: UtfTable,
    pub etoc_table: Option<UtfTable>,
    pub gtoc_table: Option<UtfTable>,
    pub itoc_table: Option<UtfTable>,
    entries: Vec<CpkEntry>,
    index_by_name: BTreeMap<String, usize>,
    index_by_file_name: BTreeMap<String, usize>,
    index_by_id: BTreeMap<u32, usize>,
}

impl CpkArchive {
    /// Parses a `CPK ` archive from an in-memory byte slice.
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut cursor = Cursor::new(data);
        Self::parse_reader(&mut cursor, data.len() as u64, None)
    }

    /// Opens a `CPK ` archive directly from a [`UmdSource`] by reading only its header
    /// and table chunks (`TOC `, `ETOC`, `GTOC`, `ITOC`).
    pub fn open_from_umd(umd: &mut UmdSource, path: &str) -> Result<Self> {
        let entry = umd
            .find(path)
            .ok_or_else(|| VfsError::NotFound(path.to_string()))?
            .clone();
        let mut reader = umd.open_file_reader(&entry.path)?;
        Self::parse_reader(&mut reader, entry.size, Some(entry.path))
    }

    /// Parses a `CPK ` archive index from any `Read + Seek` source.
    pub fn parse_reader<R: Read + Seek>(
        reader: &mut R,
        file_len: u64,
        umd_path: Option<String>,
    ) -> Result<Self> {
        if file_len < 16 {
            return Err(VfsError::InvalidCpk("file shorter than 16 bytes".into()));
        }
        reader.seek(SeekFrom::Start(0))?;
        let mut hdr = [0u8; 16];
        reader.read_exact(&mut hdr)?;
        if &hdr[0..4] != CPK_MAGIC {
            return Err(VfsError::InvalidCpk(format!(
                "expected CPK magic, got {:02X?}",
                &hdr[0..4]
            )));
        }
        let cpk_utf_len = u64::from_le_bytes(hdr[8..16].try_into().unwrap());
        if 16u64.saturating_add(cpk_utf_len) > file_len {
            return Err(VfsError::InvalidCpk(
                "CPK header @UTF length exceeds file size".into(),
            ));
        }
        let mut cpk_utf_buf = vec![0u8; cpk_utf_len as usize];
        reader.read_exact(&mut cpk_utf_buf)?;
        let header_table = UtfTable::parse(&cpk_utf_buf)?;
        let hrow = header_table
            .first_row()
            .ok_or_else(|| VfsError::InvalidCpk("CpkHeader @UTF table has 0 rows".into()))?;

        let get_u64 = |k: &str| hrow.get(k).and_then(UtfValue::as_u64);
        let toc_offset = get_u64("TocOffset");
        let toc_size = get_u64("TocSize");
        let etoc_offset = get_u64("EtocOffset");
        let etoc_size = get_u64("EtocSize");
        let gtoc_offset = get_u64("GtocOffset");
        let gtoc_size = get_u64("GtocSize");
        let itoc_offset = get_u64("ItocOffset");
        let itoc_size = get_u64("ItocSize");
        let content_offset = get_u64("ContentOffset");
        let align = get_u64("Align").unwrap_or(2048) as u32;
        let files_count = get_u64("Files").unwrap_or(0) as u32;
        let cpk_mode = get_u64("CpkMode").unwrap_or(0) as u32;

        // Per CRI CPK specification: FileOffset values in TOC are relative to
        // min(TocOffset, ContentOffset) when both are present.
        let base_offset = match (toc_offset, content_offset) {
            (Some(t), Some(c)) => t.min(c),
            (Some(t), None) => t,
            (None, Some(c)) => c,
            (None, None) => 0,
        };

        let read_chunk_table = |reader: &mut R,
                                offset: Option<u64>,
                                size: Option<u64>,
                                magic: &[u8; 4],
                                label: &str|
         -> Result<Option<UtfTable>> {
            let (Some(off), Some(sz)) = (offset, size) else {
                return Ok(None);
            };
            if sz < 16 || off.saturating_add(sz) > file_len {
                return Err(VfsError::InvalidCpk(format!(
                    "{label} chunk [0x{off:x}..0x{:x}] exceeds file len 0x{file_len:x}",
                    off.saturating_add(sz)
                )));
            }
            reader.seek(SeekFrom::Start(off))?;
            let mut chdr = [0u8; 16];
            reader.read_exact(&mut chdr)?;
            if &chdr[0..4] != magic {
                return Err(VfsError::InvalidCpk(format!(
                    "expected {label} magic at 0x{off:x}, got {:02X?}",
                    &chdr[0..4]
                )));
            }
            let payload_len = u64::from_le_bytes(chdr[8..16].try_into().unwrap());
            let max_payload = sz - 16;
            let read_len = payload_len.min(max_payload) as usize;
            let mut payload = vec![0u8; read_len];
            reader.read_exact(&mut payload)?;
            Ok(Some(UtfTable::parse(&payload)?))
        };

        let toc_table = read_chunk_table(reader, toc_offset, toc_size, TOC_MAGIC, "TOC")?;
        let etoc_table = read_chunk_table(reader, etoc_offset, etoc_size, ETOC_MAGIC, "ETOC")?;
        let gtoc_table = read_chunk_table(reader, gtoc_offset, gtoc_size, GTOC_MAGIC, "GTOC")?;
        let itoc_table = read_chunk_table(reader, itoc_offset, itoc_size, ITOC_MAGIC, "ITOC")?;

        let mut entries = Vec::new();
        let mut index_by_name = BTreeMap::new();
        let mut index_by_file_name = BTreeMap::new();
        let mut index_by_id = BTreeMap::new();

        if let Some(ref toc) = toc_table {
            entries.reserve(toc.rows.len());
            for (i, row) in toc.rows.iter().enumerate() {
                let dir_name = row
                    .get("DirName")
                    .and_then(UtfValue::as_str)
                    .unwrap_or("")
                    .replace('\\', "/");
                let file_name = row
                    .get("FileName")
                    .and_then(UtfValue::as_str)
                    .unwrap_or("")
                    .to_string();
                let full_path = if dir_name.is_empty() {
                    file_name.clone()
                } else {
                    format!("{}/{file_name}", dir_name.trim_end_matches('/'))
                };
                let rel_offset = row
                    .get("FileOffset")
                    .and_then(UtfValue::as_u64)
                    .unwrap_or(0);
                let abs_offset = base_offset.saturating_add(rel_offset);
                let file_size = row.get("FileSize").and_then(UtfValue::as_u64).unwrap_or(0);
                let extract_size = row
                    .get("ExtractSize")
                    .and_then(UtfValue::as_u64)
                    .unwrap_or(file_size);
                let id = row.get("ID").and_then(UtfValue::as_u32);
                let user_string = row
                    .get("UserString")
                    .and_then(UtfValue::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);

                if abs_offset.saturating_add(file_size) > file_len {
                    return Err(VfsError::InvalidCpk(format!(
                        "TOC entry {i} ({full_path:?}) [0x{abs_offset:x}..0x{:x}] exceeds file len 0x{file_len:x}",
                        abs_offset.saturating_add(file_size)
                    )));
                }

                let idx = entries.len();
                index_by_name.insert(full_path.to_ascii_lowercase(), idx);
                index_by_file_name
                    .entry(file_name.to_ascii_lowercase())
                    .or_insert(idx);
                if let Some(id_val) = id {
                    index_by_id.insert(id_val, idx);
                }

                entries.push(CpkEntry {
                    index: idx,
                    dir_name,
                    file_name,
                    full_path,
                    file_size,
                    extract_size,
                    file_offset: abs_offset,
                    id,
                    user_string,
                    group: None,
                });
            }
        } else if let Some(ref itoc) = itoc_table {
            // Fallback for ID-only ITOC archives without a TOC.
            if let Some(irow) = itoc.first_row() {
                let mut raw_items: Vec<(u32, u64, u64)> = Vec::new();
                for key in ["DataL", "DataH"] {
                    if let Some(blob) = irow.get(key).and_then(UtfValue::as_data) {
                        if !blob.is_empty() {
                            let sub = UtfTable::parse(blob)?;
                            for sr in &sub.rows {
                                let id = sr.get("ID").and_then(UtfValue::as_u32).unwrap_or(0);
                                let fsz =
                                    sr.get("FileSize").and_then(UtfValue::as_u64).unwrap_or(0);
                                let esz = sr
                                    .get("ExtractSize")
                                    .and_then(UtfValue::as_u64)
                                    .unwrap_or(fsz);
                                raw_items.push((id, fsz, esz));
                            }
                        }
                    }
                }
                raw_items.sort_by_key(|&(id, _, _)| id);
                let align_u64 = u64::from(align.max(1));
                let mut pos = content_offset.unwrap_or(0);
                for (id, fsz, esz) in raw_items {
                    pos = pos.div_ceil(align_u64) * align_u64;
                    if pos.saturating_add(fsz) > file_len {
                        return Err(VfsError::InvalidCpk(format!(
                            "ITOC entry id={id} [0x{pos:x}..0x{:x}] exceeds file len 0x{file_len:x}",
                            pos.saturating_add(fsz)
                        )));
                    }
                    let idx = entries.len();
                    let name = format!("{id}");
                    index_by_name.insert(name.clone(), idx);
                    index_by_file_name.insert(name.clone(), idx);
                    index_by_id.insert(id, idx);
                    entries.push(CpkEntry {
                        index: idx,
                        dir_name: String::new(),
                        file_name: name.clone(),
                        full_path: name,
                        file_size: fsz,
                        extract_size: esz,
                        file_offset: pos,
                        id: Some(id),
                        user_string: None,
                        group: None,
                    });
                    pos = pos.saturating_add(fsz);
                }
            }
        }

        // Enrich entry group labels from GTOC (`CpkMode=3`) if present.
        if let Some(ref gtoc) = gtoc_table {
            if let Some(grow) = gtoc.first_row() {
                let mut group_names: Vec<String> = Vec::new();
                if let Some(gdata) = grow.get("Gdata").and_then(UtfValue::as_data) {
                    if let Ok(gt) = UtfTable::parse(gdata) {
                        for r in &gt.rows {
                            let name = r
                                .get("GroupName")
                                .and_then(UtfValue::as_str)
                                .unwrap_or("")
                                .to_string();
                            group_names.push(name);
                        }
                    }
                }
                if !group_names.is_empty() {
                    if let Some(fdata) = grow.get("Fdata").and_then(UtfValue::as_data) {
                        if let Ok(ft) = UtfTable::parse(fdata) {
                            for r in &ft.rows {
                                let fid = r.get("ID").and_then(UtfValue::as_u32);
                                let gid = r
                                    .get("Group")
                                    .and_then(UtfValue::as_u64)
                                    .map(|g| g as usize);
                                if let (Some(fid), Some(gid)) = (fid, gid) {
                                    if let (Some(&eidx), Some(gname)) =
                                        (index_by_id.get(&fid), group_names.get(gid))
                                    {
                                        entries[eidx].group = Some(gname.clone());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        Ok(Self {
            umd_path,
            file_len,
            cpk_mode,
            align,
            files_count,
            base_offset,
            toc_offset,
            etoc_offset,
            gtoc_offset,
            itoc_offset,
            content_offset,
            header_table,
            etoc_table,
            gtoc_table,
            itoc_table,
            entries,
            index_by_name,
            index_by_file_name,
            index_by_id,
        })
    }

    pub fn umd_path(&self) -> Option<&str> {
        self.umd_path.as_deref()
    }

    pub fn entries(&self) -> &[CpkEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Finds an entry by full path or bare filename (case-insensitive, `/` or `\` separators).
    pub fn find(&self, query: &str) -> Option<&CpkEntry> {
        let norm = query
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        if let Some(&idx) = self.index_by_name.get(&norm) {
            return Some(&self.entries[idx]);
        }
        if let Some(&idx) = self.index_by_file_name.get(&norm) {
            return Some(&self.entries[idx]);
        }
        let base = norm.rsplit('/').next()?;
        self.index_by_file_name
            .get(base)
            .map(|&idx| &self.entries[idx])
    }

    /// Finds an entry by numeric `ID`.
    pub fn find_by_id(&self, id: u32) -> Option<&CpkEntry> {
        self.index_by_id.get(&id).map(|&idx| &self.entries[idx])
    }

    /// Reads the raw stored bytes of `entry` from an in-memory CPK buffer.
    pub fn read_entry_raw<'a>(&self, data: &'a [u8], entry: &CpkEntry) -> Result<&'a [u8]> {
        let start = usize::try_from(entry.file_offset)
            .map_err(|_| VfsError::OutOfBounds("CPK file_offset overflow".into()))?;
        let size = usize::try_from(entry.file_size)
            .map_err(|_| VfsError::OutOfBounds("CPK file_size overflow".into()))?;
        let end = start
            .checked_add(size)
            .ok_or_else(|| VfsError::OutOfBounds("CPK entry range overflow".into()))?;
        if end > data.len() {
            return Err(VfsError::OutOfBounds(format!(
                "CPK entry {} range [0x{start:x}..0x{end:x}] exceeds buffer len 0x{:x}",
                entry.full_path,
                data.len()
            )));
        }
        Ok(&data[start..end])
    }

    /// Reads `entry` from an in-memory CPK buffer, transparently decompressing `CRILAYLA`.
    pub fn read_entry_decompressed(&self, data: &[u8], entry: &CpkEntry) -> Result<Vec<u8>> {
        let raw = self.read_entry_raw(data, entry)?;
        if is_crilayla(raw) {
            decompress_crilayla(raw)
        } else {
            Ok(raw.to_vec())
        }
    }

    /// Streams the raw stored bytes of `entry` from a [`UmdSource`].
    pub fn read_entry_raw_from_umd(
        &self,
        umd: &mut UmdSource,
        entry: &CpkEntry,
    ) -> Result<Vec<u8>> {
        let path = self
            .umd_path
            .as_deref()
            .ok_or_else(|| VfsError::InvalidCpk("CpkArchive has no backing UMD path".into()))?;
        let len = usize::try_from(entry.file_size)
            .map_err(|_| VfsError::OutOfBounds("CPK file_size overflow".into()))?;
        umd.read_range(path, entry.file_offset, len)
    }

    /// Streams `entry` from a [`UmdSource`], transparently decompressing `CRILAYLA`.
    pub fn read_entry_decompressed_from_umd(
        &self,
        umd: &mut UmdSource,
        entry: &CpkEntry,
    ) -> Result<Vec<u8>> {
        let raw = self.read_entry_raw_from_umd(umd, entry)?;
        if is_crilayla(raw.as_slice()) {
            decompress_crilayla(&raw)
        } else {
            Ok(raw)
        }
    }

    /// Streams the raw stored bytes of `entry` from any `Read + Seek` handle.
    pub fn read_entry_raw_from_reader<R: Read + Seek>(
        &self,
        reader: &mut R,
        entry: &CpkEntry,
    ) -> Result<Vec<u8>> {
        let len = usize::try_from(entry.file_size)
            .map_err(|_| VfsError::OutOfBounds("CPK file_size overflow".into()))?;
        let mut buf = vec![0u8; len];
        reader.seek(SeekFrom::Start(entry.file_offset))?;
        reader.read_exact(&mut buf)?;
        Ok(buf)
    }

    /// Streams `entry` from any `Read + Seek` handle, transparently decompressing `CRILAYLA`.
    pub fn read_entry_decompressed_from_reader<R: Read + Seek>(
        &self,
        reader: &mut R,
        entry: &CpkEntry,
    ) -> Result<Vec<u8>> {
        let raw = self.read_entry_raw_from_reader(reader, entry)?;
        if is_crilayla(&raw) {
            decompress_crilayla(&raw)
        } else {
            Ok(raw)
        }
    }
}

// === Synthetic `@UTF` / `CPK ` / `CRILAYLA` Builders (for ROM-free unit tests) ===

/// Builder column description for [`encode_utf_table`].
enum SynthCol<'a> {
    U32Const(&'a str, u32),
    U64Const(&'a str, u64),
    U64PerRow(&'a str, Vec<u64>),
    U32PerRow(&'a str, Vec<u32>),
    StrPerRow(&'a str, Vec<&'a str>),
    DataConst(&'a str, &'a [u8]),
}

fn encode_utf_table(name: &str, num_rows: usize, cols: &[SynthCol<'_>]) -> Vec<u8> {
    let mut strings = Vec::new();
    let add_str = |s: &str, buf: &mut Vec<u8>| -> u32 {
        let off = buf.len() as u32;
        buf.extend_from_slice(s.as_bytes());
        buf.push(0);
        off
    };

    let mut data_blob = Vec::new();
    let name_off = add_str(name, &mut strings);

    let mut col_hdrs = Vec::new();
    let mut row_len = 0usize;
    let mut per_row_str_offs: Vec<Vec<u32>> = Vec::new();

    for col in cols {
        match col {
            SynthCol::U32Const(cname, v) => {
                let noff = add_str(cname, &mut strings);
                col_hdrs.push(0x30 | 0x04);
                col_hdrs.extend_from_slice(&noff.to_be_bytes());
                col_hdrs.extend_from_slice(&v.to_be_bytes());
                per_row_str_offs.push(Vec::new());
            }
            SynthCol::U64Const(cname, v) => {
                let noff = add_str(cname, &mut strings);
                col_hdrs.push(0x30 | 0x06);
                col_hdrs.extend_from_slice(&noff.to_be_bytes());
                col_hdrs.extend_from_slice(&v.to_be_bytes());
                per_row_str_offs.push(Vec::new());
            }
            SynthCol::DataConst(cname, bytes) => {
                let noff = add_str(cname, &mut strings);
                let doff = data_blob.len() as u32;
                data_blob.extend_from_slice(bytes);
                col_hdrs.push(0x30 | 0x0B);
                col_hdrs.extend_from_slice(&noff.to_be_bytes());
                col_hdrs.extend_from_slice(&doff.to_be_bytes());
                col_hdrs.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                per_row_str_offs.push(Vec::new());
            }
            SynthCol::U64PerRow(cname, _) => {
                let noff = add_str(cname, &mut strings);
                col_hdrs.push(0x50 | 0x06);
                col_hdrs.extend_from_slice(&noff.to_be_bytes());
                row_len += 8;
                per_row_str_offs.push(Vec::new());
            }
            SynthCol::U32PerRow(cname, _) => {
                let noff = add_str(cname, &mut strings);
                col_hdrs.push(0x50 | 0x04);
                col_hdrs.extend_from_slice(&noff.to_be_bytes());
                row_len += 4;
                per_row_str_offs.push(Vec::new());
            }
            SynthCol::StrPerRow(cname, vals) => {
                let noff = add_str(cname, &mut strings);
                col_hdrs.push(0x50 | 0x0A);
                col_hdrs.extend_from_slice(&noff.to_be_bytes());
                row_len += 4;
                let offs = vals.iter().map(|s| add_str(s, &mut strings)).collect();
                per_row_str_offs.push(offs);
            }
        }
    }

    let mut rows_buf = Vec::with_capacity(num_rows * row_len);
    for r in 0..num_rows {
        for (ci, col) in cols.iter().enumerate() {
            match col {
                SynthCol::U64PerRow(_, vals) => rows_buf.extend_from_slice(&vals[r].to_be_bytes()),
                SynthCol::U32PerRow(_, vals) => rows_buf.extend_from_slice(&vals[r].to_be_bytes()),
                SynthCol::StrPerRow(_, _) => {
                    rows_buf.extend_from_slice(&per_row_str_offs[ci][r].to_be_bytes())
                }
                _ => {}
            }
        }
    }

    let rows_off = 24 + col_hdrs.len();
    let strings_off = rows_off + rows_buf.len();
    let data_off = strings_off + strings.len();
    let table_size = data_off + data_blob.len();

    let mut out = Vec::with_capacity(8 + table_size);
    out.extend_from_slice(UTF_MAGIC);
    out.extend_from_slice(&(table_size as u32).to_be_bytes());
    out.extend_from_slice(&(rows_off as u32).to_be_bytes());
    out.extend_from_slice(&(strings_off as u32).to_be_bytes());
    out.extend_from_slice(&(data_off as u32).to_be_bytes());
    out.extend_from_slice(&name_off.to_be_bytes());
    out.extend_from_slice(&(cols.len() as u16).to_be_bytes());
    out.extend_from_slice(&(row_len as u16).to_be_bytes());
    out.extend_from_slice(&(num_rows as u32).to_be_bytes());
    out.extend_from_slice(&col_hdrs);
    out.extend_from_slice(&rows_buf);
    out.extend_from_slice(&strings);
    out.extend_from_slice(&data_blob);
    out
}

fn wrap_chunk(magic: &[u8; 4], utf: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + utf.len());
    out.extend_from_slice(magic);
    out.extend_from_slice(&0xFFu32.to_le_bytes());
    out.extend_from_slice(&(utf.len() as u64).to_le_bytes());
    out.extend_from_slice(utf);
    out
}

/// Encodes raw bytes using literal-only `CRILAYLA` (valid stream for unit tests).
pub fn encode_crilayla_literal(input: &[u8]) -> Vec<u8> {
    if input.len() < 0x100 {
        let mut padded = input.to_vec();
        padded.resize(0x100, 0);
        return encode_crilayla_literal(&padded);
    }
    let body = &input[0x100..];
    let uncompressed_size = body.len();

    // Emit bits forward into a MSB-first stream, then reverse bytes for the backward bitstream.
    let mut bits: Vec<u8> = Vec::new();
    let mut cur = 0u8;
    let mut count = 0u8;
    let mut push_bit = |b: u8| {
        cur = (cur << 1) | (b & 1);
        count += 1;
        if count == 8 {
            bits.push(cur);
            cur = 0;
            count = 0;
        }
    };

    for &byte in body.iter().rev() {
        push_bit(0); // literal flag
        for shift in (0..8).rev() {
            push_bit((byte >> shift) & 1);
        }
    }
    if count > 0 {
        cur <<= 8 - count;
        bits.push(cur);
    }
    bits.reverse();

    let compressed_size = bits.len();
    let mut out = Vec::with_capacity(0x10 + compressed_size + 0x100);
    out.extend_from_slice(CRILAYLA_MAGIC);
    out.extend_from_slice(&(uncompressed_size as u32).to_le_bytes());
    out.extend_from_slice(&(compressed_size as u32).to_le_bytes());
    out.extend_from_slice(&bits);
    out.extend_from_slice(&input[..0x100]);
    out
}

/// Builds a synthetic CRI `CPK ` v7.1 archive in memory (for ROM-free unit tests).
///
/// Each item is `(dir_name, file_name, id, extract_size, raw_bytes)`.
pub fn build_synthetic_cpk(
    cpk_mode: u32,
    align: u32,
    items: &[(&str, &str, u32, u64, &[u8])],
) -> Vec<u8> {
    let align_u = align.max(1) as usize;
    let toc_offset = 0x800usize;

    let dirs: Vec<&str> = items.iter().map(|i| i.0).collect();
    let names: Vec<&str> = items.iter().map(|i| i.1).collect();
    let ids: Vec<u32> = items.iter().map(|i| i.2).collect();
    let file_sizes: Vec<u32> = items.iter().map(|i| i.4.len() as u32).collect();
    let extract_sizes: Vec<u32> = items.iter().map(|i| i.3 as u32).collect();

    // First build TOC with placeholder offsets to determine its padded size.
    let dummy_offs = vec![0u64; items.len()];
    let dummy_toc = encode_utf_table(
        "CpkTocInfo",
        items.len(),
        &[
            SynthCol::StrPerRow("DirName", dirs.clone()),
            SynthCol::StrPerRow("FileName", names.clone()),
            SynthCol::U32PerRow("FileSize", file_sizes.clone()),
            SynthCol::U32PerRow("ExtractSize", extract_sizes.clone()),
            SynthCol::U64PerRow("FileOffset", dummy_offs),
            SynthCol::U32PerRow("ID", ids.clone()),
        ],
    );
    let toc_chunk_len = 16 + dummy_toc.len();
    let content_offset = (toc_offset + toc_chunk_len).div_ceil(align_u) * align_u;
    let base_offset = toc_offset.min(content_offset) as u64;

    let mut payload = Vec::new();
    let mut rel_offs = Vec::with_capacity(items.len());
    for (_, _, _, _, bytes) in items {
        let abs = content_offset + payload.len();
        let aligned = abs.div_ceil(align_u) * align_u;
        payload.resize(aligned - content_offset, 0);
        rel_offs.push((aligned as u64) - base_offset);
        payload.extend_from_slice(bytes);
    }
    let content_size = payload.len() as u64;

    let toc_utf = encode_utf_table(
        "CpkTocInfo",
        items.len(),
        &[
            SynthCol::StrPerRow("DirName", dirs),
            SynthCol::StrPerRow("FileName", names),
            SynthCol::U32PerRow("FileSize", file_sizes),
            SynthCol::U32PerRow("ExtractSize", extract_sizes),
            SynthCol::U64PerRow("FileOffset", rel_offs),
            SynthCol::U32PerRow("ID", ids.clone()),
        ],
    );
    let toc_chunk = wrap_chunk(TOC_MAGIC, &toc_utf);

    let gtoc_chunk = if cpk_mode == 3 {
        let gdata = encode_utf_table("Gdata", 1, &[SynthCol::StrPerRow("GroupName", vec!["SE"])]);
        let fdata = encode_utf_table(
            "Fdata",
            items.len(),
            &[
                SynthCol::U32PerRow("ID", ids),
                SynthCol::U32PerRow("Group", vec![0; items.len()]),
            ],
        );
        let gtoc_utf = encode_utf_table(
            "CpkGtocInfo",
            1,
            &[
                SynthCol::DataConst("Gdata", &gdata),
                SynthCol::DataConst("Fdata", &fdata),
            ],
        );
        Some(wrap_chunk(GTOC_MAGIC, &gtoc_utf))
    } else {
        None
    };

    let gtoc_offset = (content_offset + payload.len()).div_ceil(align_u) * align_u;
    let mut header_cols = vec![
        SynthCol::U64Const("ContentOffset", content_offset as u64),
        SynthCol::U64Const("ContentSize", content_size),
        SynthCol::U64Const("TocOffset", toc_offset as u64),
        SynthCol::U64Const("TocSize", toc_chunk.len() as u64),
        SynthCol::U32Const("Align", align),
        SynthCol::U32Const("Files", items.len() as u32),
        SynthCol::U32Const("CpkMode", cpk_mode),
    ];
    if let Some(ref gc) = gtoc_chunk {
        header_cols.push(SynthCol::U64Const("GtocOffset", gtoc_offset as u64));
        header_cols.push(SynthCol::U64Const("GtocSize", gc.len() as u64));
    }
    let header_utf = encode_utf_table("CpkHeader", 1, &header_cols);
    let header_chunk = wrap_chunk(CPK_MAGIC, &header_utf);

    let mut out = vec![0u8; content_offset + payload.len()];
    out[..header_chunk.len()].copy_from_slice(&header_chunk);
    out[toc_offset..toc_offset + toc_chunk.len()].copy_from_slice(&toc_chunk);
    out[content_offset..content_offset + payload.len()].copy_from_slice(&payload);
    if let Some(gc) = gtoc_chunk {
        out.resize(gtoc_offset + gc.len(), 0);
        out[gtoc_offset..gtoc_offset + gc.len()].copy_from_slice(&gc);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_crilayla_literal_stream() {
        let mut orig = Vec::with_capacity(600);
        for i in 0..600usize {
            orig.push(((i * 37) ^ (i >> 2)) as u8);
        }
        let compressed = encode_crilayla_literal(&orig);
        assert!(is_crilayla(&compressed));
        let decoded = decompress_crilayla(&compressed).unwrap();
        assert_eq!(decoded, orig);
    }

    #[test]
    fn parses_crilayla_with_backreferences() {
        // Construct a CRILAYLA stream with a 0x100 prefix of 'A', then a 1-bit backref copying 10 bytes.
        let prefix = vec![0x41u8; 0x100];
        let uncompressed_size = 10usize;
        // Bits (MSB-first forward): 1 (ref), 0000000000000 (offset=0 -> dist=3, but wait: we need valid src < total_out).
        // First emit 3 literals ('X','Y','Z'), then backref dist=3 len=7 -> output from end backwards:
        // Wait: easier to emit 1 literal 'X' at dst=total_out-1, then 2 literals, etc.
        let mut bits: Vec<u8> = Vec::new();
        let mut cur = 0u8;
        let mut cnt = 0u8;
        let mut push = |val: u32, n: u32| {
            for s in (0..n).rev() {
                cur = (cur << 1) | (((val >> s) & 1) as u8);
                cnt += 1;
                if cnt == 8 {
                    bits.push(cur);
                    cur = 0;
                    cnt = 0;
                }
            }
        };
        // 3 literals: 'C', 'B', 'A' (written to indices 265, 264, 263)
        for ch in *b"CBA" {
            push(0, 1);
            push(u32::from(ch), 8);
        }
        // Backref: offset=0 (dist=3), vle0=2 (len=3+2=5? wait len=3+3=6 needs vle0=3, vle1=0)
        // Use offset=0 (dist=3), vle0=3 (saturated), vle1=1 -> ref_len = 3 + 3 + 1 = 7
        push(1, 1);
        push(0, 13);
        push(3, 2); // saturated level 0
        push(1, 3); // stop at level 1 -> total len = 3 + 3 + 1 = 7
        if cnt > 0 {
            bits.push(cur << (8 - cnt));
        }
        bits.reverse();

        let mut blob = Vec::new();
        blob.extend_from_slice(CRILAYLA_MAGIC);
        blob.extend_from_slice(&(uncompressed_size as u32).to_le_bytes());
        blob.extend_from_slice(&(bits.len() as u32).to_le_bytes());
        blob.extend_from_slice(&bits);
        blob.extend_from_slice(&prefix);

        let dec = decompress_crilayla(&blob).unwrap();
        assert_eq!(dec.len(), 0x100 + uncompressed_size);
        assert_eq!(&dec[..0x100], prefix.as_slice());
        // From end backwards: C, B, A, C, B, A, C, B, A, C -> forward: C, A, B, C, A, B, C, A, B, C
        assert_eq!(&dec[0x100..], b"CABCABCABC");
    }

    #[test]
    fn parses_synthetic_cpk_mode1_and_crilayla() {
        let mut raw_body = vec![0u8; 512];
        for (i, b) in raw_body.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(13);
        }
        let crilayla = encode_crilayla_literal(&raw_body);
        let cpk_bytes = build_synthetic_cpk(
            1,
            2048,
            &[
                ("", "plain.bin", 0, 5, b"HELLO"),
                ("sub", "packed.dat", 1, raw_body.len() as u64, &crilayla),
            ],
        );

        let cpk = CpkArchive::parse(&cpk_bytes).unwrap();
        assert_eq!(cpk.cpk_mode, 1);
        assert_eq!(cpk.len(), 2);

        let plain = cpk.find("PLAIN.BIN").unwrap();
        assert_eq!(cpk.read_entry_raw(&cpk_bytes, plain).unwrap(), b"HELLO");

        let packed = cpk.find("sub/packed.dat").unwrap();
        assert_eq!(
            cpk.read_entry_decompressed(&cpk_bytes, packed).unwrap(),
            raw_body
        );
        assert_eq!(cpk.find_by_id(1).unwrap().file_name, "packed.dat");
    }

    #[test]
    fn parses_synthetic_cpk_mode3_with_gtoc() {
        let cpk_bytes = build_synthetic_cpk(
            3,
            2048,
            &[
                ("", "sys000.hca", 0, 4, b"HCA\x00"),
                ("", "se001.hca", 6, 4, b"HCA\x01"),
            ],
        );

        let cpk = CpkArchive::parse(&cpk_bytes).unwrap();
        assert_eq!(cpk.cpk_mode, 3);
        assert!(cpk.gtoc_table.is_some());
        let se = cpk.find_by_id(6).unwrap();
        assert_eq!(se.file_name, "se001.hca");
        assert_eq!(se.group.as_deref(), Some("SE"));
        assert_eq!(cpk.read_entry_raw(&cpk_bytes, se).unwrap(), b"HCA\x01");
    }
}
