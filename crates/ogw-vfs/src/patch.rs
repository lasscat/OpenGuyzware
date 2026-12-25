use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};

/// Supported community binary delta patch formats detected by magic header bytes.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BinaryPatchFormat {
    /// RFC 3284 VCDIFF / xdelta3 (`.xdelta`, `.xdelta3`, `.vcdiff`, `.delta`, `.patch`).
    Vcdiff,
    /// PlayStation Patch Format v1 (`PPF10`).
    Ppf1,
    /// PlayStation Patch Format v2 (`PPF20`) with file-size & 1024-byte blockcheck.
    Ppf2,
    /// PlayStation Patch Format v3 (`PPF30`) with 64-bit offsets, optional blockcheck & undo.
    Ppf3,
    /// Beat Patch System (`BPS1`) with metadata & full source/target/patch CRC-32.
    Bps,
    /// Universal Patch System (`UPS1`) with full source/target/patch CRC-32.
    Ups,
    /// Standard IPS (`PATCH`).
    Ips,
    /// Extended 32-bit IPS (`IPS32`).
    Ips32,
}

impl BinaryPatchFormat {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Vcdiff => "xdelta3 / VCDIFF",
            Self::Ppf1 => "PPF v1",
            Self::Ppf2 => "PPF v2",
            Self::Ppf3 => "PPF v3",
            Self::Bps => "BPS",
            Self::Ups => "UPS",
            Self::Ips => "IPS",
            Self::Ips32 => "IPS32",
        }
    }
}

/// Non-destructive header & attribution metadata parsed from a binary patch file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BinaryPatchHeader {
    pub format: BinaryPatchFormat,
    /// Optional human-readable description (PPF 50-byte header, BPS metadata, or VCDIFF app header).
    pub description: Option<String>,
    /// Optional extended credits/rules block (e.g. PPF `FILE_ID.DIZ` or BPS XML metadata).
    pub extended_metadata: Option<String>,
    /// Expected source file size when declared by the patch format (PPF2, BPS, UPS).
    pub expected_source_size: Option<u64>,
    /// Expected target file size when declared by the patch format (BPS, UPS).
    pub expected_target_size: Option<u64>,
    /// Expected source CRC-32 when declared by the patch format (BPS, UPS).
    pub expected_source_crc32: Option<u32>,
    /// For VCDIFF: whether `VCD_DECOMPRESS` secondary compression is declared (and its ID).
    pub vcdiff_secondary_compressor: Option<u8>,
}

/// Result of quickly probing whether a binary patch matches a candidate source file
/// without writing a full patched output image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchProbeMatch {
    /// Cryptographic checksum or 1024-byte blockcheck verified cleanly against the source file!
    ExactMatch,
    /// Source size/structure is compatible, though the patch format has no strong source hash.
    Plausible,
    /// Definitely does NOT match this source file (size mismatch, blockcheck mismatch, or Adler-32/CRC mismatch).
    Mismatch,
}

/// Detects binary patch format from leading header bytes (at least 5 bytes recommended).
pub fn detect_binary_patch_format(header: &[u8]) -> Option<BinaryPatchFormat> {
    if header.len() >= 4 && header[0..4] == [0xD6, 0xC3, 0xC4, 0x00] {
        return Some(BinaryPatchFormat::Vcdiff);
    }
    if header.len() >= 5 {
        match &header[0..5] {
            b"PPF10" => return Some(BinaryPatchFormat::Ppf1),
            b"PPF20" => return Some(BinaryPatchFormat::Ppf2),
            b"PPF30" => return Some(BinaryPatchFormat::Ppf3),
            b"PATCH" => return Some(BinaryPatchFormat::Ips),
            b"IPS32" => return Some(BinaryPatchFormat::Ips32),
            _ => {}
        }
    }
    if header.len() >= 4 {
        match &header[0..4] {
            b"BPS1" => return Some(BinaryPatchFormat::Bps),
            b"UPS1" => return Some(BinaryPatchFormat::Ups),
            _ => {}
        }
    }
    None
}

/// Inspects a binary patch file's header & embedded metadata/credits without applying it.
pub fn inspect_binary_patch_file(path: impl AsRef<Path>) -> Result<BinaryPatchHeader> {
    let mut file = File::open(path)?;
    inspect_binary_patch_reader(&mut file)
}

/// Inspects a binary patch stream's header & embedded metadata/credits without applying it.
pub fn inspect_binary_patch_reader<R: Read + Seek>(reader: &mut R) -> Result<BinaryPatchHeader> {
    let file_len = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(0))?;
    let mut magic = [0u8; 8];
    let n = read_some(reader, &mut magic)?;
    let format = detect_binary_patch_format(&magic[..n])
        .ok_or_else(|| VfsError::InvalidPatch("unrecognized binary patch magic header".into()))?;

    reader.seek(SeekFrom::Start(0))?;
    match format {
        BinaryPatchFormat::Vcdiff => inspect_vcdiff_header(reader),
        BinaryPatchFormat::Ppf1 | BinaryPatchFormat::Ppf2 | BinaryPatchFormat::Ppf3 => {
            inspect_ppf_header(reader, format, file_len)
        }
        BinaryPatchFormat::Bps => inspect_bps_header(reader, file_len),
        BinaryPatchFormat::Ups => inspect_ups_header(reader, file_len),
        BinaryPatchFormat::Ips | BinaryPatchFormat::Ips32 => Ok(BinaryPatchHeader {
            format,
            description: None,
            extended_metadata: None,
            expected_source_size: None,
            expected_target_size: None,
            expected_source_crc32: None,
            vcdiff_secondary_compressor: None,
        }),
    }
}

/// Quickly checks whether `patch_path` matches `source_path` (e.g. a PSP/PS3 `.iso` or UMD file).
///
/// Uses strong verification where available:
/// - **PPF2 / PPF3**: exact file-size & 1024-byte blockcheck at `0x9320`/`0x80A0` (instant O(1)).
/// - **BPS / UPS**: exact source file size & source CRC-32 check.
/// - **VCDIFF / xdelta3**: decodes window 0 in memory and validates `VCD_ADLER32` (and source bounds).
pub fn probe_binary_patch_against_file(
    source_path: impl AsRef<Path>,
    patch_path: impl AsRef<Path>,
) -> Result<PatchProbeMatch> {
    let mut source = File::open(source_path)?;
    let mut patch = File::open(patch_path)?;
    probe_binary_patch_readers(&mut source, &mut patch)
}

pub fn probe_binary_patch_readers<S: Read + Seek, P: Read + Seek>(
    source: &mut S,
    patch: &mut P,
) -> Result<PatchProbeMatch> {
    let hdr = inspect_binary_patch_reader(patch)?;
    let src_len = source.seek(SeekFrom::End(0))?;
    source.seek(SeekFrom::Start(0))?;

    if let Some(exp_size) = hdr.expected_source_size {
        if src_len != exp_size {
            return Ok(PatchProbeMatch::Mismatch);
        }
    }

    match hdr.format {
        BinaryPatchFormat::Ppf2 => {
            patch.seek(SeekFrom::Start(60))?;
            let mut expected_block = [0u8; 1024];
            patch.read_exact(&mut expected_block)?;
            if src_len < 0x9320 + 1024 {
                return Ok(PatchProbeMatch::Mismatch);
            }
            source.seek(SeekFrom::Start(0x9320))?;
            let mut actual_block = [0u8; 1024];
            source.read_exact(&mut actual_block)?;
            if actual_block == expected_block {
                Ok(PatchProbeMatch::ExactMatch)
            } else {
                Ok(PatchProbeMatch::Mismatch)
            }
        }
        BinaryPatchFormat::Ppf3 => {
            patch.seek(SeekFrom::Start(56))?;
            let mut flags = [0u8; 4];
            patch.read_exact(&mut flags)?;
            let img_type = flags[0];
            let blockcheck = flags[1] != 0;
            if !blockcheck {
                return Ok(PatchProbeMatch::Plausible);
            }
            let check_off = if img_type == 1 { 0x80A0u64 } else { 0x9320u64 };
            if src_len < check_off + 1024 {
                return Ok(PatchProbeMatch::Mismatch);
            }
            let mut expected_block = [0u8; 1024];
            patch.read_exact(&mut expected_block)?;
            source.seek(SeekFrom::Start(check_off))?;
            let mut actual_block = [0u8; 1024];
            source.read_exact(&mut actual_block)?;
            if actual_block == expected_block {
                Ok(PatchProbeMatch::ExactMatch)
            } else {
                Ok(PatchProbeMatch::Mismatch)
            }
        }
        BinaryPatchFormat::Bps | BinaryPatchFormat::Ups => {
            if let Some(exp_crc) = hdr.expected_source_crc32 {
                let actual = stream_crc32(source)?;
                if actual == exp_crc {
                    Ok(PatchProbeMatch::ExactMatch)
                } else {
                    Ok(PatchProbeMatch::Mismatch)
                }
            } else {
                Ok(PatchProbeMatch::Plausible)
            }
        }
        BinaryPatchFormat::Vcdiff => {
            if hdr.vcdiff_secondary_compressor.is_some() {
                return Ok(PatchProbeMatch::Plausible);
            }
            probe_vcdiff_first_windows(source, src_len, patch)
        }
        BinaryPatchFormat::Ppf1 | BinaryPatchFormat::Ips | BinaryPatchFormat::Ips32 => {
            Ok(PatchProbeMatch::Plausible)
        }
    }
}

