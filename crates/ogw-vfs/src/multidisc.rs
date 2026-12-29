use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::detect::EngineGeneration;
use crate::error::{Result, VfsError};
use crate::sfo::ParamSfo;
use crate::vfs::MountedVfs;

/// Lightweight multi-disc metadata parsed from `PSP_GAME/USRDIR/envpsp.dat`
/// (Gen 2.1 titles such as *Oreimo Tsuzuku* Disc 1 `NPJH-50568` / Disc 2 `NPJH-50569`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvPspDiscHeader {
    /// Gen 2.1 disc flags `(is_disc1, is_disc2)`, or `None` for Gen 2.0 single-disc `envpsp.dat`.
    pub disc_flags: Option<(u8, u8)>,
    pub disc1_id: Option<String>,
    pub disc2_id: Option<String>,
    pub active_disc_id: Option<String>,
    pub title: Option<String>,
}

impl EnvPspDiscHeader {
    /// Parses the leading header strings of `envpsp.dat` without loading the binary UI layout body.
    pub fn parse(data: &[u8]) -> Option<Self> {
        if data.len() < 12 {
            return None;
        }
        let version = u16::from_le_bytes([data[0], data[1]]);
        if version != 1 {
            return None;
        }

        let (disc_flags, mut pos) = if looks_like_utf16_str(data, 2) {
            (None, 2usize)
        } else if looks_like_utf16_str(data, 4) {
            (Some((data[2], data[3])), 4usize)
        } else {
            return None;
        };

        let primary_disc = read_utf16(data, &mut pos)?;
        let primary_title = read_utf16(data, &mut pos)?;
        let _primary_save_title = read_utf16(data, &mut pos)?;
        let _primary_save_detail = read_utf16(data, &mut pos)?;
        // Skip section tag u32
        if pos + 4 > data.len() {
            return None;
        }
        pos += 4;

        if disc_flags.is_some() {
            let disc1_id = read_utf16(data, &mut pos)?;
            let disc2_id = read_utf16(data, &mut pos)?;
            let active_disc_id = read_utf16(data, &mut pos)?;
            let title = read_utf16(data, &mut pos)?;
            Some(Self {
                disc_flags,
                disc1_id: Some(format_disc_id(&disc1_id)),
                disc2_id: Some(format_disc_id(&disc2_id)),
                active_disc_id: Some(format_disc_id(&active_disc_id)),
                title: Some(title),
            })
        } else {
            Some(Self {
                disc_flags: None,
                disc1_id: Some(format_disc_id(&primary_disc)),
                disc2_id: None,
                active_disc_id: Some(format_disc_id(&primary_disc)),
                title: Some(primary_title),
            })
        }
    }

    /// Returns the 1-based disc number (`1` or `2`) derived from `disc_flags` when present.
    pub fn disc_number(&self) -> Option<u8> {
        match self.disc_flags {
            Some((1, 0)) => Some(1),
            Some((0, 1)) => Some(2),
            _ => None,
        }
    }
}

/// Metadata for a single mounted disc within a [`MultiDiscMount`] logical library session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscSlot {
    /// 1-based disc number (`1` for Disc 1, `2` for Disc 2, etc.).
    pub disc_number: u8,
    pub path: PathBuf,
    pub disc_id: String,
    pub title: Option<String>,
    pub generation: EngineGeneration,
    pub envpsp_flags: Option<(u8, u8)>,
    pub partner_disc_ids: Vec<String>,
}

/// Mounts 1 or more UMD discs (e.g. *Oreimo Tsuzuku* Disc 1 `NPJH-50568` + Disc 2 `NPJH-50569`)
/// under a single logical library session with seamless hot-swapping.
pub struct MultiDiscMount {
    slots: Vec<DiscSlot>,
    active_index: usize,
    active_vfs: MountedVfs,
    logical_series_id: String,
    override_dirs: Vec<PathBuf>,
    verify_crc: bool,
    allow_png_overrides: bool,
}

impl MultiDiscMount {
    /// Mounts a single disc as a 1-disc session (while still inspecting `envpsp.dat`
    /// so Disc 2 standalone launches resolve the shared logical series save ID).
    pub fn open_single(
        path: impl AsRef<Path>,
        override_dirs: &[PathBuf],
        verify_crc: bool,
    ) -> Result<Self> {
        Self::open_discs(&[path.as_ref().to_path_buf()], override_dirs, verify_crc)
    }

