use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::error::{Result, ScriptError};

/// Parsed `first.dat/script/zz1.tmp` (`4 + count * 4` bytes).
///
/// Empirically verified across Gen 1.1 / 2.0 / 2.1:
/// `entries.len()` equals the exact `.obj.gz` script count on disc, and
/// `entries[script_id]` equals the exact instruction count (`ObjHeader::instruction_count`)
/// of the script at index `script_id` in `scriptname.txt` / `scriptlist.txt`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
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

    /// Returns the expected instruction count for `script_id`, if in bounds.
    pub fn instruction_count(&self, script_id: usize) -> Option<u32> {
        self.entries.get(script_id).copied()
    }
}

/// Parsed `first.dat/script/zz2.tmp` (`4 + count * 12` bytes).
///
/// Empirically verified across Gen 1.1 / 2.0 / 2.1:
/// Each triple `[script_id, insn_index, slot_count]` indexes a choice prompt
/// (`OP 103` standard choices and `OP 1301` Oreimo O.I.S. choices) across the disc,
/// enabling visited-branch tracking. For `OP 1301` (O.I.S.), `slot_count` is always `3`
/// (up to 2 choices plus timeout/silence branch).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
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

    /// Builds an O(1) lookup map from `(script_id, insn_index)` to global choice index.
    pub fn build_lookup_map(&self) -> HashMap<(u32, u32), usize> {
        self.records
            .iter()
            .enumerate()
            .map(|(idx, rec)| ((rec[0], rec[1]), idx))
            .collect()
    }
}

/// Parsed `first.dat/script/zz3.tmp` (`4 + count * 8` bytes).
///
/// Empirically verified across Gen 1.1 / 2.0 / 2.1:
/// Each pair `(script_id, insn_index)` indexes an `OP 100` (dialogue line) instruction
/// in exact script/instruction order across the entire disc. The record index serves as
/// the persistent global bit index for read-text skip tracking.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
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

    /// Builds an O(1) lookup map from `(script_id, insn_index)` to global read-text bit index.
    pub fn build_lookup_map(&self) -> HashMap<(u32, u32), usize> {
        self.records
            .iter()
            .enumerate()
            .map(|(idx, &pair)| (pair, idx))
            .collect()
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
        let t1 = Zz1Table::parse(&z1).unwrap();
        assert_eq!(t1.entries, vec![100, 200]);
        assert_eq!(t1.instruction_count(1), Some(200));

        let mut z2 = Vec::new();
        z2.extend_from_slice(&1u32.to_le_bytes());
        for v in [10u32, 20, 3] {
            z2.extend_from_slice(&v.to_le_bytes());
        }
        let t2 = Zz2Table::parse(&z2).unwrap();
        assert_eq!(t2.records, vec![[10, 20, 3]]);
        assert_eq!(t2.build_lookup_map().get(&(10, 20)), Some(&0));

        let mut z3 = Vec::new();
        z3.extend_from_slice(&2u32.to_le_bytes());
        for v in [1u32, 39, 1, 41] {
            z3.extend_from_slice(&v.to_le_bytes());
        }
        let t3 = Zz3Table::parse(&z3).unwrap();
        assert_eq!(t3.records, vec![(1, 39), (1, 41)]);
        assert_eq!(t3.build_lookup_map().get(&(1, 41)), Some(&1));
    }
}
