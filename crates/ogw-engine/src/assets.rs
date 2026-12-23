use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ogw_audio::{decode_audio, inspect_audio, AfsReader, AudioInfo, AwbReader, DecodedAudio};
use ogw_gfx::{decode_gim, DecodedGim, GIM_MAGIC};
use ogw_live2d::{HitMask, MocModel, MotionClip};
use ogw_motionportrait::{
    AimScene, Fgeo2Geometry, FmdlModel, FmotClip, FsklSkeleton, ItomFaceData,
    MotionPortraitInstance, MpBundleAssets, MpChangeList, MpEmotionTable, RigManifest, RigPart,
    ZmapDepthGrid,
};
use ogw_script::{LayerSlot, SeList};
use ogw_vfs::{maybe_gunzip, GpdaArchive, MountedVfs, SeekmapEntry};

use crate::fingerprint::{EngineError, Result};

/// Indexed `MP_*.dat` 2.5D MotionPortrait bundle inside `resource.dat` (`clock.dat` or `script.dat/_MP_*`).
#[derive(Debug, Clone)]
pub struct MpBundleIndex {
    pub bundle_prefix: String,
    pub bundle_name: String,
    pub script_stem: Option<String>,
    pub face_entry: Option<SeekmapEntry>,
    pub zmap_entry: Option<SeekmapEntry>,
    pub changelist_entry: Option<SeekmapEntry>,
    /// All `.gim` / `.gim.gz` textures inside `base.dat` and `layer.dat` of this bundle.
    pub texture_entries: Vec<(String, SeekmapEntry)>,
}

/// Canonical *Toradora! Portable!* `OP 800` `model_id` -> `MP_*.dat` bundle stem mapping.
pub fn mp_bundle_name_for_model_id(model_id: i16) -> Option<&'static str> {
    match model_id {
        0 => Some("MP_AMI00"),
        1 => Some("MP_AMI01"),
        2 => Some("MP_AMI02"),
        3 => Some("MP_AMI_TIWAWA00"),
        4 => Some("MP_INKO00"),
        6 => Some("MP_MINORI01"),
        7 => Some("MP_MINORI02"),
        10 => Some("MP_SAKURA02"),
        12 => Some("MP_SUMIRE02"),
        14 => Some("MP_TAIGA01"),
        15 => Some("MP_TAIGA02"),
        16 => Some("MP_TAIGA03"),
        17 => Some("MP_YASUKO00"),
        18 => Some("MP_YASUKO01"),
        _ => None,
    }
}

/// Decoded texture lookup map (`gpu_key -> DecodedGim`) returned with resolved MotionPortrait / 3D rigs.
pub type DecodedTextureMap = HashMap<String, Arc<DecodedGim>>;

/// Assembled 3D character rig tuple `(rig_name, instance, textures, optional_active_fmot_stem)`.
pub type Resolved3dRig = (
    String,
    MotionPortraitInstance,
    DecodedTextureMap,
    Option<String>,
);

/// Resident UI sound effect semantic category backed by `first.dat/systemse`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiSfxKind {
    Cursor,
    Confirm,
    Cancel,
}

/// Decoded visual asset resolved from the seekmap or resident `first.dat` archive.
#[derive(Debug, Clone)]
pub struct ResolvedGimAsset {
    pub path: String,
    pub layers: Arc<Vec<DecodedGim>>,
}

/// Decoded audio track metadata (header-only, without decoding full PCM).
#[derive(Debug, Clone)]
pub struct ResolvedAudioHeader {
    pub bank_path: String,
    pub track_label: String,
    pub info: AudioInfo,
}

/// Decoded PCM audio track ready for playback.
#[derive(Debug, Clone)]
pub struct ResolvedAudioTrack {
    pub bank_path: String,
    pub track_label: String,
    pub decoded: DecodedAudio,
}

