use serde::{Deserialize, Serialize};

use crate::error::{Live2dError, Result};
use crate::moc::MocModel;
use crate::mtn::MotionClip;

/// Expected format version header word (`u32le`) for *Toaru Ensemble* `.lbd` bundles.
pub const LBD_VERSION: u32 = 8;

/// Chunk header size in bytes: `(u32le chunk_type, u32le chunk_len, u32le param_a, u32le param_b)`.
pub const LBD_CHUNK_HEADER_SIZE: usize = 16;

/// Extracted `.mtn` motion entry inside an `.lbd` bundle (`chunk_type == 2`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LbdMotionEntry {
    /// Motion name resolved from the header string table at byte offset `param_a` (e.g. `"mot01A"`).
    pub name: String,
    /// Leading `u32le` flag stored before the UTF-8 `.mtn` payload (observed `0` = one-shot, `1` = loop/idle).
    pub flags: u32,
    /// Exact UTF-8 `.mtn` motion text bytes (`param_b` bytes, excluding alignment padding).
    pub bytes: Vec<u8>,
}

/// Preserved metadata or variant chunk inside an `.lbd` bundle (`chunk_type` in `3..=7`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LbdMetadataChunk {
    pub chunk_type: u32,
    pub param_a: u32,
    pub param_b: u32,
    /// Optional ASCII string resolved from the header string table at byte offset `param_a`
    /// (e.g., motion name on `type = 3`, parameter ID such as `"PARAM_WANSHO"` on `type = 7`).
    pub resolved_name: Option<String>,
    /// Raw chunk payload bytes (excluding the 16-byte chunk header).
    pub payload: Vec<u8>,
}

/// Parsed *Toaru Majutsu to Kagaku no Ensemble* `.lbd` Live2D 1.x character bundle.
///
/// Binary layout (all integers little-endian):
/// - `0x00`: `u32 version` (`8`)
/// - `0x04`: `u32 first_chunk_off`
/// - `0x08..first_chunk_off`: null-terminated ASCII string table (motion names + `PARAM_*` IDs)
/// - `first_chunk_off..EOF`: contiguous chunks with 16-byte header `(chunk_type, chunk_len, param_a, param_b)`:
///   - `0`: raw Live2D 1.x `.moc` (`param_a` = exact `.moc` byte length)
///   - `1`: raw `MIG.00.1PSP` `.gim` texture atlas (`param_a` = exact `.gim` byte length)
///   - `2`: motion entry (`param_a` = string-table name offset, `param_b` = exact `.mtn` byte length;
///     payload starts with `u32le flags` followed by `param_b` UTF-8 `.mtn` bytes)
///   - `3..=7`: metadata / variant flag chunks (`7` marks variant bundles such as `*_no_wanshou_model.lbd`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LbdBundle {
    pub version: u32,
    pub first_chunk_off: u32,
    moc: Vec<u8>,
    gim_atlases: Vec<Vec<u8>>,
    motions: Vec<LbdMotionEntry>,
    motion_names: Vec<String>,
    param_names: Vec<String>,
    metadata_chunks: Vec<LbdMetadataChunk>,
    variant_flags: Vec<LbdMetadataChunk>,
}

