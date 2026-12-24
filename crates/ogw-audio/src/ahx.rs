use serde::{Deserialize, Serialize};

use crate::error::{AudioError, Result};
use crate::pcm::{AudioCodec, AudioInfo, DecodedAudio};

/// Parsed CRI AHX header (`0x8000`, encoding `0x10`/`0x11` — MPEG-2 Layer II mono voice).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AhxHeader {
    pub copyright_offset: u16,
    pub data_offset: usize,
    pub encoding_type: u8,
    pub channels: u8,
    pub sample_rate: u32,
    pub total_samples: u32,
    pub version: u8,
    pub flags: u8,
}

impl AhxHeader {
    pub fn is_encrypted(&self) -> bool {
        self.flags == 0x08 || self.flags == 0x09
    }

    pub fn to_audio_info(&self) -> AudioInfo {
        AudioInfo {
            codec: AudioCodec::Ahx,
            sample_rate: self.sample_rate,
            channels: u16::from(self.channels),
            total_samples: u64::from(self.total_samples),
            loop_points: None,
            encrypted: self.is_encrypted(),
            encryption_type: u16::from(self.flags),
        }
    }
}

/// Parsed Gen 1.0 (*Suzumiya Haruhi no Yakusoku*) `sound/voice/*.dat` wrapper:
/// `[0..4]` `u32 file_size`, `[4..8]` `u32 audio_offset`, `[8..audio_offset]` signed `i16`
/// 60 Hz lip-sync amplitude envelope, `[audio_offset..]` unencrypted 44.1 kHz mono CRI AHX.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct YakusokuVoiceDat {
    pub file_size: u32,
    pub audio_offset: u32,
    pub lip_sync_i16: Vec<i16>,
    pub ahx_header: AhxHeader,
}

impl YakusokuVoiceDat {
    /// Converts the 60 Hz signed `i16` amplitude track into a normalized `[0.0..=1.0]` `VolEnvelope`.
    pub fn to_vol_envelope(&self) -> crate::pcm::VolEnvelope {
        let duration_ms = ((self.ahx_header.to_audio_info().duration_seconds() * 1000.0).round()
            as u32)
            .max(((self.lip_sync_i16.len() as f64) * (1000.0 / 60.0)).round() as u32);
        let max_abs = self
            .lip_sync_i16
            .iter()
            .map(|&v| v.unsigned_abs())
            .max()
            .unwrap_or(1)
            .max(1) as f32;
        let steps = self
            .lip_sync_i16
            .iter()
            .map(|&v| (f32::from(v.unsigned_abs()) / max_abs).clamp(0.0, 1.0))
            .collect();
        crate::pcm::VolEnvelope { duration_ms, steps }
    }
}

/// Returns true if `data` matches a Gen 1.0 `sound/voice/*.dat` lip-sync + CRI AHX wrapper.
pub fn is_yakusoku_voice_dat(data: &[u8]) -> bool {
    if data.len() < 28 {
        return false;
    }
    let file_size = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
    let audio_offset = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    file_size == data.len()
        && audio_offset >= 8
        && audio_offset + 20 <= data.len()
        && is_ahx(&data[audio_offset..])
}

/// Parses a Gen 1.0 `sound/voice/*.dat` wrapper without decoding the embedded AHX frames.
pub fn parse_yakusoku_voice_dat(data: &[u8]) -> Result<YakusokuVoiceDat> {
    if !is_yakusoku_voice_dat(data) {
        return Err(AudioError::InvalidAhx(
            "buffer is not a valid Gen 1.0 voice .dat wrapper".into(),
        ));
    }
    let file_size = u32::from_le_bytes(data[0..4].try_into().unwrap());
    let audio_offset = u32::from_le_bytes(data[4..8].try_into().unwrap());
    let aoff = audio_offset as usize;
    let mut lip_sync_i16 = Vec::with_capacity((aoff - 8) / 2);
    for chunk in data[8..aoff].as_chunks::<2>().0 {
        lip_sync_i16.push(i16::from_le_bytes([chunk[0], chunk[1]]));
    }
    let ahx_header = parse_ahx_header(&data[aoff..])?;
    Ok(YakusokuVoiceDat {
        file_size,
        audio_offset,
        lip_sync_i16,
        ahx_header,
    })
}

