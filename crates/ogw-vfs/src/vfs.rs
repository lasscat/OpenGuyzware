use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use crate::cpk::{CpkArchive, CpkEntry};
use crate::detect::{
    detect_disc_features, load_seekmap_from_first_dat, DiscFeatures, EngineGeneration,
};
use crate::disc_meta::{
    parse_ps3_disc_sfb_title_id, PS3_DISC_SFB_PATH, PS3_ICON0_PATH, PS3_PARAM_SFO_PATH,
    PS3_PIC1_PATH, UMD_ICON0_PATH, UMD_PARAM_SFO_PATH, UMD_PIC1_PATH,
};
use crate::error::{Result, VfsError};
use crate::gpda::GpdaArchive;
use crate::gzip::maybe_gunzip;
use crate::iso::{UmdRangeReader, UmdSource};
use crate::multidisc::format_disc_id;
use crate::seekmap::{Seekmap, SeekmapEntry};
use crate::sfo::{ParamSfo, UmdData};

/// Computes the CRC-32/MPEG-2 checksum (poly `0x04C11DB7`, init `0xFFFFFFFF`, MSB-first, no final XOR)
/// used by Guyzware's asset packer for seekmap integrity fields across Gen 1.1 / 2.0 / 2.1.
pub fn crc32_mpeg2(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut t = [0u32; 256];
        let mut i = 0usize;
        while i < 256 {
            let mut c = (i as u32) << 24;
            let mut b = 0;
            while b < 8 {
                c = if (c & 0x8000_0000) != 0 {
                    (c << 1) ^ 0x04C1_1DB7
                } else {
                    c << 1
                };
                b += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    };

    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        let idx = ((crc >> 24) as u8 ^ byte) as usize;
        crc = (crc << 8) ^ TABLE[idx];
    }
    crc
}

/// Identifies which backing layer resolved a virtual asset path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetLocation {
    /// Resolved from a stacked loose-file override directory on the host filesystem.
    Override(PathBuf),
    /// Resolved from the main seekmap-indexed archive (`USRDIR/resource.dat` or `INSDIR/RES.DAT`).
    ResourceArchive {
        archive_path: String,
        entry_path: String,
        offset: u64,
        size: u64,
        crc32: u32,
    },
    /// Resolved from a nested container inside `PSP_GAME/USRDIR/first.dat` or `PS3_GAME/USRDIR/FIRST.DAT`.
    FirstDat { container: String, entry: String },
    /// Resolved directly from the UMD ISO9660 / extracted directory tree.
    UmdRoot { path: String },
}

/// Unified mounted virtual filesystem for a Guyzware UMD (`.iso` or extracted folder).
///
/// Streams assets directly from `USRDIR/resource.dat` (Gen 1.1) or `INSDIR/RES.DAT` (Gen 2.0/2.1)
/// using the seekmap without loading the archive into RAM, supports optional CRC-32/MPEG-2
/// integrity checks, and stacks optional host loose-file override directories on top.
pub struct MountedVfs {
    umd: UmdSource,
    features: DiscFeatures,
    disc_id: Option<String>,
    first_dat_bytes: Option<Vec<u8>>,
    seekmap: Option<Seekmap>,
    cpk_archives: BTreeMap<String, (String, CpkArchive)>,
    override_dirs: Vec<PathBuf>,
    verify_crc: bool,
    allow_png_overrides: bool,
}

impl MountedVfs {
    /// Mounts a `.iso` disc image or extracted UMD/PS3 directory.
    pub fn open(umd_path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_overrides(umd_path, &[])
    }

    /// Mounts a `.iso` disc image or extracted UMD/PS3 directory with stacked override directories
    /// applied from the start — supporting BOTH UMD-level file overlays (patched `first.dat`,
    /// `RES.DAT`, `resource.dat`, `FIRST.DAT`, `RESOURCE.DAT`, `.cpk`, `envpsp.dat`, Gen 1.0
    /// loose `data/` files) AND seekmap/loose-asset/JSON-translation overrides.
    pub fn open_with_overrides(
        umd_path: impl AsRef<Path>,
        override_dirs: &[PathBuf],
    ) -> Result<Self> {
        let mut umd = UmdSource::open(umd_path)?;

        // Read base disc ID first so disc-scoped UMD overlays (`umd_overlay/<DISC_ID>/...`) resolve cleanly.
        let base_disc_id = read_umd_disc_id(&mut umd);

        if !override_dirs.is_empty() {
            let umd_overlays = discover_umd_overlay_roots(override_dirs, base_disc_id.as_deref());
            for ov_root in umd_overlays {
                umd.push_umd_overlay(ov_root)?;
            }
        }

        let features = detect_disc_features(&mut umd)?;
        let game_root = if features.is_ps3 {
            "PS3_GAME"
        } else {
            "PSP_GAME"
        };
        let alt_root = if features.is_ps3 {
            "PSP_GAME"
        } else {
            "PS3_GAME"
        };

        let disc_id = read_umd_disc_id(&mut umd).or(base_disc_id);

        let primary_first = format!("{game_root}/USRDIR/first.dat");
        let fallback_first = format!("{alt_root}/USRDIR/first.dat");
        let first_dat_bytes = if umd.exists(&primary_first) {
            Some(umd.read_file(&primary_first)?)
        } else if umd.exists(&fallback_first) {
            Some(umd.read_file(&fallback_first)?)
        } else {
            None
        };

        let seekmap = if let Some(ref raw) = first_dat_bytes {
            GpdaArchive::parse(raw)
                .ok()
                .and_then(|g| load_seekmap_from_first_dat(&g).ok().map(|(m, _)| m))
        } else {
            None
        };

        let mut cpk_archives = BTreeMap::new();
        if matches!(
            features.generation,
            EngineGeneration::CpkAno | EngineGeneration::CpkSsb
        ) || (features.has_cpk_archives && !features.has_first_dat)
        {
            let usrdir_prefix = format!("{}/usrdir/", game_root.to_ascii_lowercase());
            let cpk_files: Vec<_> = umd
                .list_files()
                .into_iter()
                .filter(|f| {
                    let p = f.path.to_ascii_lowercase();
                    p.starts_with(&usrdir_prefix) && p.ends_with(".cpk")
                })
                .collect();
            for f in cpk_files {
                if let Ok(archive) = CpkArchive::open_from_umd(&mut umd, &f.path) {
                    let display_name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
                    let key = display_name.to_ascii_lowercase();
                    cpk_archives.insert(key, (display_name, archive));
                }
            }
        }

        Ok(Self {
            umd,
            features,
            disc_id,
            first_dat_bytes,
            seekmap,
            cpk_archives,
            override_dirs: override_dirs.to_vec(),
            verify_crc: false,
            allow_png_overrides: true,
        })
    }

    /// Returns the display names of all indexed CRI `CPK ` archives (e.g. `GRAPH.CPK`, `SCRIPT.cpk`, `SE.CPK`).
    pub fn cpk_archives(&self) -> Vec<&str> {
        self.cpk_archives
            .values()
            .map(|(name, _)| name.as_str())
            .collect()
    }

