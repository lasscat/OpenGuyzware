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
                0x0004 | 0x0204 => {
                    let s = String::from_utf8_lossy(&data[d_start..d_end])
                        .trim_end_matches('\0')
                        .to_string();
                    SfoValue::String(s)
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

    pub fn disc_id(&self) -> Option<&str> {
        self.get_str("DISC_ID").or_else(|| self.get_str("TITLE_ID"))
    }

    pub fn title_id(&self) -> Option<&str> {
        self.get_str("TITLE_ID")
    }

    pub fn title(&self) -> Option<&str> {
        self.get_str("TITLE")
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
}