impl LbdBundle {
    /// Parses a raw `.lbd` Live2D bundle container from `data`, validating chunk framing to exact EOF.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 8 {
            return Err(Live2dError::InvalidLbd(
                "buffer shorter than 8-byte header".into(),
            ));
        }

        let version = read_u32_le(data, 0);
        if version != LBD_VERSION {
            return Err(Live2dError::InvalidLbd(format!(
                "unsupported .lbd version {version} (expected {LBD_VERSION})"
            )));
        }

        let first_chunk_off = read_u32_le(data, 4);
        let first_off = first_chunk_off as usize;
        if first_off < 8 || first_off > data.len() {
            return Err(Live2dError::InvalidLbd(format!(
                "invalid first_chunk_off 0x{first_chunk_off:x} (len=0x{:x})",
                data.len()
            )));
        }

        let string_table = &data[8..first_off];
        let param_names = parse_param_names(string_table);

        let mut moc: Option<Vec<u8>> = None;
        let mut gim_atlases: Vec<Vec<u8>> = Vec::new();
        let mut motions: Vec<LbdMotionEntry> = Vec::new();
        let mut motion_names: Vec<String> = Vec::new();
        let mut metadata_chunks: Vec<LbdMetadataChunk> = Vec::new();
        let mut variant_flags: Vec<LbdMetadataChunk> = Vec::new();

        let mut pos = first_off;
        while pos < data.len() {
            if pos + LBD_CHUNK_HEADER_SIZE > data.len() {
                return Err(Live2dError::InvalidLbd(format!(
                    "truncated chunk header at 0x{pos:x} (len=0x{:x})",
                    data.len()
                )));
            }

            let chunk_type = read_u32_le(data, pos);
            let chunk_len = read_u32_le(data, pos + 4) as usize;
            let param_a = read_u32_le(data, pos + 8);
            let param_b = read_u32_le(data, pos + 12);

            if chunk_len < LBD_CHUNK_HEADER_SIZE {
                return Err(Live2dError::InvalidLbd(format!(
                    "chunk type {chunk_type} at 0x{pos:x} has chunk_len {chunk_len} < {LBD_CHUNK_HEADER_SIZE}"
                )));
            }
            let chunk_end = pos.checked_add(chunk_len).ok_or_else(|| {
                Live2dError::InvalidLbd(format!("chunk length overflow at 0x{pos:x}"))
            })?;
            if chunk_end > data.len() {
                return Err(Live2dError::InvalidLbd(format!(
                    "chunk type {chunk_type} at 0x{pos:x} extends past EOF (end=0x{chunk_end:x}, len=0x{:x})",
                    data.len()
                )));
            }

            let payload = &data[pos + LBD_CHUNK_HEADER_SIZE..chunk_end];

            match chunk_type {
                0 => {
                    let exact_len = param_a as usize;
                    if exact_len > payload.len() {
                        return Err(Live2dError::InvalidLbd(format!(
                            "type=0 .moc chunk at 0x{pos:x} declares param_a={exact_len} > payload len {}",
                            payload.len()
                        )));
                    }
                    if moc.is_some() {
                        return Err(Live2dError::InvalidLbd(format!(
                            "duplicate type=0 .moc chunk at 0x{pos:x}"
                        )));
                    }
                    moc = Some(payload[..exact_len].to_vec());
                }
                1 => {
                    let exact_len = param_a as usize;
                    if exact_len > payload.len() {
                        return Err(Live2dError::InvalidLbd(format!(
                            "type=1 .gim chunk at 0x{pos:x} declares param_a={exact_len} > payload len {}",
                            payload.len()
                        )));
                    }
                    gim_atlases.push(payload[..exact_len].to_vec());
                }
                2 => {
                    let mtn_len = param_b as usize;
                    if payload.len() < 4 || 4 + mtn_len > payload.len() {
                        return Err(Live2dError::InvalidLbd(format!(
                            "type=2 .mtn chunk at 0x{pos:x} declares param_b={mtn_len} incompatible with payload len {}",
                            payload.len()
                        )));
                    }
                    let flags = read_u32_le(payload, 0);
                    let mtn_bytes = &payload[4..4 + mtn_len];
                    let name = resolve_cstr(string_table, param_a as usize)
                        .unwrap_or_else(|| format!("mot{}", motions.len()));
                    motion_names.push(name.clone());
                    motions.push(LbdMotionEntry {
                        name,
                        flags,
                        bytes: mtn_bytes.to_vec(),
                    });
                }
                3..=7 => {
                    let resolved_name = match chunk_type {
                        3 | 7 => resolve_cstr(string_table, param_a as usize),
                        _ => None,
                    };
                    let meta = LbdMetadataChunk {
                        chunk_type,
                        param_a,
                        param_b,
                        resolved_name,
                        payload: payload.to_vec(),
                    };
                    if chunk_type == 7 {
                        variant_flags.push(meta.clone());
                    }
                    metadata_chunks.push(meta);
                }
                other => {
                    return Err(Live2dError::InvalidLbd(format!(
                        "unsupported .lbd chunk type {other} at 0x{pos:x}"
                    )));
                }
            }

            pos = chunk_end;
        }

        let moc = moc.ok_or_else(|| {
            Live2dError::InvalidLbd("bundle contains no type=0 .moc chunk".into())
        })?;

        Ok(Self {
            version,
            first_chunk_off,
            moc,
            gim_atlases,
            motions,
            motion_names,
            param_names,
            metadata_chunks,
            variant_flags,
        })
    }

    /// Raw Live2D 1.x `.moc` binary bytes (`type = 0`).
    pub fn moc_bytes(&self) -> &[u8] {
        &self.moc
    }

    /// Parses the embedded Live2D 1.x `.moc` model rig.
    pub fn parse_moc(&self) -> Result<MocModel> {
        MocModel::parse(&self.moc)
    }

    /// Raw `MIG.00.1PSP` `.gim` texture atlas byte slices (`type = 1`).
    pub fn gim_atlases(&self) -> &[Vec<u8>] {
        &self.gim_atlases
    }

    /// Raw UTF-8 `.mtn` motion text byte slices (`type = 2`), ordered matching `motion_names()`.
    pub fn motion_bytes(&self) -> Vec<&[u8]> {
        self.motions.iter().map(|m| m.bytes.as_slice()).collect()
    }

    /// Full `.mtn` motion entries including resolved names and leading flag words (`type = 2`).
    pub fn motions(&self) -> &[LbdMotionEntry] {
        &self.motions
    }

    /// Parses every embedded `.mtn` motion clip (`type = 2`).
    pub fn parse_motions(&self) -> Result<Vec<MotionClip>> {
        self.motions
            .iter()
            .map(|m| MotionClip::parse(&m.bytes))
            .collect()
    }

    /// Motion names corresponding 1:1 with `motion_bytes()` / `motions()`.
    pub fn motion_names(&self) -> &[String] {
        &self.motion_names
    }

    /// `PARAM_*` IDs listed in the `.lbd` header string table.
    pub fn param_names(&self) -> &[String] {
        &self.param_names
    }

    /// All preserved metadata and variant chunks (`type = 3..=7`).
    pub fn metadata_chunks(&self) -> &[LbdMetadataChunk] {
        &self.metadata_chunks
    }

    /// Variant flag chunks (`type = 7`, e.g., `*_no_wanshou_model.lbd`).
    pub fn variant_flags(&self) -> &[LbdMetadataChunk] {
        &self.variant_flags
    }

    /// Returns `true` when the bundle carries at least one `type = 7` variant flag chunk.
    pub fn has_variant_flag(&self) -> bool {
        !self.variant_flags.is_empty()
    }
}

