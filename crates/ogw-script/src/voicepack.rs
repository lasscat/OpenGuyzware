use ogw_vfs::{maybe_gunzip, GpdaArchive};
use serde::{Deserialize, Serialize};

use crate::error::{Result, ScriptError};

/// Standalone `.vol` lip-sync envelope (`<duration_ms>,<0/1 steps>`), used both inside
/// companion voicepacks and as standalone `.vol` files in PS3 `speak.dat`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VoiceEnvelope {
    pub duration_ms: u32,
    pub steps: Vec<u8>,
}

impl VoiceEnvelope {
    /// Parses an ASCII `<duration_ms>,<0/1 steps>` `.vol` payload.
    pub fn parse_vol(text: &str) -> Result<Self> {
        let (duration_ms, steps) = parse_vol_str(text, 0, "<standalone>")?;
        Ok(Self { duration_ms, steps })
    }

    /// Samples normalized mouth openness (`0.0`..=`1.0`) at `elapsed_ms`.
    pub fn sample_mouth_open(&self, elapsed_ms: u32) -> f32 {
        sample_envelope(self.duration_ms, &self.steps, elapsed_ms)
    }
}

/// Single lip-sync envelope entry inside a companion voicepack (`<script>.dat.gz` / `001voicepack.gz`).
///
/// Empirically verified across all 1,232 scripts (67,130 total entries) in Gen 1.1 / 2.0 / 2.1:
/// every companion voicepack is a `GPDA` archive whose entries are ASCII `<duration_ms>,<0/1 steps>`
/// `.wav.vol` lip-sync envelopes (anonymous `#0`, `#1`, ... in Gen 1.1; named e.g. `KY_0000.wav.vol`
/// in Gen 2.0/2.1).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VoicePackEntry {
    /// 0-based index inside the voicepack GPDA.
    pub index: usize,
    /// Optional filename (`Some("KY_0000.wav.vol")` in Gen 2.x; `None` for anonymous Gen 1.1 entries).
    pub name: Option<String>,
    /// Total duration of the voice clip in milliseconds.
    pub duration_ms: u32,
    /// Quantized mouth-open envelope steps (`0` = closed, `1` = open).
    pub steps: Vec<u8>,
}

impl VoicePackEntry {
    /// Samples normalized mouth openness (`0.0`..=`1.0`) at `elapsed_ms`.
    pub fn sample_mouth_open(&self, elapsed_ms: u32) -> f32 {
        sample_envelope(self.duration_ms, &self.steps, elapsed_ms)
    }
}

fn sample_envelope(duration_ms: u32, steps: &[u8], elapsed_ms: u32) -> f32 {
    if steps.is_empty() || duration_ms == 0 || elapsed_ms >= duration_ms {
        return 0.0;
    }
    let idx = ((elapsed_ms as u64 * steps.len() as u64) / duration_ms as u64) as usize;
    let clamped = idx.min(steps.len() - 1);
    if steps[clamped] != 0 {
        1.0
    } else {
        0.0
    }
}

/// Parsed companion voicepack archive (`<script>.dat.gz` in Gen 1.1/2.0, `001voicepack.gz` in Gen 2.1).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VoicePack {
    pub entries: Vec<VoicePackEntry>,
}