#[derive(Debug, Clone)]
struct AudioBankRef {
    umd_path: String,
    is_afs: bool,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct AssetCacheKey {
    container: String,
    index: usize,
}

/// Resolves script asset IDs (backgrounds, CGs, cut-ins, effects, character portraits,
/// Tsukkomi cut-ins, UI atlases, BGM, SE, and voice tracks) across Gen 1.1 / 2.0 / 2.1 discs.
pub struct SceneAssetResolver {
    containers: HashMap<String, Vec<SeekmapEntry>>,
    live2d_models: Vec<SeekmapEntry>,
    live2d_motions: Vec<SeekmapEntry>,
    live2d_textures: Vec<SeekmapEntry>,
    hit_masks: Vec<SeekmapEntry>,
    mp_bundles: Vec<MpBundleIndex>,
    aim_manifest: Option<Arc<RigManifest>>,
    amm_manifest: Option<Arc<RigManifest>>,
    act_manifest: Option<Arc<RigManifest>>,
    card_manifest: Option<Arc<RigManifest>>,
    mp_emotion_table: Option<Arc<MpEmotionTable>>,
    fskl_by_stem: HashMap<String, SeekmapEntry>,
    fmdl_by_stem: HashMap<String, SeekmapEntry>,
    fgeo2_by_stem: HashMap<String, SeekmapEntry>,
    fmot_by_stem: HashMap<String, SeekmapEntry>,
    aim_by_stem: HashMap<String, SeekmapEntry>,
    rig_gim_by_stem: HashMap<String, SeekmapEntry>,
    first_dat_sharing_names: Vec<String>,
    first_dat_systemse_names: Vec<String>,
    bgm_bank_primary: Option<AudioBankRef>,
    bgm_bank_secondary: Option<AudioBankRef>,
    se_bank: Option<AudioBankRef>,
    voice_bank: Option<AudioBankRef>,
    gim_cache: HashMap<AssetCacheKey, ResolvedGimAsset>,
    ui_cache: HashMap<String, Arc<DecodedGim>>,
    live2d_model_cache: HashMap<usize, (String, Arc<MocModel>)>,
    live2d_motion_cache: HashMap<usize, (String, Arc<MotionClip>)>,
    live2d_texture_cache: HashMap<usize, (String, Arc<DecodedGim>)>,
    hit_mask_cache: HashMap<usize, (String, Arc<HitMask>)>,
    fskl_cache: HashMap<String, Arc<FsklSkeleton>>,
    fmdl_cache: HashMap<String, Arc<FmdlModel>>,
    fgeo2_cache: HashMap<String, Arc<Fgeo2Geometry>>,
    fmot_cache: HashMap<String, Arc<FmotClip>>,
    aim_cache: HashMap<String, Arc<AimScene>>,
    rig_gim_cache: HashMap<String, Arc<DecodedGim>>,
}

impl SceneAssetResolver {
    /// Indexes all image containers, Live2D model/motion/texture containers, `first.dat` UI/SE
    /// sub-archives, and streaming CRI audio banks.
    pub fn index(vfs: &MountedVfs) -> Self {
        let mut containers: HashMap<String, Vec<SeekmapEntry>> = HashMap::new();
        let mut live2d_models = Vec::new();
        let mut live2d_motions = Vec::new();
        let mut live2d_textures = Vec::new();
        let mut hit_masks = Vec::new();
        let mut mp_bundle_map: BTreeMap<String, MpBundleIndex> = BTreeMap::new();
        let mut fskl_by_stem: HashMap<String, SeekmapEntry> = HashMap::new();
        let mut fmdl_by_stem: HashMap<String, SeekmapEntry> = HashMap::new();
        let mut fgeo2_by_stem: HashMap<String, SeekmapEntry> = HashMap::new();
        let mut fmot_by_stem: HashMap<String, SeekmapEntry> = HashMap::new();
        let mut aim_by_stem: HashMap<String, SeekmapEntry> = HashMap::new();
        let mut rig_gim_by_stem: HashMap<String, SeekmapEntry> = HashMap::new();

        if let Some(map) = vfs.seekmap() {
            // Collect depth-2 leaf entries directly under each depth-1 container, plus depth-3
            // Live2D asset entries (`live2d/live2d_model`, `live2d_motion`, `live2d_texture`),
            // `hit*.txt` interaction masks, and Gen 1.1 MotionPortrait / 3D rig assets.
            let mut current_top: Option<String> = None;
            let mut current_sub: Option<String> = None;
            for entry in &map.entries {
                if entry.depth == 1 {
                    let norm = entry.name.trim_end_matches(' ').to_ascii_lowercase();
                    let stripped = norm.strip_suffix(".dat").unwrap_or(&norm).to_string();
                    current_top = Some(stripped);
                    current_sub = None;
                } else if entry.depth == 2 {
                    if entry.child_count.is_some() {
                        let norm = entry.name.trim_end_matches(' ').to_ascii_lowercase();
                        let stripped = norm.strip_suffix(".dat").unwrap_or(&norm).to_string();
                        current_sub = Some(stripped);
                    } else {
                        current_sub = None;
                        if let Some(ref top) = current_top {
                            containers
                                .entry(top.clone())
                                .or_default()
                                .push(entry.clone());
                        }
                    }
                } else if entry.depth == 3
                    && entry.child_count.is_none()
                    && current_top.as_deref() == Some("live2d")
                {
                    match current_sub.as_deref() {
                        Some("live2d_model") => live2d_models.push(entry.clone()),
                        Some("live2d_motion") => live2d_motions.push(entry.clone()),
                        Some("live2d_texture") => live2d_textures.push(entry.clone()),
                        _ => {}
                    }
                }
                if entry.child_count.is_none() {
                    let low = entry.name.to_ascii_lowercase();
                    if low.starts_with("hit") && low.ends_with(".txt") {
                        hit_masks.push(entry.clone());
                    }

                    // Index MotionPortrait 2.5D bundles (`MP_*.dat/...`)
                    if let Some((bundle_prefix, bundle_name, script_stem)) =
                        extract_mp_bundle_prefix(&entry.path)
                    {
                        let idx_entry =
                            mp_bundle_map
                                .entry(bundle_prefix.clone())
                                .or_insert_with(|| MpBundleIndex {
                                    bundle_prefix,
                                    bundle_name,
                                    script_stem,
                                    face_entry: None,
                                    zmap_entry: None,
                                    changelist_entry: None,
                                    texture_entries: Vec::new(),
                                });
                        if low == "face.dat" {
                            idx_entry.face_entry = Some(entry.clone());
                        } else if low == "zmap.dat" {
                            idx_entry.zmap_entry = Some(entry.clone());
                        } else if low == "changelist.dat" {
                            idx_entry.changelist_entry = Some(entry.clone());
                        } else if low.ends_with(".gim") || low.ends_with(".gim.gz") {
                            let clean_name = low.strip_suffix(".gz").unwrap_or(&low).to_string();
                            idx_entry.texture_entries.push((clean_name, entry.clone()));
                        }
                    }

                    // Index 3D rig assets (`.fskl`, `.fmdl`, `.fgeo2`, `.fmot`, `.aim`, and 3D `.gim`)
                    if let Some(stem) = low.strip_suffix(".fskl") {
                        fskl_by_stem
                            .entry(stem.to_string())
                            .or_insert_with(|| entry.clone());
                    } else if let Some(stem) = low.strip_suffix(".fmdl") {
                        fmdl_by_stem
                            .entry(stem.to_string())
                            .or_insert_with(|| entry.clone());
                    } else if let Some(stem) = low.strip_suffix(".fgeo2") {
                        fgeo2_by_stem
                            .entry(stem.to_string())
                            .or_insert_with(|| entry.clone());
                    } else if let Some(stem) = low.strip_suffix(".fmot") {
                        fmot_by_stem
                            .entry(stem.to_string())
                            .or_insert_with(|| entry.clone());
                    } else if let Some(stem) = low.strip_suffix(".aim") {
                        aim_by_stem
                            .entry(stem.to_string())
                            .or_insert_with(|| entry.clone());
                    } else if (low.ends_with(".gim") || low.ends_with(".gim.gz"))
                        && matches!(current_top.as_deref(), Some("act" | "card" | "script"))
                    {
                        let stem = low
                            .strip_suffix(".gim.gz")
                            .or_else(|| low.strip_suffix(".gim"))
                            .unwrap_or(&low)
                            .to_string();
                        rig_gim_by_stem.entry(stem).or_insert_with(|| entry.clone());
                    }
                }
            }
        }
        let mp_bundles: Vec<MpBundleIndex> = mp_bundle_map.into_values().collect();

        let mut first_dat_sharing_names = Vec::new();
        let mut first_dat_systemse_names = Vec::new();
        let mut aim_manifest = None;
        let mut amm_manifest = None;
        let mut act_manifest = None;
        let mut card_manifest = None;
        let mut mp_emotion_table = None;
        if let Ok(first) = vfs.first_dat() {
            if let Ok(sharing) = first.open_nested("image_sharing") {
                first_dat_sharing_names =
                    sharing.entries().iter().map(|e| e.name.clone()).collect();
            }
            if let Ok(sysse) = first.open_nested("systemse") {
                first_dat_systemse_names = sysse.entries().iter().map(|e| e.name.clone()).collect();
            }
            if let Ok(text_gpda) = first.open_nested("text") {
                if let Ok(raw) = text_gpda.read_raw("aim.res.gz") {
                    aim_manifest = RigManifest::parse(raw).ok().map(Arc::new);
                }
                if let Ok(raw) = text_gpda.read_raw("amm.res.gz") {
                    amm_manifest = RigManifest::parse(raw).ok().map(Arc::new);
                }
                if let Ok(raw) = text_gpda.read_raw("act.res.gz") {
                    act_manifest = RigManifest::parse(raw).ok().map(Arc::new);
                }
                if let Ok(raw) = text_gpda.read_raw("card.res.gz") {
                    card_manifest = RigManifest::parse(raw).ok().map(Arc::new);
                }
                if let Ok(raw) = text_gpda.read_raw("mptable.dat.gz") {
                    mp_emotion_table = MpEmotionTable::parse(raw).ok().map(Arc::new);
                }
            }
        }

        let mut bgm_bank_primary = None;
        let mut bgm_bank_secondary = None;
        let mut se_bank = None;
        let mut voice_bank = None;

        for f in vfs.umd().list_files() {
            let low = f.path.to_ascii_lowercase();
            let base = low.rsplit('/').next().unwrap_or(&low);
            match base {
                "bgm.afs" => {
                    bgm_bank_primary = Some(AudioBankRef {
                        umd_path: f.path.clone(),
                        is_afs: true,
                    });
                }
                "bgm.awb" => {
                    bgm_bank_primary = Some(AudioBankRef {
                        umd_path: f.path.clone(),
                        is_afs: false,
                    });
                }
                "bgm2.afs" => {
                    bgm_bank_secondary = Some(AudioBankRef {
                        umd_path: f.path.clone(),
                        is_afs: true,
                    });
                }
                "music.awb" => {
                    if bgm_bank_secondary.is_none() {
                        bgm_bank_secondary = Some(AudioBankRef {
                            umd_path: f.path.clone(),
                            is_afs: false,
                        });
                    }
                }
                "se.afs" => {
                    se_bank = Some(AudioBankRef {
                        umd_path: f.path.clone(),
                        is_afs: true,
                    });
                }
                "se.awb" => {
                    se_bank = Some(AudioBankRef {
                        umd_path: f.path.clone(),
                        is_afs: false,
                    });
                }
                "voice.afs" => {
                    voice_bank = Some(AudioBankRef {
                        umd_path: f.path.clone(),
                        is_afs: true,
                    });
                }
                "voice.awb" => {
                    voice_bank = Some(AudioBankRef {
                        umd_path: f.path.clone(),
                        is_afs: false,
                    });
                }
                _ => {}
            }
        }

        Self {
            containers,
            live2d_models,
            live2d_motions,
            live2d_textures,
            hit_masks,
            mp_bundles,
            aim_manifest,
            amm_manifest,
            act_manifest,
            card_manifest,
            mp_emotion_table,
            fskl_by_stem,
            fmdl_by_stem,
            fgeo2_by_stem,
            fmot_by_stem,
            aim_by_stem,
            rig_gim_by_stem,
            first_dat_sharing_names,
            first_dat_systemse_names,
            bgm_bank_primary,
            bgm_bank_secondary,
            se_bank,
            voice_bank,
            gim_cache: HashMap::new(),
            ui_cache: HashMap::new(),
            live2d_model_cache: HashMap::new(),
            live2d_motion_cache: HashMap::new(),
            live2d_texture_cache: HashMap::new(),
            hit_mask_cache: HashMap::new(),
            fskl_cache: HashMap::new(),
            fmdl_cache: HashMap::new(),
            fgeo2_cache: HashMap::new(),
            fmot_cache: HashMap::new(),
            aim_cache: HashMap::new(),
            rig_gim_cache: HashMap::new(),
        }
    }

