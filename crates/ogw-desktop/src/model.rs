use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use ogw_audio::{decode_audio, AfsReader, AwbReader, DecodedAudio};
use ogw_engine::{
    infer_live2d_textures_for_model, lookup_known_game, DecodedTextureMap, MpBundleIndex,
    SceneAssetResolver,
};
use ogw_gfx::{
    decode_gim, decode_phyre_anim, decode_phyre_mesh, decode_phyre_texture, decode_png_rgba,
    decode_psp_tex, BustUpBundle, DecodedGim, GimPixelFormat, PhyreAnimationSet, PhyreCamera,
    PhyreMesh, PhyreSubmesh, SbdStrip, SupSprite, GIM_MAGIC, VIRTUAL_HEIGHT, VIRTUAL_WIDTH,
};
use ogw_live2d::{LbdBundle, MocModel, MotionClip};
use ogw_motionportrait::{
    AimScene, Fgeo2Geometry, FmotClip, GmoFile, MotionPortraitInstance, MpBundleAssets,
    RigManifest, RigPart,
};
use ogw_vfs::disc_meta::{parse_ps3_disc_sfb_title_id, PS3_DISC_SFB_PATH};
use ogw_vfs::{
    maybe_gunzip, AssetLocation, CpkArchive, EngineGeneration, GpdaArchive, MountedVfs,
    SeekmapEntry, UmdData,
};
use ogw_video::{PsmfDemuxer, PsmfHeader, UsmDemuxer, UsmInfo};

/// A decoded GIM image layer (standalone GIM or one sub-layer inside a GPDA sprite bundle).
#[derive(Debug, Clone)]
pub struct DecodedLayer {
    pub label: String,
    pub image: DecodedGim,
}

/// Top-level container grouping in the seekmap tree UI.
#[derive(Debug, Clone)]
pub struct SeekmapGroup {
    pub container: String,
    pub entries: Vec<SeekmapEntry>,
}

/// Audio bank summary exposed in the explorer sidebar.
#[derive(Debug, Clone)]
pub struct AudioBankInfo {
    pub umd_path: String,
    pub display_name: String,
    pub is_afs: bool,
    pub track_count: usize,
    /// Optional track names (available for CRI AFS banks with filename tables).
    pub track_names: Vec<String>,
    /// When non-empty (Gen 1.0 loose audio folders), maps `track_index -> UMD relative path`.
    pub loose_umd_paths: Vec<String>,
}

/// Resident `first.dat` asset entry (GIM or CRI audio).
#[derive(Debug, Clone)]
pub struct ResidentAsset {
    pub container: String,
    pub name: String,
    pub size: u64,
    pub is_gim: bool,
    pub is_audio: bool,
}

/// Summary of a `.pmf` or `.usm` cutscene on the disc.
#[derive(Debug, Clone)]
pub struct PmfEntryInfo {
    pub umd_path: String,
    pub display_name: String,
    pub size: u64,
    pub header: Option<PsmfHeader>,
    pub usm_info: Option<UsmInfo>,
}

/// Decoded Live2D `.moc` rig plus its inferred `.gim` texture atlas layers.
pub struct LoadedLive2dModel {
    pub name: String,
    pub model: Arc<MocModel>,
    pub textures: Vec<(String, DecodedGim)>,
}

/// Decoded `.dae.phyre` mesh plus matching sibling `.dds.phyre`/`.tga.phyre` textures.
pub struct LoadedPhyreMesh {
    pub mesh: PhyreMesh,
    pub textures: Vec<(String, DecodedGim)>,
    pub from_override: bool,
}

/// Summary of an assembled 3D character rig entry from `act.res` / `aim.res` / `amm.res` / `card.res`.
#[derive(Debug, Clone)]
pub struct RigCharacterItem {
    pub manifest_source: String,
    pub char_id: String,
    pub skeleton: String,
    pub face_count: usize,
    pub hand_count: usize,
    pub part_count: usize,
}

/// Complete mounted disc catalog powering `ogw-desktop`.
pub struct AssetCatalog {
    pub vfs: MountedVfs,
    pub resolver: SceneAssetResolver,
    pub disc_title: String,
    pub disc_id: String,
    pub seekmap_groups: Vec<SeekmapGroup>,
    pub live2d_models: Vec<SeekmapEntry>,
    pub live2d_motions: Vec<SeekmapEntry>,
    pub live2d_textures: Vec<SeekmapEntry>,
    pub rig_characters: Vec<RigCharacterItem>,
    pub fmot_entries: Vec<SeekmapEntry>,
    pub aim_entries: Vec<SeekmapEntry>,
    pub fgeo2_entries: Vec<SeekmapEntry>,
    pub fmdl_entries: Vec<SeekmapEntry>,
    pub resident_assets: Vec<ResidentAsset>,
    pub audio_banks: Vec<AudioBankInfo>,
    pub pmf_entries: Vec<PmfEntryInfo>,
}

impl AssetCatalog {
    pub fn open(
        umd_path: PathBuf,
        override_dirs: &[PathBuf],
        verify_crc: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut vfs = MountedVfs::open(&umd_path)?;
        vfs.set_verify_crc(verify_crc);
        for dir in override_dirs {
            vfs.push_override_dir(dir);
        }

        let umd_data = vfs
            .umd_mut()
            .read_file("UMD_DATA.BIN")
            .ok()
            .and_then(|b| UmdData::parse(&b).ok());
        let param_sfo = vfs.read_param_sfo();
        let ps3_sfb_id = vfs
            .umd_mut()
            .read_file(PS3_DISC_SFB_PATH)
            .ok()
            .and_then(|b| parse_ps3_disc_sfb_title_id(&b));

        let disc_id = umd_data
            .as_ref()
            .map(|u| u.disc_id.clone())
            .or_else(|| {
                param_sfo
                    .as_ref()
                    .and_then(|s| s.disc_id().map(str::to_string))
            })
            .or(ps3_sfb_id)
            .unwrap_or_else(|| "UNKNOWN".to_string());

        let disc_title = lookup_known_game(&disc_id)
            .map(|g| g.title.to_string())
            .or_else(|| {
                param_sfo
                    .as_ref()
                    .and_then(|s| s.title().map(str::to_string))
            })
            .unwrap_or_else(|| {
                umd_path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "OpenGuyzware UMD".to_string())
            });

        let resolver = SceneAssetResolver::index(&vfs);