/// Applies any supported community binary patch (`VCDIFF/xdelta3`, `PPF1/2/3`, `BPS`, `UPS`, `IPS/IPS32`)
/// non-destructively from `source_path` + `patch_path` to `target_path`, invoking `on_progress(done, total)`
/// periodically so desktop/mobile UIs can render smooth progress bars on multi-GB PSP/PS3 ISOs.
pub fn apply_binary_patch_file<F>(
    source_path: impl AsRef<Path>,
    patch_path: impl AsRef<Path>,
    target_path: impl AsRef<Path>,
    mut on_progress: F,
) -> Result<BinaryPatchHeader>
where
    F: FnMut(u64, u64),
{
    let source_path = source_path.as_ref();
    let patch_path = patch_path.as_ref();
    let target_path = target_path.as_ref();

    let hdr = inspect_binary_patch_file(patch_path)?;

    if let Some(parent) = target_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // For VCDIFF patches using xdelta3 secondary compression (DJW/FGK/LZMA), delegate cleanly to
    // the system `xdelta3` binary when available on Desktop (never invoking any shell or script).
    if hdr.format == BinaryPatchFormat::Vcdiff {
        if let Some(comp_id) = hdr.vcdiff_secondary_compressor {
            return apply_vcdiff_via_system_xdelta3(
                source_path,
                patch_path,
                target_path,
                comp_id,
                hdr,
                &mut on_progress,
            );
        }
    }

    let mut source = File::open(source_path)?;
    let mut patch = BufReader::with_capacity(256 * 1024, File::open(patch_path)?);
    let mut target = OpenOptions::new()
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .open(target_path)?;

    apply_binary_patch_streams(&mut source, &mut patch, &mut target, &mut on_progress)?;
    target.flush()?;
    Ok(hdr)
}

/// Stream-based binary patch application usable both on files and in-memory `Cursor<Vec<u8>>` tests.
pub fn apply_binary_patch_streams<S, P, T, F>(
    source: &mut S,
    patch: &mut P,
    target: &mut T,
    mut on_progress: F,
) -> Result<BinaryPatchHeader>
where
    S: Read + Seek,
    P: Read + Seek,
    T: Read + Write + Seek,
    F: FnMut(u64, u64),
{
    let hdr = inspect_binary_patch_reader(patch)?;
    let patch_len = patch.seek(SeekFrom::End(0))?;
    patch.seek(SeekFrom::Start(0))?;
    source.seek(SeekFrom::Start(0))?;
    target.seek(SeekFrom::Start(0))?;

    match hdr.format {
        BinaryPatchFormat::Vcdiff => {
            apply_vcdiff(source, patch, target, patch_len, &mut on_progress)?;
        }
        BinaryPatchFormat::Ppf1 | BinaryPatchFormat::Ppf2 | BinaryPatchFormat::Ppf3 => {
            apply_ppf(
                source,
                patch,
                target,
                hdr.format,
                patch_len,
                &mut on_progress,
            )?;
        }
        BinaryPatchFormat::Bps => {
            apply_bps(source, patch, target, patch_len, &mut on_progress)?;
        }
        BinaryPatchFormat::Ups => {
            apply_ups(source, patch, target, patch_len, &mut on_progress)?;
        }
        BinaryPatchFormat::Ips => {
            apply_ips(source, patch, target, false, patch_len, &mut on_progress)?;
        }
        BinaryPatchFormat::Ips32 => {
            apply_ips(source, patch, target, true, patch_len, &mut on_progress)?;
        }
    }

    on_progress(patch_len, patch_len);
    Ok(hdr)
}

// ============================================================================
// RFC 3284 VCDIFF + xdelta3 (VCD_ADLER32 / VCD_APPHEADER / VCD_CODETABLE)
// ============================================================================

const VCD_DECOMPRESS: u8 = 0x01;
const VCD_CODETABLE: u8 = 0x02;
const VCD_APPHEADER: u8 = 0x04;

const VCD_SOURCE: u8 = 0x01;
const VCD_TARGET: u8 = 0x02;
const VCD_ADLER32: u8 = 0x04;

const INST_NOOP: u8 = 0;
const INST_ADD: u8 = 1;
const INST_RUN: u8 = 2;
const INST_COPY: u8 = 3;

#[derive(Debug, Clone, Copy)]
struct VcdiffOp {
    kind: u8,
    size: u8,
    mode: u8,
}

#[derive(Debug, Clone)]
struct VcdiffCodeTable {
    s_near: usize,
    s_same: usize,
    entries: [(VcdiffOp, VcdiffOp); 256],
}

impl VcdiffCodeTable {
    /// Standard RFC 3284 Section 5.6 default 256-entry instruction code table.
    fn default_table() -> Self {
        let noop = VcdiffOp {
            kind: INST_NOOP,
            size: 0,
            mode: 0,
        };
        let mut entries = [(noop, noop); 256];

        // 0: RUN size=0
        entries[0] = (
            VcdiffOp {
                kind: INST_RUN,
                size: 0,
                mode: 0,
            },
            noop,
        );
        // 1..=18: ADD size=0, 1..=17
        for i in 0..18u8 {
            entries[1 + i as usize] = (
                VcdiffOp {
                    kind: INST_ADD,
                    size: i,
                    mode: 0,
                },
                noop,
            );
        }
        // 19..=162: COPY for modes 0..=8, size=0, 4..=18
        let mut idx = 19usize;
        for mode in 0..=8u8 {
            entries[idx] = (
                VcdiffOp {
                    kind: INST_COPY,
                    size: 0,
                    mode,
                },
                noop,
            );
            idx += 1;
            for size in 4..=18u8 {
                entries[idx] = (
                    VcdiffOp {
                        kind: INST_COPY,
                        size,
                        mode,
                    },
                    noop,
                );
                idx += 1;
            }
        }
        // 163..=234: ADD (1..=4) + COPY (4..=6) for modes 0..=5
        for mode in 0..=5u8 {
            for add_sz in 1..=4u8 {
                for copy_sz in 4..=6u8 {
                    entries[idx] = (
                        VcdiffOp {
                            kind: INST_ADD,
                            size: add_sz,
                            mode: 0,
                        },
                        VcdiffOp {
                            kind: INST_COPY,
                            size: copy_sz,
                            mode,
                        },
                    );
                    idx += 1;
                }
            }
        }
        // 235..=246: ADD (1..=4) + COPY (4) for modes 6..=8
        for mode in 6..=8u8 {
            for add_sz in 1..=4u8 {
                entries[idx] = (
                    VcdiffOp {
                        kind: INST_ADD,
                        size: add_sz,
                        mode: 0,
                    },
                    VcdiffOp {
                        kind: INST_COPY,
                        size: 4,
                        mode,
                    },
                );
                idx += 1;
            }
        }
        // 247..=255: COPY (4) + ADD (1) for modes 0..=8
        for mode in 0..=8u8 {
            entries[idx] = (
                VcdiffOp {
                    kind: INST_COPY,
                    size: 4,
                    mode,
                },
                VcdiffOp {
                    kind: INST_ADD,
                    size: 1,
                    mode: 0,
                },
            );
            idx += 1;
        }
        debug_assert_eq!(idx, 256);

        Self {
            s_near: 4,
            s_same: 3,
            entries,
        }
    }

    fn to_rfc3284_bytes(&self) -> [u8; 1536] {
        let mut out = [0u8; 1536];
        for (i, (a, b)) in self.entries.iter().enumerate() {
            out[i] = a.kind;
            out[256 + i] = b.kind;
            out[512 + i] = a.size;
            out[768 + i] = b.size;
            out[1024 + i] = a.mode;
            out[1280 + i] = b.mode;
        }
        out
    }

    fn from_rfc3284_bytes(s_near: usize, s_same: usize, raw: &[u8]) -> Result<Self> {
        if raw.len() != 1536 {
            return Err(VfsError::InvalidPatch(format!(
                "VCDIFF custom code table decoded to {} bytes (expected 1536)",
                raw.len()
            )));
        }
        let noop = VcdiffOp {
            kind: INST_NOOP,
            size: 0,
            mode: 0,
        };
        let mut entries = [(noop, noop); 256];
        for i in 0..256 {
            entries[i] = (
                VcdiffOp {
                    kind: raw[i],
                    size: raw[512 + i],
                    mode: raw[1024 + i],
                },
                VcdiffOp {
                    kind: raw[256 + i],
                    size: raw[768 + i],
                    mode: raw[1280 + i],
                },
            );
        }
        Ok(Self {
            s_near,
            s_same,
            entries,
        })
    }
}

struct VcdiffAddressCache {
    near: Vec<u64>,
    next_slot: usize,
    same: Vec<u64>,
    s_near: usize,
    s_same: usize,
}

impl VcdiffAddressCache {
    fn new(s_near: usize, s_same: usize) -> Self {
        Self {
            near: vec![0u64; s_near],
            next_slot: 0,
            same: vec![0u64; s_same * 256],
            s_near,
            s_same,
        }
    }

    fn reset(&mut self) {
        self.near.fill(0);
        self.next_slot = 0;
        self.same.fill(0);
    }

    fn update(&mut self, addr: u64) {
        if self.s_near > 0 {
            self.near[self.next_slot] = addr;
            self.next_slot = (self.next_slot + 1) % self.s_near;
        }
        if self.s_same > 0 {
            let slot = (addr as usize) % (self.s_same * 256);
            self.same[slot] = addr;
        }
    }

    fn decode(
        &mut self,
        here: u64,
        mode: u8,
        addr_data: &[u8],
        addr_pos: &mut usize,
    ) -> Result<u64> {
        let mode_usize = usize::from(mode);
        let addr = if mode_usize == 0 {
            // VCD_SELF
            read_vcdiff_varint_slice(addr_data, addr_pos)?
        } else if mode_usize == 1 {
            // VCD_HERE
            let delta = read_vcdiff_varint_slice(addr_data, addr_pos)?;
            here.checked_sub(delta).ok_or_else(|| {
                VfsError::InvalidPatch(format!(
                    "VCDIFF HERE address underflow (here={here}, delta={delta})"
                ))
            })?
        } else if mode_usize < 2 + self.s_near {
            let slot = mode_usize - 2;
            let delta = read_vcdiff_varint_slice(addr_data, addr_pos)?;
            self.near[slot]
                .checked_add(delta)
                .ok_or_else(|| VfsError::InvalidPatch("VCDIFF NEAR address overflow".into()))?
        } else if mode_usize < 2 + self.s_near + self.s_same {
            let m = mode_usize - (2 + self.s_near);
            if *addr_pos >= addr_data.len() {
                return Err(VfsError::InvalidPatch(
                    "VCDIFF address section EOF reading SAME byte".into(),
                ));
            }
            let b = usize::from(addr_data[*addr_pos]);
            *addr_pos += 1;
            self.same[m * 256 + b]
        } else {
            return Err(VfsError::InvalidPatch(format!(
                "VCDIFF invalid address mode {mode} (s_near={}, s_same={})",
                self.s_near, self.s_same
            )));
        };

        self.update(addr);
        Ok(addr)
    }
}