    pub fn mp_bundles(&self) -> &[MpBundleIndex] {
        &self.mp_bundles
    }

    pub fn aim_manifest(&self) -> Option<&Arc<RigManifest>> {
        self.aim_manifest.as_ref()
    }

    pub fn amm_manifest(&self) -> Option<&Arc<RigManifest>> {
        self.amm_manifest.as_ref()
    }

    pub fn act_manifest(&self) -> Option<&Arc<RigManifest>> {
        self.act_manifest.as_ref()
    }

    pub fn card_manifest(&self) -> Option<&Arc<RigManifest>> {
        self.card_manifest.as_ref()
    }

    pub fn mp_emotion_table(&self) -> Option<&Arc<MpEmotionTable>> {
        self.mp_emotion_table.as_ref()
    }

    /// Returns a sorted list of all indexed `.fmot` skeletal animation stems on disc.
    pub fn fmot_stems(&self) -> Vec<String> {
        let mut out: Vec<String> = self.fmot_by_stem.keys().cloned().collect();
        out.sort();
        out
    }

    /// Returns a sorted list of all indexed `.fgeo2` stage prop stems on disc.
    pub fn fgeo2_stems(&self) -> Vec<String> {
        let mut out: Vec<String> = self.fgeo2_by_stem.keys().cloned().collect();
        out.sort();
        out
    }

    /// Resolves a matching 3D character rig (`.fskl` + `.fmdl` + optional idle `.fmot`)
    /// from `act.res` / `aim.res` / `amm.res` / `card.res` for a Toradora `OP 800` `model_id`
    /// or bundle name (e.g. `MP_TAIGA01` -> `"TAIGA"`, `MP_AMI00` -> `"AMI"`).
    pub fn resolve_3d_rig_for_mp_model(
        &mut self,
        vfs: &mut MountedVfs,
        model_id: i16,
        bundle_hint: Option<&str>,
    ) -> Result<Option<Resolved3dRig>> {
        let char_hint = bundle_hint
            .or_else(|| mp_bundle_name_for_model_id(model_id))
            .unwrap_or("TAIGA");
        let char_key = char_hint
            .trim()
            .to_ascii_lowercase()
            .strip_prefix("mp_")
            .unwrap_or(&char_hint.to_ascii_lowercase())
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .to_string();

        let manifests: Vec<Arc<RigManifest>> = [
            self.act_manifest.clone(),
            self.aim_manifest.clone(),
            self.amm_manifest.clone(),
            self.card_manifest.clone(),
        ]
        .into_iter()
        .flatten()
        .collect();

        for manifest in &manifests {
            let matched = manifest
                .characters
                .iter()
                .find(|c| {
                    let low = c.id.to_ascii_lowercase();
                    low == char_key || low.starts_with(&char_key) || char_key.starts_with(&low)
                })
                .or_else(|| manifest.characters.first())
                .cloned();
            let Some(chr) = matched else {
                continue;
            };
            if let Some((mut inst, textures)) =
                self.assemble_3d_character_rig(vfs, manifest, &chr.id, 0, 0)?
            {
                let mut active_motion = None;
                let motion_candidates: Vec<String> = manifest
                    .motions
                    .iter()
                    .cloned()
                    .chain(self.fmot_stems().into_iter().take(4))
                    .collect();
                for mstem in motion_candidates {
                    if let Ok(Some(clip)) = self.resolve_fmot(vfs, &mstem) {
                        inst.play_fmot(clip, true);
                        active_motion = Some(mstem);
                        break;
                    }
                }
                return Ok(Some((chr.id, inst, textures, active_motion)));
            }
        }
        Ok(None)
    }

    /// Resolves a matching `.fgeo2` stage prop geometry for Toradora 3D / MotionPortrait scenes.
    pub fn resolve_default_stage_fgeo2(
        &mut self,
        vfs: &mut MountedVfs,
        preferred_stem: Option<&str>,
    ) -> Option<(String, Arc<Fgeo2Geometry>)> {
        if let Some(stem) = preferred_stem {
            if let Ok(Some(geo)) = self.resolve_fgeo2(vfs, stem) {
                return Some((stem.to_string(), geo));
            }
        }
        // Check manifest `GEO2` declarations first
        for manifest in [
            self.card_manifest.clone(),
            self.act_manifest.clone(),
            self.aim_manifest.clone(),
            self.amm_manifest.clone(),
        ]
        .into_iter()
        .flatten()
        {
            for (_alias, stem) in &manifest.geo2_entries {
                if let Ok(Some(geo)) = self.resolve_fgeo2(vfs, stem) {
                    return Some((stem.clone(), geo));
                }
            }
        }
        // Fall back to first indexed `.fgeo2` on disc
        let first_stem = self.fgeo2_stems().into_iter().next()?;
        let geo = self.resolve_fgeo2(vfs, &first_stem).ok().flatten()?;
        Some((first_stem, geo))
    }

    /// Loads a 2.5D MotionPortrait `MP_*.dat` bundle by script stem (preferred) or `OP 800` `model_id`.
    pub fn resolve_mp_bundle(
        &mut self,
        vfs: &mut MountedVfs,
        script_stem: Option<&str>,
        model_id: i16,
    ) -> Result<Option<(MpBundleAssets, DecodedTextureMap)>> {
        let target_bundle_name = mp_bundle_name_for_model_id(model_id);
        let found = script_stem
            .and_then(|st| {
                self.mp_bundles.iter().find(|b| {
                    b.script_stem
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(st))
                })
            })
            .or_else(|| {
                target_bundle_name.and_then(|bn| {
                    self.mp_bundles
                        .iter()
                        .find(|b| b.bundle_name.eq_ignore_ascii_case(bn))
                })
            })
            .or_else(|| self.mp_bundles.first())
            .cloned();

        let Some(bundle) = found else {
            return Ok(None);
        };
        self.load_mp_bundle_index(vfs, &bundle).map(Some)
    }

    /// Loads and decodes a specific indexed `MP_*.dat` bundle (`face.dat`, `zmap.dat`, `changelist.dat`, and all `.gim.gz` layers).
    pub fn load_mp_bundle_index(
        &mut self,
        vfs: &mut MountedVfs,
        bundle: &MpBundleIndex,
    ) -> Result<(MpBundleAssets, DecodedTextureMap)> {
        let face_entry = bundle.face_entry.as_ref().ok_or_else(|| {
            EngineError::Runtime(format!("{} missing face.dat", bundle.bundle_prefix))
        })?;
        let zmap_entry = bundle.zmap_entry.as_ref().ok_or_else(|| {
            EngineError::Runtime(format!("{} missing zmap.dat", bundle.bundle_prefix))
        })?;
        let cl_entry = bundle.changelist_entry.as_ref().ok_or_else(|| {
            EngineError::Runtime(format!("{} missing changelist.dat", bundle.bundle_prefix))
        })?;

        let face = Arc::new(
            ItomFaceData::parse(&vfs.read_seekmap_entry(face_entry)?)
                .map_err(|e| EngineError::Runtime(format!("{}: {e}", face_entry.path)))?,
        );
        let zmap = Arc::new(
            ZmapDepthGrid::parse(&vfs.read_seekmap_entry(zmap_entry)?)
                .map_err(|e| EngineError::Runtime(format!("{}: {e}", zmap_entry.path)))?,
        );
        let change_list = Arc::new(
            MpChangeList::parse(&vfs.read_seekmap_entry(cl_entry)?)
                .map_err(|e| EngineError::Runtime(format!("{}: {e}", cl_entry.path)))?,
        );

        let mut texture_keys = HashMap::with_capacity(bundle.texture_entries.len());
        let mut decoded_textures = HashMap::with_capacity(bundle.texture_entries.len());
        for (fname, entry) in &bundle.texture_entries {
            let raw = vfs.read_seekmap_entry(entry)?;
            let dec = maybe_gunzip(&raw)?;
            let gim = Arc::new(decode_gim(&dec)?);
            let gpu_key = format!("mp/{}/{}", bundle.bundle_name, fname);
            texture_keys.insert(fname.clone(), gpu_key.clone());
            if let Some(stem) = fname.strip_suffix(".gim") {
                texture_keys.insert(stem.to_string(), gpu_key.clone());
            }
            decoded_textures.insert(gpu_key, gim);
        }

        Ok((
            MpBundleAssets {
                bundle_name: bundle.bundle_name.clone(),
                face,
                zmap,
                change_list,
                texture_keys,
            },
            decoded_textures,
        ))
    }