/// Decodes a Gen 1.0 `sound/voice/*.dat` wrapper into PCM16 plus its 60 Hz lip-sync envelope.
pub fn decode_yakusoku_voice_dat(data: &[u8]) -> Result<(DecodedAudio, crate::pcm::VolEnvelope)> {
    let parsed = parse_yakusoku_voice_dat(data)?;
    let env = parsed.to_vol_envelope();
    let decoded = decode_ahx(&data[parsed.audio_offset as usize..])?;
    Ok((decoded, env))
}

/// Returns true if `data` begins with a CRI AHX header (`0x8000`, encoding `0x10`/`0x11`).
pub fn is_ahx(data: &[u8]) -> bool {
    data.len() >= 20 && data[0] == 0x80 && data[1] == 0x00 && matches!(data[4], 0x10 | 0x11)
}

/// Parses a CRI AHX header without decoding MPEG-2 Layer II frames.
pub fn parse_ahx_header(data: &[u8]) -> Result<AhxHeader> {
    if data.len() < 20 {
        return Err(AudioError::InvalidAhx(
            "buffer shorter than 20 bytes".into(),
        ));
    }
    if data[0] != 0x80 || data[1] != 0x00 {
        return Err(AudioError::InvalidAhx("missing 0x8000 magic".into()));
    }
    let copyright_offset = u16::from_be_bytes([data[2], data[3]]);
    let data_offset = usize::from(copyright_offset) + 4;
    if copyright_offset < 6 || data_offset > data.len() {
        return Err(AudioError::InvalidAhx(format!(
            "invalid copyright_offset 0x{copyright_offset:04x}"
        )));
    }
    if &data[data_offset - 6..data_offset] != b"(c)CRI" {
        return Err(AudioError::InvalidAhx(
            "missing (c)CRI signature at copyright offset".into(),
        ));
    }
    let encoding_type = data[4];
    if !matches!(encoding_type, 0x10 | 0x11) {
        return Err(AudioError::InvalidAhx(format!(
            "unexpected AHX encoding_type 0x{encoding_type:02x}"
        )));
    }
    let channels = data[7];
    let sample_rate = u32::from_be_bytes(data[8..12].try_into().unwrap());
    let total_samples = u32::from_be_bytes(data[12..16].try_into().unwrap());
    let version = data[18];
    let flags = data[19];

    if channels == 0 || sample_rate == 0 {
        return Err(AudioError::InvalidAhx(format!(
            "invalid channels ({channels}) or sample_rate ({sample_rate})"
        )));
    }

    Ok(AhxHeader {
        copyright_offset,
        data_offset,
        encoding_type,
        channels,
        sample_rate,
        total_samples,
        version,
        flags,
    })
}

/// Bit reader over a byte slice (MSB-first, standard MPEG bit order).
struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8], start_byte: usize) -> Self {
        Self {
            data,
            bit_pos: start_byte * 8,
        }
    }

    fn bits_remaining(&self) -> usize {
        (self.data.len() * 8).saturating_sub(self.bit_pos)
    }

    fn read_bits(&mut self, count: usize) -> Option<u32> {
        if count == 0 {
            return Some(0);
        }
        if count > 32 || self.bits_remaining() < count {
            return None;
        }
        let mut val = 0u32;
        for _ in 0..count {
            let byte = self.data[self.bit_pos / 8];
            let bit = (byte >> (7 - (self.bit_pos % 8))) & 1;
            val = (val << 1) | u32::from(bit);
            self.bit_pos += 1;
        }
        Some(val)
    }

    fn align_byte(&mut self) {
        let rem = self.bit_pos % 8;
        if rem != 0 {
            self.bit_pos += 8 - rem;
        }
    }

    fn byte_pos(&self) -> usize {
        self.bit_pos / 8
    }
}