    fn resolve_cpk_key(cpk_name: &str) -> String {
        let base = cpk_name
            .replace('\\', "/")
            .rsplit('/')
            .next()
            .unwrap_or(cpk_name)
            .to_ascii_lowercase();
        if base.ends_with(".cpk") {
            base
        } else {
            format!("{base}.cpk")
        }
    }

    /// Returns the parsed index for a mounted `CPK ` archive by name (case-insensitive, optional `.cpk`).
    pub fn cpk_archive(&self, cpk_name: &str) -> Option<&CpkArchive> {
        let key = Self::resolve_cpk_key(cpk_name);
        self.cpk_archives.get(&key).map(|(_, a)| a)
    }

    /// Returns the entry list of a mounted `CPK ` archive.
    pub fn cpk_entry_list(&self, cpk_name: &str) -> Option<&[CpkEntry]> {
        self.cpk_archive(cpk_name).map(CpkArchive::entries)
    }

    /// Reads an entry from a mounted `CPK ` archive by filename, transparently decompressing `CRILAYLA`.
    pub fn read_cpk_file(&mut self, cpk_name: &str, filename: &str) -> Result<Vec<u8>> {
        let key = Self::resolve_cpk_key(cpk_name);
        let (_, archive) = self
            .cpk_archives
            .get(&key)
            .ok_or_else(|| VfsError::NotFound(format!("CPK archive {cpk_name}")))?;
        let entry = archive
            .find(filename)
            .ok_or_else(|| VfsError::NotFound(format!("{cpk_name}:{filename}")))?
            .clone();
        archive.read_entry_decompressed_from_umd(&mut self.umd, &entry)
    }

    /// Reads the raw stored bytes of an entry from a mounted `CPK ` archive by filename.
    pub fn read_cpk_file_raw(&mut self, cpk_name: &str, filename: &str) -> Result<Vec<u8>> {
        let key = Self::resolve_cpk_key(cpk_name);
        let (_, archive) = self
            .cpk_archives
            .get(&key)
            .ok_or_else(|| VfsError::NotFound(format!("CPK archive {cpk_name}")))?;
        let entry = archive
            .find(filename)
            .ok_or_else(|| VfsError::NotFound(format!("{cpk_name}:{filename}")))?
            .clone();
        archive.read_entry_raw_from_umd(&mut self.umd, &entry)
    }

    /// Reads an entry from a mounted `CPK ` archive by numeric ID, transparently decompressing `CRILAYLA`.
    pub fn read_cpk_file_by_id(&mut self, cpk_name: &str, id: u32) -> Result<Vec<u8>> {
        let key = Self::resolve_cpk_key(cpk_name);
        let (_, archive) = self
            .cpk_archives
            .get(&key)
            .ok_or_else(|| VfsError::NotFound(format!("CPK archive {cpk_name}")))?;
        let entry = archive
            .find_by_id(id)
            .ok_or_else(|| VfsError::NotFound(format!("{cpk_name}:id={id}")))?
            .clone();
        archive.read_entry_decompressed_from_umd(&mut self.umd, &entry)
    }

