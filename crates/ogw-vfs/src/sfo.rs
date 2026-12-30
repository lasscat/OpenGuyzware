use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};

/// Parsed fields from `/UMD_DATA.BIN`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UmdData {
    pub disc_id: String,
    pub hash: String,
    pub version: String,
    pub category: String,
}

impl UmdData {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let text = String::from_utf8_lossy(data);
        let trimmed = text.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
        let parts: Vec<&str> = trimmed.split('|').collect();
        if parts.len() < 4 {
            return Err(VfsError::InvalidIso(format!(
                "unexpected UMD_DATA.BIN format: {trimmed:?}"
            )));
        }
        Ok(Self {
            disc_id: parts[0].trim().to_string(),
            hash: parts[1].trim().to_string(),
            version: parts[2].trim().to_string(),
            category: parts[3].trim().to_string(),
        })
    }
}

/// Value stored inside Sony's `PARAM.SFO` key-value table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum SfoValue {
    String(String),
    Int(u32),
    Bytes(Vec<u8>),
}

/// Parsed Sony PSP `PARAM.SFO` metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParamSfo {
    pub version: u32,
    pub entries: BTreeMap<String, SfoValue>,
}

impl ParamSfo {
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 20 || &data[0..4] != b"\x00PSF" {
            return Err(VfsError::InvalidSfo("missing \\0PSF magic".into()));
        }

        let version = u32::from_le_bytes(data[4..8].try_into().unwrap());
        let key_table_start = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
        let data_table_start = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
        let entry_count = u32::from_le_bytes(data[16..20].try_into().unwrap()) as usize;

        let index_end = 20usize
            .checked_add(
                entry_count
                    .checked_mul(16)
                    .ok_or_else(|| VfsError::InvalidSfo("entry_count overflow".into()))?,
            )
            .ok_or_else(|| VfsError::InvalidSfo("index_end overflow".into()))?;
        if index_end > data.len() || key_table_start > data.len() || data_table_start > data.len() {
            return Err(VfsError::InvalidSfo(
                "SFO table offsets out of bounds".into(),
            ));
        }

        let mut entries = BTreeMap::new();
        for i in 0..entry_count {
            let base = 20 + i * 16;
            let key_off = u16::from_le_bytes(data[base..base + 2].try_into().unwrap()) as usize;
            let data_fmt = u16::from_le_bytes(data[base + 2..base + 4].try_into().unwrap());
            let data_len =
                u32::from_le_bytes(data[base + 4..base + 8].try_into().unwrap()) as usize;
            let data_off =
                u32::from_le_bytes(data[base + 12..base + 16].try_into().unwrap()) as usize;

            let k_start = key_table_start + key_off;
            if k_start >= data.len() {
                return Err(VfsError::InvalidSfo("SFO key offset out of bounds".into()));
            }
            let k_end = data[k_start..]
                .iter()
                .position(|&b| b == 0)
                .map(|p| k_start + p)
                .unwrap_or(data.len());
            let key = String::from_utf8_lossy(&data[k_start..k_end]).into_owned();

            let d_start = data_table_start + data_off;
            let d_end = d_start.saturating_add(data_len);
            if d_end > data.len() {
                return Err(VfsError::InvalidSfo(format!(
                    "SFO data for key {key:?} out of bounds"
                )));
            }

            let val = match data_fmt {
                0x0404 if data_len >= 4 => SfoValue::Int(u32::from_le_bytes(
                    data[d_start..d_start + 4].try_into().unwrap(),
                )),
                0x0204 => {
                    let s = String::from_utf8_lossy(&data[d_start..d_end])
                        .trim_end_matches('\0')
                        .to_string();
                    SfoValue::String(s)
                }
                0x0004 => {
                    let raw = &data[d_start..d_end];
                    let trimmed = match raw.iter().rposition(|&b| b != 0) {
                        Some(last) => &raw[..=last],
                        None => &[],
                    };
                    let is_clean_text = trimmed
                        .iter()
                        .all(|&b| b >= 0x20 || matches!(b, b'\t' | b'\n' | b'\r'));
                    if is_clean_text {
                        if let Ok(s) = std::str::from_utf8(trimmed) {
                            SfoValue::String(s.to_string())
                        } else {
                            SfoValue::Bytes(raw.to_vec())
                        }
                    } else {
                        SfoValue::Bytes(raw.to_vec())
                    }
                }
                _ => {
                    let s = String::from_utf8_lossy(&data[d_start..d_end])
                        .trim_end_matches('\0')
                        .to_string();
                    SfoValue::String(s)
                }
            };
            entries.insert(key, val);
        }