    /// Mounts one or more disc images / extracted UMD directories under a single logical session.
    ///
    /// Inspects `UMD_DATA.BIN`, `PARAM.SFO`, and `envpsp.dat` disc flags on each disc to identify
    /// Disc 1 vs Disc 2 and unify them under a single `logical_series_id` (e.g. `NPJH-50568`).
    pub fn open_discs(
        paths: &[PathBuf],
        override_dirs: &[PathBuf],
        verify_crc: bool,
    ) -> Result<Self> {
        if paths.is_empty() {
            return Err(VfsError::NotFound(
                "MultiDiscMount requires at least one disc path".into(),
            ));
        }

        let mut slots = Vec::with_capacity(paths.len());
        let mut first_vfs: Option<MountedVfs> = None;

        for (idx, path) in paths.iter().enumerate() {
            let mut vfs = open_configured_vfs(path, override_dirs, verify_crc, true)?;
            let slot = inspect_disc_slot(&mut vfs, path, (idx + 1) as u8);
            slots.push(slot);
            if idx == 0 {
                first_vfs = Some(vfs);
            }
        }

        let active_vfs = first_vfs.expect("paths is non-empty");
        let logical_series_id = compute_logical_series_id(&slots);

        Ok(Self {
            slots,
            active_index: 0,
            active_vfs,
            logical_series_id,
            override_dirs: override_dirs.to_vec(),
            verify_crc,
            allow_png_overrides: true,
        })
    }

    /// Dynamically attaches an additional disc (e.g. Disc 2 selected via Android SAF picker or UI).
    pub fn add_disc(&mut self, path: impl AsRef<Path>) -> Result<usize> {
        let path_buf = path.as_ref().to_path_buf();
        let mut vfs = open_configured_vfs(
            &path_buf,
            &self.override_dirs,
            self.verify_crc,
            self.allow_png_overrides,
        )?;
        let default_num = (self.slots.len() + 1) as u8;
        let slot = inspect_disc_slot(&mut vfs, &path_buf, default_num);
        self.slots.push(slot);
        self.logical_series_id = compute_logical_series_id(&self.slots);
        Ok(self.slots.len() - 1)
    }

    /// Returns the shared logical series/save ID (e.g. `"NPJH-50568"` for both Disc 1 & Disc 2).
    pub fn logical_series_id(&self) -> &str {
        &self.logical_series_id
    }

    /// Returns all mounted disc slots.
    pub fn discs(&self) -> &[DiscSlot] {
        &self.slots
    }

    pub fn disc_count(&self) -> usize {
        self.slots.len()
    }

    pub fn is_multi_disc(&self) -> bool {
        self.slots.len() > 1
    }

    pub fn active_index(&self) -> usize {
        self.active_index
    }

    pub fn active_slot(&self) -> &DiscSlot {
        &self.slots[self.active_index]
    }

    pub fn active_vfs(&self) -> &MountedVfs {
        &self.active_vfs
    }

    pub fn active_vfs_mut(&mut self) -> &mut MountedVfs {
        &mut self.active_vfs
    }

    pub fn override_dirs(&self) -> &[PathBuf] {
        &self.override_dirs
    }

    pub fn verify_crc(&self) -> bool {
        self.verify_crc
    }

    /// Enables or disables loose `.png` override aliasing on the active VFS and preserves
    /// the setting across disc swaps.
    pub fn set_allow_png_overrides(&mut self, enabled: bool) {
        self.allow_png_overrides = enabled;
        self.active_vfs.set_allow_png_overrides(enabled);
    }

    pub fn allow_png_overrides(&self) -> bool {
        self.allow_png_overrides
    }

    /// Hot-swaps the active `MountedVfs` to disc `index` (`0..disc_count()`).
    pub fn switch_disc(&mut self, index: usize) -> Result<&DiscSlot> {
        if index >= self.slots.len() {
            return Err(VfsError::OutOfBounds(format!(
                "disc index {index} out of bounds (mounted={})",
                self.slots.len()
            )));
        }
        if index == self.active_index {
            return Ok(&self.slots[self.active_index]);
        }
        let next_path = self.slots[index].path.clone();
        let next_vfs = open_configured_vfs(
            &next_path,
            &self.override_dirs,
            self.verify_crc,
            self.allow_png_overrides,
        )?;
        self.active_vfs = next_vfs;
        self.active_index = index;
        Ok(&self.slots[self.active_index])
    }