// Quantization descriptor for ISO/IEC 13818-3 Layer II LSF (Table B.2d).
#[derive(Clone, Copy)]
struct QuantDesc {
    steps: u32,
    bits: usize,
    grouped: bool,
}

const QUANT_LOW: [QuantDesc; 15] = [
    QuantDesc {
        steps: 3,
        bits: 5,
        grouped: true,
    },
    QuantDesc {
        steps: 5,
        bits: 7,
        grouped: true,
    },
    QuantDesc {
        steps: 7,
        bits: 3,
        grouped: false,
    },
    QuantDesc {
        steps: 9,
        bits: 10,
        grouped: true,
    },
    QuantDesc {
        steps: 15,
        bits: 4,
        grouped: false,
    },
    QuantDesc {
        steps: 31,
        bits: 5,
        grouped: false,
    },
    QuantDesc {
        steps: 63,
        bits: 6,
        grouped: false,
    },
    QuantDesc {
        steps: 127,
        bits: 7,
        grouped: false,
    },
    QuantDesc {
        steps: 255,
        bits: 8,
        grouped: false,
    },
    QuantDesc {
        steps: 511,
        bits: 9,
        grouped: false,
    },
    QuantDesc {
        steps: 1023,
        bits: 10,
        grouped: false,
    },
    QuantDesc {
        steps: 2047,
        bits: 11,
        grouped: false,
    },
    QuantDesc {
        steps: 4095,
        bits: 12,
        grouped: false,
    },
    QuantDesc {
        steps: 8191,
        bits: 13,
        grouped: false,
    },
    QuantDesc {
        steps: 16383,
        bits: 14,
        grouped: false,
    },
];

/// ISO/IEC 13818-3 Table B.1 (MPEG-2 LSF) quantization entries for subbands 4..30 (no 7-step class).
const QUANT_HIGH: [QuantDesc; 7] = [
    QuantDesc {
        steps: 3,
        bits: 5,
        grouped: true,
    },
    QuantDesc {
        steps: 5,
        bits: 7,
        grouped: true,
    },
    QuantDesc {
        steps: 9,
        bits: 10,
        grouped: true,
    },
    QuantDesc {
        steps: 15,
        bits: 4,
        grouped: false,
    },
    QuantDesc {
        steps: 31,
        bits: 5,
        grouped: false,
    },
    QuantDesc {
        steps: 63,
        bits: 6,
        grouped: false,
    },
    QuantDesc {
        steps: 127,
        bits: 7,
        grouped: false,
    },
];

/// ISO/IEC 13818-3 Table B.2d bit-allocation widths (`sblimit = 30`).
fn lsf_nbal(sb: usize) -> usize {
    if sb < 4 {
        4
    } else if sb < 11 {
        3
    } else if sb < 30 {
        2
    } else {
        0
    }
}

/// ISO/IEC 11172-3 / 13818-3 synthesis polyphase filterbank (32 subbands -> 32 PCM samples/step).
struct PolyphaseSynth {
    v: [f64; 1024],
    v_offset: usize,
    cos_mat: [[f64; 32]; 64],
    window: [f64; 512],
}

impl PolyphaseSynth {
    fn new() -> Self {
        let mut cos_mat = [[0.0f64; 32]; 64];
        for (i, row) in cos_mat.iter_mut().enumerate() {
            for (k, cell) in row.iter_mut().enumerate() {
                let angle = ((16 + i) as f64) * ((2 * k + 1) as f64) * std::f64::consts::PI / 64.0;
                *cell = angle.cos();
            }
        }
        let mut window = [0.0f64; 512];
        for (i, slot) in window.iter_mut().enumerate() {
            let c = if i <= 256 {
                ISO_SYNTH_C[i]
            } else if i % 64 == 0 {
                // Multiples of 64 (320, 384, 448) share block-sign parity with (512 - i)
                ISO_SYNTH_C[512 - i]
            } else {
                // All other indices flip block-sign parity across 256
                -ISO_SYNTH_C[512 - i]
            };
            *slot = c * 32.0;
        }
        Self {
            v: [0.0; 1024],
            v_offset: 0,
            cos_mat,
            window,
        }
    }

