use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::awb::{parse_utf_table, utf_get_data, utf_get_str, utf_get_u64, UtfRow};
use crate::error::{AudioError, Result};

/// A single cue entry resolved from a CRI `.acb` `@UTF` cue-name table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AcbCue {
    /// Human-readable cue name (e.g. `"BGM001"`, `"JNT_0000"`).
    pub name: String,
    /// Index into `CueTable`.
    pub cue_index: u32,
    /// Numeric `CueId` from `CueTable`.
    pub cue_id: u32,
    /// Resolved track ID inside the paired `.awb` archive (`StreamAwbId` / `MemoryAwbId` / `Id`).
    pub awb_id: u32,
    /// Optional streaming flag from `WaveformTable` (`1` = streamed from `.awb`, `0` = memory).
    pub streaming: Option<u8>,
    /// Optional sample rate from `WaveformTable`.
    pub sample_rate: Option<u32>,
    /// Optional channel count from `WaveformTable`.
    pub channels: Option<u16>,
    /// Optional total sample count from `WaveformTable`.
    pub num_samples: Option<u32>,
}

/// Parsed cue-name lookup table from an unencrypted CRI `@UTF` `.acb` file.
#[derive(Debug, Clone)]
pub struct AcbCueTable {
    pub version_string: Option<String>,
    cues: Vec<AcbCue>,
    index_by_name: BTreeMap<String, usize>,
    index_by_cue_id: BTreeMap<u32, usize>,
}

impl AcbCueTable {
    /// Parses a CRI `.acb` cue-name table from raw bytes.
    pub fn parse(data: &[u8]) -> Result<Self> {
        let header_rows = parse_utf_table(data)
            .map_err(|e| AudioError::InvalidAcb(format!("header @UTF parse failed: {e}")))?;
        let header = header_rows
            .first()
            .ok_or_else(|| AudioError::InvalidAcb("ACB header @UTF table is empty".into()))?;

        let version_string = utf_get_str(header, "VersionString")
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let parse_sub = |key: &str| -> Result<Vec<UtfRow>> {
            match utf_get_data(header, key) {
                Some(blob) if !blob.is_empty() => parse_utf_table(blob)
                    .map_err(|e| AudioError::InvalidAcb(format!("{key} @UTF parse failed: {e}"))),
                _ => Ok(Vec::new()),
            }
        };

        let cue_names = parse_sub("CueNameTable")?;
        let cue_table = parse_sub("CueTable")?;
        let synth_table = parse_sub("SynthTable")?;
        let waveform_table = parse_sub("WaveformTable")?;

        let mut cues = Vec::with_capacity(cue_names.len());
        let mut index_by_name = BTreeMap::new();
        let mut index_by_cue_id = BTreeMap::new();

        for row in &cue_names {
            let name = utf_get_str(row, "CueName").unwrap_or("").to_string();
            let cue_index = utf_get_u64(row, "CueIndex").unwrap_or(0) as u32;

            let cue_row = cue_table.get(cue_index as usize);
            let cue_id = cue_row
                .and_then(|r| utf_get_u64(r, "CueId"))
                .unwrap_or(u64::from(cue_index)) as u32;

            let wf_row = resolve_waveform_row(cue_row, &synth_table, &waveform_table);

            let awb_id = wf_row
                .and_then(|r| {
                    let streaming = utf_get_u64(r, "Streaming").unwrap_or(1);
                    if streaming == 0 {
                        utf_get_u64(r, "MemoryAwbId")
                            .or_else(|| utf_get_u64(r, "Id"))
                            .or_else(|| utf_get_u64(r, "StreamAwbId"))
                    } else {
                        utf_get_u64(r, "StreamAwbId")
                            .or_else(|| utf_get_u64(r, "Id"))
                            .or_else(|| utf_get_u64(r, "MemoryAwbId"))
                    }
                })
                .unwrap_or(u64::from(cue_id)) as u32;

            let streaming = wf_row
                .and_then(|r| utf_get_u64(r, "Streaming"))
                .map(|v| v as u8);
            let sample_rate = wf_row
                .and_then(|r| utf_get_u64(r, "SamplingRate"))
                .map(|v| v as u32);
            let channels = wf_row
                .and_then(|r| utf_get_u64(r, "NumChannels"))
                .map(|v| v as u16);
            let num_samples = wf_row
                .and_then(|r| utf_get_u64(r, "NumSamples"))
                .map(|v| v as u32);

            let idx = cues.len();
            index_by_name.insert(name.to_ascii_lowercase(), idx);
            index_by_cue_id.insert(cue_id, idx);
            cues.push(AcbCue {
                name,
                cue_index,
                cue_id,
                awb_id,
                streaming,
                sample_rate,
                channels,
                num_samples,
            });
        }

        Ok(Self {
            version_string,
            cues,
            index_by_name,
            index_by_cue_id,
        })
    }

    pub fn cues(&self) -> &[AcbCue] {
        &self.cues
    }

    pub fn len(&self) -> usize {
        self.cues.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cues.is_empty()
    }

