use std::io::{Read, Seek, SeekFrom};

use serde::{Deserialize, Serialize};

use crate::error::{AudioError, Result};

/// Underlying container format of a CRI `.awb` wavebank.
///
/// - Gen 2.0 (*Oreimo Portable*, CRI ADX2 1.07): `CPK ` (`@UTF` `CpkHeader` + `ITOC` `DataL`/`DataH`).
/// - Gen 2.1+ (*Oreimo Tsuzuku*, CRI ADX2 2.x): standard `AFS2`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AwbContainerKind {
    Afs2,
    CpkItoc,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AwbHeader {
    pub kind: AwbContainerKind,
    pub version: u8,
    pub offset_size: u8,
    pub id_size: u8,
    pub alignment: u16,
    pub subkey: u16,
    pub entry_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AwbEntry {
    pub index: usize,
    pub cue_id: u32,
    pub offset: u64,
    pub size: u64,
}

/// Pure-Rust streaming reader for CRI `AWB` wavebanks (`AFS2` and Gen 2.0 `CPK ` ITOC variants).
pub struct AwbReader<R: Read + Seek> {
    reader: R,
    header: AwbHeader,
    entries: Vec<AwbEntry>,
}

impl<R: Read + Seek> AwbReader<R> {
    pub fn open(mut reader: R) -> Result<Self> {
        let file_len = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(0))?;
        if file_len < 16 {
            return Err(AudioError::InvalidAwb("file shorter than 16 bytes".into()));
        }

        let mut magic = [0u8; 4];
        reader.read_exact(&mut magic)?;
        reader.seek(SeekFrom::Start(0))?;

        match &magic {
            b"AFS2" => Self::open_afs2(reader, file_len),
            b"CPK " => Self::open_cpk_itoc(reader, file_len),
            _ => Err(AudioError::InvalidAwb(format!(
                "expected AFS2 or CPK magic, got {:02X?}",
                magic
            ))),
        }
    }

    fn open_afs2(mut reader: R, file_len: u64) -> Result<Self> {
        let mut hdr = [0u8; 16];
        reader.read_exact(&mut hdr)?;

        let version = hdr[4];
        let offset_size = hdr[5];
        let id_size = hdr[6];
        let count = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
        let alignment = u16::from_le_bytes(hdr[12..14].try_into().unwrap());
        let subkey = u16::from_le_bytes(hdr[14..16].try_into().unwrap());

        if !matches!(offset_size, 2 | 4) {
            return Err(AudioError::InvalidAwb(format!(
                "unsupported AFS2 offset_size {offset_size}"
            )));
        }
        if !matches!(id_size, 2 | 4) {
            return Err(AudioError::InvalidAwb(format!(
                "unsupported AFS2 id_size {id_size}"
            )));
        }

        let count_usize = count as usize;
        let ids_bytes = count_usize
            .checked_mul(usize::from(id_size))
            .ok_or_else(|| AudioError::InvalidAwb("AFS2 ID table overflow".into()))?;
        let offs_bytes = (count_usize + 1)
            .checked_mul(usize::from(offset_size))
            .ok_or_else(|| AudioError::InvalidAwb("AFS2 offset table overflow".into()))?;
        if 16u64
            .saturating_add(ids_bytes as u64)
            .saturating_add(offs_bytes as u64)
            > file_len
        {
            return Err(AudioError::InvalidAwb(
                "AFS2 header tables exceed file length".into(),
            ));
        }

        let mut id_buf = vec![0u8; ids_bytes];
        reader.read_exact(&mut id_buf)?;
        let mut off_buf = vec![0u8; offs_bytes];
        reader.read_exact(&mut off_buf)?;

        let mut raw_offs = Vec::with_capacity(count_usize + 1);
        for i in 0..=count_usize {
            let val = match offset_size {
                2 => u64::from(u16::from_le_bytes(
                    off_buf[i * 2..i * 2 + 2].try_into().unwrap(),
                )),
                4 => u64::from(u32::from_le_bytes(
                    off_buf[i * 4..i * 4 + 4].try_into().unwrap(),
                )),
                _ => unreachable!(),
            };
            raw_offs.push(val);
        }

        let align_u64 = u64::from(alignment);
        let mut entries = Vec::with_capacity(count_usize);
        for i in 0..count_usize {
            let cue_id = match id_size {
                2 => u32::from(u16::from_le_bytes(
                    id_buf[i * 2..i * 2 + 2].try_into().unwrap(),
                )),
                4 => u32::from_le_bytes(id_buf[i * 4..i * 4 + 4].try_into().unwrap()),
                _ => unreachable!(),
            };
            let start = if align_u64 > 1 {
                raw_offs[i].div_ceil(align_u64) * align_u64
            } else {
                raw_offs[i]
            };
            let end = raw_offs[i + 1];
            if end < start || end > file_len {
                return Err(AudioError::InvalidAwb(format!(
                    "AFS2 entry {i} range [0x{start:x}..0x{end:x}] invalid (file_len={file_len})"
                )));
            }
            entries.push(AwbEntry {
                index: i,
                cue_id,
                offset: start,
                size: end - start,
            });
        }

        Ok(Self {
            reader,
            header: AwbHeader {
                kind: AwbContainerKind::Afs2,
                version,
                offset_size,
                id_size,
                alignment,
                subkey,
                entry_count: count,
            },
            entries,
        })
    }

    fn open_cpk_itoc(mut reader: R, file_len: u64) -> Result<Self> {
        let mut chunk_hdr = [0u8; 16];
        reader.read_exact(&mut chunk_hdr)?;
        let cpk_utf_len = u64::from_le_bytes(chunk_hdr[8..16].try_into().unwrap()) as usize;
        if 16u64.saturating_add(cpk_utf_len as u64) > file_len {
            return Err(AudioError::InvalidAwb(
                "CPK header @UTF length out of bounds".into(),
            ));
        }

        let mut cpk_utf_buf = vec![0u8; cpk_utf_len];
        reader.read_exact(&mut cpk_utf_buf)?;
        let cpk_rows = parse_utf_table(&cpk_utf_buf)?;
        let row = cpk_rows
            .first()
            .ok_or_else(|| AudioError::InvalidAwb("CPK @UTF table has 0 rows".into()))?;

        let content_offset = utf_get_u64(row, "ContentOffset").unwrap_or(0);
        let itoc_offset = utf_get_u64(row, "ItocOffset")
            .ok_or_else(|| AudioError::InvalidAwb("CPK AWB missing ItocOffset".into()))?;
        let itoc_size = utf_get_u64(row, "ItocSize")
            .ok_or_else(|| AudioError::InvalidAwb("CPK AWB missing ItocSize".into()))?;
        let align = utf_get_u64(row, "Align").unwrap_or(32) as u16;
        let version = utf_get_u64(row, "Version").unwrap_or(7) as u8;

        if itoc_size < 16 || itoc_offset.saturating_add(itoc_size) > file_len {
            return Err(AudioError::InvalidAwb(
                "CPK ITOC chunk out of bounds".into(),
            ));
        }

        reader.seek(SeekFrom::Start(itoc_offset))?;
        let mut itoc_buf = vec![0u8; itoc_size as usize];
        reader.read_exact(&mut itoc_buf)?;
        if &itoc_buf[0..4] != b"ITOC" {
            return Err(AudioError::InvalidAwb(format!(
                "expected ITOC chunk at 0x{itoc_offset:x}, got {:02X?}",
                &itoc_buf[0..4]
            )));
        }

        let itoc_rows = parse_utf_table(&itoc_buf[16..])?;
        let itoc_row = itoc_rows
            .first()
            .ok_or_else(|| AudioError::InvalidAwb("ITOC @UTF table is empty".into()))?;

        let mut raw_items: Vec<(u32, u64)> = Vec::new();
        for key in ["DataL", "DataH"] {
            if let Some(UtfValue::Data(blob)) = itoc_row.get(key) {
                if !blob.is_empty() {
                    let sub_rows = parse_utf_table(blob)?;
                    for sr in sub_rows {
                        let id = utf_get_u64(&sr, "ID").unwrap_or(0) as u32;
                        let sz = utf_get_u64(&sr, "FileSize").unwrap_or(0);
                        raw_items.push((id, sz));
                    }
                }
            }
        }
        raw_items.sort_by_key(|&(id, _)| id);

        let align_u64 = u64::from(align);
        let mut pos = content_offset;
        let mut entries = Vec::with_capacity(raw_items.len());
        for (idx, (cue_id, size)) in raw_items.into_iter().enumerate() {
            if align_u64 > 1 {
                pos = pos.div_ceil(align_u64) * align_u64;
            }
            let end = pos.saturating_add(size);
            if end > file_len {
                return Err(AudioError::InvalidAwb(format!(
                    "CPK AWB entry {idx} (id={cue_id}) [0x{pos:x}..0x{end:x}] exceeds file_len {file_len}"
                )));
            }
            entries.push(AwbEntry {
                index: idx,
                cue_id,
                offset: pos,
                size,
            });
            pos = end;
        }

        Ok(Self {
            reader,
            header: AwbHeader {
                kind: AwbContainerKind::CpkItoc,
                version,
                offset_size: 4,
                id_size: 2,
                alignment: align,
                subkey: 0,
                entry_count: entries.len() as u32,
            },
            entries,
        })
    }

    pub fn header(&self) -> &AwbHeader {
        &self.header
    }

    pub fn entries(&self) -> &[AwbEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn find_by_cue_id(&self, cue_id: u32) -> Option<usize> {
        self.entries.iter().position(|e| e.cue_id == cue_id)
    }

    pub fn read_entry(&mut self, index: usize) -> Result<Vec<u8>> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| AudioError::OutOfBounds(format!("AWB entry index {index}")))?;
        let mut buf = vec![0u8; entry.size as usize];
        self.reader.seek(SeekFrom::Start(entry.offset))?;
        self.reader.read_exact(&mut buf)?;
        Ok(buf)
    }

    pub fn read_entry_prefix(&mut self, index: usize, max_bytes: usize) -> Result<Vec<u8>> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| AudioError::OutOfBounds(format!("AWB entry index {index}")))?;
        let len = (entry.size as usize).min(max_bytes);
        let mut buf = vec![0u8; len];
        self.reader.seek(SeekFrom::Start(entry.offset))?;
        self.reader.read_exact(&mut buf)?;
        Ok(buf)
    }
}