    /// Builder-style helper to push a loose-file override directory on top of the lookup stack.
    /// Directories pushed later have higher precedence.
    pub fn with_override_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.override_dirs.push(dir.into());
        self
    }

    /// Pushes a loose-file override directory onto the top of the lookup stack.
    pub fn push_override_dir(&mut self, dir: impl Into<PathBuf>) {
        self.override_dirs.push(dir.into());
    }

    /// Returns the stacked override directories (from lowest to highest priority).
    pub fn override_dirs(&self) -> &[PathBuf] {
        &self.override_dirs
    }

    /// Enables or disables seekmap CRC-32/MPEG-2 verification on archive reads.
    pub fn set_verify_crc(&mut self, enabled: bool) {
        self.verify_crc = enabled;
    }

    pub fn verify_crc(&self) -> bool {
        self.verify_crc
    }

    /// Enables or disables loose `.png` override aliasing for recognized texture extensions
    /// as well as [`Self::resolve_override_layer_png`] and [`Self::resolve_override_png`].
    pub fn set_allow_png_overrides(&mut self, enabled: bool) {
        self.allow_png_overrides = enabled;
    }

    pub fn allow_png_overrides(&self) -> bool {
        self.allow_png_overrides
    }

    pub fn features(&self) -> &DiscFeatures {
        &self.features
    }

    pub fn disc_id(&self) -> Option<&str> {
        self.disc_id.as_deref()
    }

    pub fn umd(&self) -> &UmdSource {
        &self.umd
    }

    pub fn umd_mut(&mut self) -> &mut UmdSource {
        &mut self.umd
    }

    pub fn seekmap(&self) -> Option<&Seekmap> {
        self.seekmap.as_ref()
    }

    pub fn resource_archive_path(&self) -> Option<&str> {
        self.features.resource_archive_path.as_deref()
    }

    /// Returns the platform game root directory (`"PS3_GAME"` for PS3 discs, `"PSP_GAME"` for PSP).
    pub fn game_root(&self) -> &'static str {
        if self.features.is_ps3 {
            "PS3_GAME"
        } else {
            "PSP_GAME"
        }
    }

    /// Returns a parsed view of `{game_root}/USRDIR/first.dat` if present on the disc.
    pub fn first_dat(&self) -> Result<GpdaArchive<'_>> {
        let bytes = self
            .first_dat_bytes
            .as_deref()
            .ok_or_else(|| VfsError::NotFound(format!("{}/USRDIR/first.dat", self.game_root())))?;
        GpdaArchive::parse(bytes)
    }

    /// Opens a bounded streaming `Read + Seek` handle for a UMD file (`.afs`, `.awb`, `.pmf`, etc.)
    /// without loading it into RAM.
    pub fn open_umd_reader(&self, umd_path: &str) -> Result<UmdRangeReader> {
        self.umd.open_file_reader(umd_path)
    }

    /// Opens a bounded streaming `Read + Seek` handle directly over a seekmap entry inside
    /// `USRDIR/resource.dat` or `INSDIR/RES.DAT` without loading the archive into RAM.
    pub fn open_seekmap_reader(&self, entry: &SeekmapEntry) -> Result<UmdRangeReader> {
        let archive = self
            .features
            .resource_archive_path
            .as_deref()
            .ok_or_else(|| {
                VfsError::NotFound("resource archive (resource.dat / RES.DAT)".into())
            })?;
        self.umd
            .open_range_reader(archive, entry.offset, entry.size)
    }

    /// Resolves a loose-file override on the host filesystem, checking stacked override directories
    /// from highest priority (most recently pushed) to lowest.
    ///
    /// Supports both `<override_dir>/<DISC_ID>/<rel_path>` (hyphenated and compact serial IDs)
    /// and `<override_dir>/<rel_path>`, stripping optional seekmap root prefixes (`res.dat/`,
    /// `resource.dat/`) and refusing `..`.
    ///
    /// Within each `(override_dir, scope)` root, checks the exact path first; when
    /// `allow_png_overrides` is enabled and the path has a recognized texture extension
    /// (see [`strip_texture_extension`]), falls back to `<stem>.png`.
    pub fn resolve_override(&self, virtual_path: &str) -> Option<PathBuf> {
        if self.override_dirs.is_empty() {
            return None;
        }
        let candidates = override_candidate_rel_paths(virtual_path, self.seekmap.as_ref());
        if candidates.is_empty() {
            return None;
        }

        for root in self.override_scope_roots() {
            for rel in &candidates {
                let exact = root.join(rel);
                if exact.is_file() {
                    return Some(exact);
                }
                if self.allow_png_overrides {
                    if let Some(stem) = rel.to_str().and_then(strip_texture_extension) {
                        let png = root.join(format!("{stem}.png"));
                        if png.is_file() {
                            return Some(png);
                        }
                    }
                }
            }
        }
        None
    }

    /// Returns `true` if `virtual_path` resolves to a loose-file override (exact or `.png` alias).
    pub fn is_overridden(&self, virtual_path: &str) -> bool {
        self.resolve_override(virtual_path).is_some()
    }

    /// Resolves a multi-layer texture bundle override PNG for `virtual_path` and `layer_index`.
    ///
    /// Probes `<stem>/layer_{layer_index:02}.png` (matching `ogw-cli dump-textures` output) and
    /// `<stem>_layer{layer_index}.png` across stacked override directories (`<DISC_ID>`, compact
    /// `<DISC_ID_NO_DASH>`, then global). Only matches paths with a recognized texture extension.
    pub fn resolve_override_layer_png(
        &self,
        virtual_path: &str,
        layer_index: usize,
    ) -> Option<PathBuf> {
        if !self.allow_png_overrides || self.override_dirs.is_empty() {
            return None;
        }
        let candidates = override_candidate_rel_paths(virtual_path, self.seekmap.as_ref());
        if candidates.is_empty() {
            return None;
        }

        let stems: Vec<&str> = candidates
            .iter()
            .filter_map(|rel| rel.to_str().and_then(strip_texture_extension))
            .collect();
        if stems.is_empty() {
            return None;
        }

        for root in self.override_scope_roots() {
            for stem in &stems {
                let nested = root.join(format!("{stem}/layer_{layer_index:02}.png"));
                if nested.is_file() {
                    return Some(nested);
                }
                let flat = root.join(format!("{stem}_layer{layer_index}.png"));
                if flat.is_file() {
                    return Some(flat);
                }
            }
        }
        None
    }

    /// Resolves an embedded container texture override at `<rel_stem>.png` across stacked
    /// override directories (`<DISC_ID>`, compact `<DISC_ID_NO_DASH>`, then global), rejecting
    /// path traversal (`..`).
    pub fn resolve_override_png(&self, rel_stem: &str) -> Option<PathBuf> {
        if !self.allow_png_overrides || self.override_dirs.is_empty() {
            return None;
        }
        let sanitized = sanitize_rel_path(rel_stem)?;
        let stem_str = sanitized.to_str()?;

        for root in self.override_scope_roots() {
            let png = root.join(format!("{stem_str}.png"));
            if png.is_file() {
                return Some(png);
            }
        }
        None
    }

    fn override_scope_roots(&self) -> Vec<PathBuf> {
        let mut roots = Vec::with_capacity(self.override_dirs.len() * 3);
        for dir in self.override_dirs.iter().rev() {
            if let Some(ref disc_id) = self.disc_id {
                roots.push(dir.join(disc_id));
                let disc_no_dash = disc_id.replace('-', "");
                if disc_no_dash != *disc_id {
                    roots.push(dir.join(disc_no_dash));
                }
            }
            roots.push(dir.clone());
        }
        roots
    }

    /// Reads a seekmap entry's raw payload directly from the main resource archive,
    /// bypassing any stacked loose-file override.
    pub fn read_seekmap_entry_from_archive(&mut self, entry: &SeekmapEntry) -> Result<Vec<u8>> {
        let archive = self.features.resource_archive_path.clone().ok_or_else(|| {
            VfsError::NotFound("resource archive (resource.dat / RES.DAT)".into())
        })?;
        let len = usize::try_from(entry.size).map_err(|_| {
            VfsError::OutOfBounds(format!(
                "{}: entry size {} exceeds addressable memory",
                entry.path, entry.size
            ))
        })?;
        self.umd.read_range(&archive, entry.offset, len)
    }

    /// Reads a seekmap entry's raw payload directly from the main archive via random-access range
    /// read (or from a loose override file if one shadows this entry).
    ///
    /// When `verify_crc` is true and the bytes come from the archive, validates the payload
    /// against `entry.crc32` using CRC-32/MPEG-2.
    pub fn read_seekmap_entry_with_crc(
        &mut self,
        entry: &SeekmapEntry,
        verify_crc: bool,
    ) -> Result<Vec<u8>> {
        if let Some(override_path) = self.resolve_override(&entry.path) {
            return Ok(std::fs::read(override_path)?);
        }

        let bytes = self.read_seekmap_entry_from_archive(entry)?;
        if verify_crc {
            let actual = crc32_mpeg2(&bytes);
            if actual != entry.crc32 {
                return Err(VfsError::CrcMismatch {
                    path: entry.path.clone(),
                    expected: entry.crc32,
                    actual,
                });
            }
        }
        Ok(bytes)
    }

    /// Reads a seekmap entry using the VFS's configured `verify_crc` setting.
    pub fn read_seekmap_entry(&mut self, entry: &SeekmapEntry) -> Result<Vec<u8>> {
        let verify = self.verify_crc;
        self.read_seekmap_entry_with_crc(entry, verify)
    }

    /// Reads a seekmap entry and transparently gunzips it if gzip magic (`1F 8B`) is present.
    pub fn read_seekmap_entry_decompressed(&mut self, entry: &SeekmapEntry) -> Result<Vec<u8>> {
        let raw = self.read_seekmap_entry(entry)?;
        Ok(maybe_gunzip(&raw)?.into_owned())
    }

    /// Locates which layer holds `virtual_path` without reading its payload:
    /// 1. Stacked loose-file override directories
    /// 2. Seekmap-indexed resource archive (`resource.dat` / `INSDIR/RES.DAT`)
    /// 3. Resident `first.dat` nested GPDA containers
    /// 4. UMD root filesystem
    pub fn locate(&self, virtual_path: &str) -> Option<AssetLocation> {
        if let Some(override_path) = self.resolve_override(virtual_path) {
            return Some(AssetLocation::Override(override_path));
        }

        if let (Some(archive_path), Some(map)) = (
            self.features.resource_archive_path.as_ref(),
            self.seekmap.as_ref(),
        ) {
            if let Some(entry) = map.find_flexible(virtual_path) {
                return Some(AssetLocation::ResourceArchive {
                    archive_path: archive_path.clone(),
                    entry_path: entry.path.clone(),
                    offset: entry.offset,
                    size: entry.size,
                    crc32: entry.crc32,
                });
            }
        }

        if let Ok(first) = self.first_dat() {
            if let Some((container, entry)) = find_in_first_dat(&first, virtual_path) {
                return Some(AssetLocation::FirstDat { container, entry });
            }
        }

        if let Some(umd_entry) = self.umd.find(virtual_path) {
            return Some(AssetLocation::UmdRoot {
                path: umd_entry.path.clone(),
            });
        }

        // Gen 1.0 loose-file UMDs and PS3 titles place `data/...`, `sound/...`, `ENV/...` under `{game_root}/USRDIR/`.
        let usrdir_candidate = format!(
            "{}/USRDIR/{}",
            self.game_root(),
            virtual_path.trim_start_matches('/')
        );
        if let Some(umd_entry) = self.umd.find(&usrdir_candidate) {
            return Some(AssetLocation::UmdRoot {
                path: umd_entry.path.clone(),
            });
        }

        None
    }

    /// Reads a virtual asset following the full VFS lookup order:
    /// loose overrides -> seekmap resource archive -> `first.dat` -> disc root -> `{game_root}/USRDIR/<path>`.
    pub fn read_virtual(&mut self, virtual_path: &str) -> Result<Vec<u8>> {
        if let Some(override_path) = self.resolve_override(virtual_path) {
            return Ok(std::fs::read(override_path)?);
        }

        if let Some(entry) = self
            .seekmap
            .as_ref()
            .and_then(|m| m.find_flexible(virtual_path))
            .cloned()
        {
            return self.read_seekmap_entry(&entry);
        }

        if let Ok(first) = self.first_dat() {
            if let Some((container, entry_name)) = find_in_first_dat(&first, virtual_path) {
                if container.is_empty() {
                    return Ok(first.read_raw(&entry_name)?.to_vec());
                }
                let nested = first.open_nested(&container)?;
                return Ok(nested.read_raw(&entry_name)?.to_vec());
            }
        }

        if self.umd.exists(virtual_path) {
            return self.umd.read_file(virtual_path);
        }

        let usrdir_candidate = format!(
            "{}/USRDIR/{}",
            self.game_root(),
            virtual_path.trim_start_matches('/')
        );
        if self.umd.exists(&usrdir_candidate) {
            return self.umd.read_file(&usrdir_candidate);
        }

        Err(VfsError::NotFound(virtual_path.to_string()))
    }

    /// Lists disc files under `{game_root}/USRDIR/<prefix>` (case-insensitive), useful for Gen 1.0
    /// loose-file layouts (`data/script/`, `data/bg/`, `data/mp_`, `sound/bgm/`, etc.) and PS3 `ENV/` / `MOVIE/`.
    pub fn list_usrdir_files(&self, prefix: &str) -> Vec<crate::iso::UmdFileEntry> {
        let want = format!(
            "{}/usrdir/{}",
            self.game_root().to_ascii_lowercase(),
            prefix
                .replace('\\', "/")
                .trim_start_matches('/')
                .to_ascii_lowercase()
        );
        self.umd
            .list_files()
            .into_iter()
            .filter(|e| e.path.to_ascii_lowercase().starts_with(&want))
            .collect()
    }

    /// Reads a virtual asset and transparently gunzips if gzip magic (`1F 8B`) is present.
    pub fn read_virtual_decompressed(&mut self, virtual_path: &str) -> Result<Vec<u8>> {
        let raw = self.read_virtual(virtual_path)?;
        Ok(maybe_gunzip(&raw)?.into_owned())
    }

    /// Reads raw `ICON0.PNG` bytes directly from the mounted PSP or PS3 disc if present.
    pub fn read_icon0_png(&mut self) -> Option<Vec<u8>> {
        let (primary, fallback) = if self.features.is_ps3 {
            (PS3_ICON0_PATH, UMD_ICON0_PATH)
        } else {
            (UMD_ICON0_PATH, PS3_ICON0_PATH)
        };
        self.umd
            .read_file(primary)
            .or_else(|_| self.umd.read_file(fallback))
            .ok()
            .filter(|b| b.len() >= 8 && &b[0..8] == b"\x89PNG\r\n\x1a\n")
    }

    /// Reads raw `PIC1.PNG` bytes directly from the mounted PSP or PS3 disc if present.
    pub fn read_pic1_png(&mut self) -> Option<Vec<u8>> {
        let (primary, fallback) = if self.features.is_ps3 {
            (PS3_PIC1_PATH, UMD_PIC1_PATH)
        } else {
            (UMD_PIC1_PATH, PS3_PIC1_PATH)
        };
        self.umd
            .read_file(primary)
            .or_else(|_| self.umd.read_file(fallback))
            .ok()
            .filter(|b| b.len() >= 8 && &b[0..8] == b"\x89PNG\r\n\x1a\n")
    }

    /// Reads and parses `PARAM.SFO` from the mounted PSP or PS3 disc if present.
    pub fn read_param_sfo(&mut self) -> Option<ParamSfo> {
        let (primary, fallback) = if self.features.is_ps3 {
            (PS3_PARAM_SFO_PATH, UMD_PARAM_SFO_PATH)
        } else {
            (UMD_PARAM_SFO_PATH, PS3_PARAM_SFO_PATH)
        };
        self.umd
            .read_file(primary)
            .or_else(|_| self.umd.read_file(fallback))
            .ok()
            .and_then(|b| ParamSfo::parse(&b).ok())
    }
}

