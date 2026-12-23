use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ScriptError {
    #[error("invalid table format ({table}): {reason}")]
    InvalidTable { table: &'static str, reason: String },
}

pub type Result<T> = std::result::Result<T, ScriptError>;

/// Parsed `first.dat/script/zz1.tmp` (`4 + count * 4` bytes).
/// Empirically verified: `entries.len()` equals the exact `.obj.gz` script count on disc.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Zz1Table {
    pub entries: Vec<u32>,
}

impl Zz1Table {
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 4 {
            return Err(ScriptError::InvalidTable {
                table: "zz1.tmp",
                reason: "shorter than 4-byte count header".into(),
            });
        }
        let count = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
        let expected = 4usize.checked_add(count.saturating_mul(4)).ok_or_else(|| {
            ScriptError::InvalidTable {
                table: "zz1.tmp",
                reason: "size overflow".into(),
            }
        })?;
        if data.len() != expected {
            return Err(ScriptError::InvalidTable {
                table: "zz1.tmp",
                reason: format!(
                    "expected {expected} bytes for {count} entries, got {}",
                    data.len()
                ),
            });
        }
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let off = 4 + i * 4;
            entries.push(u32::from_le_bytes(data[off..off + 4].try_into().unwrap()));
        }
        Ok(Self { entries })
    }
}

/// Parsed `first.dat/script/zz2.tmp` (`4 + count * 12` bytes).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Zz2Table {
    pub records: Vec<[u32; 3]>,
}

impl Zz2Table {
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 4 {
            return Err(ScriptError::InvalidTable {
                table: "zz2.tmp",
                reason: "shorter than 4-byte count header".into(),
            });
        }
        let count = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
        let expected = 4usize
            .checked_add(count.saturating_mul(12))
            .ok_or_else(|| ScriptError::InvalidTable {
                table: "zz2.tmp",
                reason: "size overflow".into(),
            })?;
        if data.len() != expected {
            return Err(ScriptError::InvalidTable {
                table: "zz2.tmp",
                reason: format!(
                    "expected {expected} bytes for {count} records, got {}",
                    data.len()
                ),
            });
        }
        let mut records = Vec::with_capacity(count);
        for i in 0..count {
            let off = 4 + i * 12;
            records.push([
                u32::from_le_bytes(data[off..off + 4].try_into().unwrap()),
                u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap()),
                u32::from_le_bytes(data[off + 8..off + 12].try_into().unwrap()),
            ]);
        }
        Ok(Self { records })
    }
}

/// Parsed `first.dat/script/zz3.tmp` (`4 + count * 8` bytes).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Zz3Table {
    pub records: Vec<(u32, u32)>,
}

impl Zz3Table {
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 4 {
            return Err(ScriptError::InvalidTable {
                table: "zz3.tmp",
                reason: "shorter than 4-byte count header".into(),
            });
        }
        let count = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
        let expected = 4usize.checked_add(count.saturating_mul(8)).ok_or_else(|| {
            ScriptError::InvalidTable {
                table: "zz3.tmp",
                reason: "size overflow".into(),
            }
        })?;
        if data.len() != expected {
            return Err(ScriptError::InvalidTable {
                table: "zz3.tmp",
                reason: format!(
                    "expected {expected} bytes for {count} records, got {}",
                    data.len()
                ),
            });
        }
        let mut records = Vec::with_capacity(count);
        for i in 0..count {
            let off = 4 + i * 8;
            records.push((
                u32::from_le_bytes(data[off..off + 4].try_into().unwrap()),
                u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap()),
            ));
        }
        Ok(Self { records })
    }
}

/// Summary of `zz1/zz2/zz3` table dimensions (safe for copyright-free fingerprints).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZzSummary {
    pub zz1_script_count: usize,
    pub zz2_record_count: usize,
    pub zz3_record_count: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_zz_tables() {
        let mut z1 = Vec::new();
        z1.extend_from_slice(&2u32.to_le_bytes());
        z1.extend_from_slice(&100u32.to_le_bytes());
        z1.extend_from_slice(&200u32.to_le_bytes());
        assert_eq!(Zz1Table::parse(&z1).unwrap().entries, vec![100, 200]);

        let mut z2 = Vec::new();
        z2.extend_from_slice(&1u32.to_le_bytes());
        for v in [10u32, 20, 30] {
            z2.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(Zz2Table::parse(&z2).unwrap().records, vec![[10, 20, 30]]);

        let mut z3 = Vec::new();
        z3.extend_from_slice(&2u32.to_le_bytes());
        for v in [1u32, 39, 1, 41] {
            z3.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(
            Zz3Table::parse(&z3).unwrap().records,
            vec![(1, 39), (1, 41)]
        );
    }
}