        // Group seekmap leaf entries by top-level container and index Live2D & 3D Rig assets
        let mut group_map: BTreeMap<String, Vec<SeekmapEntry>> = BTreeMap::new();
        let mut live2d_models = Vec::new();
        let mut live2d_motions = Vec::new();
        let mut live2d_textures = Vec::new();
        let mut fmot_entries = Vec::new();
        let mut aim_entries = Vec::new();
        let mut fgeo2_entries = Vec::new();
        let mut fmdl_entries = Vec::new();
        let mut seen_fmot = HashSet::new();
        let mut seen_aim = HashSet::new();
        let mut seen_fgeo2 = HashSet::new();
        let mut seen_fmdl = HashSet::new();
        if let Some(map) = vfs.seekmap() {
            for entry in map.leaf_entries() {
                let rel = map.relative_path(entry);
                let top = rel.split('/').next().unwrap_or(&map.root_name).to_string();
                group_map.entry(top).or_default().push(entry.clone());

                let path_low = entry.path.to_ascii_lowercase();
                let name_low = entry.name.to_ascii_lowercase();
                if path_low.contains("live2d_model")
                    && (name_low.ends_with(".moc") || name_low.ends_with(".moc.gz"))
                {
                    live2d_models.push(entry.clone());
                } else if path_low.contains("live2d_motion")
                    && (name_low.ends_with(".mtn") || name_low.ends_with(".mtn.gz"))
                {
                    live2d_motions.push(entry.clone());
                } else if path_low.contains("live2d_texture")
                    && (name_low.ends_with(".gim") || name_low.ends_with(".gim.gz"))
                {
                    live2d_textures.push(entry.clone());
                } else if name_low.ends_with(".fmot") && seen_fmot.insert(name_low.clone()) {
                    fmot_entries.push(entry.clone());
                } else if name_low.ends_with(".aim") && seen_aim.insert(name_low.clone()) {
                    aim_entries.push(entry.clone());
                } else if name_low.ends_with(".fgeo2") && seen_fgeo2.insert(name_low.clone()) {
                    fgeo2_entries.push(entry.clone());
                } else if name_low.ends_with(".fmdl") && seen_fmdl.insert(name_low.clone()) {
                    fmdl_entries.push(entry.clone());
                }
            }
        } else if matches!(
            vfs.features().generation,
            EngineGeneration::CpkAno | EngineGeneration::CpkSsb
        ) {
            // Populate Asset Explorer from mounted CPK archives without requiring seekmap.dat
            let cpk_paths: Vec<String> = vfs
                .umd()
                .list_files()
                .into_iter()
                .filter(|f| {
                    let low = f.path.to_ascii_lowercase();
                    low.starts_with("psp_game/usrdir/") && low.ends_with(".cpk")
                })
                .map(|f| f.path)
                .collect();
            for cpk_path in cpk_paths {
                let cpk_name = cpk_path.rsplit('/').next().unwrap_or(&cpk_path).to_string();
                if let Ok(cpk) = CpkArchive::open_from_umd(vfs.umd_mut(), &cpk_path) {
                    let group_entries = group_map.entry(cpk_name.clone()).or_default();
                    for ce in cpk.entries() {
                        let vpath = format!("{cpk_path}::{}", ce.file_name);
                        let name_low = ce.file_name.to_ascii_lowercase();
                        let entry = SeekmapEntry {
                            depth: 1,
                            name: ce.file_name.clone(),
                            path: vpath,
                            offset: ce.id.unwrap_or(0) as u64,
                            size: ce.extract_size,
                            crc32: 0,
                            child_count: None,
                        };
                        if name_low.ends_with(".lbd") {
                            live2d_models.push(entry.clone());
                        }
                        group_entries.push(entry);
                    }
                }
            }
        } else if vfs.features().is_loose_filesystem {
            // Expose Gen 1.0 / PS3 loose USRDIR files grouped by folder in the Asset Explorer
            for f in vfs.umd().list_files() {
                if let Some(rel) = f
                    .path
                    .strip_prefix("PSP_GAME/USRDIR/")
                    .or_else(|| f.path.strip_prefix("PS3_GAME/USRDIR/"))
                {
                    let mut parts = rel.split('/');
                    let top = match (parts.next(), parts.next()) {
                        (Some(a), Some(b)) if rel.matches('/').count() >= 2 => format!("{a}/{b}"),
                        (Some(a), _) => a.to_string(),
                        _ => "USRDIR".to_string(),
                    };
                    let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
                    group_map.entry(top).or_default().push(SeekmapEntry {
                        depth: 1,
                        name,
                        path: rel.to_string(),
                        offset: 0,
                        size: f.size,
                        crc32: 0,
                        child_count: None,
                    });
                }
            }
        }
        fmot_entries.sort_by(|a, b| a.name.cmp(&b.name));
        aim_entries.sort_by(|a, b| a.name.cmp(&b.name));
        fgeo2_entries.sort_by(|a, b| a.name.cmp(&b.name));
        fmdl_entries.sort_by(|a, b| a.name.cmp(&b.name));

        let mut rig_characters = Vec::new();
        let manifests: [(&str, Option<&Arc<RigManifest>>); 4] = [
            ("act.res", resolver.act_manifest()),
            ("aim.res", resolver.aim_manifest()),
            ("amm.res", resolver.amm_manifest()),
            ("card.res", resolver.card_manifest()),
        ];
        for (source, manifest_opt) in manifests {
            if let Some(m) = manifest_opt {
                for chr in &m.characters {
                    let face_count = m
                        .face_sets
                        .get(&chr.face_set_id)
                        .map_or(0, |f| f.texture_aliases.len());
                    let hand_count = m
                        .hand_sets
                        .get(&chr.left_hand_set)
                        .map_or(0, |h| h.model_aliases.len())
                        .max(
                            m.hand_sets
                                .get(&chr.right_hand_set)
                                .map_or(0, |h| h.model_aliases.len()),
                        );
                    rig_characters.push(RigCharacterItem {
                        manifest_source: source.to_string(),
                        char_id: chr.id.clone(),
                        skeleton: chr.skeleton.clone(),
                        face_count,
                        hand_count,
                        part_count: chr.body_part_aliases.len() + 3,
                    });
                }
            }
        }
        // Also expose Gen 1.0 `.mpb` rigs and Gen 2.0b `.funi` 3D Union rigs in the 3D/MP tab!
        for rig in resolver.mp_v1_rigs() {
            rig_characters.push(RigCharacterItem {
                manifest_source: ".mpb".to_string(),
                char_id: rig.variant.clone(),
                skeleton: rig.character.clone(),
                face_count: 1,
                hand_count: 0,
                part_count: 3 + rig.common_gim_paths.len(),
            });
        }
        for funi in resolver.funi_entries() {
            let stem = funi
                .name
                .strip_suffix(".funi.gz")
                .or_else(|| funi.name.strip_suffix(".funi"))
                .unwrap_or(&funi.name)
                .to_string();
            rig_characters.push(RigCharacterItem {
                manifest_source: ".funi".to_string(),
                char_id: stem,
                skeleton: "FUNI".to_string(),
                face_count: 1,
                hand_count: 0,
                part_count: 1,
            });
        }
        let seekmap_groups = group_map
            .into_iter()
            .map(|(container, entries)| SeekmapGroup { container, entries })
            .collect();