    pub fn resolve_fskl(
        &mut self,
        vfs: &mut MountedVfs,
        stem: &str,
    ) -> Result<Option<Arc<FsklSkeleton>>> {
        let key = stem.trim().to_ascii_lowercase();
        if let Some(cached) = self.fskl_cache.get(&key) {
            return Ok(Some(Arc::clone(cached)));
        }
        let Some(entry) = self.fskl_by_stem.get(&key).cloned() else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let skl = Arc::new(
            FsklSkeleton::parse(&raw)
                .map_err(|e| EngineError::Runtime(format!(".fskl {}: {e}", entry.path)))?,
        );
        self.fskl_cache.insert(key, Arc::clone(&skl));
        Ok(Some(skl))
    }

    pub fn resolve_fmdl(
        &mut self,
        vfs: &mut MountedVfs,
        stem: &str,
    ) -> Result<Option<Arc<FmdlModel>>> {
        let key = stem.trim().to_ascii_lowercase();
        if let Some(cached) = self.fmdl_cache.get(&key) {
            return Ok(Some(Arc::clone(cached)));
        }
        let Some(entry) = self.fmdl_by_stem.get(&key).cloned() else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let mdl = Arc::new(
            FmdlModel::parse(&raw)
                .map_err(|e| EngineError::Runtime(format!(".fmdl {}: {e}", entry.path)))?,
        );
        self.fmdl_cache.insert(key, Arc::clone(&mdl));
        Ok(Some(mdl))
    }

    pub fn resolve_fgeo2(
        &mut self,
        vfs: &mut MountedVfs,
        stem: &str,
    ) -> Result<Option<Arc<Fgeo2Geometry>>> {
        let key = stem.trim().to_ascii_lowercase();
        if let Some(cached) = self.fgeo2_cache.get(&key) {
            return Ok(Some(Arc::clone(cached)));
        }
        let Some(entry) = self.fgeo2_by_stem.get(&key).cloned() else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let geo = Arc::new(
            Fgeo2Geometry::parse(&raw)
                .map_err(|e| EngineError::Runtime(format!(".fgeo2 {}: {e}", entry.path)))?,
        );
        self.fgeo2_cache.insert(key, Arc::clone(&geo));
        Ok(Some(geo))
    }

    pub fn resolve_fmot(
        &mut self,
        vfs: &mut MountedVfs,
        stem: &str,
    ) -> Result<Option<Arc<FmotClip>>> {
        let key = stem.trim().to_ascii_lowercase();
        if let Some(cached) = self.fmot_cache.get(&key) {
            return Ok(Some(Arc::clone(cached)));
        }
        let Some(entry) = self.fmot_by_stem.get(&key).cloned() else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let clip = Arc::new(
            FmotClip::parse(&raw)
                .map_err(|e| EngineError::Runtime(format!(".fmot {}: {e}", entry.path)))?,
        );
        self.fmot_cache.insert(key, Arc::clone(&clip));
        Ok(Some(clip))
    }

    pub fn resolve_aim(
        &mut self,
        vfs: &mut MountedVfs,
        stem: &str,
    ) -> Result<Option<Arc<AimScene>>> {
        let key = stem.trim().to_ascii_lowercase();
        if let Some(cached) = self.aim_cache.get(&key) {
            return Ok(Some(Arc::clone(cached)));
        }
        let Some(entry) = self.aim_by_stem.get(&key).cloned() else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let scene = Arc::new(
            AimScene::parse(&raw)
                .map_err(|e| EngineError::Runtime(format!(".aim {}: {e}", entry.path)))?,
        );
        self.aim_cache.insert(key, Arc::clone(&scene));
        Ok(Some(scene))
    }

    pub fn resolve_rig_gim(
        &mut self,
        vfs: &mut MountedVfs,
        stem: &str,
    ) -> Result<Option<Arc<DecodedGim>>> {
        let low = stem.trim().to_ascii_lowercase();
        let key = low
            .strip_suffix(".gim.gz")
            .or_else(|| low.strip_suffix(".gim"))
            .unwrap_or(&low)
            .to_string();
        if let Some(cached) = self.rig_gim_cache.get(&key) {
            return Ok(Some(Arc::clone(cached)));
        }
        let Some(entry) = self.rig_gim_by_stem.get(&key).cloned() else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let dec = maybe_gunzip(&raw)?;
        let gim = Arc::new(decode_gim(&dec)?);
        self.rig_gim_cache.insert(key, Arc::clone(&gim));
        Ok(Some(gim))
    }

    /// Assembles a complete 3D character rig (`MotionPortraitInstance::from_rig`) from a manifest
    /// character ID (e.g. `"TAIGA"`, `"RYUJI"`, `"Ami"` in `act.res` / `aim.res` / `amm.res`).
    pub fn assemble_3d_character_rig(
        &mut self,
        vfs: &mut MountedVfs,
        manifest: &RigManifest,
        char_id: &str,
        face_index: usize,
        hand_pose_index: usize,
    ) -> Result<Option<(MotionPortraitInstance, DecodedTextureMap)>> {
        let Some(chr) = manifest.find_character(char_id).cloned() else {
            return Ok(None);
        };
        let Some(skeleton) = self.resolve_fskl(vfs, &chr.skeleton)? else {
            return Ok(None);
        };

        let resolved_parts = manifest.resolve_character_parts(&chr, face_index, hand_pose_index);
        let mut parts = Vec::new();
        let mut textures = HashMap::new();

        for (order, (alias, fmdl_stem, tex_stem_opt)) in resolved_parts.into_iter().enumerate() {
            let Some(model) = self.resolve_fmdl(vfs, &fmdl_stem)? else {
                continue;
            };
            let tex_stem = tex_stem_opt
                .or_else(|| model.primary_texture_name().map(str::to_string))
                .unwrap_or_else(|| fmdl_stem.clone());
            let gpu_key = format!("rig/{}", tex_stem.to_ascii_lowercase());
            if !textures.contains_key(&gpu_key) {
                if let Some(gim) = self.resolve_rig_gim(vfs, &tex_stem)? {
                    textures.insert(gpu_key.clone(), gim);
                }
            }
            parts.push(RigPart::new(alias, model, gpu_key, order as i32));
        }

        if parts.is_empty() {
            return Ok(None);
        }
        Ok(Some((
            MotionPortraitInstance::from_rig(skeleton, parts),
            textures,
        )))
    }

    /// Lists indexed `.moc` entries from `live2d/live2d_model`.
    pub fn live2d_model_entries(&self) -> &[SeekmapEntry] {
        &self.live2d_models
    }

    /// Lists indexed `.mtn` entries from `live2d/live2d_motion`.
    pub fn live2d_motion_entries(&self) -> &[SeekmapEntry] {
        &self.live2d_motions
    }

    /// Lists indexed `.gim` texture entries from `live2d/live2d_texture`.
    pub fn live2d_texture_entries(&self) -> &[SeekmapEntry] {
        &self.live2d_textures
    }

    /// Lists indexed `hit*.txt` interaction mask entries.
    pub fn hit_mask_entries(&self) -> &[SeekmapEntry] {
        &self.hit_masks
    }

    /// Loads, parses, and caches a Live2D `hit*.txt` interaction mask by index.
    pub fn resolve_hit_mask(
        &mut self,
        vfs: &mut MountedVfs,
        mask_index: usize,
    ) -> Result<Option<(String, Arc<HitMask>)>> {
        if let Some(cached) = self.hit_mask_cache.get(&mask_index) {
            return Ok(Some(cached.clone()));
        }
        let Some(entry) = self.hit_masks.get(mask_index).cloned() else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let mask =
            Arc::new(HitMask::parse(&raw).map_err(|e| {
                EngineError::Runtime(format!("Live2D hit mask {}: {e}", entry.path))
            })?);
        let pair = (entry.name, mask);
        self.hit_mask_cache.insert(mask_index, pair.clone());
        Ok(Some(pair))
    }