    /// Hot-swaps to the next mounted disc in round-robin order (`Disc 1` ↔ `Disc 2`).
    pub fn switch_next_disc(&mut self) -> Result<&DiscSlot> {
        if self.slots.len() <= 1 {
            return Ok(&self.slots[self.active_index]);
        }
        let next = (self.active_index + 1) % self.slots.len();
        self.switch_disc(next)
    }

    /// Hot-swaps to the disc slot matching `disc_id` (hyphen-insensitive, e.g. `"NPJH50569"` == `"NPJH-50569"`).
    pub fn switch_to_disc_id(&mut self, disc_id: &str) -> Result<&DiscSlot> {
        let target = normalize_disc_id(disc_id);
        let idx = self
            .slots
            .iter()
            .position(|s| normalize_disc_id(&s.disc_id) == target)
            .ok_or_else(|| VfsError::NotFound(format!("mounted disc {disc_id}")))?;
        self.switch_disc(idx)
    }

    /// Consumes the mount and returns the currently active `MountedVfs`.
    pub fn into_active_vfs(self) -> MountedVfs {
        self.active_vfs
    }
}

fn open_configured_vfs(
    path: &Path,
    override_dirs: &[PathBuf],
    verify_crc: bool,
    allow_png_overrides: bool,
) -> Result<MountedVfs> {
    let mut vfs = MountedVfs::open_with_overrides(path, override_dirs)?;
    vfs.set_verify_crc(verify_crc);
    vfs.set_allow_png_overrides(allow_png_overrides);
    Ok(vfs)
}

fn inspect_disc_slot(vfs: &mut MountedVfs, path: &Path, fallback_disc_num: u8) -> DiscSlot {
    let envpsp = vfs
        .umd_mut()
        .read_file("PSP_GAME/USRDIR/envpsp.dat")
        .ok()
        .and_then(|b| EnvPspDiscHeader::parse(&b));

    let sfo = vfs
        .umd_mut()
        .read_file("PSP_GAME/PARAM.SFO")
        .ok()
        .and_then(|b| ParamSfo::parse(&b).ok());

    let disc_id = vfs
        .disc_id()
        .map(format_disc_id)
        .or_else(|| envpsp.as_ref().and_then(|e| e.active_disc_id.clone()))
        .unwrap_or_else(|| "UNKNOWN".to_string());

    let title = sfo
        .as_ref()
        .and_then(|s| s.title().map(str::to_string))
        .or_else(|| envpsp.as_ref().and_then(|e| e.title.clone()));

    let disc_number = envpsp
        .as_ref()
        .and_then(EnvPspDiscHeader::disc_number)
        .or_else(|| sfo.as_ref().and_then(|s| s.disc_number()).map(|n| n as u8))
        .unwrap_or(fallback_disc_num);

    let mut partner_disc_ids = Vec::new();
    if let Some(ref e) = envpsp {
        if let Some(ref d1) = e.disc1_id {
            partner_disc_ids.push(d1.clone());
        }
        if let Some(ref d2) = e.disc2_id {
            if !partner_disc_ids.contains(d2) {
                partner_disc_ids.push(d2.clone());
            }
        }
    }

    DiscSlot {
        disc_number,
        path: path.to_path_buf(),
        disc_id,
        title,
        generation: vfs.features().generation,
        envpsp_flags: envpsp.and_then(|e| e.disc_flags),
        partner_disc_ids,
    }
}

fn compute_logical_series_id(slots: &[DiscSlot]) -> String {
    // Prefer explicit `disc1_id` declared in `envpsp.dat` multi-disc header (e.g. `NPJH-50568`
    // even if Disc 2 `NPJH-50569` was mounted first or alone).
    for slot in slots {
        if let Some(first_partner) = slot.partner_disc_ids.first() {
            if !first_partner.is_empty() {
                return format_disc_id(first_partner);
            }
        }
    }
    // Otherwise prefer the slot marked disc_number == 1, falling back to slot 0.
    slots
        .iter()
        .find(|s| s.disc_number == 1)
        .or_else(|| slots.first())
        .map(|s| format_disc_id(&s.disc_id))
        .unwrap_or_else(|| "UNKNOWN".to_string())
}