struct ParsedVcdiffPreamble {
    secondary_compressor: Option<u8>,
    code_table: VcdiffCodeTable,
    app_header: Option<String>,
}

fn parse_vcdiff_preamble<R: Read>(reader: &mut R) -> Result<ParsedVcdiffPreamble> {
    let mut magic = [0u8; 5];
    reader.read_exact(&mut magic)?;
    if magic[0..4] != [0xD6, 0xC3, 0xC4, 0x00] {
        return Err(VfsError::InvalidPatch("missing VCDIFF magic header".into()));
    }
    let hdr_ind = magic[4];

    let secondary_compressor = if (hdr_ind & VCD_DECOMPRESS) != 0 {
        Some(read_u8(reader)?)
    } else {
        None
    };

    let code_table = if (hdr_ind & VCD_CODETABLE) != 0 {
        let table_len = read_vcdiff_varint_reader(reader)? as usize;
        if !(2..=1024 * 1024).contains(&table_len) {
            return Err(VfsError::InvalidPatch(format!(
                "invalid VCDIFF custom code table length {table_len}"
            )));
        }
        let s_near = usize::from(read_u8(reader)?);
        let s_same = usize::from(read_u8(reader)?);
        let mut encoded = vec![0u8; table_len - 2];
        reader.read_exact(&mut encoded)?;
        let default_bytes = VcdiffCodeTable::default_table().to_rfc3284_bytes();
        let mut src_cursor = std::io::Cursor::new(&default_bytes[..]);
        let mut patch_cursor = std::io::Cursor::new(&encoded[..]);
        let mut decoded_table = std::io::Cursor::new(Vec::<u8>::with_capacity(1536));
        apply_vcdiff(
            &mut src_cursor,
            &mut patch_cursor,
            &mut decoded_table,
            encoded.len() as u64,
            &mut |_, _| {},
        )?;
        VcdiffCodeTable::from_rfc3284_bytes(s_near, s_same, &decoded_table.into_inner())?
    } else {
        VcdiffCodeTable::default_table()
    };

    let app_header = if (hdr_ind & VCD_APPHEADER) != 0 {
        let app_len = read_vcdiff_varint_reader(reader)? as usize;
        if app_len > 1024 * 1024 {
            return Err(VfsError::InvalidPatch(format!(
                "VCDIFF application header too large ({app_len} bytes)"
            )));
        }
        let mut app_bytes = vec![0u8; app_len];
        reader.read_exact(&mut app_bytes)?;
        let text = String::from_utf8_lossy(&app_bytes)
            .trim_matches(|c: char| c == '\0' || c.is_whitespace())
            .to_string();
        (!text.is_empty()).then_some(text)
    } else {
        None
    };

    Ok(ParsedVcdiffPreamble {
        secondary_compressor,
        code_table,
        app_header,
    })
}

fn inspect_vcdiff_header<R: Read + Seek>(reader: &mut R) -> Result<BinaryPatchHeader> {
    let pre = parse_vcdiff_preamble(reader)?;
    Ok(BinaryPatchHeader {
        format: BinaryPatchFormat::Vcdiff,
        description: pre.app_header,
        extended_metadata: None,
        expected_source_size: None,
        expected_target_size: None,
        expected_source_crc32: None,
        vcdiff_secondary_compressor: pre.secondary_compressor,
    })
}

fn probe_vcdiff_first_windows<S: Read + Seek, P: Read + Seek>(
    source: &mut S,
    source_len: u64,
    patch: &mut P,
) -> Result<PatchProbeMatch> {
    patch.seek(SeekFrom::Start(0))?;
    let pre = parse_vcdiff_preamble(patch)?;
    if pre.secondary_compressor.is_some() {
        return Ok(PatchProbeMatch::Plausible);
    }

    let mut cache = VcdiffAddressCache::new(pre.code_table.s_near, pre.code_table.s_same);
    let mut target_prefix: Vec<u8> = Vec::new();
    let mut verified_adler = false;

    // Probe up to 4 windows (enough to hit the first VCD_SOURCE + VCD_ADLER32 window without scanning the full patch).
    for _ in 0..4 {
        let Some(win_ind) = read_optional_u8(patch)? else {
            break;
        };
        let has_source = (win_ind & VCD_SOURCE) != 0;
        let has_target = (win_ind & VCD_TARGET) != 0;
        let has_adler = (win_ind & VCD_ADLER32) != 0;
        if has_source && has_target {
            return Ok(PatchProbeMatch::Mismatch);
        }

        let (copy_len, copy_off) = if has_source || has_target {
            let len = read_vcdiff_varint_reader(patch)?;
            let off = read_vcdiff_varint_reader(patch)?;
            (len, off)
        } else {
            (0, 0)
        };

        if has_source
            && copy_off
                .checked_add(copy_len)
                .is_none_or(|e| e > source_len)
        {
            return Ok(PatchProbeMatch::Mismatch);
        }
        if has_target
            && copy_off
                .checked_add(copy_len)
                .is_none_or(|e| e > target_prefix.len() as u64)
        {
            return Ok(PatchProbeMatch::Mismatch);
        }

        let delta_len = read_vcdiff_varint_reader(patch)? as usize;
        if delta_len > 128 * 1024 * 1024 {
            return Ok(PatchProbeMatch::Plausible);
        }
        let mut delta = vec![0u8; delta_len];
        patch.read_exact(&mut delta)?;

        let copy_buf = if has_source {
            let mut b = vec![0u8; copy_len as usize];
            source.seek(SeekFrom::Start(copy_off))?;
            source.read_exact(&mut b)?;
            b
        } else if has_target {
            target_prefix[copy_off as usize..(copy_off + copy_len) as usize].to_vec()
        } else {
            Vec::new()
        };

        match decode_vcdiff_window(&delta, &copy_buf, has_adler, &pre.code_table, &mut cache) {
            Ok(win_out) => {
                if has_adler && has_source {
                    verified_adler = true;
                    break;
                }
                if target_prefix.len() < 16 * 1024 * 1024 {
                    target_prefix.extend_from_slice(&win_out);
                }
            }
            Err(VfsError::PatchSourceMismatch(_)) => return Ok(PatchProbeMatch::Mismatch),
            Err(_) => return Ok(PatchProbeMatch::Mismatch),
        }
    }

    if verified_adler {
        Ok(PatchProbeMatch::ExactMatch)
    } else {
        Ok(PatchProbeMatch::Plausible)
    }
}

fn apply_vcdiff<S, P, T, F>(
    source: &mut S,
    patch: &mut P,
    target: &mut T,
    patch_len: u64,
    on_progress: &mut F,
) -> Result<()>
where
    S: Read + Seek,
    P: Read + Seek,
    T: Read + Write + Seek,
    F: FnMut(u64, u64),
{
    let pre = parse_vcdiff_preamble(patch)?;
    if let Some(comp_id) = pre.secondary_compressor {
        return Err(VfsError::InvalidPatch(format!(
            "VCDIFF secondary compressor id={comp_id} ({}) requires external xdelta3 tool",
            vcdiff_secondary_name(comp_id)
        )));
    }

    let source_len = source.seek(SeekFrom::End(0))?;
    let mut cache = VcdiffAddressCache::new(pre.code_table.s_near, pre.code_table.s_same);
    let mut target_written = 0u64;
    let mut copy_buf: Vec<u8> = Vec::new();
    let mut delta_buf: Vec<u8> = Vec::new();

    while let Some(win_ind) = read_optional_u8(patch)? {
        let has_source = (win_ind & VCD_SOURCE) != 0;
        let has_target = (win_ind & VCD_TARGET) != 0;
        let has_adler = (win_ind & VCD_ADLER32) != 0;
        if has_source && has_target {
            return Err(VfsError::InvalidPatch(
                "VCDIFF window sets both VCD_SOURCE and VCD_TARGET".into(),
            ));
        }

        let (copy_len, copy_off) = if has_source || has_target {
            let len = read_vcdiff_varint_reader(patch)?;
            let off = read_vcdiff_varint_reader(patch)?;
            (len, off)
        } else {
            (0, 0)
        };

        let delta_len = read_vcdiff_varint_reader(patch)? as usize;
        if delta_len > 256 * 1024 * 1024 {
            return Err(VfsError::InvalidPatch(format!(
                "VCDIFF window delta encoding too large ({delta_len} bytes)"
            )));
        }
        delta_buf.resize(delta_len, 0);
        patch.read_exact(&mut delta_buf)?;

        copy_buf.clear();
        if has_source {
            let end = copy_off.checked_add(copy_len).ok_or_else(|| {
                VfsError::PatchSourceMismatch("VCDIFF source window offset overflow".into())
            })?;
            if end > source_len {
                return Err(VfsError::PatchSourceMismatch(format!(
                    "patch expects source range [0x{copy_off:x}..0x{end:x}], but source file is only {source_len} bytes (wrong clean ISO/disc?)"
                )));
            }
            copy_buf.resize(copy_len as usize, 0);
            source.seek(SeekFrom::Start(copy_off))?;
            source.read_exact(&mut copy_buf)?;
        } else if has_target {
            let end = copy_off.checked_add(copy_len).ok_or_else(|| {
                VfsError::InvalidPatch("VCDIFF target window offset overflow".into())
            })?;
            if end > target_written {
                return Err(VfsError::InvalidPatch(format!(
                    "VCDIFF target copy window [0x{copy_off:x}..0x{end:x}] exceeds written output ({target_written} bytes)"
                )));
            }
            copy_buf.resize(copy_len as usize, 0);
            target.flush()?;
            target.seek(SeekFrom::Start(copy_off))?;
            target.read_exact(&mut copy_buf)?;
            target.seek(SeekFrom::Start(target_written))?;
        }

        let out_window = decode_vcdiff_window(
            &delta_buf,
            &copy_buf,
            has_adler,
            &pre.code_table,
            &mut cache,
        )?;
        target.write_all(&out_window)?;
        target_written = target_written.saturating_add(out_window.len() as u64);

        let cur_patch_pos = patch.stream_position().unwrap_or(patch_len);
        on_progress(cur_patch_pos.min(patch_len), patch_len);
    }

    Ok(())
}