        // Index resident first.dat GIM and audio assets
        let mut resident_assets = Vec::new();
        if let Ok(first) = vfs.first_dat() {
            for (idx, top) in first.entries().iter().enumerate() {
                if let Ok(raw) = first.entry_bytes(idx) {
                    if let Ok(sub) = GpdaArchive::parse(raw) {
                        for e in sub.entries() {
                            let low = e.name.to_ascii_lowercase();
                            let is_gim = low.ends_with(".gim") || low.ends_with(".gim.gz");
                            let is_audio = low.ends_with(".adx")
                                || low.ends_with(".ahx")
                                || low.ends_with(".hca");
                            if is_gim || is_audio {
                                resident_assets.push(ResidentAsset {
                                    container: top.name.clone(),
                                    name: e.name.clone(),
                                    size: e.size,
                                    is_gim,
                                    is_audio,
                                });
                            }
                        }
                    }
                }
            }
        }

        // Index UMD .afs / .awb streaming audio banks and .pmf cutscenes
        let mut audio_banks = Vec::new();
        let mut pmf_entries = Vec::new();
        for f in vfs.umd().list_files() {
            let low = f.path.to_ascii_lowercase();
            let display_name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
            if low.ends_with(".afs") {
                if let Ok(reader) = vfs.open_umd_reader(&f.path) {
                    if let Ok(afs) = AfsReader::open(reader) {
                        let track_names = afs
                            .entries()
                            .iter()
                            .enumerate()
                            .map(|(i, e)| e.name.clone().unwrap_or_else(|| format!("track_{i:05}")))
                            .collect();
                        audio_banks.push(AudioBankInfo {
                            umd_path: f.path.clone(),
                            display_name,
                            is_afs: true,
                            track_count: afs.len(),
                            track_names,
                            loose_umd_paths: Vec::new(),
                        });
                    }
                }
            } else if low.ends_with(".awb") {
                if let Ok(reader) = vfs.open_umd_reader(&f.path) {
                    if let Ok(awb) = AwbReader::open(reader) {
                        let track_names = awb
                            .entries()
                            .iter()
                            .map(|e| format!("cue_{:05}", e.cue_id))
                            .collect();
                        audio_banks.push(AudioBankInfo {
                            umd_path: f.path.clone(),
                            display_name,
                            is_afs: false,
                            track_count: awb.len(),
                            track_names,
                            loose_umd_paths: Vec::new(),
                        });
                    }
                }
            } else if low.ends_with(".pmf") {
                let header = vfs
                    .open_umd_reader(&f.path)
                    .ok()
                    .and_then(|r| PsmfDemuxer::open(r).ok())
                    .map(|d| d.header().clone());
                pmf_entries.push(PmfEntryInfo {
                    umd_path: f.path.clone(),
                    display_name,
                    size: f.size,
                    header,
                    usm_info: None,
                });
            } else if low.ends_with(".usm") {
                let usm_info = vfs
                    .open_umd_reader(&f.path)
                    .ok()
                    .and_then(|r| UsmDemuxer::open(r).ok())
                    .map(|d| d.info().clone());
                pmf_entries.push(PmfEntryInfo {
                    umd_path: f.path.clone(),
                    display_name,
                    size: f.size,
                    header: None,
                    usm_info,
                });
            }
        }

        // Index CPK-backed audio banks for CpkAno (`SE.CPK`) and CpkSsb (`DATA.cpk/systemSE.awb`, `STRM.cpk`)
        if matches!(
            vfs.features().generation,
            EngineGeneration::CpkAno | EngineGeneration::CpkSsb
        ) {
            for (cpk_rel, label) in [
                ("PSP_GAME/USRDIR/SE.CPK", "SE.CPK"),
                ("PSP_GAME/USRDIR/STRM.cpk", "STRM.cpk"),
            ] {
                if vfs.umd().exists(cpk_rel) {
                    if let Ok(cpk) = CpkArchive::open_from_umd(vfs.umd_mut(), cpk_rel) {
                        let track_names: Vec<String> = cpk
                            .entries()
                            .iter()
                            .filter(|e| {
                                let low = e.file_name.to_ascii_lowercase();
                                low.ends_with(".adx")
                                    || low.ends_with(".hca")
                                    || low.ends_with(".ahx")
                            })
                            .map(|e| e.file_name.clone())
                            .collect();
                        if !track_names.is_empty() {
                            audio_banks.push(AudioBankInfo {
                                umd_path: cpk_rel.to_string(),
                                display_name: label.to_string(),
                                is_afs: false,
                                track_count: track_names.len(),
                                track_names,
                                loose_umd_paths: Vec::new(),
                            });
                        }
                    }
                }
            }
            if vfs.umd().exists("PSP_GAME/USRDIR/DATA.cpk") {
                if let Ok(cpk) =
                    CpkArchive::open_from_umd(vfs.umd_mut(), "PSP_GAME/USRDIR/DATA.cpk")
                {
                    if let Some(sys_entry) = cpk.find("systemSE.awb").cloned() {
                        if let Ok(awb_bytes) =
                            cpk.read_entry_decompressed_from_umd(vfs.umd_mut(), &sys_entry)
                        {
                            if let Ok(awb) = AwbReader::open(std::io::Cursor::new(&awb_bytes)) {
                                let track_names = awb
                                    .entries()
                                    .iter()
                                    .map(|e| format!("cue_{:05}", e.cue_id))
                                    .collect();
                                audio_banks.push(AudioBankInfo {
                                    umd_path: "PSP_GAME/USRDIR/DATA.cpk::systemSE.awb".to_string(),
                                    display_name: "systemSE.awb (DATA.cpk)".to_string(),
                                    is_afs: false,
                                    track_count: awb.len(),
                                    track_names,
                                    loose_umd_paths: Vec::new(),
                                });
                            }
                        }
                    }
                }
            }
        }

        // Index Gen 1.0 loose sound folders (`sound/bgm`, `sound/se`) as virtual banks in Audio Explorer
        if vfs.features().is_loose_filesystem {
            for (prefix, label) in [
                ("sound/bgm/", "sound/bgm (ADX)"),
                ("sound/se/", "sound/se (ADX/AHX)"),
            ] {
                let mut paths: Vec<String> = vfs
                    .list_usrdir_files(prefix)
                    .into_iter()
                    .filter(|f| {
                        let low = f.path.to_ascii_lowercase();
                        low.ends_with(".adx") || low.ends_with(".ahx")
                    })
                    .map(|f| f.path)
                    .collect();
                paths.sort_by_key(|p| p.to_ascii_lowercase());
                if !paths.is_empty() {
                    let track_names: Vec<String> = paths
                        .iter()
                        .map(|p| p.rsplit('/').next().unwrap_or(p).to_string())
                        .collect();
                    audio_banks.push(AudioBankInfo {
                        umd_path: prefix.to_string(),
                        display_name: label.to_string(),
                        is_afs: false,
                        track_count: paths.len(),
                        track_names,
                        loose_umd_paths: paths,
                    });
                }
            }
        }