    /// Loads all `hit*.txt` interaction masks belonging to `character_id` (Oreimo convention:
    /// `hit{char}{zone}.txt`, e.g. `hit00.txt`, `hit01.txt`, `hit02.txt`), falling back to the
    /// first available zone masks when no exact prefix matches.
    pub fn resolve_hit_masks_for_character(
        &mut self,
        vfs: &mut MountedVfs,
        character_id: u32,
    ) -> Result<Vec<(usize, String, Arc<HitMask>)>> {
        if self.hit_masks.is_empty() {
            return Ok(Vec::new());
        }
        let char_digit = (character_id % 7) as usize;
        let prefix = format!("hit{char_digit}");
        let mut indices: Vec<(usize, usize)> = self
            .hit_masks
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let low = e.name.to_ascii_lowercase();
                if let Some(rest) = low.strip_prefix(&prefix) {
                    let zone = rest
                        .strip_suffix(".txt")
                        .and_then(|z| z.parse::<usize>().ok())
                        .unwrap_or(0);
                    Some((zone, i))
                } else {
                    None
                }
            })
            .collect();

        if indices.is_empty() {
            // Fallback for synthetic or differently-named masks: check up to 3 masks
            for i in 0..self.hit_masks.len().min(3) {
                indices.push((i, i));
            }
        }
        indices.sort_by_key(|&(zone, _)| zone);

        let mut out = Vec::with_capacity(indices.len());
        for (zone, idx) in indices {
            if let Some((name, mask)) = self.resolve_hit_mask(vfs, idx)? {
                out.push((zone, name, mask));
            }
        }
        Ok(out)
    }

    /// Loads, parses, and caches a Live2D `.moc` model by 0-based `model_id` in `live2d/live2d_model`.
    pub fn resolve_live2d_model(
        &mut self,
        vfs: &mut MountedVfs,
        model_id: usize,
    ) -> Result<Option<(String, Arc<MocModel>)>> {
        if let Some(cached) = self.live2d_model_cache.get(&model_id) {
            return Ok(Some(cached.clone()));
        }
        let Some(entry) = self.live2d_models.get(model_id).cloned() else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let model = Arc::new(
            MocModel::parse(&raw)
                .map_err(|e| EngineError::Runtime(format!("Live2D .moc {}: {e}", entry.path)))?,
        );
        let pair = (entry.path, model);
        self.live2d_model_cache.insert(model_id, pair.clone());
        Ok(Some(pair))
    }

    /// Loads, parses, and caches a Live2D `.mtn` motion clip by 0-based `motion_id` in `live2d/live2d_motion`.
    pub fn resolve_live2d_motion(
        &mut self,
        vfs: &mut MountedVfs,
        motion_id: usize,
    ) -> Result<Option<(String, Arc<MotionClip>)>> {
        if let Some(cached) = self.live2d_motion_cache.get(&motion_id) {
            return Ok(Some(cached.clone()));
        }
        let Some(entry) = self.live2d_motions.get(motion_id).cloned() else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let clip = Arc::new(
            MotionClip::parse(&raw)
                .map_err(|e| EngineError::Runtime(format!("Live2D .mtn {}: {e}", entry.path)))?,
        );
        let pair = (entry.path, clip);
        self.live2d_motion_cache.insert(motion_id, pair.clone());
        Ok(Some(pair))
    }

    /// Loads, decodes, and caches a Live2D `.gim` texture atlas by 0-based `texture_id` in `live2d/live2d_texture`.
    pub fn resolve_live2d_texture(
        &mut self,
        vfs: &mut MountedVfs,
        texture_id: usize,
    ) -> Result<Option<(String, Arc<DecodedGim>)>> {
        if let Some(cached) = self.live2d_texture_cache.get(&texture_id) {
            return Ok(Some(cached.clone()));
        }
        let Some(entry) = self.live2d_textures.get(texture_id).cloned() else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let dec = maybe_gunzip(&raw)?;
        let gim = Arc::new(decode_gim(&dec)?);
        let pair = (entry.path, gim);
        self.live2d_texture_cache.insert(texture_id, pair.clone());
        Ok(Some(pair))
    }

    /// Returns the number of indexed leaf entries in a normalized container (e.g. `"image_bg"`).
    pub fn container_len(&self, container: &str) -> usize {
        self.containers
            .get(&container.to_ascii_lowercase())
            .map_or(0, Vec::len)
    }

    /// Looks up the seekmap entry for a `(LayerSlot, image_id)` pair across Gen 1.1 / 2.0 / 2.1.
    pub fn locate_layer_entry(
        &self,
        layer: LayerSlot,
        image_id: i32,
    ) -> Option<(String, SeekmapEntry)> {
        if image_id < 0 {
            return None;
        }
        let idx = image_id as usize;
        let candidates: &[&str] = match layer {
            LayerSlot::Background | LayerSlot::BackgroundOverlay | LayerSlot::BackgroundSub => {
                &["image_bg"]
            }
            LayerSlot::EventCg | LayerSlot::EventCgDiff => &["image_event"],
            LayerSlot::CutIn | LayerSlot::CutInAlt => &["image_cutin", "image_event"],
            LayerSlot::EffectOverlay => &["image_ornament", "image_main"],
            LayerSlot::Auxiliary(_) => &["image_ornament", "image_main", "image_event", "image_bg"],
        };

        for &container in candidates {
            if let Some(entries) = self.containers.get(container) {
                if let Some(entry) = entries.get(idx) {
                    return Some((container.to_string(), entry.clone()));
                }
            }
        }
        None
    }

    /// Decodes (and caches) the GIM texture(s) for a visual layer command (`OP 204..220`).
    pub fn resolve_layer_gim(
        &mut self,
        vfs: &mut MountedVfs,
        layer: LayerSlot,
        image_id: i32,
    ) -> Result<Option<ResolvedGimAsset>> {
        if image_id < 0 {
            return Ok(None);
        }
        if let Some((container, entry)) = self.locate_layer_entry(layer, image_id) {
            let key = AssetCacheKey {
                container,
                index: image_id as usize,
            };
            if let Some(cached) = self.gim_cache.get(&key) {
                return Ok(Some(cached.clone()));
            }
            let raw = vfs.read_seekmap_entry(&entry)?;
            let layers = decode_gim_or_bundle(&entry.path, &raw)?;
            let asset = ResolvedGimAsset {
                path: entry.path,
                layers: Arc::new(layers),
            };
            self.gim_cache.insert(key, asset.clone());
            return Ok(Some(asset));
        }

        // Gen 1.1 fallback for `EffectOverlay`: check `first.dat/image_sharing` by index.
        if layer == LayerSlot::EffectOverlay {
            let idx = image_id as usize;
            if let Some(name) = self.first_dat_sharing_names.get(idx).cloned() {
                if let Some(img) = self.load_ui_atlas(vfs, &name)? {
                    return Ok(Some(ResolvedGimAsset {
                        path: format!("first.dat/image_sharing/{name}"),
                        layers: Arc::new(vec![(*img).clone()]),
                    }));
                }
            }
        }

        Ok(None)
    }

    /// Decodes (and caches) the GPDA sprite bundle (or standalone GIM) for a `5xx` portrait `slot`.
    pub fn resolve_portrait_bundle(
        &mut self,
        vfs: &mut MountedVfs,
        slot: u16,
    ) -> Result<Option<ResolvedGimAsset>> {
        let idx = usize::from(slot);
        let key = AssetCacheKey {
            container: "image_charactor".to_string(),
            index: idx,
        };
        if let Some(cached) = self.gim_cache.get(&key) {
            return Ok(Some(cached.clone()));
        }
        let Some(entry) = self
            .containers
            .get("image_charactor")
            .and_then(|v| v.get(idx))
            .cloned()
        else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let layers = decode_gim_or_bundle(&entry.path, &raw)?;
        let asset = ResolvedGimAsset {
            path: entry.path,
            layers: Arc::new(layers),
        };
        self.gim_cache.insert(key, asset.clone());
        Ok(Some(asset))
    }

    /// Decodes (and caches) a Tsukkomi cut-in texture from `image_tukkomi`.
    pub fn resolve_tukkomi_gim(
        &mut self,
        vfs: &mut MountedVfs,
        cutin_id: u32,
    ) -> Result<Option<ResolvedGimAsset>> {
        let idx = cutin_id as usize;
        let key = AssetCacheKey {
            container: "image_tukkomi".to_string(),
            index: idx,
        };
        if let Some(cached) = self.gim_cache.get(&key) {
            return Ok(Some(cached.clone()));
        }
        let Some(entry) = self
            .containers
            .get("image_tukkomi")
            .and_then(|v| v.get(idx))
            .cloned()
        else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let layers = decode_gim_or_bundle(&entry.path, &raw)?;
        let asset = ResolvedGimAsset {
            path: entry.path,
            layers: Arc::new(layers),
        };
        self.gim_cache.insert(key, asset.clone());
        Ok(Some(asset))
    }

    /// Loads (and caches) a resident UI atlas GIM from `first.dat/image_sharing` (e.g. `sg_megwin.gim`).
    pub fn load_ui_atlas(
        &mut self,
        vfs: &mut MountedVfs,
        name: &str,
    ) -> Result<Option<Arc<DecodedGim>>> {
        let low = name.to_ascii_lowercase();
        let stem = low
            .strip_suffix(".gim.gz")
            .or_else(|| low.strip_suffix(".gim"))
            .unwrap_or(&low)
            .to_string();
        if let Some(cached) = self.ui_cache.get(&stem) {
            return Ok(Some(Arc::clone(cached)));
        }

        let matched = self.first_dat_sharing_names.iter().find(|n| {
            let nl = n.to_ascii_lowercase();
            let ns = nl
                .strip_suffix(".gim.gz")
                .or_else(|| nl.strip_suffix(".gim"))
                .unwrap_or(&nl);
            nl == low || ns == stem
        });
        let Some(actual_name) = matched.cloned() else {
            return Ok(None);
        };
        let vpath = format!("first.dat/image_sharing/{actual_name}");
        let raw = vfs.read_virtual(&vpath)?;
        let img = Arc::new(decode_gim(&raw)?);
        self.ui_cache.insert(stem, Arc::clone(&img));
        Ok(Some(img))
    }

    /// Lists available resident UI atlas names inside `first.dat/image_sharing`.
    pub fn ui_atlas_names(&self) -> &[String] {
        &self.first_dat_sharing_names
    }

    /// Resolves the best real Title Screen backdrop GIM from `image_title` (e.g. `tt_bgak.gim.gz`,
    /// `tt_bgka.gim.gz`, `tt_bg.gim.gz`, `image_block_title.dat/title_chara.gim.gz`, `image_music.dat/ABG01.gim.gz`)
    /// or `first.dat/logo` fallback.
    pub fn resolve_title_backdrop(
        &mut self,
        vfs: &mut MountedVfs,
    ) -> Result<Option<ResolvedGimAsset>> {
        let preferred_names = [
            "tt_bgak.gim.gz",
            "tt_bgka.gim.gz",
            "tt_bgro.gim.gz",
            "tt_bgky1.gim.gz",
            "tt_bg.gim.gz",
            "et_bg.gim.gz",
            "title_chara.gim.gz",
            "abg01.gim.gz",
        ];
        let found_entry: Option<SeekmapEntry> = vfs.seekmap().and_then(|map| {
            preferred_names.iter().find_map(|want| {
                map.leaf_entries()
                    .find(|e| e.name.eq_ignore_ascii_case(want))
                    .cloned()
            })
        });
        if let Some(entry) = found_entry {
            let raw = vfs.read_seekmap_entry(&entry)?;
            let layers = decode_gim_or_bundle(&entry.path, &raw)?;
            return Ok(Some(ResolvedGimAsset {
                path: entry.path,
                layers: Arc::new(layers),
            }));
        }
        // Fallback: first GIM in `first.dat/logo`
        if let Ok(first) = vfs.first_dat() {
            if let Ok(logo) = first.open_nested("logo") {
                for (i, e) in logo.entries().iter().enumerate() {
                    let low = e.name.to_ascii_lowercase();
                    if low.ends_with(".gim") || low.ends_with(".gim.gz") {
                        let raw = logo.entry_bytes(i)?.to_vec();
                        let layers = decode_gim_or_bundle(&e.name, &raw)?;
                        return Ok(Some(ResolvedGimAsset {
                            path: format!("first.dat/logo/{}", e.name),
                            layers: Arc::new(layers),
                        }));
                    }
                }
            }
        }
        Ok(None)
    }

    /// Resolves the real Title Screen logo GIM (`sg_title_logo.gim.gz`, `image_block_title.dat/logo.gim.gz`,
    /// `first.dat/image_sharing/sg_logo.gim.gz`, or `first.dat/logo/tt_guyzware.gim`).
    pub fn resolve_title_logo(&mut self, vfs: &mut MountedVfs) -> Result<Option<ResolvedGimAsset>> {
        let preferred_seekmap = ["sg_title_logo.gim.gz", "logo.gim.gz"];
        let found_entry: Option<SeekmapEntry> = vfs.seekmap().and_then(|map| {
            preferred_seekmap.iter().find_map(|want| {
                map.leaf_entries()
                    .find(|e| {
                        e.name.eq_ignore_ascii_case(want)
                            && e.path.to_ascii_lowercase().contains("title")
                    })
                    .cloned()
            })
        });
        if let Some(entry) = found_entry {
            let raw = vfs.read_seekmap_entry(&entry)?;
            let layers = decode_gim_or_bundle(&entry.path, &raw)?;
            return Ok(Some(ResolvedGimAsset {
                path: entry.path,
                layers: Arc::new(layers),
            }));
        }
        if let Some(img) = self.load_ui_atlas(vfs, "sg_logo")? {
            return Ok(Some(ResolvedGimAsset {
                path: "first.dat/image_sharing/sg_logo".into(),
                layers: Arc::new(vec![(*img).clone()]),
            }));
        }
        if let Ok(first) = vfs.first_dat() {
            if let Ok(logo) = first.open_nested("logo") {
                for (i, e) in logo.entries().iter().enumerate() {
                    let low = e.name.to_ascii_lowercase();
                    if low.contains("guyzware")
                        && (low.ends_with(".gim") || low.ends_with(".gim.gz"))
                    {
                        let raw = logo.entry_bytes(i)?.to_vec();
                        let layers = decode_gim_or_bundle(&e.name, &raw)?;
                        return Ok(Some(ResolvedGimAsset {
                            path: format!("first.dat/logo/{}", e.name),
                            layers: Arc::new(layers),
                        }));
                    }
                }
            }
        }
        Ok(None)
    }

    /// Decodes a UI sound effect (`Cursor` / `Confirm` / `Cancel`) directly from `first.dat/systemse`.
    pub fn decode_ui_sfx(
        &self,
        vfs: &mut MountedVfs,
        kind: UiSfxKind,
    ) -> Result<Option<DecodedAudio>> {
        if self.first_dat_systemse_names.is_empty() {
            return Ok(None);
        }
        let candidates: &[&str] = match kind {
            UiSfxKind::Cursor => &["se200.hca", "se500.adx", "se000.adx"],
            UiSfxKind::Confirm => &["se201.hca", "se501.adx", "se001.adx"],
            UiSfxKind::Cancel => &["se202.hca", "se502.adx", "se002.adx"],
        };
        let fallback_idx = match kind {
            UiSfxKind::Cursor => 0,
            UiSfxKind::Confirm => 1,
            UiSfxKind::Cancel => 2,
        };
        let chosen = candidates
            .iter()
            .find_map(|want| {
                self.first_dat_systemse_names
                    .iter()
                    .find(|n| n.eq_ignore_ascii_case(want))
            })
            .or_else(|| self.first_dat_systemse_names.get(fallback_idx))
            .or_else(|| self.first_dat_systemse_names.first())
            .cloned();

        let Some(entry_name) = chosen else {
            return Ok(None);
        };
        let vpath = format!("first.dat/systemse/{entry_name}");
        let raw = vfs.read_virtual(&vpath)?;
        Ok(Some(decode_audio(&raw)?))
    }

    /// Decodes any audio track from a named UMD `.afs` or `.awb` bank (used by Music & Cast Commentary Gallery).
    pub fn decode_bank_track(
        &self,
        vfs: &MountedVfs,
        bank_path: &str,
        is_afs: bool,
        index: usize,
        label: Option<&str>,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let bank = AudioBankRef {
            umd_path: bank_path.to_string(),
            is_afs,
        };
        decode_bank_entry(vfs, &bank, index, label)
    }

    /// Decodes a GIM (or GPDA GIM bundle) by exact seekmap path (used by Gallery CG viewer, Card Album, Clock Mode).
    pub fn decode_seekmap_gim_path(
        &mut self,
        vfs: &mut MountedVfs,
        seekmap_path: &str,
    ) -> Result<Option<ResolvedGimAsset>> {
        let Some(entry) = vfs
            .seekmap()
            .and_then(|m| m.find_flexible(seekmap_path))
            .cloned()
        else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let layers = decode_gim_or_bundle(&entry.path, &raw)?;
        Ok(Some(ResolvedGimAsset {
            path: entry.path,
            layers: Arc::new(layers),
        }))
    }

    /// Decodes a standalone CRI `.ahx` / `.adx` / `.hca` entry inside the seekmap (e.g. `albumvoice.dat`, `clock.dat`).
    pub fn decode_seekmap_audio_path(
        &self,
        vfs: &mut MountedVfs,
        seekmap_path: &str,
    ) -> Result<Option<DecodedAudio>> {
        let Some(entry) = vfs
            .seekmap()
            .and_then(|m| m.find_flexible(seekmap_path))
            .cloned()
        else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let dec = maybe_gunzip(&raw)?;
        Ok(Some(decode_audio(&dec)?))
    }

    /// Loads a specific `MP_*.dat` bundle by its bundle name (e.g. `"MP_YASUKO"` for Toradora Clock Mode).
    pub fn resolve_mp_bundle_by_name(
        &mut self,
        vfs: &mut MountedVfs,
        bundle_name: &str,
    ) -> Result<Option<(MpBundleAssets, DecodedTextureMap)>> {
        let found = self
            .mp_bundles
            .iter()
            .find(|b| b.bundle_name.eq_ignore_ascii_case(bundle_name))
            .cloned();
        match found {
            Some(b) => self.load_mp_bundle_index(vfs, &b).map(Some),
            None => Ok(None),
        }
    }

    /// Inspects the CRI audio header for a BGM track (`channel 0` -> `bgm`, `channel 1` -> `bgm2`/`music`).
    pub fn inspect_bgm_header(
        &self,
        vfs: &MountedVfs,
        channel: u8,
        track_id: u32,
    ) -> Result<Option<ResolvedAudioHeader>> {
        let bank = self.pick_bgm_bank(channel);
        let Some(bank) = bank else {
            return Ok(None);
        };
        inspect_bank_entry(vfs, bank, track_id as usize, None)
    }

    /// Decodes a BGM track to interleaved PCM16 with sample-accurate loop points.
    pub fn decode_bgm(
        &self,
        vfs: &MountedVfs,
        channel: u8,
        track_id: u32,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let bank = self.pick_bgm_bank(channel);
        let Some(bank) = bank else {
            return Ok(None);
        };
        decode_bank_entry(vfs, bank, track_id as usize, None)
    }

    /// Inspects the CRI audio header for a sound effect (`OP 604`) via `selist.txt` + `se.afs`/`se.awb`/`first.dat/systemse`.
    pub fn inspect_se_header(
        &self,
        vfs: &mut MountedVfs,
        se_id: u32,
        se_list: Option<&SeList>,
    ) -> Result<Option<ResolvedAudioHeader>> {
        let label = se_list
            .and_then(|list| list.entries.get(se_id as usize))
            .cloned();

        if let Some(ref bank) = self.se_bank {
            if let Some(hdr) = inspect_bank_entry(vfs, bank, se_id as usize, label.as_deref())? {
                return Ok(Some(hdr));
            }
        }
        if let Some((entry_name, bytes)) = self.read_system_se(vfs, se_id, label.as_deref())? {
            let info = inspect_audio(&bytes)?;
            return Ok(Some(ResolvedAudioHeader {
                bank_path: "first.dat/systemse".to_string(),
                track_label: entry_name,
                info,
            }));
        }
        Ok(None)
    }

    /// Decodes a sound effect (`OP 604`) to PCM16.
    pub fn decode_se(
        &self,
        vfs: &mut MountedVfs,
        se_id: u32,
        se_list: Option<&SeList>,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let label = se_list
            .and_then(|list| list.entries.get(se_id as usize))
            .cloned();

        if let Some(ref bank) = self.se_bank {
            if let Some(track) = decode_bank_entry(vfs, bank, se_id as usize, label.as_deref())? {
                return Ok(Some(track));
            }
        }
        if let Some((entry_name, bytes)) = self.read_system_se(vfs, se_id, label.as_deref())? {
            let decoded = decode_audio(&bytes)?;
            return Ok(Some(ResolvedAudioTrack {
                bank_path: "first.dat/systemse".to_string(),
                track_label: entry_name,
                decoded,
            }));
        }
        Ok(None)
    }

    /// Inspects the CRI audio header for a voiced dialogue clip (`voice_id` -> `voice.afs`/`voice.awb`).
    pub fn inspect_voice_header(
        &self,
        vfs: &MountedVfs,
        voice_id: u32,
    ) -> Result<Option<ResolvedAudioHeader>> {
        let Some(ref bank) = self.voice_bank else {
            return Ok(None);
        };
        inspect_bank_entry(vfs, bank, voice_id as usize, None)
    }

    /// Decodes a voiced dialogue clip (`voice_id` -> `voice.afs`/`voice.awb`) to PCM16.
    pub fn decode_voice(
        &self,
        vfs: &MountedVfs,
        voice_id: u32,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let Some(ref bank) = self.voice_bank else {
            return Ok(None);
        };
        decode_bank_entry(vfs, bank, voice_id as usize, None)
    }

    fn pick_bgm_bank(&self, channel: u8) -> Option<&AudioBankRef> {
        if channel == 1 {
            self.bgm_bank_secondary
                .as_ref()
                .or(self.bgm_bank_primary.as_ref())
        } else {
            self.bgm_bank_primary.as_ref()
        }
    }

    fn read_system_se(
        &self,
        vfs: &mut MountedVfs,
        se_id: u32,
        selist_name: Option<&str>,
    ) -> Result<Option<(String, Vec<u8>)>> {
        if self.first_dat_systemse_names.is_empty() {
            return Ok(None);
        }
        let target_low = selist_name.map(str::to_ascii_lowercase);
        let fallback_stem = format!("se{se_id:03}");

        let matched = self
            .first_dat_systemse_names
            .iter()
            .find(|name| {
                let low = name.to_ascii_lowercase();
                if let Some(ref t) = target_low {
                    if low == *t {
                        return true;
                    }
                }
                let stem = low.split('.').next().unwrap_or(&low);
                stem == fallback_stem
            })
            .cloned();

        let Some(entry_name) = matched else {
            return Ok(None);
        };
        let vpath = format!("first.dat/systemse/{entry_name}");
        let raw = vfs.read_virtual(&vpath)?;
        Ok(Some((entry_name, raw)))
    }
}