fn decode_vcdiff_window(
    delta: &[u8],
    copy_window: &[u8],
    has_adler: bool,
    table: &VcdiffCodeTable,
    cache: &mut VcdiffAddressCache,
) -> Result<Vec<u8>> {
    let mut pos = 0usize;
    let target_len = read_vcdiff_varint_slice(delta, &mut pos)? as usize;
    if target_len > 256 * 1024 * 1024 {
        return Err(VfsError::InvalidPatch(format!(
            "VCDIFF target window size too large ({target_len} bytes)"
        )));
    }
    if pos >= delta.len() {
        return Err(VfsError::InvalidPatch(
            "VCDIFF window truncated at delta indicator".into(),
        ));
    }
    let delta_ind = delta[pos];
    pos += 1;
    if delta_ind != 0 {
        return Err(VfsError::InvalidPatch(format!(
            "VCDIFF secondary section compression (delta_indicator=0x{delta_ind:02x}) not supported in pure-Rust path"
        )));
    }

    let data_len = read_vcdiff_varint_slice(delta, &mut pos)? as usize;
    let inst_len = read_vcdiff_varint_slice(delta, &mut pos)? as usize;
    let addr_len = read_vcdiff_varint_slice(delta, &mut pos)? as usize;

    let expected_adler = if has_adler {
        if pos + 4 > delta.len() {
            return Err(VfsError::InvalidPatch(
                "VCDIFF window truncated at Adler-32 checksum".into(),
            ));
        }
        let cksum = u32::from_be_bytes(delta[pos..pos + 4].try_into().unwrap());
        pos += 4;
        Some(cksum)
    } else {
        None
    };

    let sections_end = pos
        .checked_add(data_len)
        .and_then(|v| v.checked_add(inst_len))
        .and_then(|v| v.checked_add(addr_len))
        .ok_or_else(|| VfsError::InvalidPatch("VCDIFF section length overflow".into()))?;
    if sections_end > delta.len() {
        return Err(VfsError::InvalidPatch(format!(
            "VCDIFF window sections exceed delta length ({sections_end} > {})",
            delta.len()
        )));
    }

    let data_sec = &delta[pos..pos + data_len];
    let inst_sec = &delta[pos + data_len..pos + data_len + inst_len];
    let addr_sec = &delta[pos + data_len + inst_len..sections_end];

    let mut data_pos = 0usize;
    let mut inst_pos = 0usize;
    let mut addr_pos = 0usize;

    cache.reset();
    let copy_len = copy_window.len() as u64;
    let mut out = Vec::with_capacity(target_len);

    while inst_pos < inst_sec.len() {
        let code = inst_sec[inst_pos] as usize;
        inst_pos += 1;
        let (op1, op2) = table.entries[code];
        for op in [op1, op2] {
            if op.kind == INST_NOOP {
                continue;
            }
            let size = if op.size == 0 {
                read_vcdiff_varint_slice(inst_sec, &mut inst_pos)? as usize
            } else {
                usize::from(op.size)
            };
            match op.kind {
                INST_ADD => {
                    if data_pos + size > data_sec.len() {
                        return Err(VfsError::InvalidPatch(
                            "VCDIFF ADD overflows data section".into(),
                        ));
                    }
                    out.extend_from_slice(&data_sec[data_pos..data_pos + size]);
                    data_pos += size;
                }
                INST_RUN => {
                    if data_pos >= data_sec.len() {
                        return Err(VfsError::InvalidPatch(
                            "VCDIFF RUN overflows data section".into(),
                        ));
                    }
                    let byte = data_sec[data_pos];
                    data_pos += 1;
                    out.resize(out.len() + size, byte);
                }
                INST_COPY => {
                    let here = copy_len + out.len() as u64;
                    let addr = cache.decode(here, op.mode, addr_sec, &mut addr_pos)?;
                    let copy_end = addr.checked_add(size as u64).ok_or_else(|| {
                        VfsError::InvalidPatch("VCDIFF COPY address overflow".into())
                    })?;
                    if copy_end <= copy_len {
                        let a = addr as usize;
                        out.extend_from_slice(&copy_window[a..a + size]);
                    } else if addr >= copy_len {
                        let rel = (addr - copy_len) as usize;
                        if rel >= out.len() {
                            return Err(VfsError::InvalidPatch(
                                "VCDIFF target COPY starts beyond emitted bytes".into(),
                            ));
                        }
                        for k in 0..size {
                            let b = out[rel + k];
                            out.push(b);
                        }
                    } else {
                        // Spans boundary from copy_window into target out
                        for k in 0..size as u64 {
                            let cur = addr + k;
                            let b = if cur < copy_len {
                                copy_window[cur as usize]
                            } else {
                                let rel = (cur - copy_len) as usize;
                                *out.get(rel).ok_or_else(|| {
                                    VfsError::InvalidPatch(
                                        "VCDIFF cross-boundary COPY out of range".into(),
                                    )
                                })?
                            };
                            out.push(b);
                        }
                    }
                }
                other => {
                    return Err(VfsError::InvalidPatch(format!(
                        "VCDIFF unknown instruction kind {other}"
                    )));
                }
            }
        }
    }

    if out.len() != target_len {
        return Err(VfsError::InvalidPatch(format!(
            "VCDIFF window produced {} bytes (expected {target_len})",
            out.len()
        )));
    }

    if let Some(expected) = expected_adler {
        let actual = adler32(&out);
        if actual != expected {
            return Err(VfsError::PatchSourceMismatch(format!(
                "VCDIFF Adler-32 checksum mismatch (expected 0x{expected:08x}, got 0x{actual:08x}) — verify you have a clean, unmodified original Japanese ISO dump matching this patch"
            )));
        }
    }

    Ok(out)
}

fn vcdiff_secondary_name(id: u8) -> &'static str {
    match id {
        1 => "DJW Huffman",
        2 => "LZMA",
        16 => "FGK Huffman",
        _ => "custom",
    }
}

fn apply_vcdiff_via_system_xdelta3<F>(
    source_path: &Path,
    patch_path: &Path,
    target_path: &Path,
    comp_id: u8,
    hdr: BinaryPatchHeader,
    on_progress: &mut F,
) -> Result<BinaryPatchHeader>
where
    F: FnMut(u64, u64),
{
    #[cfg(not(target_os = "android"))]
    {
        use std::process::Command;

        on_progress(0, 100);
        let status = Command::new("xdelta3")
            .arg("-d")
            .arg("-f")
            .arg("-s")
            .arg(source_path)
            .arg(patch_path)
            .arg(target_path)
            .output();
        match status {
            Ok(output) if output.status.success() => {
                on_progress(100, 100);
                Ok(hdr)
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let lower = stderr.to_ascii_lowercase();
                if lower.contains("checksum")
                    || lower.contains("mismatch")
                    || lower.contains("source")
                {
                    return Err(VfsError::PatchSourceMismatch(format!(
                        "xdelta3 rejected source file: {stderr}"
                    )));
                }
                Err(VfsError::InvalidPatch(format!("xdelta3 failed: {stderr}")))
            }
            Err(_) => Err(VfsError::InvalidPatch(format!(
                "this xdelta3 patch uses {} secondary compression (id={comp_id}). Install `xdelta3` on your system PATH (e.g. `brew install xdelta` on macOS or `apt install xdelta3` on Linux) and drop the patch again.",
                vcdiff_secondary_name(comp_id)
            ))),
        }
    }
    #[cfg(target_os = "android")]
    {
        let _ = (source_path, patch_path, target_path, hdr, on_progress);
        Err(VfsError::InvalidPatch(format!(
            "this xdelta3 patch uses {} secondary compression (id={comp_id}), which is not supported on Android; re-encode the patch with `xdelta3 -S none` or apply on desktop",
            vcdiff_secondary_name(comp_id)
        )))
    }
}

/// Pure-Rust RFC 1950 Adler-32 (used by xdelta3 `VCD_ADLER32`).
pub fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65521;
    let mut a = 1u32;
    let mut b = 0u32;
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        a %= MOD_ADLER;
        b %= MOD_ADLER;
    }
    (b << 16) | a
}

// ============================================================================
// PlayStation Patch Format (PPF v1 / v2 / v3)
// ============================================================================

fn inspect_ppf_header<R: Read + Seek>(
    reader: &mut R,
    format: BinaryPatchFormat,
    file_len: u64,
) -> Result<BinaryPatchHeader> {
    if file_len < 56 {
        return Err(VfsError::InvalidPatch(
            "PPF file shorter than 56 bytes".into(),
        ));
    }
    reader.seek(SeekFrom::Start(0))?;
    let mut hdr = [0u8; 56];
    reader.read_exact(&mut hdr)?;
    let desc = String::from_utf8_lossy(&hdr[6..56])
        .trim_matches(|c: char| c == '\0' || c.is_whitespace())
        .to_string();
    let description = (!desc.is_empty()).then_some(desc);

    let expected_source_size = if format == BinaryPatchFormat::Ppf2 {
        if file_len < 60 + 1024 {
            return Err(VfsError::InvalidPatch("PPF2 header truncated".into()));
        }
        let mut sz = [0u8; 4];
        reader.read_exact(&mut sz)?;
        Some(u64::from(u32::from_le_bytes(sz)))
    } else {
        None
    };

    let (extended_metadata, _) = read_ppf_file_id_diz(reader, file_len)?;

    Ok(BinaryPatchHeader {
        format,
        description,
        extended_metadata,
        expected_source_size,
        expected_target_size: None,
        expected_source_crc32: None,
        vcdiff_secondary_compressor: None,
    })
}