fn read_umd_disc_id(umd: &mut UmdSource) -> Option<String> {
    umd.read_file("UMD_DATA.BIN")
        .ok()
        .and_then(|b| UmdData::parse(&b).ok())
        .map(|u| format_disc_id(&u.disc_id))
        .or_else(|| {
            umd.read_file(UMD_PARAM_SFO_PATH)
                .or_else(|_| umd.read_file(PS3_PARAM_SFO_PATH))
                .ok()
                .and_then(|b| ParamSfo::parse(&b).ok())
                .and_then(|s| s.disc_id().map(format_disc_id))
        })
        .or_else(|| {
            umd.read_file(PS3_DISC_SFB_PATH)
                .ok()
                .and_then(|b| parse_ps3_disc_sfb_title_id(&b))
                .map(|id| format_disc_id(&id))
        })
}

fn is_umd_overlay_root(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let s = name.to_string_lossy();
        if s.eq_ignore_ascii_case("PSP_GAME")
            || s.eq_ignore_ascii_case("PS3_GAME")
            || s.eq_ignore_ascii_case("UMD_DATA.BIN")
            || s.eq_ignore_ascii_case("PS3_DISC.SFB")
        {
            return true;
        }
    }
    false
}

/// Discovers UMD-level overlay roots inside stacked override directories (lowest to highest
/// priority), supporting `<override>/umd_overlay/<DISC_ID>`, `<override>/umd_overlay`,
/// `<override>/<DISC_ID>`, and `<override>` when they contain `PSP_GAME/` / `PS3_GAME/` / `UMD_DATA.BIN`.
fn discover_umd_overlay_roots(override_dirs: &[PathBuf], disc_id: Option<&str>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in override_dirs {
        let mut candidates = Vec::new();
        candidates.push(dir.clone());
        candidates.push(dir.join("umd_overlay"));
        if let Some(id) = disc_id {
            let formatted = format_disc_id(id);
            let compact = formatted.replace('-', "");
            candidates.push(dir.join(&compact));
            candidates.push(dir.join(&formatted));
            candidates.push(dir.join("umd_overlay").join(&compact));
            candidates.push(dir.join("umd_overlay").join(&formatted));
        }
        for cand in candidates {
            if is_umd_overlay_root(&cand) && !out.contains(&cand) {
                out.push(cand);
            }
        }
    }
    out
}