/// Builds a synthetic, 16-byte-aligned `.lbd` v8 bundle for ROM-free unit and integration tests.
pub fn build_synthetic_lbd(
    moc: &[u8],
    gims: &[&[u8]],
    motions: &[(&str, &[u8])],
    param_names: &[&str],
    variant_flag_name: Option<&str>,
) -> Vec<u8> {
    let mut string_table = Vec::new();
    let mut motion_offsets = Vec::with_capacity(motions.len());

    // 1. Primary motion name list (referenced by type=2 chunks)
    for &(name, _) in motions {
        motion_offsets.push(string_table.len() as u32);
        string_table.extend_from_slice(name.as_bytes());
        string_table.push(0);
    }

    // 2. Duplicate motion name list (referenced by type=3 metadata chunks)
    let mut meta_motion_offsets = Vec::with_capacity(motions.len());
    for &(name, _) in motions {
        meta_motion_offsets.push(string_table.len() as u32);
        string_table.extend_from_slice(name.as_bytes());
        string_table.push(0);
    }

    // 3. PARAM_* list
    let mut variant_offset: Option<u32> = None;
    for &pname in param_names {
        if variant_flag_name == Some(pname) {
            variant_offset = Some(string_table.len() as u32);
        }
        string_table.extend_from_slice(pname.as_bytes());
        string_table.push(0);
    }
    if let Some(vname) = variant_flag_name {
        if variant_offset.is_none() {
            variant_offset = Some(string_table.len() as u32);
            string_table.extend_from_slice(vname.as_bytes());
            string_table.push(0);
        }
    }

    let raw_hdr_end = 8 + string_table.len();
    let first_chunk_off = align_up_16(raw_hdr_end);

    let mut out = Vec::with_capacity(first_chunk_off + moc.len() + 256);
    out.extend_from_slice(&LBD_VERSION.to_le_bytes());
    out.extend_from_slice(&(first_chunk_off as u32).to_le_bytes());
    out.extend_from_slice(&string_table);
    out.resize(first_chunk_off, 0);

    // type=0: .moc
    push_chunk(&mut out, 0, moc.len() as u32, 0, &[], moc);

    // type=1: .gim atlases
    for &gim in gims {
        push_chunk(&mut out, 1, gim.len() as u32, 0, &[], gim);
    }

    // type=2: .mtn motions (u32le flags + exact bytes)
    for (i, &(_, mtn)) in motions.iter().enumerate() {
        let flags = 0u32;
        push_chunk(
            &mut out,
            2,
            motion_offsets[i],
            mtn.len() as u32,
            &flags.to_le_bytes(),
            mtn,
        );
    }

    // type=3: motion metadata
    for &moff in &meta_motion_offsets {
        let payload = [0u8; 16];
        push_chunk(&mut out, 3, moff, 2, &[], &payload);
    }

    // type=6: 16-byte header-only flag chunk
    push_chunk(&mut out, 6, 1, 1, &[], &[]);

    // type=7: optional variant flag chunk
    if let Some(voff) = variant_offset {
        push_chunk(&mut out, 7, voff, 0, &[], &[]);
    }

    out
}