fn read_ppf_file_id_diz<R: Read + Seek>(
    reader: &mut R,
    file_len: u64,
) -> Result<(Option<String>, u64)> {
    // PPF2/PPF3 optionally append `@BEGIN_FILE_ID.DIZ<text>@END_FILE_ID.DIZ<u16_len>` at EOF.
    let probe_len = file_len.min(4096) as usize;
    if probe_len < 36 {
        return Ok((None, file_len));
    }
    reader.seek(SeekFrom::Start(file_len - probe_len as u64))?;
    let mut tail = vec![0u8; probe_len];
    reader.read_exact(&mut tail)?;

    const BEGIN_TAG: &[u8] = b"@BEGIN_FILE_ID.DIZ";
    const END_TAG: &[u8] = b"@END_FILE_ID.DIZ";
    if let Some(begin_pos) = find_subslice(&tail, BEGIN_TAG) {
        let body_start = begin_pos + BEGIN_TAG.len();
        if let Some(end_rel) = find_subslice(&tail[body_start..], END_TAG) {
            let diz = String::from_utf8_lossy(&tail[body_start..body_start + end_rel])
                .trim_matches(|c: char| c == '\0' || c.is_whitespace())
                .to_string();
            let data_end = file_len - probe_len as u64 + begin_pos as u64;
            return Ok(((!diz.is_empty()).then_some(diz), data_end));
        }
    }
    Ok((None, file_len))
}

fn apply_ppf<S, P, T, F>(
    source: &mut S,
    patch: &mut P,
    target: &mut T,
    format: BinaryPatchFormat,
    patch_len: u64,
    on_progress: &mut F,
) -> Result<()>
where
    S: Read + Seek,
    P: Read + Seek,
    T: Read + Write + Seek,
    F: FnMut(u64, u64),
{
    let src_len = source.seek(SeekFrom::End(0))?;
    let (_, data_end) = read_ppf_file_id_diz(patch, patch_len)?;

    let (data_start, is_64bit, has_undo) = match format {
        BinaryPatchFormat::Ppf1 => (56u64, false, false),
        BinaryPatchFormat::Ppf2 => {
            patch.seek(SeekFrom::Start(56))?;
            let mut sz_buf = [0u8; 4];
            patch.read_exact(&mut sz_buf)?;
            let expected_len = u64::from(u32::from_le_bytes(sz_buf));
            if src_len != expected_len {
                return Err(VfsError::PatchSourceMismatch(format!(
                    "PPF2 expects source file size {expected_len} bytes, got {src_len} bytes"
                )));
            }
            let mut exp_block = [0u8; 1024];
            patch.read_exact(&mut exp_block)?;
            if src_len < 0x9320 + 1024 {
                return Err(VfsError::PatchSourceMismatch(
                    "source file too small for PPF2 blockcheck at 0x9320".into(),
                ));
            }
            source.seek(SeekFrom::Start(0x9320))?;
            let mut act_block = [0u8; 1024];
            source.read_exact(&mut act_block)?;
            if act_block != exp_block {
                return Err(VfsError::PatchSourceMismatch(
                    "PPF2 1024-byte blockcheck mismatch — wrong ISO or modified dump".into(),
                ));
            }
            (56 + 4 + 1024, false, false)
        }
        BinaryPatchFormat::Ppf3 => {
            patch.seek(SeekFrom::Start(56))?;
            let mut flags = [0u8; 4];
            patch.read_exact(&mut flags)?;
            let img_type = flags[0];
            let blockcheck = flags[1] != 0;
            let undo = flags[2] != 0;
            let mut start = 60u64;
            if blockcheck {
                let check_off = if img_type == 1 { 0x80A0u64 } else { 0x9320u64 };
                if src_len < check_off + 1024 {
                    return Err(VfsError::PatchSourceMismatch(
                        "source file too small for PPF3 blockcheck".into(),
                    ));
                }
                let mut exp_block = [0u8; 1024];
                patch.read_exact(&mut exp_block)?;
                source.seek(SeekFrom::Start(check_off))?;
                let mut act_block = [0u8; 1024];
                source.read_exact(&mut act_block)?;
                if act_block != exp_block {
                    return Err(VfsError::PatchSourceMismatch(
                        "PPF3 1024-byte blockcheck mismatch — wrong ISO or modified dump".into(),
                    ));
                }
                start += 1024;
            }
            (start, true, undo)
        }
        _ => unreachable!(),
    };

    // Stream-copy clean source into target (first half of progress bar).
    copy_stream_with_progress(source, target, src_len, |done, total| {
        on_progress(done / 2, total.max(1));
    })?;

    patch.seek(SeekFrom::Start(data_start))?;
    let mut pos = data_start;
    let mut buf = [0u8; 256];

    while pos < data_end {
        let offset = if is_64bit {
            if pos + 9 > data_end {
                return Err(VfsError::InvalidPatch("truncated PPF3 hunk header".into()));
            }
            let mut b = [0u8; 8];
            patch.read_exact(&mut b)?;
            pos += 8;
            u64::from_le_bytes(b)
        } else {
            if pos + 5 > data_end {
                return Err(VfsError::InvalidPatch(
                    "truncated PPF1/2 hunk header".into(),
                ));
            }
            let mut b = [0u8; 4];
            patch.read_exact(&mut b)?;
            pos += 4;
            u64::from(u32::from_le_bytes(b))
        };
        let len = usize::from(read_u8(patch)?);
        pos += 1;
        let record_bytes = if has_undo { len * 2 } else { len } as u64;
        if pos + record_bytes > data_end {
            return Err(VfsError::InvalidPatch("truncated PPF hunk payload".into()));
        }
        patch.read_exact(&mut buf[..len])?;
        if has_undo {
            // Skip undo bytes
            patch.seek(SeekFrom::Current(len as i64))?;
        }
        pos += record_bytes;

        target.seek(SeekFrom::Start(offset))?;
        target.write_all(&buf[..len])?;
        on_progress(
            src_len / 2 + ((pos - data_start) * (src_len / 2)) / (data_end - data_start).max(1),
            src_len.max(1),
        );
    }

    Ok(())
}

// ============================================================================
// Beat Patch System (BPS1)
// ============================================================================

fn inspect_bps_header<R: Read + Seek>(reader: &mut R, file_len: u64) -> Result<BinaryPatchHeader> {
    if file_len < 16 {
        return Err(VfsError::InvalidPatch(
            "BPS file shorter than 16 bytes".into(),
        ));
    }
    reader.seek(SeekFrom::Start(0))?;
    let mut magic = [0u8; 4];
    reader.read_exact(&mut magic)?;
    if &magic != b"BPS1" {
        return Err(VfsError::InvalidPatch("missing BPS1 magic".into()));
    }
    let source_size = read_byuu_varint(reader)?;
    let target_size = read_byuu_varint(reader)?;
    let meta_size = read_byuu_varint(reader)? as usize;
    if meta_size > 4 * 1024 * 1024 {
        return Err(VfsError::InvalidPatch(
            "BPS metadata exceeds 4 MiB limit".into(),
        ));
    }
    let mut meta_bytes = vec![0u8; meta_size];
    reader.read_exact(&mut meta_bytes)?;
    let meta_text = String::from_utf8_lossy(&meta_bytes).trim().to_string();

    reader.seek(SeekFrom::Start(file_len - 12))?;
    let mut foot = [0u8; 12];
    reader.read_exact(&mut foot)?;
    let source_crc = u32::from_le_bytes(foot[0..4].try_into().unwrap());

    Ok(BinaryPatchHeader {
        format: BinaryPatchFormat::Bps,
        description: None,
        extended_metadata: (!meta_text.is_empty()).then_some(meta_text),
        expected_source_size: Some(source_size),
        expected_target_size: Some(target_size),
        expected_source_crc32: Some(source_crc),
        vcdiff_secondary_compressor: None,
    })
}