        Ok(Self {
            vfs,
            resolver,
            disc_title,
            disc_id,
            seekmap_groups,
            live2d_models,
            live2d_motions,
            live2d_textures,
            rig_characters,
            fmot_entries,
            aim_entries,
            fgeo2_entries,
            fmdl_entries,
            resident_assets,
            audio_banks,
            pmf_entries,
        })
    }

    /// Returns `true` when this disc contains Toradora-style MotionPortrait (`MP_*.dat`) or 3D rig assets.
    pub fn has_motionportrait_assets(&self) -> bool {
        !self.resolver.mp_bundles().is_empty()
            || !self.rig_characters.is_empty()
            || !self.fmdl_entries.is_empty()
    }

    pub fn mp_bundles(&self) -> &[MpBundleIndex] {
        self.resolver.mp_bundles()
    }

    /// Loads a 2.5D MotionPortrait bundle (`MP_*.dat`) at `idx` along with all decoded GIM layers.
    pub fn load_mp_bundle(
        &mut self,
        idx: usize,
    ) -> Result<(MpBundleAssets, DecodedTextureMap), String> {
        let bundle = self
            .resolver
            .mp_bundles()
            .get(idx)
            .cloned()
            .ok_or_else(|| format!("MP bundle #{idx} out of range"))?;
        self.resolver
            .load_mp_bundle_index(&mut self.vfs, &bundle)
            .map_err(|e| e.to_string())
    }

    /// Assembles a full 3D skinned character rig from `rig_characters[char_idx]`.
    pub fn load_3d_character_rig(
        &mut self,
        char_idx: usize,
        face_idx: usize,
        hand_idx: usize,
    ) -> Result<(String, MotionPortraitInstance, DecodedTextureMap), String> {
        let item = self
            .rig_characters
            .get(char_idx)
            .cloned()
            .ok_or_else(|| format!("3D rig #{char_idx} out of range"))?;

        if item.manifest_source == ".mpb" {
            let (bundle, textures) = self
                .resolver
                .resolve_mp_v1_rig(&mut self.vfs, &item.char_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("failed to load MP v1 rig {}", item.char_id))?;
            let instance = MotionPortraitInstance::from_mp_bundle(bundle);
            return Ok((format!("{} (.mpb)", item.char_id), instance, textures));
        }

        if item.manifest_source == ".funi" {
            let (name, instance, textures, _mot) = self
                .resolver
                .resolve_funi_rig(&mut self.vfs, &item.char_id, None)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("failed to assemble .funi rig {}", item.char_id))?;
            return Ok((format!("{name} (.funi)"), instance, textures));
        }

        let manifest = match item.manifest_source.as_str() {
            "act.res" => self.resolver.act_manifest().cloned(),
            "aim.res" => self.resolver.aim_manifest().cloned(),
            "amm.res" => self.resolver.amm_manifest().cloned(),
            "card.res" => self.resolver.card_manifest().cloned(),
            _ => None,
        }
        .ok_or_else(|| format!("manifest {} not loaded", item.manifest_source))?;

        let (instance, textures) = self
            .resolver
            .assemble_3d_character_rig(&mut self.vfs, &manifest, &item.char_id, face_idx, hand_idx)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("failed to assemble 3D rig {}", item.char_id))?;

        Ok((
            format!("{} ({})", item.char_id, item.manifest_source),
            instance,
            textures,
        ))
    }

    /// Loads a standalone `.fmdl` model mounted on the disc's `BASIC` skeleton for 3D inspection.
    pub fn load_standalone_fmdl(
        &mut self,
        idx: usize,
    ) -> Result<(String, MotionPortraitInstance, DecodedTextureMap), String> {
        let entry = self
            .fmdl_entries
            .get(idx)
            .cloned()
            .ok_or_else(|| format!(".fmdl #{idx} out of range"))?;
        let stem = entry
            .name
            .strip_suffix(".fmdl")
            .or_else(|| entry.name.strip_suffix(".FMDL"))
            .unwrap_or(&entry.name)
            .to_string();
        let model = self
            .resolver
            .resolve_fmdl(&mut self.vfs, &stem)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("failed to parse {}", entry.name))?;
        let skeleton = self
            .resolver
            .resolve_fskl(&mut self.vfs, "BASIC")
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "BASIC.fskl skeleton not found on disc".to_string())?;
        let tex_stem = model
            .primary_texture_name()
            .map(str::to_string)
            .unwrap_or_else(|| stem.clone());
        let gpu_key = format!("rig/{}", tex_stem.to_ascii_lowercase());
        let mut textures = DecodedTextureMap::new();
        if let Some(gim) = self
            .resolver
            .resolve_rig_gim(&mut self.vfs, &tex_stem)
            .map_err(|e| e.to_string())?
        {
            textures.insert(gpu_key.clone(), gim);
        }
        let part = RigPart::new(stem.clone(), model, gpu_key, 0);
        let instance = MotionPortraitInstance::from_rig(skeleton, vec![part]);
        Ok((entry.name, instance, textures))
    }

    /// Loads and parses a `.fmot` skeletal animation clip from `fmot_entries[idx]`.
    pub fn load_fmot(&mut self, idx: usize) -> Result<(String, Arc<FmotClip>), String> {
        let entry = self
            .fmot_entries
            .get(idx)
            .cloned()
            .ok_or_else(|| format!(".fmot #{idx} out of range"))?;
        let stem = entry
            .name
            .strip_suffix(".fmot")
            .or_else(|| entry.name.strip_suffix(".FMOT"))
            .unwrap_or(&entry.name);
        let clip = self
            .resolver
            .resolve_fmot(&mut self.vfs, stem)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("failed to load {}", entry.name))?;
        Ok((entry.name, clip))
    }

    /// Loads and parses an `.aim` scene animation/camera graph from `aim_entries[idx]`.
    pub fn load_aim(&mut self, idx: usize) -> Result<(String, Arc<AimScene>), String> {
        let entry = self
            .aim_entries
            .get(idx)
            .cloned()
            .ok_or_else(|| format!(".aim #{idx} out of range"))?;
        let stem = entry
            .name
            .strip_suffix(".aim")
            .or_else(|| entry.name.strip_suffix(".AIM"))
            .unwrap_or(&entry.name);
        let scene = self
            .resolver
            .resolve_aim(&mut self.vfs, stem)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("failed to load {}", entry.name))?;
        Ok((entry.name, scene))
    }

    /// Loads and parses an `.fgeo2` 2D stage geometry file from `fgeo2_entries[idx]`.
    pub fn load_fgeo2(&mut self, idx: usize) -> Result<(String, Arc<Fgeo2Geometry>), String> {
        let entry = self
            .fgeo2_entries
            .get(idx)
            .cloned()
            .ok_or_else(|| format!(".fgeo2 #{idx} out of range"))?;
        let stem = entry
            .name
            .strip_suffix(".fgeo2")
            .or_else(|| entry.name.strip_suffix(".FGEO2"))
            .unwrap_or(&entry.name);
        let geo = self
            .resolver
            .resolve_fgeo2(&mut self.vfs, stem)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("failed to load {}", entry.name))?;
        Ok((entry.name, geo))
    }

    /// Loads a Live2D `.moc` model (or `.lbd` Live2D bundle inside a CPK) from `live2d_models[idx]`
    /// and auto-decodes its inferred (or embedded) `.gim` texture atlas layers.
    pub fn load_live2d_model(&mut self, idx: usize) -> Result<LoadedLive2dModel, String> {
        let entry = self
            .live2d_models
            .get(idx)
            .cloned()
            .ok_or_else(|| format!("Live2D model #{idx} out of range"))?;

        if let Some((cpk_path, entry_name)) = entry.path.split_once("::") {
            let cpk = CpkArchive::open_from_umd(self.vfs.umd_mut(), cpk_path)
                .map_err(|e| e.to_string())?;
            let ce = cpk
                .find(entry_name)
                .cloned()
                .ok_or_else(|| format!("CPK entry {entry_name} not found in {cpk_path}"))?;
            let raw = cpk
                .read_entry_decompressed_from_umd(self.vfs.umd_mut(), &ce)
                .map_err(|e| e.to_string())?;
            let lbd = LbdBundle::parse(&raw).map_err(|e| e.to_string())?;
            let model = Arc::new(lbd.parse_moc().map_err(|e| e.to_string())?);
            let mut textures = Vec::with_capacity(lbd.gim_atlases().len());
            for (gi, gbytes) in lbd.gim_atlases().iter().enumerate() {
                let gim = decode_gim(gbytes).map_err(|e| e.to_string())?;
                textures.push((format!("{}#tex{gi}", entry.path), gim));
            }
            return Ok(LoadedLive2dModel {
                name: entry.name,
                model,
                textures,
            });
        }

        let raw = self
            .vfs
            .read_seekmap_entry(&entry)
            .map_err(|e| e.to_string())?;
        let model = Arc::new(MocModel::parse(&raw).map_err(|e| e.to_string())?);

        let tex_indices = infer_live2d_textures_for_model(
            &entry.name,
            &self.live2d_textures,
            model.texture_count,
        );
        let mut textures = Vec::with_capacity(tex_indices.len());
        for tid in tex_indices {
            if let Some(tex_entry) = self.live2d_textures.get(tid).cloned() {
                let traw = self
                    .vfs
                    .read_seekmap_entry(&tex_entry)
                    .map_err(|e| e.to_string())?;
                let tdec = maybe_gunzip(&traw).map_err(|e| e.to_string())?;
                let gim = decode_gim(&tdec).map_err(|e| e.to_string())?;
                textures.push((tex_entry.path, gim));
            }
        }
        Ok(LoadedLive2dModel {
            name: entry.name,
            model,
            textures,
        })
    }

    /// Loads and parses a Live2D `.mtn` motion curve from `live2d_motions[idx]`.
    pub fn load_live2d_motion(&mut self, idx: usize) -> Result<(String, Arc<MotionClip>), String> {
        let entry = self
            .live2d_motions
            .get(idx)
            .cloned()
            .ok_or_else(|| format!("Live2D motion #{idx} out of range"))?;
        let raw = self
            .vfs
            .read_seekmap_entry(&entry)
            .map_err(|e| e.to_string())?;
        let clip = Arc::new(MotionClip::parse(&raw).map_err(|e| e.to_string())?);
        Ok((entry.name, clip))
    }

    /// Loads and decodes a seekmap, loose, or CPK entry as one or more previewable layers
    /// (supporting `.gim`, `.gim.gz`, 13/22-slot bust-up bundles, GPDA sprite bundles, `.PSP`,
    /// `.sup`, `.sbd`, `.PNG`, `.lbd` atlases, and `.gmo` embedded GIMs).
    pub fn load_seekmap_gim(
        &mut self,
        entry: &SeekmapEntry,
    ) -> Result<(Vec<DecodedLayer>, bool), String> {
        if let Some((cpk_path, entry_name)) = entry.path.split_once("::") {
            let cpk = CpkArchive::open_from_umd(self.vfs.umd_mut(), cpk_path)
                .map_err(|e| e.to_string())?;
            let ce = cpk
                .find(entry_name)
                .cloned()
                .ok_or_else(|| format!("CPK entry {entry_name} not found in {cpk_path}"))?;
            let raw = cpk
                .read_entry_decompressed_from_umd(self.vfs.umd_mut(), &ce)
                .map_err(|e| e.to_string())?;
            let layers = decode_preview_asset(&entry.name, &raw)?;
            return Ok((layers, false));
        }
        let from_override = matches!(
            self.vfs.locate(&entry.path),
            Some(AssetLocation::Override(_))
        );
        let raw = if self.vfs.features().is_loose_filesystem {
            self.vfs
                .read_virtual(&entry.path)
                .map_err(|e| e.to_string())?
        } else {
            self.vfs
                .read_seekmap_entry(entry)
                .map_err(|e| e.to_string())?
        };
        let layers = decode_preview_asset(&entry.name, &raw)?;
        Ok((layers, from_override))
    }

    /// Loads and decodes a `.dae.phyre` 3D mesh together with matching sibling `.dds.phyre` /
    /// `.tga.phyre` textures from the same seekmap container directory.
    pub fn load_phyre_mesh_with_textures(
        &mut self,
        entry: &SeekmapEntry,
    ) -> Result<LoadedPhyreMesh, String> {
        let from_override = matches!(
            self.vfs.locate(&entry.path),
            Some(AssetLocation::Override(_))
        );
        let raw = self.read_catalog_entry_bytes(entry)?;
        let dec = maybe_gunzip(&raw).map_err(|e| e.to_string())?;
        let mesh = decode_phyre_mesh(&dec).map_err(|e| e.to_string())?;

        // Collect sibling `.dds.phyre` / `.tga.phyre` entries in the same container directory.
        let parent_dir = entry
            .path
            .rsplit_once('/')
            .map(|(dir, _)| dir.to_ascii_lowercase())
            .unwrap_or_default();
        let wanted_stems: HashSet<String> = mesh
            .texture_refs
            .iter()
            .chain(mesh.import_refs.iter())
            .map(|r| phyre_asset_stem(r))
            .filter(|s| !s.is_empty())
            .collect();

        let sibling_entries: Vec<SeekmapEntry> = self
            .seekmap_groups
            .iter()
            .flat_map(|g| g.entries.iter())
            .filter(|e| {
                let low = e.name.to_ascii_lowercase();
                if !low.ends_with(".dds.phyre") && !low.ends_with(".tga.phyre") {
                    return false;
                }
                let e_dir = e
                    .path
                    .rsplit_once('/')
                    .map(|(d, _)| d.to_ascii_lowercase())
                    .unwrap_or_default();
                let same_dir = !parent_dir.is_empty() && e_dir == parent_dir;
                same_dir
                    && (wanted_stems.is_empty()
                        || wanted_stems.contains(&phyre_asset_stem(&e.name)))
            })
            .take(64)
            .cloned()
            .collect();

        let mut textures = Vec::new();
        for sib in sibling_entries {
            let Ok(sraw) = self.read_catalog_entry_bytes(&sib) else {
                continue;
            };
            let Ok(sdec) = maybe_gunzip(&sraw) else {
                continue;
            };
            if let Ok(tex) = decode_phyre_texture(&sdec) {
                let key = sib.path.to_ascii_lowercase();
                textures.push((
                    key,
                    DecodedGim {
                        width: tex.width,
                        height: tex.height,
                        rgba: tex.rgba,
                        pixel_format: GimPixelFormat::Rgba8888,
                        swizzled: false,
                        file_info: Some(sib.name),
                    },
                ));
            }
        }

        Ok(LoadedPhyreMesh {
            mesh,
            textures,
            from_override,
        })
    }

    /// Loads and decodes a `.ags.phyre` skeletal animation set.
    pub fn load_phyre_anim(
        &mut self,
        entry: &SeekmapEntry,
    ) -> Result<(PhyreAnimationSet, bool), String> {
        let from_override = matches!(
            self.vfs.locate(&entry.path),
            Some(AssetLocation::Override(_))
        );
        let raw = self.read_catalog_entry_bytes(entry)?;
        let dec = maybe_gunzip(&raw).map_err(|e| e.to_string())?;
        let anim = decode_phyre_anim(&dec).map_err(|e| e.to_string())?;
        Ok((anim, from_override))
    }

    fn read_catalog_entry_bytes(&mut self, entry: &SeekmapEntry) -> Result<Vec<u8>, String> {
        if let Some((cpk_path, entry_name)) = entry.path.split_once("::") {
            let cpk = CpkArchive::open_from_umd(self.vfs.umd_mut(), cpk_path)
                .map_err(|e| e.to_string())?;
            let ce = cpk
                .find(entry_name)
                .cloned()
                .ok_or_else(|| format!("CPK entry {entry_name} not found in {cpk_path}"))?;
            return cpk
                .read_entry_decompressed_from_umd(self.vfs.umd_mut(), &ce)
                .map_err(|e| e.to_string());
        }
        if self.vfs.features().is_loose_filesystem {
            self.vfs
                .read_virtual(&entry.path)
                .map_err(|e| e.to_string())
        } else {
            self.vfs
                .read_seekmap_entry(entry)
                .map_err(|e| e.to_string())
        }
    }

    /// Loads and decodes a resident `first.dat` GIM entry.
    pub fn load_resident_gim(
        &mut self,
        asset: &ResidentAsset,
    ) -> Result<Vec<DecodedLayer>, String> {
        let vpath = format!("first.dat/{}/{}", asset.container, asset.name);
        let raw = self.vfs.read_virtual(&vpath).map_err(|e| e.to_string())?;
        decode_gim_or_bundle(&asset.name, &raw)
    }

    /// Loads and decodes a resident `first.dat` CRI audio entry.
    pub fn load_resident_audio(&mut self, asset: &ResidentAsset) -> Result<DecodedAudio, String> {
        let vpath = format!("first.dat/{}/{}", asset.container, asset.name);
        let raw = self.vfs.read_virtual(&vpath).map_err(|e| e.to_string())?;
        decode_audio(&raw).map_err(|e| e.to_string())
    }

    /// Streams and decodes a single track from a UMD `.afs`, `.awb`, loose folder, or CPK audio bank.
    pub fn load_bank_track(
        &mut self,
        bank: &AudioBankInfo,
        track_index: usize,
    ) -> Result<DecodedAudio, String> {
        if let Some(loose_path) = bank.loose_umd_paths.get(track_index) {
            let raw = self
                .vfs
                .umd_mut()
                .read_file(loose_path)
                .map_err(|e| e.to_string())?;
            return decode_audio(&raw).map_err(|e| e.to_string());
        }
        if let Some((cpk_path, inner_name)) = bank.umd_path.split_once("::") {
            let cpk = CpkArchive::open_from_umd(self.vfs.umd_mut(), cpk_path)
                .map_err(|e| e.to_string())?;
            let ce = cpk
                .find(inner_name)
                .cloned()
                .ok_or_else(|| format!("CPK entry {inner_name} not found in {cpk_path}"))?;
            let awb_bytes = cpk
                .read_entry_decompressed_from_umd(self.vfs.umd_mut(), &ce)
                .map_err(|e| e.to_string())?;
            let mut awb =
                AwbReader::open(std::io::Cursor::new(&awb_bytes)).map_err(|e| e.to_string())?;
            let raw = awb.read_entry(track_index).map_err(|e| e.to_string())?;
            return decode_audio(&raw).map_err(|e| e.to_string());
        }
        if bank.umd_path.to_ascii_lowercase().ends_with(".cpk") {
            let track_name = bank
                .track_names
                .get(track_index)
                .ok_or_else(|| format!("track #{track_index} out of range"))?;
            let cpk = CpkArchive::open_from_umd(self.vfs.umd_mut(), &bank.umd_path)
                .map_err(|e| e.to_string())?;
            let ce = cpk
                .find(track_name)
                .cloned()
                .ok_or_else(|| format!("CPK entry {track_name} not found in {}", bank.umd_path))?;
            let raw = cpk
                .read_entry_decompressed_from_umd(self.vfs.umd_mut(), &ce)
                .map_err(|e| e.to_string())?;
            return decode_audio(&raw).map_err(|e| e.to_string());
        }
        let reader = self
            .vfs
            .open_umd_reader(&bank.umd_path)
            .map_err(|e| e.to_string())?;
        let raw = if bank.is_afs {
            let mut afs = AfsReader::open(reader).map_err(|e| e.to_string())?;
            afs.read_entry(track_index).map_err(|e| e.to_string())?
        } else {
            let mut awb = AwbReader::open(reader).map_err(|e| e.to_string())?;
            awb.read_entry(track_index).map_err(|e| e.to_string())?
        };
        decode_audio(&raw).map_err(|e| e.to_string())
    }
}