/// Decodes either a standalone GIM (raw or gzipped) or a GPDA-wrapped multi-layer GIM sprite bundle.
pub fn decode_gim_or_bundle(label: &str, raw: &[u8]) -> Result<Vec<DecodedGim>> {
    let dec = maybe_gunzip(raw)?;
    if GpdaArchive::is_gpda(&dec) {
        let bundle = GpdaArchive::parse(&dec)?;
        let mut layers = Vec::new();
        for idx in 0..bundle.entries().len() {
            let sub_raw = bundle.entry_bytes(idx)?;
            let sub_dec = maybe_gunzip(sub_raw)?;
            if sub_dec.len() >= GIM_MAGIC.len() && &sub_dec[0..GIM_MAGIC.len()] == GIM_MAGIC {
                layers.push(decode_gim(&sub_dec)?);
            }
        }
        if layers.is_empty() {
            return Err(EngineError::Runtime(format!(
                "GPDA sprite bundle {label} contains 0 GIM layers"
            )));
        }
        Ok(layers)
    } else {
        Ok(vec![decode_gim(&dec)?])
    }
}

fn inspect_bank_entry(
    vfs: &MountedVfs,
    bank: &AudioBankRef,
    id: usize,
    override_label: Option<&str>,
) -> Result<Option<ResolvedAudioHeader>> {
    let reader = vfs.open_umd_reader(&bank.umd_path)?;
    if bank.is_afs {
        let mut afs = AfsReader::open(reader)?;
        if id >= afs.len() {
            return Ok(None);
        }
        let label = override_label
            .map(str::to_string)
            .or_else(|| afs.entries()[id].name.clone())
            .unwrap_or_else(|| format!("track_{id:05}"));
        let prefix = afs.read_entry_prefix(id, 2048)?;
        let info = inspect_audio(&prefix)?;
        Ok(Some(ResolvedAudioHeader {
            bank_path: bank.umd_path.clone(),
            track_label: label,
            info,
        }))
    } else {
        let mut awb = AwbReader::open(reader)?;
        let entry_idx = resolve_awb_index(&awb, id);
        let Some(entry_idx) = entry_idx else {
            return Ok(None);
        };
        let cue_id = awb.entries()[entry_idx].cue_id;
        let label = override_label
            .map(str::to_string)
            .unwrap_or_else(|| format!("cue_{cue_id:05}"));
        let prefix = awb.read_entry_prefix(entry_idx, 2048)?;
        let info = inspect_audio(&prefix)?;
        Ok(Some(ResolvedAudioHeader {
            bank_path: bank.umd_path.clone(),
            track_label: label,
            info,
        }))
    }
}