    fn synthesize(&mut self, subbands: &[f64; 32], out: &mut [i16; 32]) {
        self.v_offset = (self.v_offset + 1024 - 64) & 1023;
        for i in 0..64 {
            let mut sum = 0.0f64;
            let row = &self.cos_mat[i];
            for k in 0..32 {
                sum += row[k] * subbands[k];
            }
            self.v[(self.v_offset + i) & 1023] = sum;
        }

        let mut u = [0.0f64; 512];
        for i in 0..8 {
            for j in 0..32 {
                u[i * 64 + j] = self.v[(self.v_offset + i * 128 + j) & 1023];
                u[i * 64 + 32 + j] = self.v[(self.v_offset + i * 128 + 96 + j) & 1023];
            }
        }

        for (j, out_slot) in out.iter_mut().enumerate() {
            let mut sum = 0.0f64;
            for i in 0..16 {
                let idx = i * 32 + j;
                sum += u[idx] * self.window[idx];
            }
            let scaled = (sum * 32768.0)
                .round()
                .clamp(f64::from(i16::MIN), f64::from(i16::MAX));
            *out_slot = scaled as i16;
        }
    }
}

/// Pure-Rust clean-room decoder for CRI AHX (MPEG-2 Layer II LSF mono voice streams).
///
/// CRI AHX packs variable-length MPEG-2 Layer II mono frames (`0xFF 0xF5 ...`) back-to-back
/// on byte boundaries starting at `copyright_offset + 4`, terminated by `0x80 0x01 ... "AHXE(c)CRI"`.
pub fn decode_ahx(data: &[u8]) -> Result<DecodedAudio> {
    let hdr = parse_ahx_header(data)?;
    if hdr.is_encrypted() {
        return Err(AudioError::EncryptedStream {
            codec: "AHX",
            scheme: u16::from(hdr.flags),
        });
    }
    if hdr.channels != 1 {
        return Err(AudioError::Unsupported(format!(
            "AHX decoder expects mono (1 channel), got {}",
            hdr.channels
        )));
    }

    // Scale factor lookup table: 2.0 * 2^(-i / 3) per ISO/IEC 11172-3 Table 3-B.1
    let mut scalefactors = [0.0f64; 64];
    for (i, slot) in scalefactors.iter_mut().enumerate() {
        *slot = 2.0f64.powf((3.0 - i as f64) / 3.0);
    }

    let mut synth = PolyphaseSynth::new();
    let expected_samples = hdr.total_samples as usize;
    let mut out = Vec::with_capacity(expected_samples + 1152);

    let mut pos = hdr.data_offset;
    while pos + 4 <= data.len() {
        // Check CRI AHX EOF marker (`0x8001` followed by `AHXE(c)CRI`)
        if data[pos] == 0x80 && data[pos + 1] == 0x01 {
            break;
        }

        // Locate next MPEG-2 Layer II frame sync (12-bit 0xFFF, ID=0, layer=10 => 0xFF 0xF4/0xF5)
        if data[pos] != 0xFF || (data[pos + 1] & 0xFE) != 0xF4 {
            // Scan forward for sync or EOF marker
            if let Some(rel) = find_next_ahx_sync(&data[pos..]) {
                pos += rel;
                if data[pos] == 0x80 && data[pos + 1] == 0x01 {
                    break;
                }
            } else {
                break;
            }
        }

        if pos + 4 > data.len() {
            break;
        }
        let header_word = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap());
        let has_crc = ((header_word >> 16) & 1) == 0;
        let header_bytes = if has_crc { 6 } else { 4 };
        if pos + header_bytes > data.len() {
            break;
        }

        let mut br = BitReader::new(data, pos + header_bytes);
        if !decode_mp2_lsf_mono_frame(&mut br, &scalefactors, &mut synth, &mut out) {
            break;
        }
        br.align_byte();
        let next_pos = br.byte_pos();
        pos = if next_pos > pos { next_pos } else { pos + 1 };
    }

    // Standard MPEG Layer II synthesis filterbank has a 481-sample group delay (often accounted
    // for by CRI's encoder padding at start/end); trim to header `total_samples` if shorter.
    if expected_samples > 0 && out.len() > expected_samples {
        out.truncate(expected_samples);
    }

    let mut info = hdr.to_audio_info();
    info.total_samples = out.len() as u64;
    Ok(DecodedAudio { info, samples: out })
}