fn find_in_first_dat(first: &GpdaArchive<'_>, virtual_path: &str) -> Option<(String, String)> {
    let cleaned = virtual_path.replace('\\', "/");
    let trimmed = cleaned.trim_start_matches('/');
    let stripped = trimmed
        .strip_prefix("first.dat/")
        .or_else(|| trimmed.strip_prefix("FIRST.DAT/"))
        .unwrap_or(trimmed);

    let mut parts = stripped.splitn(2, '/');
    let first_seg = parts.next()?;
    if let Some(rest) = parts.next() {
        if let Ok(nested) = first.open_nested(first_seg) {
            if let Some((_, entry)) = nested.find(rest) {
                return Some((first_seg.to_string(), entry.name.clone()));
            }
        }
    } else if let Some((_, entry)) = first.find(first_seg) {
        return Some((String::new(), entry.name.clone()));
    }
    None
}

/// Strips a recognized texture extension (case-insensitive, ignoring trailing spaces)
/// from a virtual or relative asset path, returning the stem without that suffix.
///
/// Recognized compound and single suffixes:
/// `.gim.gz`, `.dds.phyre`, `.tga.phyre`, `.gim`, `.tga`, `.psp`, `.dds`.
///
/// Non-texture formats (`.obj`, `.obj.gz`, `.adx`, `.ahx`, `.hca`, `.csv`, `.dat`, `.funi`,
/// `.moc`, `.mtn`, `.pmf`, `.usm`, `.png`) return `None`.
pub fn strip_texture_extension(path: &str) -> Option<&str> {
    const SUFFIXES: &[&str] = &[
        ".gim.gz",
        ".dds.phyre",
        ".tga.phyre",
        ".gim",
        ".tga",
        ".psp",
        ".dds",
    ];
    let trimmed = path.trim_end_matches(' ');
    let lower = trimmed.to_ascii_lowercase();
    for suffix in SUFFIXES {
        if lower.ends_with(suffix) {
            let stem = &trimmed[..trimmed.len() - suffix.len()];
            if !stem.is_empty() && !stem.ends_with('/') && !stem.ends_with('\\') {
                return Some(stem);
            }
            return None;
        }
    }
    None
}