fn decode_bank_entry(
    vfs: &MountedVfs,
    bank: &AudioBankRef,
    id: usize,
    override_label: Option<&str>,
) -> Result<Option<ResolvedAudioTrack>> {
    let reader = vfs.open_umd_reader(&bank.umd_path)?;
    if bank.is_afs {
        let mut afs = AfsReader::open(reader)?;
        if id >= afs.len() {
            return Ok(None);
        }
        let label = override_label
            .map(str::to_string)
            .or_else(|| afs.entries()[id].name.clone())
            .unwrap_or_else(|| format!("track_{id:05}"));
        let raw = afs.read_entry(id)?;
        let decoded = decode_audio(&raw)?;
        Ok(Some(ResolvedAudioTrack {
            bank_path: bank.umd_path.clone(),
            track_label: label,
            decoded,
        }))
    } else {
        let mut awb = AwbReader::open(reader)?;
        let entry_idx = resolve_awb_index(&awb, id);
        let Some(entry_idx) = entry_idx else {
            return Ok(None);
        };
        let cue_id = awb.entries()[entry_idx].cue_id;
        let label = override_label
            .map(str::to_string)
            .unwrap_or_else(|| format!("cue_{cue_id:05}"));
        let raw = awb.read_entry(entry_idx)?;
        let decoded = decode_audio(&raw)?;
        Ok(Some(ResolvedAudioTrack {
            bank_path: bank.umd_path.clone(),
            track_label: label,
            decoded,
        }))
    }
}