/// Normalizes a PSP serial ID to uppercase without hyphens (e.g. `"NPJH-50568"` -> `"NPJH50568"`).
pub fn normalize_disc_id(id: &str) -> String {
    id.trim().replace('-', "").to_ascii_uppercase()
}

/// Formats a 9-character PSP serial ID canonically with hyphen (`"NPJH50568"` -> `"NPJH-50568"`).
pub fn format_disc_id(id: &str) -> String {
    let norm = normalize_disc_id(id);
    if norm.len() == 9
        && norm[..4].bytes().all(|b| b.is_ascii_alphabetic())
        && norm[4..].bytes().all(|b| b.is_ascii_digit())
    {
        format!("{}-{}", &norm[..4], &norm[4..])
    } else {
        id.trim().to_ascii_uppercase()
    }
}

fn looks_like_utf16_str(data: &[u8], offset: usize) -> bool {
    if offset + 6 > data.len() {
        return false;
    }
    let n = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
    if n == 0 || n > 200 {
        return false;
    }
    let Some(end) = offset.checked_add(4 + n * 2) else {
        return false;
    };
    if end > data.len() {
        return false;
    }
    data[offset + 4..end]
        .as_chunks::<2>()
        .0
        .iter()
        .all(|&c| u16::from_le_bytes(c) >= 0x20)
}