/// Returns `true` when `name` has an extension previewable in the Asset Explorer viewport.
pub fn is_previewable_asset_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.ends_with(".gim")
        || low.ends_with(".gim.gz")
        || low.ends_with(".dds.phyre")
        || low.ends_with(".tga.phyre")
        || low.ends_with(".dae.phyre")
        || low.ends_with(".ags.phyre")
        || low.ends_with(".psp")
        || low.ends_with(".sup")
        || low.ends_with(".sbd")
        || low.ends_with(".png")
        || low.ends_with(".lbd")
        || low.ends_with(".gmo")
}

/// Normalizes a Phyre texture or asset path down to its lowercase basename without `.phyre`/`.dds`/`.tga` suffixes.
pub fn phyre_asset_stem(path: &str) -> String {
    let base = path
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase();
    let base = base.strip_suffix(".gz").unwrap_or(&base);
    let base = base.strip_suffix(".phyre").unwrap_or(base);
    base.strip_suffix(".dds")
        .or_else(|| base.strip_suffix(".tga"))
        .or_else(|| base.strip_suffix(".png"))
        .or_else(|| base.strip_suffix(".gim"))
        .unwrap_or(base)
        .to_string()
}

/// Matches a [`PhyreSubmesh`]'s resolved texture reference against available sibling texture keys
/// (normalized exact path suffix first, then stem fallback).
pub fn resolve_phyre_submesh_texture_key<'a>(
    sub: &PhyreSubmesh,
    mesh: &PhyreMesh,
    available_keys: &'a [String],
) -> Option<&'a str> {
    if available_keys.is_empty() {
        return None;
    }
    let candidate = sub
        .resolved_texture_ref
        .as_deref()
        .or_else(|| mesh.texture_refs.first().map(String::as_str));
    if let Some(cand) = candidate {
        let cand_norm = cand.replace('\\', "/").to_ascii_lowercase();
        let cand_file = cand_norm.rsplit('/').next().unwrap_or(&cand_norm);
        if let Some(exact) = available_keys
            .iter()
            .find(|k| k.ends_with(&cand_norm) || k.ends_with(cand_file))
        {
            return Some(exact.as_str());
        }
        let stem = phyre_asset_stem(cand);
        if !stem.is_empty() {
            if let Some(by_stem) = available_keys.iter().find(|k| phyre_asset_stem(k) == stem) {
                return Some(by_stem.as_str());
            }
        }
    }
    None
}