fn apply_bps<S, P, T, F>(
    source: &mut S,
    patch: &mut P,
    target: &mut T,
    patch_len: u64,
    on_progress: &mut F,
) -> Result<()>
where
    S: Read + Seek,
    P: Read + Seek,
    T: Read + Write + Seek,
    F: FnMut(u64, u64),
{
    if patch_len < 16 {
        return Err(VfsError::InvalidPatch("BPS file too small".into()));
    }
    // Verify patch file CRC-32 (covers bytes 0..patch_len - 4).
    patch.seek(SeekFrom::Start(0))?;
    let actual_patch_crc = stream_crc32_bounded(patch, patch_len - 4)?;
    let mut foot = [0u8; 12];
    patch.seek(SeekFrom::Start(patch_len - 12))?;
    patch.read_exact(&mut foot)?;
    let expected_src_crc = u32::from_le_bytes(foot[0..4].try_into().unwrap());
    let expected_tgt_crc = u32::from_le_bytes(foot[4..8].try_into().unwrap());
    let expected_patch_crc = u32::from_le_bytes(foot[8..12].try_into().unwrap());
    if actual_patch_crc != expected_patch_crc {
        return Err(VfsError::InvalidPatch(format!(
            "BPS patch file CRC32 mismatch (expected 0x{expected_patch_crc:08x}, got 0x{actual_patch_crc:08x})"
        )));
    }

    patch.seek(SeekFrom::Start(4))?;
    let source_size = read_byuu_varint(patch)?;
    let target_size = read_byuu_varint(patch)?;
    let meta_size = read_byuu_varint(patch)?;
    patch.seek(SeekFrom::Current(meta_size as i64))?;

    let actual_src_len = source.seek(SeekFrom::End(0))?;
    if actual_src_len != source_size {
        return Err(VfsError::PatchSourceMismatch(format!(
            "BPS expects source size {source_size} bytes, got {actual_src_len} bytes"
        )));
    }
    let actual_src_crc = stream_crc32(source)?;
    if actual_src_crc != expected_src_crc {
        return Err(VfsError::PatchSourceMismatch(format!(
            "BPS source CRC32 mismatch (expected 0x{expected_src_crc:08x}, got 0x{actual_src_crc:08x})"
        )));
    }

    let commands_end = patch_len - 12;
    let mut out_offset = 0u64;
    let mut src_rel_off = 0i64;
    let mut tgt_rel_off = 0i64;
    let mut tgt_hasher = crc32fast::Hasher::new();
    let mut buf = vec![0u8; 64 * 1024];

    while patch.stream_position()? < commands_end {
        let data = read_byuu_varint(patch)?;
        let action = data & 3;
        let length = (data >> 2) + 1;

        match action {
            0 => {
                // SourceRead
                source.seek(SeekFrom::Start(out_offset))?;
                let mut rem = length;
                while rem > 0 {
                    let take = rem.min(buf.len() as u64) as usize;
                    source.read_exact(&mut buf[..take])?;
                    tgt_hasher.update(&buf[..take]);
                    target.write_all(&buf[..take])?;
                    out_offset += take as u64;
                    rem -= take as u64;
                }
            }
            1 => {
                // TargetRead
                let mut rem = length;
                while rem > 0 {
                    let take = rem.min(buf.len() as u64) as usize;
                    patch.read_exact(&mut buf[..take])?;
                    tgt_hasher.update(&buf[..take]);
                    target.write_all(&buf[..take])?;
                    out_offset += take as u64;
                    rem -= take as u64;
                }
            }
            2 => {
                // SourceCopy
                let raw = read_byuu_varint(patch)?;
                let signed = if (raw & 1) != 0 {
                    -((raw >> 1) as i64)
                } else {
                    (raw >> 1) as i64
                };
                src_rel_off += signed;
                if src_rel_off < 0 || (src_rel_off as u64) + length > source_size {
                    return Err(VfsError::InvalidPatch(
                        "BPS SourceCopy out of bounds".into(),
                    ));
                }
                source.seek(SeekFrom::Start(src_rel_off as u64))?;
                let mut rem = length;
                while rem > 0 {
                    let take = rem.min(buf.len() as u64) as usize;
                    source.read_exact(&mut buf[..take])?;
                    tgt_hasher.update(&buf[..take]);
                    target.write_all(&buf[..take])?;
                    out_offset += take as u64;
                    src_rel_off += take as i64;
                    rem -= take as u64;
                }
            }
            3 => {
                // TargetCopy (must support overlapping RLE copies)
                let raw = read_byuu_varint(patch)?;
                let signed = if (raw & 1) != 0 {
                    -((raw >> 1) as i64)
                } else {
                    (raw >> 1) as i64
                };
                tgt_rel_off += signed;
                if tgt_rel_off < 0 || (tgt_rel_off as u64) >= out_offset {
                    return Err(VfsError::InvalidPatch(
                        "BPS TargetCopy out of bounds".into(),
                    ));
                }
                target.flush()?;
                let mut rem = length;
                while rem > 0 {
                    let avail = (out_offset - tgt_rel_off as u64)
                        .min(rem)
                        .min(buf.len() as u64) as usize;
                    target.seek(SeekFrom::Start(tgt_rel_off as u64))?;
                    target.read_exact(&mut buf[..avail])?;
                    target.seek(SeekFrom::Start(out_offset))?;
                    tgt_hasher.update(&buf[..avail]);
                    target.write_all(&buf[..avail])?;
                    out_offset += avail as u64;
                    tgt_rel_off += avail as i64;
                    rem -= avail as u64;
                }
            }
            _ => unreachable!(),
        }

        let pos = patch.stream_position().unwrap_or(commands_end);
        on_progress(pos.min(patch_len), patch_len);
    }

    if out_offset != target_size {
        return Err(VfsError::InvalidPatch(format!(
            "BPS produced {out_offset} bytes (expected {target_size})"
        )));
    }
    let actual_tgt_crc = tgt_hasher.finalize();
    if actual_tgt_crc != expected_tgt_crc {
        return Err(VfsError::InvalidPatch(format!(
            "BPS output CRC32 mismatch (expected 0x{expected_tgt_crc:08x}, got 0x{actual_tgt_crc:08x})"
        )));
    }
    Ok(())
}

// ============================================================================
// Universal Patch System (UPS1)
// ============================================================================

fn inspect_ups_header<R: Read + Seek>(reader: &mut R, file_len: u64) -> Result<BinaryPatchHeader> {
    if file_len < 18 {
        return Err(VfsError::InvalidPatch(
            "UPS file shorter than 18 bytes".into(),
        ));
    }
    reader.seek(SeekFrom::Start(0))?;
    let mut magic = [0u8; 4];
    reader.read_exact(&mut magic)?;
    if &magic != b"UPS1" {
        return Err(VfsError::InvalidPatch("missing UPS1 magic".into()));
    }
    let source_size = read_byuu_varint(reader)?;
    let target_size = read_byuu_varint(reader)?;
    reader.seek(SeekFrom::Start(file_len - 12))?;
    let mut foot = [0u8; 12];
    reader.read_exact(&mut foot)?;
    let source_crc = u32::from_le_bytes(foot[0..4].try_into().unwrap());

    Ok(BinaryPatchHeader {
        format: BinaryPatchFormat::Ups,
        description: None,
        extended_metadata: None,
        expected_source_size: Some(source_size),
        expected_target_size: Some(target_size),
        expected_source_crc32: Some(source_crc),
        vcdiff_secondary_compressor: None,
    })
}

fn apply_ups<S, P, T, F>(
    source: &mut S,
    patch: &mut P,
    target: &mut T,
    patch_len: u64,
    on_progress: &mut F,
) -> Result<()>
where
    S: Read + Seek,
    P: Read + Seek,
    T: Read + Write + Seek,
    F: FnMut(u64, u64),
{
    if patch_len < 18 {
        return Err(VfsError::InvalidPatch("UPS file too small".into()));
    }
    patch.seek(SeekFrom::Start(0))?;
    let actual_patch_crc = stream_crc32_bounded(patch, patch_len - 4)?;
    let mut foot = [0u8; 12];
    patch.seek(SeekFrom::Start(patch_len - 12))?;
    patch.read_exact(&mut foot)?;
    let expected_src_crc = u32::from_le_bytes(foot[0..4].try_into().unwrap());
    let expected_tgt_crc = u32::from_le_bytes(foot[4..8].try_into().unwrap());
    let expected_patch_crc = u32::from_le_bytes(foot[8..12].try_into().unwrap());
    if actual_patch_crc != expected_patch_crc {
        return Err(VfsError::InvalidPatch(
            "UPS patch file CRC32 mismatch".into(),
        ));
    }

    patch.seek(SeekFrom::Start(4))?;
    let source_size = read_byuu_varint(patch)?;
    let target_size = read_byuu_varint(patch)?;
    let actual_src_len = source.seek(SeekFrom::End(0))?;
    if actual_src_len != source_size {
        return Err(VfsError::PatchSourceMismatch(format!(
            "UPS expects source size {source_size} bytes, got {actual_src_len} bytes"
        )));
    }
    let actual_src_crc = stream_crc32(source)?;
    if actual_src_crc != expected_src_crc {
        return Err(VfsError::PatchSourceMismatch(format!(
            "UPS source CRC32 mismatch (expected 0x{expected_src_crc:08x}, got 0x{actual_src_crc:08x})"
        )));
    }

    // Stream-copy source (truncated or zero-padded to target_size) into target.
    source.seek(SeekFrom::Start(0))?;
    target.seek(SeekFrom::Start(0))?;
    let copy_len = source_size.min(target_size);
    copy_stream_with_progress(source, target, copy_len, |done, total| {
        on_progress(done / 2, total.max(1));
    })?;
    if target_size > source_size {
        let zeros = vec![0u8; 64 * 1024];
        let mut rem = target_size - source_size;
        while rem > 0 {
            let take = rem.min(zeros.len() as u64) as usize;
            target.write_all(&zeros[..take])?;
            rem -= take as u64;
        }
    }

    let commands_end = patch_len - 12;
    let mut offset = 0u64;
    while patch.stream_position()? < commands_end {
        let skip = read_byuu_varint(patch)?;
        offset = offset.saturating_add(skip);
        loop {
            let xor_byte = read_u8(patch)?;
            if xor_byte == 0 {
                offset += 1;
                break;
            }
            if offset >= target_size {
                return Err(VfsError::InvalidPatch(
                    "UPS XOR write exceeds target size".into(),
                ));
            }
            let base = if offset < source_size {
                source.seek(SeekFrom::Start(offset))?;
                read_u8(source)?
            } else {
                0
            };
            target.seek(SeekFrom::Start(offset))?;
            target.write_all(&[base ^ xor_byte])?;
            offset += 1;
        }
    }

    target.flush()?;
    let actual_tgt_crc = stream_crc32(target)?;
    if actual_tgt_crc != expected_tgt_crc {
        return Err(VfsError::InvalidPatch(format!(
            "UPS output CRC32 mismatch (expected 0x{expected_tgt_crc:08x}, got 0x{actual_tgt_crc:08x})"
        )));
    }
    Ok(())
}

// ============================================================================
// IPS / IPS32
// ============================================================================