    /// Looks up a cue by name (case-insensitive).
    pub fn find_by_name(&self, name: &str) -> Option<&AcbCue> {
        self.index_by_name
            .get(&name.to_ascii_lowercase())
            .map(|&idx| &self.cues[idx])
    }

    /// Looks up a cue by numeric `CueId`.
    pub fn find_by_cue_id(&self, cue_id: u32) -> Option<&AcbCue> {
        self.index_by_cue_id
            .get(&cue_id)
            .map(|&idx| &self.cues[idx])
    }

    /// Resolves a cue name directly to its `.awb` track ID.
    pub fn awb_id_for_name(&self, name: &str) -> Option<u32> {
        self.find_by_name(name).map(|c| c.awb_id)
    }
}

fn resolve_waveform_row<'a>(
    cue_row: Option<&'a UtfRow>,
    synth_table: &'a [UtfRow],
    waveform_table: &'a [UtfRow],
) -> Option<&'a UtfRow> {
    let cue = cue_row?;
    let ref_type = utf_get_u64(cue, "ReferenceType").unwrap_or(1);
    let ref_idx = utf_get_u64(cue, "ReferenceIndex")? as usize;

    match ref_type {
        // Direct WaveformTable reference (used by Anohana BGM.acb & VOICE.acb).
        1 => waveform_table.get(ref_idx),
        // SynthTable reference: `ReferenceItems` contains `(u16be type, u16be index)` pairs.
        2 => {
            let synth = synth_table.get(ref_idx)?;
            let items = utf_get_data(synth, "ReferenceItems")?;
            if items.len() >= 4 {
                let item_type = u16::from_be_bytes([items[0], items[1]]);
                let item_idx = u16::from_be_bytes([items[2], items[3]]) as usize;
                if item_type == 1 {
                    return waveform_table.get(item_idx);
                }
            }
            waveform_table.get(ref_idx)
        }
        _ => waveform_table.get(ref_idx),
    }
}

/// Builds a synthetic unencrypted CRI `@UTF` `.acb` cue table in memory (for unit tests).
pub fn build_synthetic_acb(items: &[(&str, u32)]) -> Vec<u8> {
    let cue_name_utf = encode_utf_cue_names(items);
    let cue_table_utf = encode_utf_cues(items.len());
    let waveform_utf = encode_utf_waveforms(items);
    encode_utf_acb_header(&cue_name_utf, &cue_table_utf, &waveform_utf)
}

struct UtfTableParts {
    num_rows: usize,
    col_hdrs: Vec<u8>,
    rows_buf: Vec<u8>,
    strings: Vec<u8>,
    data_blob: Vec<u8>,
    num_cols: u16,
    row_len: u16,
    name_off: u32,
}

fn finish_utf(table: UtfTableParts) -> Vec<u8> {
    let UtfTableParts {
        num_rows,
        col_hdrs,
        rows_buf,
        strings,
        data_blob,
        num_cols,
        row_len,
        name_off,
    } = table;
    let rows_off = 24 + col_hdrs.len();
    let strings_off = rows_off + rows_buf.len();
    let data_off = strings_off + strings.len();
    let table_size = data_off + data_blob.len();

    let mut out = Vec::with_capacity(8 + table_size);
    out.extend_from_slice(b"@UTF");
    out.extend_from_slice(&(table_size as u32).to_be_bytes());
    out.extend_from_slice(&(rows_off as u32).to_be_bytes());
    out.extend_from_slice(&(strings_off as u32).to_be_bytes());
    out.extend_from_slice(&(data_off as u32).to_be_bytes());
    out.extend_from_slice(&name_off.to_be_bytes());
    out.extend_from_slice(&num_cols.to_be_bytes());
    out.extend_from_slice(&row_len.to_be_bytes());
    out.extend_from_slice(&(num_rows as u32).to_be_bytes());
    out.extend_from_slice(&col_hdrs);
    out.extend_from_slice(&rows_buf);
    out.extend_from_slice(&strings);
    out.extend_from_slice(&data_blob);
    out
}

fn push_str(buf: &mut Vec<u8>, s: &str) -> u32 {
    let off = buf.len() as u32;
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
    off
}

fn encode_utf_cue_names(items: &[(&str, u32)]) -> Vec<u8> {
    let mut strings = Vec::new();
    let name_off = push_str(&mut strings, "CueName");
    let c0 = push_str(&mut strings, "CueName");
    let c1 = push_str(&mut strings, "CueIndex");

    let mut col_hdrs = Vec::new();
    col_hdrs.push(0x5A);
    col_hdrs.extend_from_slice(&c0.to_be_bytes());
    col_hdrs.push(0x52);
    col_hdrs.extend_from_slice(&c1.to_be_bytes());

    let mut rows = Vec::with_capacity(items.len() * 6);
    for (i, (cname, _)) in items.iter().enumerate() {
        let off = push_str(&mut strings, cname);
        rows.extend_from_slice(&off.to_be_bytes());
        rows.extend_from_slice(&(i as u16).to_be_bytes());
    }
    finish_utf(UtfTableParts {
        num_rows: items.len(),
        col_hdrs,
        rows_buf: rows,
        strings,
        data_blob: Vec::new(),
        num_cols: 2,
        row_len: 6,
        name_off,
    })
}