/// Computes an auto-framed right-handed Y-up [`PhyreCamera`] orbiting a [`PhyreMesh`]'s bounding box.
pub fn auto_frame_phyre_camera(
    mesh: &PhyreMesh,
    orbit_yaw_rad: f32,
    orbit_pitch_rad: f32,
    zoom: f32,
) -> PhyreCamera {
    let min = mesh.bounds_min;
    let max = mesh.bounds_max;
    let center = [
        (min[0] + max[0]) * 0.5,
        (min[1] + max[1]) * 0.5,
        (min[2] + max[2]) * 0.5,
    ];
    let dx = (max[0] - min[0]).abs();
    let dy = (max[1] - min[1]).abs();
    let dz = (max[2] - min[2]).abs();
    let radius = (dx * dx + dy * dy + dz * dz).sqrt().max(0.2) * 0.5;
    let fov_y_deg = 36.0f32;
    let half_tan = (fov_y_deg * 0.5).to_radians().tan().max(0.05);
    let base_dist = (radius / half_tan) * 1.15;
    let dist = (base_dist / zoom.clamp(0.25, 6.0)).max(0.25);

    let pitch = orbit_pitch_rad.clamp(-1.35, 1.35);
    let (sp, cp) = pitch.sin_cos();
    let (sy, cy) = orbit_yaw_rad.sin_cos();
    let eye = [
        center[0] + dist * cp * sy,
        center[1] + dist * sp,
        center[2] + dist * cp * cy,
    ];
    PhyreCamera {
        eye,
        target: center,
        up: [0.0, 1.0, 0.0],
        fov_y_deg,
        aspect: VIRTUAL_WIDTH / VIRTUAL_HEIGHT,
        near: (dist * 0.01).clamp(0.01, 0.25),
        far: (dist * 10.0).max(50.0),
    }
}