fn read_utf16(data: &[u8], pos: &mut usize) -> Option<String> {
    if *pos + 4 > data.len() {
        return None;
    }
    let n = u32::from_le_bytes(data[*pos..*pos + 4].try_into().unwrap()) as usize;
    *pos += 4;
    let byte_len = n.checked_mul(2)?;
    if *pos + byte_len > data.len() {
        return None;
    }
    let units: Vec<u16> = data[*pos..*pos + byte_len]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    *pos += byte_len;
    let mut s = String::from_utf16_lossy(&units);
    while s.ends_with('\0') {
        s.pop();
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpda::build_synthetic_gpda;
    use crate::vfs::crc32_mpeg2;

    fn utf16_prefixed(s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut out = Vec::with_capacity(4 + units.len() * 2);
        out.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out
    }

    fn build_synthetic_disc(root: &Path, disc_num: u8, payload: &[u8]) {
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        let (disc_id, flags) = if disc_num == 1 {
            ("NPJH-50568", [1u8, 0u8])
        } else {
            ("NPJH-50569", [0u8, 1u8])
        };
        let active_no_dash = disc_id.replace('-', "");
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            format!("{disc_id}|0000000000000000|0001|G             |"),
        )
        .unwrap();
        std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"AFS2").unwrap();

        let mut env = Vec::new();
        env.extend_from_slice(&1u16.to_le_bytes());
        env.extend_from_slice(&flags);
        for s in ["ULJS00358", "Prequel", "Save", "Detail"] {
            env.extend_from_slice(&utf16_prefixed(s));
        }
        env.extend_from_slice(&5u32.to_le_bytes());
        for s in [
            "NPJH50568",
            "NPJH50569",
            &active_no_dash,
            &format!("Oreimo Tsuzuku Disc {disc_num}"),
            "Save",
            "Detail",
        ] {
            env.extend_from_slice(&utf16_prefixed(s));
        }
        env.extend_from_slice(&7u32.to_le_bytes());
        std::fs::write(root.join("PSP_GAME/USRDIR/envpsp.dat"), &env).unwrap();

        let mut archive = vec![0u8; 4096];
        archive[2048..2048 + payload.len()].copy_from_slice(payload);
        std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

        let sm = format!(
            "res.dat 0 4096 0 0 1 \r\n\
             \timage_bg 2048 2048 0 0 1 \r\n\
             \t\tMARKER.bin 2048 {} {} \r\n",
            payload.len(),
            crc32_mpeg2(payload)
        );
        let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm.as_bytes())]);
        let first_dat = build_synthetic_gpda(&[("seekmap", &sm_gpda)]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();
    }

    #[test]
    fn mounts_two_discs_unifies_series_id_and_hotswaps() {
        let base = std::env::temp_dir().join(format!(
            "ogw_multidisc_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let d1 = base.join("disc1");
        let d2 = base.join("disc2");
        build_synthetic_disc(&d1, 1, b"DISC_ONE_PAYLOAD");
        build_synthetic_disc(&d2, 2, b"DISC_TWO_PAYLOAD");

        let mut mount = MultiDiscMount::open_discs(&[d1.clone(), d2.clone()], &[], true).unwrap();
        assert!(mount.is_multi_disc());
        assert_eq!(mount.disc_count(), 2);
        assert_eq!(mount.logical_series_id(), "NPJH-50568");
        assert_eq!(mount.active_slot().disc_id, "NPJH-50568");
        assert_eq!(mount.active_slot().disc_number, 1);
        assert_eq!(mount.active_slot().envpsp_flags, Some((1, 0)));
        assert_eq!(
            mount
                .active_vfs_mut()
                .read_virtual("image_bg/MARKER.bin")
                .unwrap(),
            b"DISC_ONE_PAYLOAD"
        );

        // Hot-swap to Disc 2
        mount.switch_next_disc().unwrap();
        assert_eq!(mount.active_index(), 1);
        assert_eq!(mount.active_slot().disc_id, "NPJH-50569");
        assert_eq!(mount.active_slot().disc_number, 2);
        assert_eq!(mount.active_slot().envpsp_flags, Some((0, 1)));
        assert_eq!(
            mount
                .active_vfs_mut()
                .read_virtual("image_bg/MARKER.bin")
                .unwrap(),
            b"DISC_TWO_PAYLOAD"
        );

        // Switch back by disc ID (hyphen-insensitive)
        mount.switch_to_disc_id("NPJH50568").unwrap();
        assert_eq!(mount.active_index(), 0);
        assert_eq!(mount.active_slot().disc_id, "NPJH-50568");

        // Standalone Disc 2 still resolves shared logical_series_id = NPJH-50568
        let solo_d2 = MultiDiscMount::open_single(&d2, &[], false).unwrap();
        assert_eq!(solo_d2.logical_series_id(), "NPJH-50568");
        assert_eq!(solo_d2.active_slot().disc_number, 2);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn allow_png_overrides_persists_across_disc_swaps() {
        let base = std::env::temp_dir().join(format!(
            "ogw_multidisc_png_ov_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let d1 = base.join("disc1");
        let d2 = base.join("disc2");
        let ov = base.join("overrides");
        build_synthetic_disc(&d1, 1, b"DISC_ONE_PAYLOAD");
        build_synthetic_disc(&d2, 2, b"DISC_TWO_PAYLOAD");
        std::fs::create_dir_all(ov.join("image_bg")).unwrap();
        std::fs::write(ov.join("image_bg/BG00A.png"), b"PNG_OVERRIDE").unwrap();

        let mut mount = MultiDiscMount::open_discs(&[d1, d2], &[ov], false).unwrap();
        assert!(mount.allow_png_overrides());
        assert!(mount.active_vfs().allow_png_overrides());
        assert!(mount
            .active_vfs()
            .resolve_override("image_bg/BG00A.gim")
            .is_some());

        mount.set_allow_png_overrides(false);
        assert!(!mount.allow_png_overrides());
        assert!(!mount.active_vfs().allow_png_overrides());
        assert!(mount
            .active_vfs()
            .resolve_override("image_bg/BG00A.gim")
            .is_none());

        // Swap to Disc 2 and verify toggle persisted
        mount.switch_next_disc().unwrap();
        assert!(!mount.allow_png_overrides());
        assert!(!mount.active_vfs().allow_png_overrides());
        assert!(mount
            .active_vfs()
            .resolve_override("image_bg/BG00A.gim")
            .is_none());

        // Re-enable and swap back to Disc 1
        mount.set_allow_png_overrides(true);
        mount.switch_next_disc().unwrap();
        assert!(mount.allow_png_overrides());
        assert!(mount.active_vfs().allow_png_overrides());
        assert!(mount
            .active_vfs()
            .resolve_override("image_bg/BG00A.gim")
            .is_some());

        let _ = std::fs::remove_dir_all(&base);
    }
}