fn encode_utf_cues(count: usize) -> Vec<u8> {
    let mut strings = Vec::new();
    let name_off = push_str(&mut strings, "Cue");
    let c0 = push_str(&mut strings, "CueId");
    let c1 = push_str(&mut strings, "ReferenceType");
    let c2 = push_str(&mut strings, "ReferenceIndex");

    let mut col_hdrs = Vec::new();
    col_hdrs.push(0x54);
    col_hdrs.extend_from_slice(&c0.to_be_bytes());
    col_hdrs.push(0x30);
    col_hdrs.extend_from_slice(&c1.to_be_bytes());
    col_hdrs.push(1);
    col_hdrs.push(0x52);
    col_hdrs.extend_from_slice(&c2.to_be_bytes());

    let mut rows = Vec::with_capacity(count * 6);
    for i in 0..count {
        rows.extend_from_slice(&(i as u32).to_be_bytes());
        rows.extend_from_slice(&(i as u16).to_be_bytes());
    }
    finish_utf(UtfTableParts {
        num_rows: count,
        col_hdrs,
        rows_buf: rows,
        strings,
        data_blob: Vec::new(),
        num_cols: 3,
        row_len: 6,
        name_off,
    })
}

fn encode_utf_waveforms(items: &[(&str, u32)]) -> Vec<u8> {
    let mut strings = Vec::new();
    let name_off = push_str(&mut strings, "Waveform");
    let c0 = push_str(&mut strings, "Id");
    let c1 = push_str(&mut strings, "Streaming");
    let c2 = push_str(&mut strings, "SamplingRate");
    let c3 = push_str(&mut strings, "NumChannels");

    let mut col_hdrs = Vec::new();
    col_hdrs.push(0x52);
    col_hdrs.extend_from_slice(&c0.to_be_bytes());
    col_hdrs.push(0x30);
    col_hdrs.extend_from_slice(&c1.to_be_bytes());
    col_hdrs.push(1);
    col_hdrs.push(0x32);
    col_hdrs.extend_from_slice(&c2.to_be_bytes());
    col_hdrs.extend_from_slice(&22050u16.to_be_bytes());
    col_hdrs.push(0x30);
    col_hdrs.extend_from_slice(&c3.to_be_bytes());
    col_hdrs.push(2);

    let mut rows = Vec::with_capacity(items.len() * 2);
    for &(_, awb_id) in items {
        rows.extend_from_slice(&(awb_id as u16).to_be_bytes());
    }
    finish_utf(UtfTableParts {
        num_rows: items.len(),
        col_hdrs,
        rows_buf: rows,
        strings,
        data_blob: Vec::new(),
        num_cols: 4,
        row_len: 2,
        name_off,
    })
}

fn encode_utf_acb_header(cue_names: &[u8], cues: &[u8], waveforms: &[u8]) -> Vec<u8> {
    let mut strings = Vec::new();
    let mut data_blob = Vec::new();
    let name_off = push_str(&mut strings, "Header");
    let ver_off = push_str(&mut strings, "PSP Ver.1.03.00");

    let c_ver = push_str(&mut strings, "VersionString");
    let c_cn = push_str(&mut strings, "CueNameTable");
    let c_ct = push_str(&mut strings, "CueTable");
    let c_wf = push_str(&mut strings, "WaveformTable");

    let mut col_hdrs = Vec::new();
    col_hdrs.push(0x3A);
    col_hdrs.extend_from_slice(&c_ver.to_be_bytes());
    col_hdrs.extend_from_slice(&ver_off.to_be_bytes());

    for (coff, blob) in [(c_cn, cue_names), (c_ct, cues), (c_wf, waveforms)] {
        let doff = data_blob.len() as u32;
        data_blob.extend_from_slice(blob);
        col_hdrs.push(0x3B);
        col_hdrs.extend_from_slice(&coff.to_be_bytes());
        col_hdrs.extend_from_slice(&doff.to_be_bytes());
        col_hdrs.extend_from_slice(&(blob.len() as u32).to_be_bytes());
    }

    finish_utf(UtfTableParts {
        num_rows: 1,
        col_hdrs,
        rows_buf: Vec::new(),
        strings,
        data_blob,
        num_cols: 4,
        row_len: 0,
        name_off,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_acb_cue_table() {
        let acb_bytes = build_synthetic_acb(&[("BGM001", 0), ("BGM002", 5), ("JNT_0000", 12)]);
        let table = AcbCueTable::parse(&acb_bytes).unwrap();
        assert_eq!(table.version_string.as_deref(), Some("PSP Ver.1.03.00"));
        assert_eq!(table.len(), 3);
        assert_eq!(table.awb_id_for_name("bgm002"), Some(5));
        let jnt = table.find_by_name("JNT_0000").unwrap();
        assert_eq!(jnt.awb_id, 12);
        assert_eq!(jnt.sample_rate, Some(22050));
        assert_eq!(jnt.channels, Some(2));
        assert_eq!(jnt.streaming, Some(1));
        assert_eq!(table.find_by_cue_id(1).unwrap().name, "BGM002");
    }
}