/// Decodes any previewable image/sprite/bundle/model-texture asset (`.gim`, bust-up bundles,
/// GPDA sprite bundles, `.dds.phyre`, `.tga.phyre`, `.PSP`, `.sup`, `.sbd`, `.PNG`, `.lbd` atlases,
/// `.gmo` embedded GIMs).
pub fn decode_preview_asset(label: &str, raw: &[u8]) -> Result<Vec<DecodedLayer>, String> {
    let low = label.to_ascii_lowercase();
    if low.ends_with(".dds.phyre") || low.ends_with(".tga.phyre") {
        let tex = decode_phyre_texture(raw).map_err(|e| e.to_string())?;
        return Ok(vec![DecodedLayer {
            label: format!("{label} (.phyre)"),
            image: DecodedGim {
                width: tex.width,
                height: tex.height,
                rgba: tex.rgba,
                pixel_format: GimPixelFormat::Rgba8888,
                swizzled: false,
                file_info: Some(label.to_string()),
            },
        }]);
    }
    if low.ends_with(".psp") {
        let tex = decode_psp_tex(raw).map_err(|e| e.to_string())?;
        return Ok(vec![DecodedLayer {
            label: format!("{label} (.PSP {:?})", tex.format),
            image: DecodedGim {
                width: tex.width,
                height: tex.height,
                rgba: tex.rgba,
                pixel_format: GimPixelFormat::Rgba8888,
                swizzled: true,
                file_info: Some(label.to_string()),
            },
        }]);
    }
    if low.ends_with(".sup") {
        let sup = SupSprite::parse(raw).map_err(|e| e.to_string())?;
        let img = sup.decode_rgba().map_err(|e| e.to_string())?;
        return Ok(vec![DecodedLayer {
            label: format!("{label} (.sup)"),
            image: img,
        }]);
    }
    if low.ends_with(".sbd") {
        let sbd = SbdStrip::parse(raw).map_err(|e| e.to_string())?;
        let img = sbd.decode_rgba().map_err(|e| e.to_string())?;
        return Ok(vec![DecodedLayer {
            label: format!("{label} (.sbd)"),
            image: img,
        }]);
    }
    if low.ends_with(".png") {
        let png = decode_png_rgba(raw).map_err(|e| e.to_string())?;
        return Ok(vec![DecodedLayer {
            label: format!("{label} (.png)"),
            image: DecodedGim {
                width: png.width,
                height: png.height,
                rgba: png.rgba,
                pixel_format: GimPixelFormat::Rgba8888,
                swizzled: false,
                file_info: Some(label.to_string()),
            },
        }]);
    }
    if low.ends_with(".lbd") {
        let lbd = LbdBundle::parse(raw).map_err(|e| e.to_string())?;
        let mut layers = Vec::new();
        for (idx, gbytes) in lbd.gim_atlases().iter().enumerate() {
            let img = decode_gim(gbytes).map_err(|e| e.to_string())?;
            layers.push(DecodedLayer {
                label: format!("LBD Atlas #{idx}"),
                image: img,
            });
        }
        return if layers.is_empty() {
            Err(format!("LBD bundle {label} contains no GIM atlases"))
        } else {
            Ok(layers)
        };
    }
    if low.ends_with(".gmo") {
        let gmo = GmoFile::parse(raw).map_err(|e| e.to_string())?;
        let mut layers = Vec::new();
        for (idx, (gname, gbytes)) in gmo.embedded_gim_images().into_iter().enumerate() {
            let img = decode_gim(gbytes).map_err(|e| e.to_string())?;
            layers.push(DecodedLayer {
                label: format!("GMO Tex #{idx} ({gname})"),
                image: img,
            });
        }
        return if layers.is_empty() {
            Err(format!(
                "GMO {label} contains no embedded GIM textures ({})",
                gmo.summary()
            ))
        } else {
            Ok(layers)
        };
    }
    decode_gim_or_bundle(label, raw)
}