fn push_chunk(
    out: &mut Vec<u8>,
    chunk_type: u32,
    param_a: u32,
    param_b: u32,
    prefix: &[u8],
    body: &[u8],
) {
    let raw_len = LBD_CHUNK_HEADER_SIZE + prefix.len() + body.len();
    let padded_len = align_up_16(raw_len);
    out.extend_from_slice(&chunk_type.to_le_bytes());
    out.extend_from_slice(&(padded_len as u32).to_le_bytes());
    out.extend_from_slice(&param_a.to_le_bytes());
    out.extend_from_slice(&param_b.to_le_bytes());
    out.extend_from_slice(prefix);
    out.extend_from_slice(body);
    out.resize(out.len() + (padded_len - raw_len), 0);
}

fn align_up_16(n: usize) -> usize {
    (n + 15) & !15
}

fn read_u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
}

fn resolve_cstr(table: &[u8], off: usize) -> Option<String> {
    if off >= table.len() {
        return None;
    }
    let slice = &table[off..];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    if end == 0 {
        return None;
    }
    let s = std::str::from_utf8(&slice[..end]).ok()?;
    if s.is_ascii() {
        Some(s.to_string())
    } else {
        Some(String::from_utf8_lossy(&slice[..end]).into_owned())
    }
}

fn parse_param_names(table: &[u8]) -> Vec<String> {
    let mut params = Vec::new();
    for part in table.split(|&b| b == 0) {
        if part.is_empty() {
            continue;
        }
        if let Ok(s) = std::str::from_utf8(part) {
            if s.starts_with("PARAM_") && !params.iter().any(|p: &String| p == s) {
                params.push(s.to_string());
            }
        }
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moc::{build_synthetic_moc, BlendMode};
    use crate::runtime::Live2dModelInstance;
    use std::sync::Arc;

    #[test]
    fn round_trips_synthetic_lbd_with_multi_textures_and_variant_flag() {
        let moc = build_synthetic_moc(1280, 1380, BlendMode::Alpha);
        let gim0 = b"MIG.00.1PSP\x00\x00\x00\x00\x00fake0";
        let gim1 = b"MIG.00.1PSP\x00\x00\x00\x00\x00fake1";
        let gim2 = b"MIG.00.1PSP\x00\x00\x00\x00\x00fake2";
        let mtn0 = b"# Live2D Animator Motion Data\r\n$fps=30\r\nPARAM_ANGLE_X=0,10,20\r\n";
        let mtn1 = b"# Live2D Animator Motion Data\r\n$fps=30\r\nPARAM_EYE_L_OPEN=1\r\n";
        let params = &["PARAM_ANGLE_X", "PARAM_EYE_L_OPEN", "PARAM_WANSHO"];

        let raw = build_synthetic_lbd(
            &moc,
            &[gim0, gim1, gim2],
            &[("mot01A", mtn0), ("mot02G", mtn1)],
            params,
            Some("PARAM_WANSHO"),
        );

        let bundle = LbdBundle::parse(&raw).unwrap();
        assert_eq!(bundle.version, LBD_VERSION);
        assert_eq!(bundle.moc_bytes(), moc.as_slice());
        assert_eq!(bundle.gim_atlases().len(), 3);
        assert_eq!(bundle.gim_atlases()[0], gim0);
        assert_eq!(bundle.gim_atlases()[1], gim1);
        assert_eq!(bundle.gim_atlases()[2], gim2);
        assert_eq!(bundle.motion_names(), &["mot01A", "mot02G"]);
        assert_eq!(bundle.motion_bytes(), vec![&mtn0[..], &mtn1[..]]);
        assert_eq!(
            bundle.param_names(),
            &["PARAM_ANGLE_X", "PARAM_EYE_L_OPEN", "PARAM_WANSHO"]
        );
        assert!(bundle.has_variant_flag());
        assert_eq!(bundle.variant_flags().len(), 1);
        assert_eq!(
            bundle.variant_flags()[0].resolved_name.as_deref(),
            Some("PARAM_WANSHO")
        );

        let parsed_moc = Arc::new(bundle.parse_moc().unwrap());
        assert_eq!(parsed_moc.canvas_width, 1280);
        let mut inst = Live2dModelInstance::new(parsed_moc);
        assert!(!inst.evaluate_meshes().is_empty());

        let parsed_mtns = bundle.parse_motions().unwrap();
        assert_eq!(parsed_mtns.len(), 2);
        assert_eq!(parsed_mtns[0].max_frames, 3);
    }

    #[test]
    fn parses_non_variant_lbd_without_flag() {
        let moc = build_synthetic_moc(1000, 1000, BlendMode::Alpha);
        let raw = build_synthetic_lbd(&moc, &[], &[], &["PARAM_ANGLE_X"], None);
        let bundle = LbdBundle::parse(&raw).unwrap();
        assert!(!bundle.has_variant_flag());
        assert!(bundle.variant_flags().is_empty());
        assert_eq!(bundle.motion_names().len(), 0);
        assert_eq!(bundle.gim_atlases().len(), 0);
        assert_eq!(bundle.param_names(), &["PARAM_ANGLE_X"]);
    }

    #[test]
    fn rejects_malformed_lbd_headers_and_chunks() {
        // Too short
        assert!(LbdBundle::parse(b"short").is_err());

        // Wrong version
        let mut bad_ver = vec![0u8; 16];
        bad_ver[0..4].copy_from_slice(&9u32.to_le_bytes());
        bad_ver[4..8].copy_from_slice(&16u32.to_le_bytes());
        assert!(LbdBundle::parse(&bad_ver).is_err());

        // Missing type=0 .moc chunk
        let mut no_moc = Vec::new();
        no_moc.extend_from_slice(&LBD_VERSION.to_le_bytes());
        no_moc.extend_from_slice(&16u32.to_le_bytes());
        no_moc.resize(16, 0);
        push_chunk(&mut no_moc, 6, 1, 1, &[], &[]);
        assert!(LbdBundle::parse(&no_moc).is_err());

        // Chunk extends past EOF
        let mut truncated = build_synthetic_lbd(b"moc\x091234", &[], &[], &[], None);
        truncated.pop();
        assert!(LbdBundle::parse(&truncated).is_err());

        // type=0 param_a larger than payload
        let mut bad_moc_len = Vec::new();
        bad_moc_len.extend_from_slice(&LBD_VERSION.to_le_bytes());
        bad_moc_len.extend_from_slice(&16u32.to_le_bytes());
        bad_moc_len.resize(16, 0);
        bad_moc_len.extend_from_slice(&0u32.to_le_bytes());
        bad_moc_len.extend_from_slice(&32u32.to_le_bytes()); // 16-byte payload
        bad_moc_len.extend_from_slice(&99u32.to_le_bytes()); // param_a > 16
        bad_moc_len.extend_from_slice(&0u32.to_le_bytes());
        bad_moc_len.resize(bad_moc_len.len() + 16, 0);
        assert!(LbdBundle::parse(&bad_moc_len).is_err());

        // Unknown chunk type
        let mut bad_type = Vec::new();
        bad_type.extend_from_slice(&LBD_VERSION.to_le_bytes());
        bad_type.extend_from_slice(&16u32.to_le_bytes());
        bad_type.resize(16, 0);
        push_chunk(&mut bad_type, 0, 8, 0, &[], b"moc\x091234");
        push_chunk(&mut bad_type, 99, 0, 0, &[], &[]);
        assert!(LbdBundle::parse(&bad_type).is_err());
    }
}