fn find_next_ahx_sync(slice: &[u8]) -> Option<usize> {
    (0..slice.len().saturating_sub(1)).find(|&i| {
        (slice[i] == 0xFF && (slice[i + 1] & 0xFE) == 0xF4)
            || (slice[i] == 0x80 && slice[i + 1] == 0x01)
    })
}

fn decode_mp2_lsf_mono_frame(
    br: &mut BitReader<'_>,
    scalefactors: &[f64; 64],
    synth: &mut PolyphaseSynth,
    out: &mut Vec<i16>,
) -> bool {
    const SBLIMIT: usize = 30;
    let mut alloc = [0usize; 32];
    for (sb, slot) in alloc.iter_mut().enumerate().take(SBLIMIT) {
        let nb = lsf_nbal(sb);
        let Some(v) = br.read_bits(nb) else {
            return false;
        };
        *slot = v as usize;
    }

    let mut scfsi = [0u8; 32];
    for sb in 0..SBLIMIT {
        if alloc[sb] != 0 {
            let Some(v) = br.read_bits(2) else {
                return false;
            };
            scfsi[sb] = v as u8;
        }
    }

    let mut scf = [[0usize; 3]; 32];
    for sb in 0..SBLIMIT {
        if alloc[sb] != 0 {
            match scfsi[sb] {
                0 => {
                    let (Some(a), Some(b), Some(c)) =
                        (br.read_bits(6), br.read_bits(6), br.read_bits(6))
                    else {
                        return false;
                    };
                    scf[sb] = [a as usize, b as usize, c as usize];
                }
                1 => {
                    let (Some(a), Some(c)) = (br.read_bits(6), br.read_bits(6)) else {
                        return false;
                    };
                    scf[sb] = [a as usize, a as usize, c as usize];
                }
                2 => {
                    let Some(a) = br.read_bits(6) else {
                        return false;
                    };
                    scf[sb] = [a as usize, a as usize, a as usize];
                }
                3 => {
                    let (Some(a), Some(b)) = (br.read_bits(6), br.read_bits(6)) else {
                        return false;
                    };
                    scf[sb] = [a as usize, b as usize, b as usize];
                }
                _ => unreachable!(),
            }
        }
    }

    // 12 granules × 3 subband samples = 36 subband sets × 32 PCM samples = 1152 samples
    let mut pcm_block = [0i16; 32];
    for gr in 0..12 {
        let scf_part = gr / 4;
        let mut sb_samples = [[0.0f64; 32]; 3];

        for sb in 0..SBLIMIT {
            let a = alloc[sb];
            if a == 0 {
                continue;
            }
            let q = if sb < 4 {
                QUANT_LOW[a - 1]
            } else {
                QUANT_HIGH[a - 1]
            };
            let sf = scalefactors[scf[sb][scf_part].min(63)];
            let steps_f = f64::from(q.steps);

            if q.grouped {
                let Some(mut code) = br.read_bits(q.bits) else {
                    return false;
                };
                for slot in &mut sb_samples {
                    let s = code % q.steps;
                    code /= q.steps;
                    let norm = (2.0 * f64::from(s) - (steps_f - 1.0)) / steps_f;
                    slot[sb] = norm * sf;
                }
            } else {
                for slot in &mut sb_samples {
                    let Some(raw) = br.read_bits(q.bits) else {
                        return false;
                    };
                    // ISO/IEC 11172-3 linear dequantization: c * (s''' + d) == (2*raw - (steps - 1)) / steps
                    let norm = (2.0 * f64::from(raw) - (steps_f - 1.0)) / steps_f;
                    slot[sb] = norm * sf;
                }
            }
        }

        for sample_set in &sb_samples {
            synth.synthesize(sample_set, &mut pcm_block);
            out.extend_from_slice(&pcm_block);
        }
    }

    true
}