fn apply_ips<S, P, T, F>(
    source: &mut S,
    patch: &mut P,
    target: &mut T,
    ips32: bool,
    patch_len: u64,
    on_progress: &mut F,
) -> Result<()>
where
    S: Read + Seek,
    P: Read + Seek,
    T: Read + Write + Seek,
    F: FnMut(u64, u64),
{
    let src_len = source.seek(SeekFrom::End(0))?;
    copy_stream_with_progress(source, target, src_len, |done, total| {
        on_progress(done / 2, total.max(1));
    })?;

    patch.seek(SeekFrom::Start(5))?;
    let mut out_len = src_len;
    let mut buf = vec![0u8; 65536];

    loop {
        let offset = if ips32 {
            let mut b = [0u8; 4];
            patch.read_exact(&mut b)?;
            if &b == b"EEOF" {
                break;
            }
            u64::from(u32::from_be_bytes(b))
        } else {
            let mut b = [0u8; 3];
            patch.read_exact(&mut b)?;
            if &b == b"EOF" {
                break;
            }
            u64::from(u32::from_be_bytes([0, b[0], b[1], b[2]]))
        };

        let mut sz_b = [0u8; 2];
        patch.read_exact(&mut sz_b)?;
        let size = usize::from(u16::from_be_bytes(sz_b));

        if size == 0 {
            // RLE hunk
            let mut rle_b = [0u8; 2];
            patch.read_exact(&mut rle_b)?;
            let rle_len = usize::from(u16::from_be_bytes(rle_b));
            let val = read_u8(patch)?;
            buf[..rle_len].fill(val);
            target.seek(SeekFrom::Start(offset))?;
            target.write_all(&buf[..rle_len])?;
            out_len = out_len.max(offset + rle_len as u64);
        } else {
            patch.read_exact(&mut buf[..size])?;
            target.seek(SeekFrom::Start(offset))?;
            target.write_all(&buf[..size])?;
            out_len = out_len.max(offset + size as u64);
        }

        let pos = patch.stream_position().unwrap_or(patch_len);
        on_progress(
            src_len / 2 + (pos * (src_len / 2)) / patch_len.max(1),
            src_len.max(1),
        );
    }

    let _ = out_len;
    Ok(())
}

// ============================================================================
// Low-level Helpers
// ============================================================================

fn read_u8<R: Read>(r: &mut R) -> Result<u8> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    Ok(b[0])
}

fn read_optional_u8<R: Read>(r: &mut R) -> Result<Option<u8>> {
    let mut b = [0u8; 1];
    match r.read(&mut b)? {
        0 => Ok(None),
        1 => Ok(Some(b[0])),
        _ => unreachable!(),
    }
}

fn read_some<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<usize> {
    let mut total = 0usize;
    while total < buf.len() {
        let n = r.read(&mut buf[total..])?;
        if n == 0 {
            break;
        }
        total += n;
    }
    Ok(total)
}

fn read_vcdiff_varint_reader<R: Read>(r: &mut R) -> Result<u64> {
    let mut value = 0u64;
    for _ in 0..10 {
        let b = read_u8(r)?;
        if value > (u64::MAX >> 7) {
            return Err(VfsError::InvalidPatch("VCDIFF varint overflow".into()));
        }
        value = (value << 7) | u64::from(b & 0x7F);
        if (b & 0x80) == 0 {
            return Ok(value);
        }
    }
    Err(VfsError::InvalidPatch(
        "VCDIFF varint exceeds 10 bytes".into(),
    ))
}

fn read_vcdiff_varint_slice(buf: &[u8], pos: &mut usize) -> Result<u64> {
    let mut value = 0u64;
    for _ in 0..10 {
        if *pos >= buf.len() {
            return Err(VfsError::InvalidPatch(
                "VCDIFF varint unexpected EOF".into(),
            ));
        }
        let b = buf[*pos];
        *pos += 1;
        if value > (u64::MAX >> 7) {
            return Err(VfsError::InvalidPatch("VCDIFF varint overflow".into()));
        }
        value = (value << 7) | u64::from(b & 0x7F);
        if (b & 0x80) == 0 {
            return Ok(value);
        }
    }
    Err(VfsError::InvalidPatch(
        "VCDIFF varint exceeds 10 bytes".into(),
    ))
}

fn read_byuu_varint<R: Read>(r: &mut R) -> Result<u64> {
    let mut data = 0u64;
    let mut shift = 1u64;
    for _ in 0..10 {
        let x = u64::from(read_u8(r)?);
        data = data
            .checked_add((x & 0x7F).saturating_mul(shift))
            .ok_or_else(|| VfsError::InvalidPatch("BPS/UPS varint overflow".into()))?;
        if (x & 0x80) != 0 {
            return Ok(data);
        }
        shift = shift
            .checked_shl(7)
            .ok_or_else(|| VfsError::InvalidPatch("BPS/UPS varint shift overflow".into()))?;
        data = data
            .checked_add(shift)
            .ok_or_else(|| VfsError::InvalidPatch("BPS/UPS varint overflow".into()))?;
    }
    Err(VfsError::InvalidPatch(
        "BPS/UPS varint exceeds 10 bytes".into(),
    ))
}

fn stream_crc32<R: Read + Seek>(reader: &mut R) -> Result<u32> {
    let len = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(0))?;
    stream_crc32_bounded(reader, len)
}

fn stream_crc32_bounded<R: Read>(reader: &mut R, len: u64) -> Result<u32> {
    let mut hasher = crc32fast::Hasher::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut rem = len;
    while rem > 0 {
        let take = rem.min(buf.len() as u64) as usize;
        let n = reader.read(&mut buf[..take])?;
        if n == 0 {
            return Err(VfsError::InvalidPatch(
                "unexpected EOF computing CRC32".into(),
            ));
        }
        hasher.update(&buf[..n]);
        rem -= n as u64;
    }
    Ok(hasher.finalize())
}

fn copy_stream_with_progress<S, T, F>(
    source: &mut S,
    target: &mut T,
    len: u64,
    mut on_progress: F,
) -> Result<()>
where
    S: Read + Seek,
    T: Write + Seek,
    F: FnMut(u64, u64),
{
    source.seek(SeekFrom::Start(0))?;
    target.seek(SeekFrom::Start(0))?;
    let mut writer = BufWriter::with_capacity(1024 * 1024, target);
    let mut buf = vec![0u8; 512 * 1024];
    let mut copied = 0u64;
    while copied < len {
        let take = (len - copied).min(buf.len() as u64) as usize;
        let n = source.read(&mut buf[..take])?;
        if n == 0 {
            return Err(VfsError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "unexpected EOF copying source stream",
            )));
        }
        writer.write_all(&buf[..n])?;
        copied += n as u64;
        on_progress(copied, len);
    }
    writer.flush()?;
    Ok(())
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

// ============================================================================
// Synthetic Patch Builders (for clean-room unit & integration tests)
// ============================================================================

/// Encodes a clean-room RFC 3284 VCDIFF (+ xdelta3 `VCD_ADLER32` & optional `VCD_APPHEADER`)
/// patch turning `source` into `target` for unit and integration testing.
pub fn build_synthetic_vcdiff(
    source: &[u8],
    target: &[u8],
    app_header: Option<&str>,
    include_adler32: bool,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0xD6, 0xC3, 0xC4, 0x00]);
    let hdr_ind = if app_header.is_some() {
        VCD_APPHEADER
    } else {
        0
    };
    out.push(hdr_ind);
    if let Some(app) = app_header {
        write_vcdiff_varint(&mut out, app.len() as u64);
        out.extend_from_slice(app.as_bytes());
    }

    // Emit windows up to 64 KiB each; copy matching prefix/suffix regions from source via VCD_SOURCE.
    const WIN_SIZE: usize = 64 * 1024;
    let mut offset = 0usize;
    while offset < target.len() || (target.is_empty() && offset == 0) {
        let end = (offset + WIN_SIZE).min(target.len());
        let tgt_win = &target[offset..end];
        let src_start = offset.min(source.len());
        let src_end = end.min(source.len());
        let src_win = &source[src_start..src_end];

        let mut data_sec = Vec::new();
        let mut inst_sec = Vec::new();
        let mut addr_sec = Vec::new();

        // Build simple diff instructions: COPY identical runs >= 4 bytes from src_win, ADD otherwise.
        let mut pos = 0usize;
        while pos < tgt_win.len() {
            let mut match_len = 0usize;
            while pos + match_len < tgt_win.len()
                && pos + match_len < src_win.len()
                && tgt_win[pos + match_len] == src_win[pos + match_len]
            {
                match_len += 1;
            }
            if match_len >= 4 {
                // Opcode 19 = COPY size=0 (varint), mode=0 (VCD_SELF)
                inst_sec.push(19);
                write_vcdiff_varint(&mut inst_sec, match_len as u64);
                write_vcdiff_varint(&mut addr_sec, pos as u64);
                pos += match_len;
            } else {
                let start = pos;
                pos += 1;
                while pos < tgt_win.len() {
                    let mut look = 0usize;
                    while look < 4
                        && pos + look < tgt_win.len()
                        && pos + look < src_win.len()
                        && tgt_win[pos + look] == src_win[pos + look]
                    {
                        look += 1;
                    }
                    if look == 4 {
                        break;
                    }
                    pos += 1;
                }
                let run = &tgt_win[start..pos];
                // Opcode 1 = ADD size=0 (varint)
                inst_sec.push(1);
                write_vcdiff_varint(&mut inst_sec, run.len() as u64);
                data_sec.extend_from_slice(run);
            }
        }

        let mut win_ind = 0u8;
        if !src_win.is_empty() {
            win_ind |= VCD_SOURCE;
        }
        if include_adler32 {
            win_ind |= VCD_ADLER32;
        }
        out.push(win_ind);
        if !src_win.is_empty() {
            write_vcdiff_varint(&mut out, src_win.len() as u64);
            write_vcdiff_varint(&mut out, src_start as u64);
        }

        let mut delta = Vec::new();
        write_vcdiff_varint(&mut delta, tgt_win.len() as u64);
        delta.push(0); // delta_indicator = uncompressed
        write_vcdiff_varint(&mut delta, data_sec.len() as u64);
        write_vcdiff_varint(&mut delta, inst_sec.len() as u64);
        write_vcdiff_varint(&mut delta, addr_sec.len() as u64);
        if include_adler32 {
            delta.extend_from_slice(&adler32(tgt_win).to_be_bytes());
        }
        delta.extend_from_slice(&data_sec);
        delta.extend_from_slice(&inst_sec);
        delta.extend_from_slice(&addr_sec);

        write_vcdiff_varint(&mut out, delta.len() as u64);
        out.extend_from_slice(&delta);

        if target.is_empty() {
            break;
        }
        offset = end;
    }

    out
}