// === Minimal Clean-Room CRI `@UTF` Binary Table Parser (for Gen 2.0 CPK AWB & ACB) ===

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) enum UtfValue {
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

pub(crate) type UtfRow = std::collections::BTreeMap<String, UtfValue>;

pub(crate) fn utf_get_u64(row: &UtfRow, key: &str) -> Option<u64> {
    match row.get(key)? {
        UtfValue::U8(v) => Some(u64::from(*v)),
        UtfValue::U16(v) => Some(u64::from(*v)),
        UtfValue::U32(v) => Some(u64::from(*v)),
        UtfValue::U64(v) => Some(*v),
        UtfValue::I8(v) if *v >= 0 => Some(*v as u64),
        UtfValue::I16(v) if *v >= 0 => Some(*v as u64),
        UtfValue::I32(v) if *v >= 0 => Some(*v as u64),
        UtfValue::I64(v) if *v >= 0 => Some(*v as u64),
        _ => None,
    }
}

pub(crate) fn utf_get_str<'a>(row: &'a UtfRow, key: &str) -> Option<&'a str> {
    match row.get(key)? {
        UtfValue::Str(s) => Some(s.as_str()),
        _ => None,
    }
}

pub(crate) fn utf_get_data<'a>(row: &'a UtfRow, key: &str) -> Option<&'a [u8]> {
    match row.get(key)? {
        UtfValue::Data(d) => Some(d.as_slice()),
        _ => None,
    }
}