/// ISO/IEC 11172-3 Table B.3 synthesis filterbank window coefficients `D[0..=256]`
/// (standard MPEG Layer I/II/III synthesis window; `D[512 - i] = -D[i]` for `i = 1..255`).
#[rustfmt::skip]
const ISO_SYNTH_C: [f64; 257] = [
     0.000000000, -0.000000477, -0.000000477, -0.000000477, -0.000000477, -0.000000477, -0.000000477, -0.000000954,
    -0.000000954, -0.000000954, -0.000000954, -0.000001431, -0.000001431, -0.000001907, -0.000001907, -0.000002384,
    -0.000002384, -0.000002861, -0.000003338, -0.000003338, -0.000003815, -0.000004292, -0.000004768, -0.000005245,
    -0.000006199, -0.000006676, -0.000007629, -0.000008106, -0.000009060, -0.000010014, -0.000011444, -0.000012398,
    -0.000013828, -0.000014782, -0.000016689, -0.000018120, -0.000019550, -0.000021458, -0.000023365, -0.000025272,
    -0.000027657, -0.000030041, -0.000032425, -0.000034809, -0.000037670, -0.000040531, -0.000043392, -0.000046253,
    -0.000049591, -0.000052929, -0.000055790, -0.000059605, -0.000062943, -0.000066280, -0.000070095, -0.000073433,
    -0.000076771, -0.000080585, -0.000083923, -0.000087261, -0.000090599, -0.000093460, -0.000096321, -0.000099182,
     0.000101566,  0.000103951,  0.000105858,  0.000107288,  0.000108242,  0.000108719,  0.000108719,  0.000108242,
     0.000106812,  0.000105381,  0.000102520,  0.000099182,  0.000095367,  0.000090122,  0.000084400,  0.000077724,
     0.000069618,  0.000060558,  0.000050545,  0.000039577,  0.000027180,  0.000013828, -0.000000954, -0.000017166,
    -0.000034332, -0.000052929, -0.000072956, -0.000093937, -0.000116348, -0.000140190, -0.000165462, -0.000191212,
    -0.000218868, -0.000247478, -0.000277042, -0.000307560, -0.000339031, -0.000371456, -0.000404358, -0.000438213,
    -0.000472546, -0.000507355, -0.000542164, -0.000576973, -0.000611782, -0.000646591, -0.000680923, -0.000714302,
    -0.000747204, -0.000779152, -0.000809669, -0.000838757, -0.000866413, -0.000891685, -0.000915051, -0.000935555,
    -0.000954151, -0.000968933, -0.000980854, -0.000989437, -0.000994205, -0.000995159, -0.000991821, -0.000983715,
     0.000971317,  0.000953674,  0.000930786,  0.000902653,  0.000868797,  0.000829220,  0.000783920,  0.000731945,
     0.000674248,  0.000610352,  0.000539303,  0.000462532,  0.000378609,  0.000288486,  0.000191689,  0.000088215,
    -0.000021458, -0.000137329, -0.000259876, -0.000388145, -0.000522137, -0.000661850, -0.000806808, -0.000956535,
    -0.001111031, -0.001269817, -0.001432419, -0.001597881, -0.001766682, -0.001937389, -0.002110004, -0.002283096,
    -0.002457142, -0.002630711, -0.002803326, -0.002974033, -0.003141880, -0.003306866, -0.003467083, -0.003622532,
    -0.003771782, -0.003914356, -0.004048824, -0.004174709, -0.004290581, -0.004395962, -0.004489899, -0.004570484,
    -0.004638195, -0.004691124, -0.004728317, -0.004748821, -0.004752159, -0.004737377, -0.004703045, -0.004649162,
    -0.004573822, -0.004477024, -0.004357815, -0.004215240, -0.004049301, -0.003858566, -0.003643036, -0.003401756,
     0.003134727,  0.002841473,  0.002521515,  0.002174854,  0.001800537,  0.001399517,  0.000971317,  0.000515938,
     0.000033379, -0.000475883, -0.001011848, -0.001573563, -0.002161503, -0.002774239, -0.003411293, -0.004072189,
    -0.004756451, -0.005462170, -0.006189346, -0.006937027, -0.007703304, -0.008487225, -0.009287834, -0.010103703,
    -0.010933399, -0.011775017, -0.012627602, -0.013489246, -0.014358521, -0.015233517, -0.016112804, -0.016994476,
    -0.017876148, -0.018756866, -0.019634247, -0.020506859, -0.021372318, -0.022228718, -0.023074150, -0.023907185,
    -0.024725437, -0.025527000, -0.026310921, -0.027073860, -0.027815342, -0.028532982, -0.029224873, -0.029890060,
    -0.030526638, -0.031132698, -0.031706810, -0.032248020, -0.032754898, -0.033225536, -0.033659935, -0.034055710,
    -0.034412861, -0.034730434, -0.035007000, -0.035242081, -0.035435200, -0.035586357, -0.035694122, -0.035758972,
     0.035780907,
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a minimal valid synthetic AHX file containing 1 silent MPEG-2 Layer II frame.
    fn build_synthetic_silent_ahx() -> Vec<u8> {
        let mut buf = vec![0u8; 0x24];
        buf[0] = 0x80;
        buf[1] = 0x00;
        buf[2..4].copy_from_slice(&0x0020u16.to_be_bytes());
        buf[4] = 0x11; // AHX
        buf[7] = 1; // mono
        buf[8..12].copy_from_slice(&22050u32.to_be_bytes());
        buf[12..16].copy_from_slice(&1152u32.to_be_bytes());
        buf[18] = 6; // version 6
        buf[19] = 0; // unencrypted
        buf[0x1E..0x24].copy_from_slice(b"(c)CRI");

        // 1 MPEG-2 Layer II mono frame with all-zero bit allocations:
        // Header: 0xFF 0xF5 0xE0 0xC0 (4 bytes)
        // Bit allocations: 4*4 + 7*3 + 19*2 = 16 + 21 + 38 = 75 bits = 10 zero bytes
        buf.extend_from_slice(&[0xFF, 0xF5, 0xE0, 0xC0]);
        buf.extend_from_slice(&[0u8; 10]);
        // AHX EOF footer
        buf.extend_from_slice(&[0x80, 0x01, 0x00, 0x0C]);
        buf.extend_from_slice(b"AHXE(c)CRI\0\0");
        buf
    }

    #[test]
    fn decodes_synthetic_ahx_frame() {
        let ahx = build_synthetic_silent_ahx();
        assert!(is_ahx(&ahx));
        let hdr = parse_ahx_header(&ahx).unwrap();
        assert_eq!(hdr.sample_rate, 22050);
        assert_eq!(hdr.channels, 1);
        assert!(!hdr.is_encrypted());

        let decoded = decode_ahx(&ahx).unwrap();
        assert_eq!(decoded.samples.len(), 1152);
        assert!(decoded.samples.iter().all(|&s| s == 0));
    }
}