fn resolve_awb_index<R: std::io::Read + std::io::Seek>(
    awb: &AwbReader<R>,
    id: usize,
) -> Option<usize> {
    if id < awb.len() && awb.entries()[id].cue_id as usize == id {
        return Some(id);
    }
    if let Some(found) = awb.entries().iter().position(|e| e.cue_id as usize == id) {
        return Some(found);
    }
    if id < awb.len() {
        Some(id)
    } else {
        None
    }
}

/// Infers the ordered `live2d_texture` indices for a standalone `.moc` filename when previewing
/// models outside of a script's explicit `OP 1500 subcmd 2` binding (e.g. Asset Explorer).
pub fn infer_live2d_textures_for_model(
    model_name: &str,
    textures: &[SeekmapEntry],
    expected_count: usize,
) -> Vec<usize> {
    let low = model_name.to_ascii_lowercase();
    let stem = low
        .strip_suffix(".moc.gz")
        .or_else(|| low.strip_suffix(".moc"))
        .unwrap_or(&low);

    // Special prefixes observed in Oreimo 2 Disc 2 (`manami_dai*`, `saori_ojousama`).
    let (char_prefix, outfit) = if let Some(rest) = stem.strip_prefix("manami_dai") {
        ("manami_dai", rest.trim_start_matches('_'))
    } else if stem == "saori_ojousama" {
        ("ojousama", "ojousama")
    } else if let Some((c, o)) = stem.split_once('_') {
        (c, o)
    } else {
        (stem, "")
    };

    let tex_stems: Vec<(usize, String)> = textures
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let n = e.name.to_ascii_lowercase();
            let s = n
                .strip_suffix(".gim.gz")
                .or_else(|| n.strip_suffix(".gim"))
                .unwrap_or(&n)
                .to_string();
            (i, s)
        })
        .collect();

    let mut chosen: Vec<usize> = Vec::new();

    // 1. Collect numbered base sheets (`<prefix>_texture_00`, `_01`, `_02`, ...)
    let base_prefix = format!("{char_prefix}_texture_");
    for (idx, ts) in &tex_stems {
        if let Some(tail) = ts.strip_prefix(&base_prefix) {
            if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) && !chosen.contains(idx)
            {
                chosen.push(*idx);
            }
        }
    }

    // 2. Collect outfit sheets matching exact outfit or `<outfit>_01`/`<outfit>_02`
    let fallback_char = char_prefix.split('_').next().unwrap_or(char_prefix);
    let mut outfit_candidates: Vec<String> = Vec::new();
    if !outfit.is_empty() {
        outfit_candidates.push(outfit.to_string());
        if let Some((head, _)) = outfit.rsplit_once('_') {
            outfit_candidates.push(head.to_string());
        }
        if outfit == "yamineko" {
            outfit_candidates.push("gothic".to_string());
        }
    } else if char_prefix == "manami_dai" {
        outfit_candidates.push("dai_meganenashi".to_string());
    }

    for cand in &outfit_candidates {
        let exact_a = format!("{char_prefix}_texture_{cand}");
        let exact_b = format!("{fallback_char}_texture_{cand}");
        let pref_a = format!("{exact_a}_");
        let pref_b = format!("{exact_b}_");
        let before = chosen.len();
        for (idx, ts) in &tex_stems {
            if (ts == &exact_a
                || ts == &exact_b
                || (ts.starts_with(&pref_a)
                    && ts[pref_a.len()..].bytes().all(|b| b.is_ascii_digit()))
                || (ts.starts_with(&pref_b)
                    && ts[pref_b.len()..].bytes().all(|b| b.is_ascii_digit())))
                && !chosen.contains(idx)
            {
                chosen.push(*idx);
            }
        }
        if chosen.len() > before {
            break;
        }
    }

    // 3. Fallback: fill remaining texture slots from matching character prefix if needed.
    if chosen.len() < expected_count {
        let fb_prefix = format!("{fallback_char}_texture_");
        for (idx, ts) in &tex_stems {
            if ts.starts_with(&fb_prefix) && !chosen.contains(idx) {
                chosen.push(*idx);
                if chosen.len() >= expected_count {
                    break;
                }
            }
        }
    }

    chosen
}

fn extract_mp_bundle_prefix(path: &str) -> Option<(String, String, Option<String>)> {
    let segs: Vec<&str> = path.split('/').collect();
    for (idx, seg) in segs.iter().enumerate() {
        let up = seg.to_ascii_uppercase();
        if up.starts_with("MP_") && up.ends_with(".DAT") {
            let prefix = segs[..=idx].join("/");
            let bundle_name = seg
                .strip_suffix(".dat")
                .or_else(|| seg.strip_suffix(".DAT"))
                .unwrap_or(seg)
                .to_string();
            let script_stem = if segs
                .first()
                .is_some_and(|s| s.eq_ignore_ascii_case("script.dat"))
            {
                segs.get(1).map(|s| {
                    s.strip_suffix(".dat")
                        .or_else(|| s.strip_suffix(".DAT"))
                        .unwrap_or(s)
                        .to_string()
                })
            } else {
                None
            };
            return Some((prefix, bundle_name, script_stem));
        }
    }
    None
}