fn decrypt_utf_if_needed(raw: &[u8]) -> Result<std::borrow::Cow<'_, [u8]>> {
    if raw.len() < 8 {
        return Err(AudioError::InvalidAwb("@UTF buffer truncated".into()));
    }
    if &raw[0..4] == b"@UTF" {
        return Ok(std::borrow::Cow::Borrowed(raw));
    }
    // Standard CRI @UTF XOR obfuscation (seed 0x655f, mult 0x4115)
    let mut dec = raw.to_vec();
    let mut key: u32 = 0x0000_655F;
    for b in &mut dec {
        *b ^= (key & 0xFF) as u8;
        key = key.wrapping_mul(0x0000_4115);
    }
    if &dec[0..4] == b"@UTF" {
        Ok(std::borrow::Cow::Owned(dec))
    } else {
        Err(AudioError::InvalidAwb(format!(
            "missing @UTF table magic (got {:02X?})",
            &raw[0..4]
        )))
    }
}

pub(crate) fn parse_utf_table(raw: &[u8]) -> Result<Vec<UtfRow>> {
    let buf = decrypt_utf_if_needed(raw)?;
    let table_size = u32::from_be_bytes(buf[4..8].try_into().unwrap()) as usize;
    if 8 + table_size > buf.len() || table_size < 24 {
        return Err(AudioError::InvalidAwb(
            "@UTF table_size out of bounds".into(),
        ));
    }
    let t = &buf[8..8 + table_size];
    let rows_off = u32::from_be_bytes(t[0..4].try_into().unwrap()) as usize;
    let strings_off = u32::from_be_bytes(t[4..8].try_into().unwrap()) as usize;
    let data_off = u32::from_be_bytes(t[8..12].try_into().unwrap()) as usize;
    let num_cols = u16::from_be_bytes(t[16..18].try_into().unwrap()) as usize;
    let row_len = u16::from_be_bytes(t[18..20].try_into().unwrap()) as usize;
    let num_rows = u32::from_be_bytes(t[20..24].try_into().unwrap()) as usize;

    let read_str = |off: usize| -> Result<String> {
        let start = strings_off.saturating_add(off);
        if start >= t.len() {
            return Err(AudioError::InvalidAwb("@UTF string offset OOB".into()));
        }
        let end = t[start..]
            .iter()
            .position(|&b| b == 0)
            .map(|p| start + p)
            .unwrap_or(t.len());
        Ok(String::from_utf8_lossy(&t[start..end]).into_owned())
    };

    let read_val = |pos: &mut usize, ctype: u8| -> Result<UtfValue> {
        let p = *pos;
        let check = |n: usize| -> Result<()> {
            if p + n > t.len() {
                Err(AudioError::InvalidAwb("@UTF field OOB".into()))
            } else {
                Ok(())
            }
        };
        let v = match ctype {
            0 => {
                check(1)?;
                *pos += 1;
                UtfValue::U8(t[p])
            }
            1 => {
                check(1)?;
                *pos += 1;
                UtfValue::I8(t[p] as i8)
            }
            2 => {
                check(2)?;
                *pos += 2;
                UtfValue::U16(u16::from_be_bytes(t[p..p + 2].try_into().unwrap()))
            }
            3 => {
                check(2)?;
                *pos += 2;
                UtfValue::I16(i16::from_be_bytes(t[p..p + 2].try_into().unwrap()))
            }
            4 => {
                check(4)?;
                *pos += 4;
                UtfValue::U32(u32::from_be_bytes(t[p..p + 4].try_into().unwrap()))
            }
            5 => {
                check(4)?;
                *pos += 4;
                UtfValue::I32(i32::from_be_bytes(t[p..p + 4].try_into().unwrap()))
            }
            6 => {
                check(8)?;
                *pos += 8;
                UtfValue::U64(u64::from_be_bytes(t[p..p + 8].try_into().unwrap()))
            }
            7 => {
                check(8)?;
                *pos += 8;
                UtfValue::I64(i64::from_be_bytes(t[p..p + 8].try_into().unwrap()))
            }
            8 => {
                check(4)?;
                *pos += 4;
                UtfValue::F32(f32::from_be_bytes(t[p..p + 4].try_into().unwrap()))
            }
            10 => {
                check(4)?;
                *pos += 4;
                let off = u32::from_be_bytes(t[p..p + 4].try_into().unwrap()) as usize;
                UtfValue::Str(read_str(off)?)
            }
            11 => {
                check(8)?;
                *pos += 8;
                let off = u32::from_be_bytes(t[p..p + 4].try_into().unwrap()) as usize;
                let sz = u32::from_be_bytes(t[p + 4..p + 8].try_into().unwrap()) as usize;
                let ds = data_off.saturating_add(off);
                let de = ds.saturating_add(sz);
                if de > t.len() {
                    return Err(AudioError::InvalidAwb("@UTF data blob OOB".into()));
                }
                UtfValue::Data(t[ds..de].to_vec())
            }
            other => {
                return Err(AudioError::InvalidAwb(format!(
                    "unknown @UTF column type {other}"
                )));
            }
        };
        Ok(v)
    };

    let mut cols = Vec::with_capacity(num_cols);
    let mut pos = 24usize;
    for _ in 0..num_cols {
        if pos + 5 > t.len() {
            return Err(AudioError::InvalidAwb("@UTF column header OOB".into()));
        }
        let flags = t[pos];
        pos += 1;
        let name_off = u32::from_be_bytes(t[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4;
        let name = read_str(name_off)?;
        let storage = flags & 0xF0;
        let ctype = flags & 0x0F;
        let const_val = if storage == 0x30 {
            Some(read_val(&mut pos, ctype)?)
        } else {
            None
        };
        cols.push((name, storage, ctype, const_val));
    }

    let mut rows = Vec::with_capacity(num_rows);
    for r in 0..num_rows {
        let mut rp = rows_off.saturating_add(r.saturating_mul(row_len));
        let mut row = UtfRow::new();
        for (name, storage, ctype, cval) in &cols {
            let val = match *storage {
                0x10 => UtfValue::Null,
                0x30 => cval.clone().unwrap_or(UtfValue::Null),
                0x50 => read_val(&mut rp, *ctype)?,
                _ => UtfValue::Null,
            };
            row.insert(name.clone(), val);
        }
        rows.push(row);
    }

    Ok(rows)
}

/// Builds a valid synthetic CRI `AFS2` (AWB) archive in memory (for unit tests).
pub fn build_synthetic_afs2(items: &[(u16, &[u8])], alignment: u16) -> Vec<u8> {
    let count = items.len();
    let align = usize::from(alignment.max(1));
    let header_len = 16 + count * 2 + (count + 1) * 4;
    let first_start = header_len.div_ceil(align) * align;

    let mut offsets = Vec::with_capacity(count + 1);
    let mut payload = Vec::new();
    let mut cursor = header_len;
    for (_, bytes) in items {
        offsets.push(cursor as u32);
        let aligned = cursor.div_ceil(align) * align;
        while first_start + payload.len() < aligned {
            payload.push(0);
        }
        payload.extend_from_slice(bytes);
        cursor = aligned + bytes.len();
    }
    offsets.push(cursor as u32);

    let mut out = Vec::with_capacity(cursor);
    out.extend_from_slice(b"AFS2");
    out.push(1); // version
    out.push(4); // offset_size
    out.push(2); // id_size
    out.push(0); // reserved
    out.extend_from_slice(&(count as u32).to_le_bytes());
    out.extend_from_slice(&alignment.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // subkey

    for &(cue_id, _) in items {
        out.extend_from_slice(&cue_id.to_le_bytes());
    }
    for off in offsets {
        out.extend_from_slice(&off.to_le_bytes());
    }
    out.resize(first_start, 0);
    out.extend_from_slice(&payload);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn reads_synthetic_afs2_with_alignment() {
        let blob = build_synthetic_afs2(&[(10, b"HCA_ONE"), (42, b"HCA_TWO_DATA")], 32);
        let mut awb = AwbReader::open(Cursor::new(blob)).unwrap();
        assert_eq!(awb.header().kind, AwbContainerKind::Afs2);
        assert_eq!(awb.header().alignment, 32);
        assert_eq!(awb.len(), 2);
        assert_eq!(awb.find_by_cue_id(42), Some(1));
        assert_eq!(awb.read_entry(0).unwrap(), b"HCA_ONE");
        assert_eq!(awb.read_entry(1).unwrap(), b"HCA_TWO_DATA");
    }
}