/// Decodes either a standalone GIM (raw or gzipped), a 13/22-slot bust-up bundle,
/// or a GPDA-wrapped multi-layer GIM sprite bundle.
pub fn decode_gim_or_bundle(label: &str, raw: &[u8]) -> Result<Vec<DecodedLayer>, String> {
    let dec = maybe_gunzip(raw).map_err(|e| e.to_string())?;
    if BustUpBundle::is_bustup_bundle(&dec) {
        let bundle = BustUpBundle::parse(&dec).map_err(|e| e.to_string())?;
        let mut layers = vec![DecodedLayer {
            label: format!("Base ({})", bundle.patch_count()),
            image: bundle.decode_base().map_err(|e| e.to_string())?,
        }];
        for slot in bundle.non_empty_patch_slots() {
            if let Some(patch) = bundle.decode_patch(slot).map_err(|e| e.to_string())? {
                layers.push(DecodedLayer {
                    label: format!("Patch #{slot}"),
                    image: patch,
                });
            }
        }
        return Ok(layers);
    }
    if GpdaArchive::is_gpda(&dec) {
        let bundle = GpdaArchive::parse(&dec).map_err(|e| e.to_string())?;
        let mut layers = Vec::new();
        for (idx, e) in bundle.entries().iter().enumerate() {
            let sub_raw = bundle.entry_bytes(idx).map_err(|err| err.to_string())?;
            let sub_dec = maybe_gunzip(sub_raw).map_err(|err| err.to_string())?;
            if sub_dec.len() >= 11 && &sub_dec[0..11] == GIM_MAGIC {
                let img = decode_gim(&sub_dec).map_err(|err| err.to_string())?;
                layers.push(DecodedLayer {
                    label: format!("Layer {} ({})", idx, e.name),
                    image: img,
                });
            }
        }
        if layers.is_empty() {
            Err(format!("GPDA bundle {label} contains no GIM layers"))
        } else {
            Ok(layers)
        }
    } else {
        let img = decode_gim(&dec).map_err(|e| e.to_string())?;
        Ok(vec![DecodedLayer {
            label: label.to_string(),
            image: img,
        }])
    }
}

/// Filters a list of seekmap entries by case-insensitive substring and optional GIM-only toggle.
pub fn filter_seekmap_entries<'a>(
    entries: &'a [SeekmapEntry],
    query: &str,
    gim_only: bool,
) -> Vec<&'a SeekmapEntry> {
    let q = query.trim().to_ascii_lowercase();
    entries
        .iter()
        .filter(|e| {
            if gim_only && !is_previewable_asset_name(&e.name) {
                return false;
            }
            q.is_empty() || e.path.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_seekmap_entries_by_query_and_gim_flag() {
        let entries = vec![
            SeekmapEntry {
                path: "res.dat/image_bg/BG00A.gim".into(),
                name: "BG00A.gim".into(),
                depth: 2,
                offset: 0,
                size: 100,
                crc32: 0,
                child_count: None,
            },
            SeekmapEntry {
                path: "res.dat/script/SCENE01.obj.gz".into(),
                name: "SCENE01.obj.gz".into(),
                depth: 2,
                offset: 100,
                size: 200,
                crc32: 0,
                child_count: None,
            },
        ];

        assert_eq!(filter_seekmap_entries(&entries, "", true).len(), 1);
        assert_eq!(filter_seekmap_entries(&entries, "scene", false).len(), 1);
        assert_eq!(filter_seekmap_entries(&entries, "bg00", true).len(), 1);
    }

    #[test]
    fn recognizes_and_decodes_new_title_preview_assets() {
        assert!(is_previewable_asset_name("BG01.PSP"));
        assert!(is_previewable_asset_name("stand_01.sup"));
        assert!(is_previewable_asset_name("cut_01.sbd"));
        assert!(is_previewable_asset_name("title_bg.gim"));
        assert!(is_previewable_asset_name("logo.PNG"));
        assert!(is_previewable_asset_name("char01.lbd"));
        assert!(is_previewable_asset_name("menma.gmo"));
        assert!(!is_previewable_asset_name("ANO00_CMD.DAT"));
        assert!(!is_previewable_asset_name("D1_0700.ssb"));

        // Synthetic 16x8 INDEX8+RGBA8888 .PSP texture decodes cleanly via decode_preview_asset
        let mut clut = vec![0u8; 256 * 4];
        clut[0..4].copy_from_slice(&[0x11, 0x22, 0x33, 0xFF]);
        let pixels = vec![0u8; 16 * 8];
        let raw_psp = ogw_gfx::build_synthetic_psp_tex(
            ogw_gfx::PspTexFormat::Index8Rgba8888,
            16,
            8,
            0x1234,
            &clut,
            &pixels,
        );
        let layers = decode_preview_asset("TEST.PSP", &raw_psp).unwrap();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].image.width, 16);
        assert_eq!(layers[0].image.height, 8);

        // PS3 PhyreEngine `.dds.phyre` / `.tga.phyre` textures preview via `decode_phyre_texture`
        assert!(is_previewable_asset_name("bg_01.dds.phyre"));
        assert!(is_previewable_asset_name("ui_logo.tga.phyre"));
        let phyre_rgba: Vec<u8> = [0xAA, 0xBB, 0xCC, 0xFF].repeat(4 * 4);
        let raw_phyre = ogw_gfx::build_synthetic_phyre_texture(
            4,
            4,
            ogw_gfx::CELL_GCM_TEXTURE_A8R8G8B8_LINEAR,
            0x0000_aa93,
            16,
            "ARGB8",
            &phyre_rgba,
        );
        let phyre_layers = decode_preview_asset("bg_01.dds.phyre", &raw_phyre).unwrap();
        assert_eq!(phyre_layers.len(), 1);
        assert_eq!(phyre_layers[0].image.width, 4);
        assert_eq!(phyre_layers[0].image.height, 4);

        // PS3 PhyreEngine 3D meshes & animations are previewable in Asset Explorer
        assert!(is_previewable_asset_name("kirino_uni_a_body.dae.phyre"));
        assert!(is_previewable_asset_name("ADV_C_KIRI_UNI_A_body.ags.phyre"));
        assert_eq!(
            phyre_asset_stem("mysis/chara/kirino/kirino_base_face.dds.phyre"),
            "kirino_base_face"
        );

        let syn_mesh = ogw_gfx::build_synthetic_phyre_mesh(
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 2.0, 0.0]],
            &[[0.0, 0.0, 1.0]; 3],
            &[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            &[0, 1, 2],
            &["mysis/chara/sample/body_tex.dds"],
        );
        let decoded_mesh = decode_phyre_mesh(&syn_mesh).unwrap();
        let cam = auto_frame_phyre_camera(&decoded_mesh, 0.0, 0.0, 1.0);
        assert!(cam.eye[2] > cam.target[2]);
        assert!((cam.target[1] - 1.0).abs() < 1e-4);

        let ch = ogw_gfx::PhyreAnimChannel {
            target_bone_index: 2,
            key_type: ogw_gfx::PhyreKeyType::Translation,
            interp: ogw_gfx::PhyreAnimInterp::Linear,
            times: vec![0.0, 0.5, 1.0],
            values: vec![
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
            ],
        };
        let syn_anim = ogw_gfx::build_synthetic_phyre_anim(&[ogw_gfx::SyntheticAnimClipDesc {
            name: "./ADV/exp/TEST_CLIP",
            start_time: 0.0,
            end_time: 1.0,
            channels: &[ch],
            constant_channels: &[],
        }]);
        let decoded_anim = decode_phyre_anim(&syn_anim).unwrap();
        assert_eq!(decoded_anim.clips.len(), 1);
        assert_eq!(decoded_anim.clips[0].short_name(), "TEST_CLIP");
    }
}