        Ok(Self { version, entries })
    }

    /// Serializes this metadata table into a valid `\x00PSF` binary `PARAM.SFO`.
    ///
    /// Keys are emitted in sorted order (via `BTreeMap`) with 4-byte aligned key and data
    /// table entries, using format codes `0x0204` (`String`), `0x0404` (`Int`), and
    /// `0x0004` (`Bytes`).
    pub fn to_bytes(&self) -> Vec<u8> {
        let entry_count = self.entries.len();
        let key_table_start = 20usize + entry_count * 16;

        let mut key_table = Vec::new();
        let mut data_table = Vec::new();
        let mut index = Vec::with_capacity(entry_count * 16);

        for (key, value) in &self.entries {
            let key_off = u16::try_from(key_table.len()).expect("SFO key table exceeds u16::MAX");
            key_table.extend_from_slice(key.as_bytes());
            key_table.push(0);

            let (data_fmt, data_len, payload_len) = match value {
                SfoValue::String(s) => {
                    let bytes = s.as_bytes();
                    let len = bytes.len() + 1;
                    let max_len = align_up_4(len);
                    (0x0204u16, len, max_len)
                }
                SfoValue::Int(_) => (0x0404u16, 4usize, 4usize),
                SfoValue::Bytes(b) => {
                    let len = b.len();
                    let max_len = align_up_4(len);
                    (0x0004u16, len, max_len)
                }
            };

            let data_off = u32::try_from(data_table.len()).expect("SFO data table exceeds u32");
            let data_len_u32 = u32::try_from(data_len).expect("SFO value length exceeds u32");
            let data_max_u32 = u32::try_from(payload_len).expect("SFO max length exceeds u32");

            match value {
                SfoValue::String(s) => {
                    data_table.extend_from_slice(s.as_bytes());
                    data_table.push(0);
                }
                SfoValue::Int(v) => {
                    data_table.extend_from_slice(&v.to_le_bytes());
                }
                SfoValue::Bytes(b) => {
                    data_table.extend_from_slice(b);
                }
            }
            data_table.resize(data_table.len() + (payload_len - data_len), 0);

            index.extend_from_slice(&key_off.to_le_bytes());
            index.extend_from_slice(&data_fmt.to_le_bytes());
            index.extend_from_slice(&data_len_u32.to_le_bytes());
            index.extend_from_slice(&data_max_u32.to_le_bytes());
            index.extend_from_slice(&data_off.to_le_bytes());
        }

        let padded_key_len = align_up_4(key_table.len());
        key_table.resize(padded_key_len, 0);

        let key_table_start_u32 =
            u32::try_from(key_table_start).expect("SFO key table start exceeds u32");
        let data_table_start_u32 = u32::try_from(key_table_start + key_table.len())
            .expect("SFO data table start exceeds u32");
        let entry_count_u32 = u32::try_from(entry_count).expect("SFO entry count exceeds u32");

        let mut out = Vec::with_capacity(key_table_start + key_table.len() + data_table.len());
        out.extend_from_slice(b"\x00PSF");
        out.extend_from_slice(&self.version.to_le_bytes());
        out.extend_from_slice(&key_table_start_u32.to_le_bytes());
        out.extend_from_slice(&data_table_start_u32.to_le_bytes());
        out.extend_from_slice(&entry_count_u32.to_le_bytes());
        out.extend_from_slice(&index);
        out.extend_from_slice(&key_table);
        out.extend_from_slice(&data_table);
        out
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        match self.entries.get(key) {
            Some(SfoValue::String(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn get_u32(&self, key: &str) -> Option<u32> {
        match self.entries.get(key) {
            Some(SfoValue::Int(v)) => Some(*v),
            _ => None,
        }
    }

    /// Returns raw bytes for `SfoValue::Bytes` or UTF-8 bytes for `SfoValue::String`.
    ///
    /// Returning both lets callers inspect `0x0004` fields such as `SAVEDATA_PARAMS`
    /// consistently whether their contents decoded as text or raw binary.
    pub fn get_bytes(&self, key: &str) -> Option<&[u8]> {
        match self.entries.get(key) {
            Some(SfoValue::Bytes(b)) => Some(b.as_slice()),
            Some(SfoValue::String(s)) => Some(s.as_bytes()),
            _ => None,
        }
    }

    pub fn disc_id(&self) -> Option<&str> {
        self.get_str("DISC_ID").or_else(|| self.get_str("TITLE_ID"))
    }

    pub fn title_id(&self) -> Option<&str> {
        self.get_str("TITLE_ID")
    }

    pub fn title(&self) -> Option<&str> {
        self.get_str("TITLE")
    }

    pub fn category(&self) -> Option<&str> {
        self.get_str("CATEGORY")
    }

    pub fn sub_title(&self) -> Option<&str> {
        self.get_str("SUB_TITLE")
    }

    pub fn detail(&self) -> Option<&str> {
        self.get_str("DETAIL")
    }

    pub fn savedata_title(&self) -> Option<&str> {
        self.get_str("SAVEDATA_TITLE").or_else(|| self.sub_title())
    }

    pub fn savedata_detail(&self) -> Option<&str> {
        self.get_str("SAVEDATA_DETAIL").or_else(|| self.detail())
    }

    pub fn savedata_directory(&self) -> Option<&str> {
        self.get_str("SAVEDATA_DIRECTORY")
    }

    pub fn savedata_list_param(&self) -> Option<&str> {
        self.get_str("SAVEDATA_LIST_PARAM")
    }

    pub fn disc_version(&self) -> Option<&str> {
        self.get_str("DISC_VERSION")
    }

    pub fn disc_number(&self) -> Option<u32> {
        self.get_u32("DISC_NUMBER")
    }

    pub fn disc_total(&self) -> Option<u32> {
        self.get_u32("DISC_TOTAL")
    }
}

fn align_up_4(n: usize) -> usize {
    (n + 3) & !3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_umd_data() {
        let raw = b"ULJS-00358|0A9F105BF7185E5F|0001|G             |";
        let umd = UmdData::parse(raw).unwrap();
        assert_eq!(umd.disc_id, "ULJS-00358");
        assert_eq!(umd.version, "0001");
        assert_eq!(umd.category, "G");
    }

    #[test]
    fn parses_synthetic_param_sfo() {
        // Construct a minimal valid PARAM.SFO with DISC_ID and DISC_NUMBER
        let mut buf = Vec::new();
        buf.extend_from_slice(b"\x00PSF");
        buf.extend_from_slice(&0x0000_0101u32.to_le_bytes());
        let key_start = 20u32 + 2 * 16; // 52
        let keys = b"DISC_ID\0DISC_NUMBER\0"; // 20 bytes -> align to 4 => 20 bytes
        let data_start = key_start + keys.len() as u32; // 72
        buf.extend_from_slice(&key_start.to_le_bytes());
        buf.extend_from_slice(&data_start.to_le_bytes());
        buf.extend_from_slice(&2u32.to_le_bytes());

        // Entry 0: DISC_ID (string, 10 bytes)
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0x0204u16.to_le_bytes());
        buf.extend_from_slice(&10u32.to_le_bytes());
        buf.extend_from_slice(&12u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());

        // Entry 1: DISC_NUMBER (u32 = 1)
        buf.extend_from_slice(&8u16.to_le_bytes());
        buf.extend_from_slice(&0x0404u16.to_le_bytes());
        buf.extend_from_slice(&4u32.to_le_bytes());
        buf.extend_from_slice(&4u32.to_le_bytes());
        buf.extend_from_slice(&12u32.to_le_bytes());

        buf.extend_from_slice(keys);
        buf.extend_from_slice(b"ULJS00358\0\0\0");
        buf.extend_from_slice(&1u32.to_le_bytes());

        let sfo = ParamSfo::parse(&buf).unwrap();
        assert_eq!(sfo.disc_id(), Some("ULJS00358"));
        assert_eq!(sfo.disc_number(), Some(1));
    }

    #[test]
    fn parses_ps3_title_id_fallback() {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"\x00PSF");
        buf.extend_from_slice(&0x0000_0101u32.to_le_bytes());
        let key_start = 20u32 + 16;
        let keys = b"TITLE_ID\0\0\0\0";
        let data_start = key_start + keys.len() as u32;
        buf.extend_from_slice(&key_start.to_le_bytes());
        buf.extend_from_slice(&data_start.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());

        // Entry 0: TITLE_ID (string, 10 bytes)
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0x0204u16.to_le_bytes());
        buf.extend_from_slice(&10u32.to_le_bytes());
        buf.extend_from_slice(&12u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());

        buf.extend_from_slice(keys);
        buf.extend_from_slice(b"BLJS10238\0\0\0");

        let sfo = ParamSfo::parse(&buf).unwrap();
        assert_eq!(sfo.title_id(), Some("BLJS10238"));
        assert_eq!(sfo.disc_id(), Some("BLJS10238"));
    }

    #[test]
    fn round_trips_strings_ints_and_raw_bytes() {
        let mut entries = BTreeMap::new();
        entries.insert("CATEGORY".into(), SfoValue::String("MS".into()));
        entries.insert("DISC_NUMBER".into(), SfoValue::Int(2));
        entries.insert("TITLE".into(), SfoValue::String("Example Novel".into()));
        entries.insert(
            "SAVEDATA_TITLE".into(),
            SfoValue::String("Chapter 3\nMorning".into()),
        );
        entries.insert(
            "SAVEDATA_DETAIL".into(),
            SfoValue::String("Slot 01\tAuto".into()),
        );
        entries.insert(
            "SAVEDATA_DIRECTORY".into(),
            SfoValue::String("ULJS00358DATA00".into()),
        );
        entries.insert(
            "SAVEDATA_LIST_PARAM".into(),
            SfoValue::String("00001".into()),
        );
        let raw_params = vec![0x00, 0x01, 0x02, 0x80, 0xFF, 0x00, 0x00, 0x00];
        entries.insert(
            "SAVEDATA_PARAMS".into(),
            SfoValue::Bytes(raw_params.clone()),
        );

        let sfo = ParamSfo {
            version: 0x0000_0101,
            entries,
        };
        let encoded = sfo.to_bytes();
        assert_eq!(&encoded[0..4], b"\x00PSF");
        let data_table_start = u32::from_le_bytes(encoded[12..16].try_into().unwrap());
        assert_eq!(data_table_start % 4, 0);

        let parsed = ParamSfo::parse(&encoded).unwrap();
        assert_eq!(parsed.version, sfo.version);
        assert_eq!(parsed.entries, sfo.entries);
        assert_eq!(parsed.category(), Some("MS"));
        assert_eq!(parsed.disc_number(), Some(2));
        assert_eq!(parsed.savedata_title(), Some("Chapter 3\nMorning"));
        assert_eq!(parsed.savedata_detail(), Some("Slot 01\tAuto"));
        assert_eq!(parsed.savedata_directory(), Some("ULJS00358DATA00"));
        assert_eq!(parsed.savedata_list_param(), Some("00001"));
        assert_eq!(
            parsed.get_bytes("SAVEDATA_PARAMS"),
            Some(raw_params.as_slice())
        );
        assert_eq!(parsed.get_bytes("CATEGORY"), Some(b"MS".as_slice()));
        assert_eq!(parsed.get_bytes("DISC_NUMBER"), None);
    }

    #[test]
    fn savedata_getters_fallback_and_0004_text_compat() {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"\x00PSF");
        buf.extend_from_slice(&0x0000_0101u32.to_le_bytes());
        let key_start = 20u32 + 3 * 16;
        let keys = b"DETAIL\0SAVEDATA_FILE_LIST\0SUB_TITLE\0";
        let data_start = key_start + keys.len() as u32;
        buf.extend_from_slice(&key_start.to_le_bytes());
        buf.extend_from_slice(&data_start.to_le_bytes());
        buf.extend_from_slice(&3u32.to_le_bytes());

        // DETAIL (0x0204)
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0x0204u16.to_le_bytes());
        buf.extend_from_slice(&8u32.to_le_bytes());
        buf.extend_from_slice(&8u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());

        // SAVEDATA_FILE_LIST (0x0004 containing clean UTF-8 text + trailing NULs)
        buf.extend_from_slice(&7u16.to_le_bytes());
        buf.extend_from_slice(&0x0004u16.to_le_bytes());
        buf.extend_from_slice(&12u32.to_le_bytes());
        buf.extend_from_slice(&12u32.to_le_bytes());
        buf.extend_from_slice(&8u32.to_le_bytes());

        // SUB_TITLE (0x0204)
        buf.extend_from_slice(&26u16.to_le_bytes());
        buf.extend_from_slice(&0x0204u16.to_le_bytes());
        buf.extend_from_slice(&8u32.to_le_bytes());
        buf.extend_from_slice(&8u32.to_le_bytes());
        buf.extend_from_slice(&20u32.to_le_bytes());

        buf.extend_from_slice(keys);
        buf.extend_from_slice(b"Details\0");
        buf.extend_from_slice(b"DATA.BIN\0\0\0\0");
        buf.extend_from_slice(b"Chapter\0");

        let sfo = ParamSfo::parse(&buf).unwrap();
        assert_eq!(sfo.sub_title(), Some("Chapter"));
        assert_eq!(sfo.detail(), Some("Details"));
        assert_eq!(sfo.savedata_title(), Some("Chapter"));
        assert_eq!(sfo.savedata_detail(), Some("Details"));
        assert_eq!(
            sfo.entries.get("SAVEDATA_FILE_LIST"),
            Some(&SfoValue::String("DATA.BIN".into()))
        );
        assert_eq!(
            sfo.get_bytes("SAVEDATA_FILE_LIST"),
            Some(b"DATA.BIN".as_slice())
        );
    }

    #[test]
    fn format_0004_preserves_invalid_utf8_and_control_bytes() {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"\x00PSF");
        buf.extend_from_slice(&0x0000_0101u32.to_le_bytes());
        let key_start = 20u32 + 2 * 16;
        let keys = b"BAD_UTF8\0CTRL\0\0\0";
        let data_start = key_start + keys.len() as u32;
        buf.extend_from_slice(&key_start.to_le_bytes());
        buf.extend_from_slice(&data_start.to_le_bytes());
        buf.extend_from_slice(&2u32.to_le_bytes());

        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0x0004u16.to_le_bytes());
        buf.extend_from_slice(&4u32.to_le_bytes());
        buf.extend_from_slice(&4u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());

        buf.extend_from_slice(&9u16.to_le_bytes());
        buf.extend_from_slice(&0x0004u16.to_le_bytes());
        buf.extend_from_slice(&6u32.to_le_bytes());
        buf.extend_from_slice(&8u32.to_le_bytes());
        buf.extend_from_slice(&4u32.to_le_bytes());

        buf.extend_from_slice(keys);
        buf.extend_from_slice(&[0xC3, 0x28, 0x00, 0x00]);
        buf.extend_from_slice(&[b'A', 0x00, b'B', 0x07, 0x00, 0x00, 0x00, 0x00]);

        let sfo = ParamSfo::parse(&buf).unwrap();
        assert_eq!(
            sfo.entries.get("BAD_UTF8"),
            Some(&SfoValue::Bytes(vec![0xC3, 0x28, 0x00, 0x00]))
        );
        assert_eq!(
            sfo.entries.get("CTRL"),
            Some(&SfoValue::Bytes(vec![b'A', 0x00, b'B', 0x07, 0x00, 0x00]))
        );
    }
}