fn sanitize_rel_path(path: &str) -> Option<PathBuf> {
    let normalized = path.replace('\\', "/");
    let mut out = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
            Component::ParentDir => return None,
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn override_candidate_rel_paths(virtual_path: &str, seekmap: Option<&Seekmap>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let cleaned = virtual_path.replace('\\', "/");
    let trimmed = cleaned.trim_start_matches('/');

    if let Some(p) = sanitize_rel_path(trimmed) {
        out.push(p);
    }

    // Also try without seekmap root prefix (e.g., `res.dat/image_bg/BG00A.gim` -> `image_bg/BG00A.gim`)
    let root_prefixes: Vec<&str> = match seekmap {
        Some(m) => vec![m.root_name.as_str(), "res.dat", "resource.dat"],
        None => vec!["res.dat", "resource.dat"],
    };
    for prefix in root_prefixes {
        if let Some(rest) = trimmed
            .strip_prefix(prefix)
            .and_then(|s| s.strip_prefix('/'))
        {
            if let Some(p) = sanitize_rel_path(rest) {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpda::build_synthetic_gpda;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::{Read, Seek, SeekFrom, Write};

    fn make_temp_dir(label: &str) -> PathBuf {
        let unique = format!(
            "ogw_vfs_test_{}_{}_{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn build_synthetic_umd_dir(root: &Path, gen21: bool) {
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"NPJH-50568|0000000000000000|0001|G             |",
        )
        .unwrap();

        let payload_a = b"HELLO_BG_TEXTURE_PAYLOAD";
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(b"COMPRESSED_SCRIPT_DATA").unwrap();
        let payload_b = gz.finish().unwrap();

        // Build resource archive (RES.DAT or resource.dat) with payload_a at 2048 and payload_b at 4096
        let mut archive = vec![0u8; 8192];
        archive[2048..2048 + payload_a.len()].copy_from_slice(payload_a);
        archive[4096..4096 + payload_b.len()].copy_from_slice(&payload_b);

        let crc_a = crc32_mpeg2(payload_a);
        let crc_b = crc32_mpeg2(&payload_b);

        let (root_name, container_name, archive_rel) = if gen21 {
            ("res.dat", "image_bg", "PSP_GAME/INSDIR/RES.DAT")
        } else {
            (
                "resource.dat",
                "image_bg.dat",
                "PSP_GAME/USRDIR/resource.dat",
            )
        };

        if gen21 {
            std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        }
        std::fs::write(root.join(archive_rel), &archive).unwrap();

        let seekmap_text = format!(
            "{root_name} 0 8192 0 0 1 \r\n\
             \t{container_name} 2048 6144 0 0 2 \r\n\
             \t\tBG00A.gim 2048 {} {crc_a} \r\n\
             \t\tSCENE01.obj.gz 4096 {} {crc_b} \r\n",
            payload_a.len(),
            payload_b.len()
        );
        let mut sm_gz = GzEncoder::new(Vec::new(), Compression::default());
        sm_gz.write_all(seekmap_text.as_bytes()).unwrap();
        let sm_bytes = sm_gz.finish().unwrap();

        let first_dat = if gen21 {
            let nested_sm = build_synthetic_gpda(&[("res.map.gz", &sm_bytes)]);
            build_synthetic_gpda(&[("seekmap", &nested_sm)])
        } else {
            build_synthetic_gpda(&[("seekmap.dat", &sm_bytes)])
        };
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();
    }

    #[test]
    fn crc32_mpeg2_known_test_vector() {
        // Standard CRC-32/MPEG-2 check value for ASCII "123456789" is 0x0376E6E7.
        assert_eq!(crc32_mpeg2(b"123456789"), 0x0376_E6E7);
    }

    #[test]
    fn streams_seekmap_entries_verifies_crc_and_stacks_overrides() {
        let umd_dir = make_temp_dir("umd");
        let ov_low = make_temp_dir("ov_low");
        let ov_high = make_temp_dir("ov_high");

        build_synthetic_umd_dir(&umd_dir, true);

        let mut vfs = MountedVfs::open(&umd_dir).unwrap();
        vfs.set_verify_crc(true);
        assert_eq!(vfs.disc_id(), Some("NPJH-50568"));
        assert_eq!(vfs.resource_archive_path(), Some("PSP_GAME/INSDIR/RES.DAT"));

        // Stream directly via UmdRangeReader without loading archive into RAM
        let bg_entry = vfs
            .seekmap()
            .unwrap()
            .find_flexible("image_bg/BG00A.gim")
            .unwrap()
            .clone();
        let mut reader = vfs.open_seekmap_reader(&bg_entry).unwrap();
        assert_eq!(reader.len(), 24);
        reader.seek(SeekFrom::Start(6)).unwrap();
        let mut slice = [0u8; 10];
        reader.read_exact(&mut slice).unwrap();
        assert_eq!(&slice, b"BG_TEXTURE");

        // Verified CRC read + transparent decompression
        assert_eq!(
            vfs.read_virtual("image_bg/BG00A.gim").unwrap(),
            b"HELLO_BG_TEXTURE_PAYLOAD"
        );
        assert_eq!(
            vfs.read_virtual_decompressed("image_bg/SCENE01.obj.gz")
                .unwrap(),
            b"COMPRESSED_SCRIPT_DATA"
        );

        // Tampered CRC triggers CrcMismatch
        let mut bad_entry = bg_entry.clone();
        bad_entry.crc32 ^= 1;
        assert!(matches!(
            vfs.read_seekmap_entry(&bad_entry),
            Err(VfsError::CrcMismatch { .. })
        ));

        // Loose-file override stacking: ov_low < ov_high, supporting <GAME_ID>/<path>
        std::fs::create_dir_all(ov_low.join("image_bg")).unwrap();
        std::fs::write(ov_low.join("image_bg/BG00A.gim"), b"LOW_MOD").unwrap();
        vfs.push_override_dir(&ov_low);
        assert_eq!(vfs.read_virtual("image_bg/BG00A.gim").unwrap(), b"LOW_MOD");

        std::fs::create_dir_all(ov_high.join("NPJH-50568/image_bg")).unwrap();
        std::fs::write(
            ov_high.join("NPJH-50568/image_bg/BG00A.gim"),
            b"HIGH_GAME_ID_MOD",
        )
        .unwrap();
        vfs.push_override_dir(&ov_high);
        assert_eq!(
            vfs.read_virtual("res.dat/image_bg/BG00A.gim").unwrap(),
            b"HIGH_GAME_ID_MOD"
        );
        assert!(matches!(
            vfs.locate("image_bg/BG00A.gim"),
            Some(AssetLocation::Override(_))
        ));

        // Path traversal is ignored safely
        assert!(vfs.resolve_override("../etc/passwd").is_none());

        let _ = std::fs::remove_dir_all(&umd_dir);
        let _ = std::fs::remove_dir_all(&ov_low);
        let _ = std::fs::remove_dir_all(&ov_high);
    }

    #[test]
    fn mounts_cpk_disc_and_reads_entries_by_name_and_id() {
        let umd_dir = make_temp_dir("cpk_mount");
        let usrdir = umd_dir.join("PSP_GAME/USRDIR");
        std::fs::create_dir_all(&usrdir).unwrap();

        let body = vec![0x5Au8; 320];
        let packed = crate::cpk::encode_crilayla_literal(&body);
        let script_cpk = crate::cpk::build_synthetic_cpk(
            1,
            2048,
            &[("", "ANO00_CMD.DAT", 0, body.len() as u64, &packed)],
        );
        let graph_cpk =
            crate::cpk::build_synthetic_cpk(1, 2048, &[("", "BG01.PSP", 0, 4, b"PSP!")]);
        let se_cpk = crate::cpk::build_synthetic_cpk(3, 2048, &[("", "se001.hca", 6, 4, b"HCA\0")]);

        std::fs::write(usrdir.join("SCRIPT.cpk"), &script_cpk).unwrap();
        std::fs::write(usrdir.join("GRAPH.CPK"), &graph_cpk).unwrap();
        std::fs::write(usrdir.join("SE.CPK"), &se_cpk).unwrap();

        let mut vfs = MountedVfs::open(&umd_dir).unwrap();
        assert_eq!(vfs.features().generation, EngineGeneration::CpkAno);
        assert_eq!(vfs.cpk_archives().len(), 3);
        assert_eq!(vfs.cpk_entry_list("SCRIPT.cpk").unwrap().len(), 1);
        assert_eq!(
            vfs.read_cpk_file("script.cpk", "ano00_cmd.dat").unwrap(),
            body
        );
        assert_eq!(
            vfs.read_cpk_file_raw("SCRIPT.cpk", "ANO00_CMD.DAT")
                .unwrap(),
            packed
        );
        assert_eq!(vfs.read_cpk_file_by_id("SE.CPK", 6).unwrap(), b"HCA\0");
        assert_eq!(vfs.read_cpk_file("GRAPH", "BG01.PSP").unwrap(), b"PSP!");

        let _ = std::fs::remove_dir_all(&umd_dir);
    }

    #[test]
    fn mounts_ps3_disc_with_gpda64_and_streams_seekmap_and_metadata() {
        use crate::gpda::build_synthetic_gpda64;

        let umd_dir = make_temp_dir("ps3_mount");
        let usrdir = umd_dir.join("PS3_GAME/USRDIR");
        std::fs::create_dir_all(usrdir.join("ENV")).unwrap();
        std::fs::create_dir_all(usrdir.join("MOVIE")).unwrap();

        // Synthetic PARAM.SFO with TITLE_ID = BLJS10238
        let mut sfo = Vec::new();
        sfo.extend_from_slice(b"\x00PSF");
        sfo.extend_from_slice(&0x0000_0101u32.to_le_bytes());
        let key_start = 20u32 + 16;
        let keys = b"TITLE_ID\0\0\0\0";
        let data_start = key_start + keys.len() as u32;
        sfo.extend_from_slice(&key_start.to_le_bytes());
        sfo.extend_from_slice(&data_start.to_le_bytes());
        sfo.extend_from_slice(&1u32.to_le_bytes());
        sfo.extend_from_slice(&0u16.to_le_bytes());
        sfo.extend_from_slice(&0x0204u16.to_le_bytes());
        sfo.extend_from_slice(&10u32.to_le_bytes());
        sfo.extend_from_slice(&12u32.to_le_bytes());
        sfo.extend_from_slice(&0u32.to_le_bytes());
        sfo.extend_from_slice(keys);
        sfo.extend_from_slice(b"BLJS10238\0\0\0");
        std::fs::write(umd_dir.join("PS3_GAME/PARAM.SFO"), &sfo).unwrap();

        let payload = b"PHYRE_MODEL_PAYLOAD";
        let mut res = vec![0u8; 4096];
        res[2048..2048 + payload.len()].copy_from_slice(payload);
        std::fs::write(usrdir.join("RESOURCE.DAT"), &res).unwrap();
        std::fs::write(usrdir.join("ENV/SCENE.ENV"), b"STAGE").unwrap();
        std::fs::write(usrdir.join("MOVIE/OP.USM"), b"CRID").unwrap();
        std::fs::write(umd_dir.join("PS3_GAME/ICON0.PNG"), b"\x89PNG\r\n\x1a\nICON").unwrap();

        let sm_text = format!(
            "resource.dat 0 4096 0 0 1 \r\n\
             \tmodels.dat 2048 2048 0 0 1 \r\n\
             \t\tHERO.dae.phyre 2048 {} {} \r\n",
            payload.len(),
            crc32_mpeg2(payload)
        );
        let mut sm_gz = GzEncoder::new(Vec::new(), Compression::default());
        sm_gz.write_all(sm_text.as_bytes()).unwrap();
        let first = build_synthetic_gpda64(&[("seekmap.dat", &sm_gz.finish().unwrap(), 0)]);
        std::fs::write(usrdir.join("FIRST.DAT"), &first).unwrap();

        let mut vfs = MountedVfs::open(&umd_dir).unwrap();
        vfs.set_verify_crc(true);
        assert_eq!(vfs.game_root(), "PS3_GAME");
        assert_eq!(vfs.disc_id(), Some("BLJS-10238"));
        assert_eq!(vfs.features().generation, EngineGeneration::Gen3_0);
        assert!(vfs.features().is_ps3);
        assert!(vfs.features().has_gpda64);
        assert!(vfs.features().has_phyre_assets);
        assert_eq!(vfs.list_usrdir_files("ENV/").len(), 1);
        assert_eq!(vfs.read_virtual("models/HERO.dae.phyre").unwrap(), payload);
        assert_eq!(vfs.read_virtual("ENV/SCENE.ENV").unwrap(), b"STAGE");
        assert!(vfs.read_icon0_png().is_some());
        assert_eq!(
            vfs.read_param_sfo()
                .and_then(|s| s.title_id().map(str::to_string)),
            Some("BLJS10238".to_string())
        );

        let _ = std::fs::remove_dir_all(&umd_dir);
    }

    #[test]
    fn opens_with_umd_level_overlay_replacing_first_dat_and_res_dat_non_destructively() {
        let base_dir = make_temp_dir("umd_ov_base");
        let patch_ov = make_temp_dir("umd_ov_patch");
        build_synthetic_umd_dir(&base_dir, true);

        // Build a patched first.dat + RES.DAT inside `<patch_ov>/umd_overlay/NPJH-50568/...`
        let patched_payload = b"ENGLISH_TRANSLATED_SCRIPT_PAYLOAD!!";
        let mut patched_archive = vec![0u8; 8192];
        patched_archive[2048..2048 + patched_payload.len()].copy_from_slice(patched_payload);
        let crc_en = crc32_mpeg2(patched_payload);
        let sm_text = format!(
            "res.dat 0 8192 0 0 1 \r\n\
             \timage_bg 2048 6144 0 0 1 \r\n\
             \t\tSCENE01.obj.gz 2048 {} {crc_en} \r\n",
            patched_payload.len()
        );
        let mut sm_gz = GzEncoder::new(Vec::new(), Compression::default());
        sm_gz.write_all(sm_text.as_bytes()).unwrap();
        let nested_sm = build_synthetic_gpda(&[("res.map.gz", &sm_gz.finish().unwrap())]);
        let patched_first = build_synthetic_gpda(&[("seekmap", &nested_sm)]);

        let ov_root = patch_ov.join("umd_overlay/NPJH-50568");
        std::fs::create_dir_all(ov_root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::create_dir_all(ov_root.join("PSP_GAME/INSDIR")).unwrap();
        std::fs::write(ov_root.join("PSP_GAME/USRDIR/first.dat"), &patched_first).unwrap();
        std::fs::write(ov_root.join("PSP_GAME/INSDIR/RES.DAT"), &patched_archive).unwrap();

        // Mount with overlay: patched first.dat + RES.DAT take effect while original base dir stays untouched!
        let mut vfs_patched =
            MountedVfs::open_with_overrides(&base_dir, std::slice::from_ref(&patch_ov)).unwrap();
        vfs_patched.set_verify_crc(true);
        assert_eq!(vfs_patched.umd().umd_overlay_file_count(), 2);
        assert_eq!(
            vfs_patched.read_virtual("image_bg/SCENE01.obj.gz").unwrap(),
            patched_payload
        );

        // Original clean disc mounted without overlay still returns untouched original data!
        let mut vfs_clean = MountedVfs::open(&base_dir).unwrap();
        assert_eq!(
            vfs_clean
                .read_virtual_decompressed("image_bg/SCENE01.obj.gz")
                .unwrap(),
            b"COMPRESSED_SCRIPT_DATA"
        );

        let _ = std::fs::remove_dir_all(&base_dir);
        let _ = std::fs::remove_dir_all(&patch_ov);
    }

    #[test]
    fn strip_texture_extension_matches_only_texture_suffixes() {
        assert_eq!(
            strip_texture_extension("image_bg/BG00A.gim"),
            Some("image_bg/BG00A")
        );
        assert_eq!(
            strip_texture_extension("image_bg/BG00A.GIM.GZ  "),
            Some("image_bg/BG00A")
        );
        assert_eq!(
            strip_texture_extension("model/HERO.dds.phyre"),
            Some("model/HERO")
        );
        assert_eq!(
            strip_texture_extension("stage/ROOM.TGA.PHYRE "),
            Some("stage/ROOM")
        );
        assert_eq!(
            strip_texture_extension("image_event/EV01.tga"),
            Some("image_event/EV01")
        );
        assert_eq!(
            strip_texture_extension("graph/BG01.PSP"),
            Some("graph/BG01")
        );
        assert_eq!(strip_texture_extension("tex/WALL.dds"), Some("tex/WALL"));
        assert_eq!(
            strip_texture_extension("image_bg/BG00.v2.gim"),
            Some("image_bg/BG00.v2")
        );

        for non_tex in [
            "script/SCENE01.obj",
            "script/SCENE01.obj.gz",
            "sound/BGM.adx",
            "sound/VO.ahx",
            "sound/SE.hca",
            "table/TEXT.csv",
            "archive/MP_01.dat",
            "anim/CHAR.funi",
            "live2d/CHAR.moc",
            "live2d/IDLE.mtn",
            "movie/OP.pmf",
            "movie/OP.usm",
            "image_bg/BG00A.png",
            ".gim",
            "image_bg/.gim",
        ] {
            assert_eq!(
                strip_texture_extension(non_tex),
                None,
                "expected None for {non_tex}"
            );
        }
    }

    #[test]
    fn png_overrides_shadow_textures_with_scope_priority_and_respect_toggle() {
        let umd_dir = make_temp_dir("png_ov_umd");
        let ov_low = make_temp_dir("png_ov_low");
        let ov_high = make_temp_dir("png_ov_high");
        build_synthetic_umd_dir(&umd_dir, true);

        let mut vfs =
            MountedVfs::open_with_overrides(&umd_dir, &[ov_low.clone(), ov_high.clone()]).unwrap();
        assert!(vfs.allow_png_overrides());

        // Global PNG shadows .gim, .gim.gz, .dds.phyre, .tga.phyre
        std::fs::create_dir_all(ov_low.join("image_bg")).unwrap();
        std::fs::write(ov_low.join("image_bg/BG00A.png"), b"PNG_GLOBAL_LOW").unwrap();
        std::fs::write(ov_low.join("image_bg/BG00B.png"), b"PNG_GZ_ALIAS").unwrap();
        std::fs::create_dir_all(ov_low.join("models")).unwrap();
        std::fs::write(ov_low.join("models/HERO.png"), b"PNG_DDS_PHYRE").unwrap();
        std::fs::write(ov_low.join("models/CAPE.png"), b"PNG_TGA_PHYRE").unwrap();

        assert_eq!(
            vfs.resolve_override("image_bg/BG00A.gim"),
            Some(ov_low.join("image_bg/BG00A.png"))
        );
        assert!(vfs.is_overridden("res.dat/image_bg/BG00A.gim"));
        assert_eq!(
            vfs.resolve_override("image_bg/BG00B.gim.gz"),
            Some(ov_low.join("image_bg/BG00B.png"))
        );
        assert_eq!(
            vfs.resolve_override("models/HERO.dds.phyre"),
            Some(ov_low.join("models/HERO.png"))
        );
        assert_eq!(
            vfs.resolve_override("models/CAPE.tga.phyre"),
            Some(ov_low.join("models/CAPE.png"))
        );
        assert_eq!(
            vfs.read_virtual("image_bg/BG00A.gim").unwrap(),
            b"PNG_GLOBAL_LOW"
        );

        // Compact disc ID beats global in same override dir
        std::fs::create_dir_all(ov_low.join("NPJH50568/image_bg")).unwrap();
        std::fs::write(
            ov_low.join("NPJH50568/image_bg/BG00A.png"),
            b"PNG_COMPACT_ID",
        )
        .unwrap();
        assert_eq!(
            vfs.resolve_override("image_bg/BG00A.gim"),
            Some(ov_low.join("NPJH50568/image_bg/BG00A.png"))
        );

        // Hyphenated disc ID beats compact disc ID in same override dir
        std::fs::create_dir_all(ov_low.join("NPJH-50568/image_bg")).unwrap();
        std::fs::write(
            ov_low.join("NPJH-50568/image_bg/BG00A.png"),
            b"PNG_DASHED_ID",
        )
        .unwrap();
        assert_eq!(
            vfs.resolve_override("image_bg/BG00A.gim"),
            Some(ov_low.join("NPJH-50568/image_bg/BG00A.png"))
        );

        // Exact .gim in the same scope root beats .png
        std::fs::write(
            ov_low.join("NPJH-50568/image_bg/BG00A.gim"),
            b"EXACT_GIM_LOW",
        )
        .unwrap();
        assert_eq!(
            vfs.resolve_override("image_bg/BG00A.gim"),
            Some(ov_low.join("NPJH-50568/image_bg/BG00A.gim"))
        );

        // Higher-priority override dir .png beats lower-priority override dir exact .gim
        std::fs::create_dir_all(ov_high.join("image_bg")).unwrap();
        std::fs::write(ov_high.join("image_bg/BG00A.png"), b"PNG_HIGH_DIR").unwrap();
        assert_eq!(
            vfs.resolve_override("image_bg/BG00A.gim"),
            Some(ov_high.join("image_bg/BG00A.png"))
        );

        // Non-texture extensions NEVER alias to .png
        std::fs::create_dir_all(ov_high.join("non_tex")).unwrap();
        for stem in ["A", "B", "C", "D"] {
            std::fs::write(ov_high.join(format!("non_tex/{stem}.png")), b"TRAP").unwrap();
        }
        assert!(vfs.resolve_override("non_tex/A.obj").is_none());
        assert!(vfs.resolve_override("non_tex/A.obj.gz").is_none());
        assert!(vfs.resolve_override("non_tex/B.adx").is_none());
        assert!(vfs.resolve_override("non_tex/C.dat").is_none());
        assert!(vfs.resolve_override("non_tex/D.funi").is_none());
        assert!(!vfs.is_overridden("non_tex/A.obj"));

        // Toggling allow_png_overrides off disables .png aliasing while keeping exact .gim
        vfs.set_allow_png_overrides(false);
        assert!(!vfs.allow_png_overrides());
        assert_eq!(
            vfs.resolve_override("image_bg/BG00A.gim"),
            Some(ov_low.join("NPJH-50568/image_bg/BG00A.gim"))
        );
        assert!(vfs.resolve_override("image_bg/BG00B.gim.gz").is_none());
        assert!(vfs.resolve_override("models/HERO.dds.phyre").is_none());

        let _ = std::fs::remove_dir_all(&umd_dir);
        let _ = std::fs::remove_dir_all(&ov_low);
        let _ = std::fs::remove_dir_all(&ov_high);
    }

    #[test]
    fn resolves_layer_png_and_embedded_png_with_priority_toggle_and_traversal_guard() {
        let umd_dir = make_temp_dir("layer_png_umd");
        let ov_low = make_temp_dir("layer_png_low");
        let ov_high = make_temp_dir("layer_png_high");
        build_synthetic_umd_dir(&umd_dir, true);

        let mut vfs =
            MountedVfs::open_with_overrides(&umd_dir, &[ov_low.clone(), ov_high.clone()]).unwrap();

        // Low global flat alias + nested alias
        std::fs::create_dir_all(ov_low.join("image_charactor/CH01")).unwrap();
        std::fs::write(
            ov_low.join("image_charactor/CH01/layer_00.png"),
            b"NESTED_LOW_0",
        )
        .unwrap();
        std::fs::write(
            ov_low.join("image_charactor/CH01_layer1.png"),
            b"FLAT_LOW_1",
        )
        .unwrap();

        assert_eq!(
            vfs.resolve_override_layer_png("res.dat/image_charactor/CH01.gim", 0),
            Some(ov_low.join("image_charactor/CH01/layer_00.png"))
        );
        assert_eq!(
            vfs.resolve_override_layer_png("image_charactor/CH01.gim", 1),
            Some(ov_low.join("image_charactor/CH01_layer1.png"))
        );
        assert!(vfs
            .resolve_override_layer_png("image_charactor/CH01.gim", 2)
            .is_none());
        assert!(vfs
            .resolve_override_layer_png("script/SCENE01.obj", 0)
            .is_none());

        // High disc-scoped flat alias beats low nested alias
        std::fs::create_dir_all(ov_high.join("NPJH50568/image_charactor")).unwrap();
        std::fs::write(
            ov_high.join("NPJH50568/image_charactor/CH01_layer0.png"),
            b"FLAT_HIGH_0",
        )
        .unwrap();
        assert_eq!(
            vfs.resolve_override_layer_png("image_charactor/CH01.gim", 0),
            Some(ov_high.join("NPJH50568/image_charactor/CH01_layer0.png"))
        );

        // Nested wins over flat in the same scope root
        std::fs::create_dir_all(ov_high.join("NPJH50568/image_charactor/CH01")).unwrap();
        std::fs::write(
            ov_high.join("NPJH50568/image_charactor/CH01/layer_00.png"),
            b"NESTED_HIGH_0",
        )
        .unwrap();
        assert_eq!(
            vfs.resolve_override_layer_png("image_charactor/CH01.gim", 0),
            Some(ov_high.join("NPJH50568/image_charactor/CH01/layer_00.png"))
        );

        // Embedded texture PNG resolver + traversal rejection
        std::fs::create_dir_all(ov_low.join("model/hero")).unwrap();
        std::fs::write(ov_low.join("model/hero/tex0.png"), b"TEX_LOW").unwrap();
        std::fs::create_dir_all(ov_high.join("NPJH-50568/model/hero")).unwrap();
        std::fs::write(ov_high.join("NPJH-50568/model/hero/tex0.png"), b"TEX_HIGH").unwrap();
        assert_eq!(
            vfs.resolve_override_png("model/hero/tex0"),
            Some(ov_high.join("NPJH-50568/model/hero/tex0.png"))
        );
        assert!(vfs.resolve_override_png("../secret").is_none());
        assert!(vfs
            .resolve_override_png("model/hero/../../secret")
            .is_none());
        assert!(vfs.resolve_override_png("").is_none());

        // Toggle off disables both resolvers
        vfs.set_allow_png_overrides(false);
        assert!(vfs
            .resolve_override_layer_png("image_charactor/CH01.gim", 0)
            .is_none());
        assert!(vfs.resolve_override_png("model/hero/tex0").is_none());

        let _ = std::fs::remove_dir_all(&umd_dir);
        let _ = std::fs::remove_dir_all(&ov_low);
        let _ = std::fs::remove_dir_all(&ov_high);
    }
}