impl VoicePack {
    /// Parses raw or gzipped companion voicepack bytes.
    pub fn parse(data: &[u8]) -> Result<Self> {
        let dec = maybe_gunzip(data)?;
        let gpda = GpdaArchive::parse(&dec)
            .map_err(|e| ScriptError::InvalidVoicepack(format!("GPDA header error: {e}")))?;

        let mut entries = Vec::with_capacity(gpda.entries().len());
        for (index, entry) in gpda.entries().iter().enumerate() {
            let payload = gpda.entry_bytes(index).map_err(|e| {
                ScriptError::InvalidVoicepack(format!("entry {index} payload error: {e}"))
            })?;
            let (duration_ms, steps) = parse_vol_payload(payload, index, &entry.name)?;
            let name = if entry.raw_name.is_empty() {
                None
            } else {
                Some(entry.name.clone())
            };
            entries.push(VoicePackEntry {
                index,
                name,
                duration_ms,
                steps,
            });
        }
        Ok(Self { entries })
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Finds an entry by exact or case-insensitive stem/filename (e.g. `KY_0000` or `KY_0000.wav.vol`).
    pub fn find_by_name(&self, query: &str) -> Option<&VoicePackEntry> {
        let q = query.trim().to_ascii_lowercase();
        let q_stem = q.strip_suffix(".wav.vol").unwrap_or(&q);
        self.entries.iter().find(|e| {
            e.name.as_deref().is_some_and(|n| {
                let low = n.to_ascii_lowercase();
                low == q || low.strip_suffix(".wav.vol").unwrap_or(&low) == q_stem
            })
        })
    }
}

fn parse_vol_payload(payload: &[u8], index: usize, name: &str) -> Result<(u32, Vec<u8>)> {
    let text = std::str::from_utf8(payload).map_err(|_| {
        ScriptError::InvalidVoicepack(format!("entry {index} ({name}) is not valid ASCII/UTF-8"))
    })?;
    parse_vol_str(text, index, name)
}

fn parse_vol_str(text: &str, index: usize, name: &str) -> Result<(u32, Vec<u8>)> {
    let text = text.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());

    let (dur_str, steps_str) = text.split_once(',').ok_or_else(|| {
        ScriptError::InvalidVoicepack(format!(
            "entry {index} ({name}) missing comma in .vol envelope: {text:?}"
        ))
    })?;

    let duration_ms = dur_str.trim().parse::<u32>().map_err(|_| {
        ScriptError::InvalidVoicepack(format!(
            "entry {index} ({name}) invalid duration_ms: {dur_str:?}"
        ))
    })?;

    let mut steps = Vec::with_capacity(steps_str.len());
    for b in steps_str.trim().bytes() {
        if b.is_ascii_digit() {
            steps.push(b - b'0');
        } else {
            return Err(ScriptError::InvalidVoicepack(format!(
                "entry {index} ({name}) unexpected non-digit byte 0x{b:02x} in .vol steps"
            )));
        }
    }

    Ok((duration_ms, steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogw_vfs::build_synthetic_gpda;

    #[test]
    fn parses_synthetic_voicepack_and_samples_lip_sync() {
        let raw = build_synthetic_gpda(&[
            ("KY_0000.wav.vol", b"1000,00110"),
            ("KY_0001.wav.vol", b"500,10"),
        ]);
        let vp = VoicePack::parse(&raw).unwrap();
        assert_eq!(vp.len(), 2);
        let e0 = vp.find_by_name("KY_0000").unwrap();
        assert_eq!(e0.duration_ms, 1000);
        assert_eq!(e0.steps, vec![0, 0, 1, 1, 0]);
        assert_eq!(e0.sample_mouth_open(100), 0.0);
        assert_eq!(e0.sample_mouth_open(500), 1.0);
        assert_eq!(e0.sample_mouth_open(1000), 0.0);
    }

    #[test]
    fn parses_empty_voicepack() {
        let raw = build_synthetic_gpda(&[]);
        let vp = VoicePack::parse(&raw).unwrap();
        assert!(vp.is_empty());
    }

    #[test]
    fn parses_gpda64_voicepack_and_standalone_vol() {
        let raw = ogw_vfs::build_synthetic_gpda64(&[
            ("00001.vol", b"800,0110", 0),
            ("00002.vol", b"400,10\r\n", 1),
        ]);
        let vp = VoicePack::parse(&raw).unwrap();
        assert_eq!(vp.len(), 2);
        assert_eq!(vp.entries[0].duration_ms, 800);
        assert_eq!(vp.entries[0].sample_mouth_open(300), 1.0);
        assert_eq!(vp.entries[1].steps, vec![1, 0]);

        let env = VoiceEnvelope::parse_vol("600,001\0").unwrap();
        assert_eq!(env.duration_ms, 600);
        assert_eq!(env.steps, vec![0, 0, 1]);
        assert_eq!(env.sample_mouth_open(500), 1.0);
    }
}