fn write_vcdiff_varint(out: &mut Vec<u8>, mut val: u64) {
    let mut tmp = [0u8; 10];
    let mut n = 0usize;
    loop {
        tmp[n] = (val & 0x7F) as u8;
        val >>= 7;
        n += 1;
        if val == 0 {
            break;
        }
    }
    for i in (0..n).rev() {
        let byte = if i > 0 { tmp[i] | 0x80 } else { tmp[i] };
        out.push(byte);
    }
}

/// Builds a synthetic PPF3 patch with description, optional blockcheck, and optional `FILE_ID.DIZ`.
pub fn build_synthetic_ppf3(
    source: &[u8],
    hunks: &[(u64, &[u8])],
    description: &str,
    file_id_diz: Option<&str>,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"PPF30");
    out.push(0x02); // encoding method 2 (PPF3)
    let mut desc_buf = [b' '; 50];
    let db = description.as_bytes();
    let copy_n = db.len().min(50);
    desc_buf[..copy_n].copy_from_slice(&db[..copy_n]);
    out.extend_from_slice(&desc_buf);

    let has_blockcheck = source.len() >= 0x9320 + 1024;
    out.push(0); // image type = BIN/ISO
    out.push(u8::from(has_blockcheck));
    out.push(0); // no undo data
    out.push(0); // dummy
    if has_blockcheck {
        out.extend_from_slice(&source[0x9320..0x9320 + 1024]);
    }

    for &(off, bytes) in hunks {
        let mut cur_off = off;
        for chunk in bytes.chunks(255) {
            out.extend_from_slice(&cur_off.to_le_bytes());
            out.push(chunk.len() as u8);
            out.extend_from_slice(chunk);
            cur_off += chunk.len() as u64;
        }
    }

    if let Some(diz) = file_id_diz {
        out.extend_from_slice(b"@BEGIN_FILE_ID.DIZ");
        out.extend_from_slice(diz.as_bytes());
        out.extend_from_slice(b"@END_FILE_ID.DIZ");
        out.extend_from_slice(&(diz.len() as u16).to_le_bytes());
    }
    out
}

/// Builds a synthetic BPS1 patch with metadata & verified source/target/patch CRC-32.
pub fn build_synthetic_bps(source: &[u8], target: &[u8], metadata: &str) -> Vec<u8> {
    fn write_varint(out: &mut Vec<u8>, mut data: u64) {
        loop {
            let x = (data & 0x7F) as u8;
            data >>= 7;
            if data == 0 {
                out.push(0x80 | x);
                break;
            }
            out.push(x);
            data -= 1;
        }
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"BPS1");
    write_varint(&mut out, source.len() as u64);
    write_varint(&mut out, target.len() as u64);
    write_varint(&mut out, metadata.len() as u64);
    out.extend_from_slice(metadata.as_bytes());

    // Emit SourceRead for matching runs and TargetRead for differing bytes.
    let mut pos = 0usize;
    while pos < target.len() {
        let mut same = 0usize;
        while pos + same < target.len()
            && pos + same < source.len()
            && target[pos + same] == source[pos + same]
        {
            same += 1;
        }
        if same > 0 {
            write_varint(&mut out, (same as u64 - 1) << 2);
            pos += same;
        } else {
            let start = pos;
            pos += 1;
            while pos < target.len() && (pos >= source.len() || target[pos] != source[pos]) {
                pos += 1;
            }
            let diff = &target[start..pos];
            write_varint(&mut out, ((diff.len() as u64 - 1) << 2) | 1);
            out.extend_from_slice(diff);
        }
    }

    let src_crc = crc32fast::hash(source);
    let tgt_crc = crc32fast::hash(target);
    out.extend_from_slice(&src_crc.to_le_bytes());
    out.extend_from_slice(&tgt_crc.to_le_bytes());
    let patch_crc = crc32fast::hash(&out);
    out.extend_from_slice(&patch_crc.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn roundtrips_multi_window_vcdiff_with_adler32_and_rejects_wrong_source() {
        let mut source = vec![0x41u8; 140_000];
        for (i, b) in source.iter_mut().enumerate() {
            *b = ((i * 31 + 7) & 0xFF) as u8;
        }
        let mut target = source.clone();
        target[100..113].copy_from_slice(b"Hello English");
        target[70_000..70_018].copy_from_slice(b"Second Window Text");
        target.extend_from_slice(b"APPENDED_TAIL_DATA");

        let patch = build_synthetic_vcdiff(&source, &target, Some("Toradora EN v1.10"), true);
        let hdr = inspect_binary_patch_reader(&mut Cursor::new(&patch)).unwrap();
        assert_eq!(hdr.format, BinaryPatchFormat::Vcdiff);
        assert_eq!(hdr.description.as_deref(), Some("Toradora EN v1.10"));

        // Exact probe passes on matching source and rejects tampered source.
        assert_eq!(
            probe_binary_patch_readers(&mut Cursor::new(&source), &mut Cursor::new(&patch))
                .unwrap(),
            PatchProbeMatch::ExactMatch
        );
        let mut wrong_source = source.clone();
        wrong_source[16] ^= 0xFF;
        assert_eq!(
            probe_binary_patch_readers(&mut Cursor::new(&wrong_source), &mut Cursor::new(&patch))
                .unwrap(),
            PatchProbeMatch::Mismatch
        );

        // Apply succeeds and matches target byte-for-byte.
        let mut out = Cursor::new(Vec::new());
        apply_binary_patch_streams(
            &mut Cursor::new(&source),
            &mut Cursor::new(&patch),
            &mut out,
            |_, _| {},
        )
        .unwrap();
        assert_eq!(out.into_inner(), target);

        // Wrong source fails with PatchSourceMismatch (Adler-32 check).
        let mut bad_out = Cursor::new(Vec::new());
        assert!(matches!(
            apply_binary_patch_streams(
                &mut Cursor::new(&wrong_source),
                &mut Cursor::new(&patch),
                &mut bad_out,
                |_, _| {},
            ),
            Err(VfsError::PatchSourceMismatch(_))
        ));
    }

    #[test]
    fn roundtrips_ppf3_with_blockcheck_and_file_id_diz() {
        let mut source = vec![0x11u8; 0xA000];
        source[0x9320..0x9330].copy_from_slice(b"BLOCKCHECK_SIG!!");
        let patch = build_synthetic_ppf3(
            &source,
            &[(128, b"ENGLISH_TITLE"), (0x9800, b"TRANSLATED_TEXT")],
            "Community English Patch v1.0",
            Some("Credits: Fan Translation Team\nDo not redistribute patched ISOs."),
        );
        let hdr = inspect_binary_patch_reader(&mut Cursor::new(&patch)).unwrap();
        assert_eq!(hdr.format, BinaryPatchFormat::Ppf3);
        assert_eq!(
            hdr.description.as_deref(),
            Some("Community English Patch v1.0")
        );
        assert!(hdr
            .extended_metadata
            .as_deref()
            .unwrap()
            .contains("Fan Translation Team"));

        assert_eq!(
            probe_binary_patch_readers(&mut Cursor::new(&source), &mut Cursor::new(&patch))
                .unwrap(),
            PatchProbeMatch::ExactMatch
        );

        let mut out = Cursor::new(Vec::new());
        apply_binary_patch_streams(
            &mut Cursor::new(&source),
            &mut Cursor::new(&patch),
            &mut out,
            |_, _| {},
        )
        .unwrap();
        let res = out.into_inner();
        assert_eq!(&res[128..141], b"ENGLISH_TITLE");
        assert_eq!(&res[0x9800..0x980F], b"TRANSLATED_TEXT");

        // Tampered blockcheck rejects wrong ISO.
        let mut wrong = source.clone();
        wrong[0x9320] ^= 0xFF;
        assert_eq!(
            probe_binary_patch_readers(&mut Cursor::new(&wrong), &mut Cursor::new(&patch)).unwrap(),
            PatchProbeMatch::Mismatch
        );
    }

    #[test]
    fn roundtrips_bps_and_verifies_crcs() {
        let source = b"Original Japanese dialogue text in ROM image!".to_vec();
        let target = b"Translated English dialogue text in ROM image! Extra.".to_vec();
        let patch = build_synthetic_bps(&source, &target, "<patch><author>Team</author></patch>");

        let hdr = inspect_binary_patch_reader(&mut Cursor::new(&patch)).unwrap();
        assert_eq!(hdr.format, BinaryPatchFormat::Bps);
        assert_eq!(
            hdr.extended_metadata.as_deref(),
            Some("<patch><author>Team</author></patch>")
        );
        assert_eq!(
            probe_binary_patch_readers(&mut Cursor::new(&source), &mut Cursor::new(&patch))
                .unwrap(),
            PatchProbeMatch::ExactMatch
        );

        let mut out = Cursor::new(Vec::new());
        apply_binary_patch_streams(
            &mut Cursor::new(&source),
            &mut Cursor::new(&patch),
            &mut out,
            |_, _| {},
        )
        .unwrap();
        assert_eq!(out.into_inner(), target);
    }

    #[test]
    fn roundtrips_ips_with_normal_and_rle_hunks() {
        let source = b"AAAAAAAAAA_BBBBBB".to_vec();
        let mut patch = Vec::new();
        patch.extend_from_slice(b"PATCH");
        // Normal write at offset 0: "HELLO"
        patch.extend_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x05]);
        patch.extend_from_slice(b"HELLO");
        // RLE write at offset 11: 6 × '!'
        patch.extend_from_slice(&[0x00, 0x00, 0x0B, 0x00, 0x00, 0x00, 0x06, b'!']);
        patch.extend_from_slice(b"EOF");

        let mut out = Cursor::new(Vec::new());
        apply_binary_patch_streams(
            &mut Cursor::new(&source),
            &mut Cursor::new(&patch),
            &mut out,
            |_, _| {},
        )
        .unwrap();
        assert_eq!(&out.into_inner(), b"HELLOAAAAA_!!!!!!");
    }
}
