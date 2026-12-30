use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use ogw_audio::{AcbCueTable, AfsEntry, AudioInfo, AwbEntry, DecodedAudio};
use ogw_gfx::{DecodedGim, FontGfAtlasSet};
use ogw_live2d::{HitMask, MocModel, MotionClip};
use ogw_motionportrait::{
    AimScene, Fgeo2Geometry, FmdlModel, FmotClip, FsklSkeleton, MotionPortraitInstance,
    MpEmotionTable, RigManifest, UnionActorActionTable,
};
use ogw_vfs::{CpkArchive, CpkEntry, EngineGeneration, FontGfArchive, MountedVfs, SeekmapEntry};

use crate::fingerprint::Result;
use crate::portrait::SpriteSheetLayout;

mod audio_tables;
mod phyre3d;
mod portraits;
mod textures;

#[cfg(test)]
mod tests;

pub use phyre3d::{Gen3PhyreModelBundle, Gen3PhyreMotionBundle, Gen3PhyrePart, Gen3PhyrePartRole};
pub use portraits::{
    build_ano_portrait_asset, build_sup_portrait_asset, infer_live2d_textures_for_model,
};
#[allow(unused_imports)]
pub(crate) use textures::{crop_padded_512_right_black_bar, crop_padded_512_top_layer};
pub use textures::{
    decode_gim_bundle_with_layout, decode_gim_or_bundle, decode_gim_or_png, is_png,
};

/// Indexed Gen 1.0 (*Suzumiya Haruhi no Yakusoku*) MotionPortrait v1 rig under
/// `data/mp_<char>/<variant>/` paired with its `Common_*/` grayscale TGA depth maps and eye layers.
#[derive(Debug, Clone)]
pub struct MpV1RigIndex {
    pub character: String,
    pub variant: String,
    pub mpb_path: String,
    pub face_gim_path: Option<String>,
    pub hair_gim_path: Option<String>,
    pub lip_gim_path: Option<String>,
    pub facez_tga_path: Option<String>,
    pub hairz_tga_path: Option<String>,
    pub common_gim_paths: Vec<(String, String)>,
}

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

pub(super) enum CachedBankKind {
    Afs(Vec<AfsEntry>),
    Awb {
        entries: Vec<AwbEntry>,
        cue_to_idx: HashMap<u32, usize>,
    },
}

pub(super) struct CachedBankIndex {
    pub(super) kind: CachedBankKind,
}

/// Decoded visual asset resolved from the seekmap or resident `first.dat` archive.
#[derive(Debug, Clone)]
pub struct ResolvedGimAsset {
    pub path: String,
    pub layers: Arc<Vec<DecodedGim>>,
}

/// Decoded character portrait bundle, including optional layered expression-sheet metadata.
#[derive(Debug, Clone)]
pub struct ResolvedPortraitAsset {
    pub path: String,
    pub layers: Arc<Vec<DecodedGim>>,
    pub layout: Option<Arc<SpriteSheetLayout>>,
    /// Original native PSP pixel size `[width, height]` when a standalone loose PNG overrides a portrait.
    pub logical_size: Option<[u32; 2]>,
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
pub(super) struct AudioBankRef {
    pub(super) umd_path: String,
    pub(super) is_afs: bool,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub(super) struct AssetCacheKey {
    pub(super) container: String,
    pub(super) index: usize,
}

/// Resolves script asset IDs (backgrounds, CGs, cut-ins, effects, character portraits,
/// Tsukkomi cut-ins, UI atlases, BGM, SE, voice tracks, Gen 1.0 loose files, and Gen 2.0b
/// `.funi` Union 3D rigs) across Gen 1.0 / 1.1 / 2.0 / 2.0b / 2.1 discs.
pub struct SceneAssetResolver {
    pub(super) generation: EngineGeneration,
    pub(super) containers: HashMap<String, Vec<SeekmapEntry>>,
    pub(super) live2d_models: Vec<SeekmapEntry>,
    pub(super) live2d_motions: Vec<SeekmapEntry>,
    pub(super) live2d_textures: Vec<SeekmapEntry>,
    pub(super) hit_masks: Vec<SeekmapEntry>,
    pub(super) mp_bundles: Vec<MpBundleIndex>,
    pub(super) mp_v1_rigs: Vec<MpV1RigIndex>,
    pub(super) funi_entries: Vec<SeekmapEntry>,
    pub(super) funi_by_stem: HashMap<String, SeekmapEntry>,
    pub(super) union_csv_entries: Vec<SeekmapEntry>,
    pub(super) union_actions_loaded: bool,
    pub(super) union_actions: UnionActorActionTable,
    pub(super) seekmap_gim_by_stem: HashMap<String, SeekmapEntry>,
    pub(super) loose_gim_by_stem: HashMap<String, String>,
    pub(super) loose_bgm_by_stem: HashMap<String, String>,
    pub(super) loose_se_by_stem: HashMap<String, String>,
    pub(super) loose_voice_by_stem: HashMap<String, String>,
    pub(super) loose_btd_by_stem: HashMap<String, String>,
    pub(super) loose_map_by_stem: HashMap<String, String>,
    pub(super) aim_manifest: Option<Arc<RigManifest>>,
    pub(super) amm_manifest: Option<Arc<RigManifest>>,
    pub(super) act_manifest: Option<Arc<RigManifest>>,
    pub(super) card_manifest: Option<Arc<RigManifest>>,
    pub(super) mp_emotion_table: Option<Arc<MpEmotionTable>>,
    pub(super) fskl_by_stem: HashMap<String, SeekmapEntry>,
    pub(super) fmdl_by_stem: HashMap<String, SeekmapEntry>,
    pub(super) fgeo2_by_stem: HashMap<String, SeekmapEntry>,
    pub(super) fmot_by_stem: HashMap<String, SeekmapEntry>,
    pub(super) aim_by_stem: HashMap<String, SeekmapEntry>,
    pub(super) rig_gim_by_stem: HashMap<String, SeekmapEntry>,
    pub(super) first_dat_sharing_names: Vec<String>,
    pub(super) first_dat_systemse_names: Vec<String>,
    pub(super) bgm_bank_primary: Option<AudioBankRef>,
    pub(super) bgm_bank_secondary: Option<AudioBankRef>,
    pub(super) gen3_comment_bank: Option<AudioBankRef>,
    pub(super) se_bank: Option<AudioBankRef>,
    pub(super) voice_bank: Option<AudioBankRef>,
    pub(super) gen3_model_bundles: HashMap<String, SeekmapEntry>,
    pub(super) gen3_stage_bundles: HashMap<String, SeekmapEntry>,
    pub(super) gen3_motion_bundles: HashMap<String, SeekmapEntry>,
    pub(super) gen3_script_dat_by_stem: HashMap<String, SeekmapEntry>,
    pub(super) gen3_model_cache: HashMap<String, Arc<Gen3PhyreModelBundle>>,
    pub(super) gen3_stage_cache: HashMap<String, Arc<Gen3PhyreModelBundle>>,
    pub(super) gen3_motion_cache: HashMap<String, Arc<Gen3PhyreMotionBundle>>,
    pub(super) gen3_se_bank_cache: HashMap<String, Vec<(String, Vec<u8>)>>,
    pub(super) gen3_font_gf: Option<Arc<FontGfAtlasSet>>,
    pub(super) bank_index_cache: Mutex<HashMap<String, Arc<CachedBankIndex>>>,
    pub(super) verified_audio_headers: Mutex<HashMap<(String, u32), ResolvedAudioHeader>>,
    pub(super) cpk_index_cache: Mutex<HashMap<String, Arc<CpkArchive>>>,
    pub(super) acb_cue_cache: Mutex<HashMap<String, Arc<AcbCueTable>>>,
    pub(super) gim_cache: HashMap<AssetCacheKey, ResolvedGimAsset>,
    pub(super) portrait_bundle_cache: HashMap<usize, ResolvedPortraitAsset>,
    pub(super) loose_gim_cache: HashMap<String, ResolvedGimAsset>,
    pub(super) ui_cache: HashMap<String, Arc<DecodedGim>>,
    pub(super) live2d_model_cache: HashMap<usize, (String, Arc<MocModel>)>,
    pub(super) live2d_motion_cache: HashMap<usize, (String, Arc<MotionClip>)>,
    pub(super) live2d_texture_cache: HashMap<usize, (String, Arc<DecodedGim>)>,
    pub(super) hit_mask_cache: HashMap<usize, (String, Arc<HitMask>)>,
    pub(super) fskl_cache: HashMap<String, Arc<FsklSkeleton>>,
    pub(super) fmdl_cache: HashMap<String, Arc<FmdlModel>>,
    pub(super) fgeo2_cache: HashMap<String, Arc<Fgeo2Geometry>>,
    pub(super) fmot_cache: HashMap<String, Arc<FmotClip>>,
    pub(super) aim_cache: HashMap<String, Arc<AimScene>>,
    pub(super) rig_gim_cache: HashMap<String, Arc<DecodedGim>>,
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
        let mut funi_entries: Vec<SeekmapEntry> = Vec::new();
        let mut funi_by_stem: HashMap<String, SeekmapEntry> = HashMap::new();
        let mut union_csv_entries: Vec<SeekmapEntry> = Vec::new();
        let mut seekmap_gim_by_stem: HashMap<String, SeekmapEntry> = HashMap::new();
        let mut gen3_model_bundles: HashMap<String, SeekmapEntry> = HashMap::new();
        let mut gen3_stage_bundles: HashMap<String, SeekmapEntry> = HashMap::new();
        let mut gen3_motion_bundles: HashMap<String, SeekmapEntry> = HashMap::new();
        let mut gen3_script_dat_by_stem: HashMap<String, SeekmapEntry> = HashMap::new();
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
                        if current_top.as_deref() == Some("model") {
                            gen3_model_bundles.insert(stripped.clone(), entry.clone());
                        } else if current_top.as_deref() == Some("stage") {
                            gen3_stage_bundles.insert(stripped.clone(), entry.clone());
                        } else if current_top.as_deref() == Some("motion") {
                            gen3_motion_bundles.insert(stripped.clone(), entry.clone());
                        } else if current_top.as_deref() == Some("script") {
                            gen3_script_dat_by_stem.insert(stripped.clone(), entry.clone());
                        }
                        current_sub = Some(stripped);
                    } else {
                        current_sub = None;
                        if let Some(ref top) = current_top {
                            containers
                                .entry(top.clone())
                                .or_default()
                                .push(entry.clone());
                            let norm = entry.name.trim_end_matches(' ').to_ascii_lowercase();
                            if let Some(stripped) = norm.strip_suffix(".dat") {
                                if top == "model" {
                                    gen3_model_bundles.insert(stripped.to_string(), entry.clone());
                                } else if top == "stage" {
                                    gen3_stage_bundles.insert(stripped.to_string(), entry.clone());
                                } else if top == "motion" {
                                    gen3_motion_bundles.insert(stripped.to_string(), entry.clone());
                                } else if top == "script" {
                                    gen3_script_dat_by_stem
                                        .insert(stripped.to_string(), entry.clone());
                                }
                            }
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

                    // Index Gen 2.0b `.funi` 3D Union rig containers and `Actor.csv` / `Scene.csv`
                    if low.ends_with(".funi") || low.ends_with(".funi.gz") {
                        let stem = low
                            .strip_suffix(".funi.gz")
                            .or_else(|| low.strip_suffix(".funi"))
                            .unwrap_or(&low)
                            .to_string();
                        funi_entries.push(entry.clone());
                        funi_by_stem
                            .entry(stem.clone())
                            .or_insert_with(|| entry.clone());
                        let path_low = entry.path.to_ascii_lowercase();
                        if let Some((parent_dir, _)) = path_low.rsplit_once('/') {
                            let parent_leaf = parent_dir
                                .rsplit('/')
                                .next()
                                .unwrap_or(parent_dir)
                                .trim_end_matches(".dat");
                            funi_by_stem
                                .entry(format!("{parent_leaf}/{stem}"))
                                .or_insert_with(|| entry.clone());
                            if stem == "union" {
                                funi_by_stem
                                    .entry(parent_leaf.to_string())
                                    .or_insert_with(|| entry.clone());
                            }
                        }
                    } else if (low == "actor.csv" || low == "scene.csv")
                        && entry.path.to_ascii_lowercase().contains("union")
                    {
                        union_csv_entries.push(entry.clone());
                    }
                    if low.ends_with(".gim") || low.ends_with(".gim.gz") {
                        let stem = low
                            .strip_suffix(".gim.gz")
                            .or_else(|| low.strip_suffix(".gim"))
                            .unwrap_or(&low)
                            .to_string();
                        seekmap_gim_by_stem
                            .entry(stem)
                            .or_insert_with(|| entry.clone());
                    }
                }
            }
        }
        let mp_bundles: Vec<MpBundleIndex> = mp_bundle_map.into_values().collect();

        // Index Gen 1.0 loose-filesystem UMD assets (`data/bg/`, `data/bu/`, `data/obj/`,
        // `data/mp/`, `data/map/`, `data/mp_*/`, `sound/bgm/`, `sound/se/`, `sound/voice/`).
        let mut loose_gim_by_stem: HashMap<String, String> = HashMap::new();
        let mut loose_bgm_by_stem: HashMap<String, String> = HashMap::new();
        let mut loose_se_by_stem: HashMap<String, String> = HashMap::new();
        let mut loose_voice_by_stem: HashMap<String, String> = HashMap::new();
        let mut loose_btd_by_stem: HashMap<String, String> = HashMap::new();
        let mut loose_map_by_stem: HashMap<String, String> = HashMap::new();
        let mut mp_v1_rigs: Vec<MpV1RigIndex> = Vec::new();

        if vfs.features().is_loose_filesystem {
            // Collect MotionPortrait v1 Common directories & character variant folders
            #[derive(Default)]
            struct CommonDirFiles {
                facez: Option<String>,
                hairz: Option<String>,
                gims: Vec<(String, String)>,
            }
            #[derive(Default)]
            struct VariantDirFiles {
                character: String,
                variant: String,
                mpb: Option<String>,
                face_gim: Option<String>,
                hair_gim: Option<String>,
                lip_gim: Option<String>,
            }
            let mut mp_commons: BTreeMap<String, CommonDirFiles> = BTreeMap::new();
            let mut mp_variants: BTreeMap<String, VariantDirFiles> = BTreeMap::new();

            for f in vfs.umd().list_files() {
                let Some(rel) = strip_usrdir_prefix(&f.path) else {
                    continue;
                };
                let rel_low = rel.to_ascii_lowercase();
                let fname = rel_low.rsplit('/').next().unwrap_or(&rel_low);
                if fname.starts_with('.') {
                    continue;
                }

                if rel_low.ends_with(".gim") {
                    let stem = fname.strip_suffix(".gim").unwrap_or(fname).to_string();
                    loose_gim_by_stem.insert(rel_low.clone(), rel.clone());
                    if let Some(sub) = rel_low.strip_prefix("data/") {
                        let sub_stem = sub.strip_suffix(".gim").unwrap_or(sub).to_string();
                        loose_gim_by_stem.insert(sub_stem, rel.clone());
                    }
                    // Prefer data/bg, data/bu, data/obj over mp_* when indexing bare stems
                    if !rel_low.starts_with("data/mp_") {
                        loose_gim_by_stem.entry(stem).or_insert_with(|| rel.clone());
                    }
                } else if rel_low.starts_with("sound/bgm/") && rel_low.ends_with(".adx") {
                    let stem = fname.strip_suffix(".adx").unwrap_or(fname).to_string();
                    loose_bgm_by_stem.insert(rel_low.clone(), rel.clone());
                    loose_bgm_by_stem.insert(fname.to_string(), rel.clone());
                    loose_bgm_by_stem.insert(stem, rel.clone());
                } else if rel_low.starts_with("sound/se/") && rel_low.ends_with(".adx") {
                    let stem = fname.strip_suffix(".adx").unwrap_or(fname).to_string();
                    loose_se_by_stem.insert(rel_low.clone(), rel.clone());
                    loose_se_by_stem.insert(fname.to_string(), rel.clone());
                    loose_se_by_stem.entry(stem).or_insert_with(|| rel.clone());
                } else if rel_low.starts_with("sound/voice/")
                    && (rel_low.ends_with(".dat") || rel_low.ends_with(".ahx"))
                {
                    let stem = fname
                        .strip_suffix(".dat")
                        .or_else(|| fname.strip_suffix(".ahx"))
                        .unwrap_or(fname)
                        .to_string();
                    loose_voice_by_stem.insert(rel_low.clone(), rel.clone());
                    loose_voice_by_stem.insert(fname.to_string(), rel.clone());
                    loose_voice_by_stem.insert(stem, rel.clone());
                } else if rel_low.starts_with("data/mp/") && rel_low.ends_with(".btd") {
                    let stem = fname.strip_suffix(".btd").unwrap_or(fname).to_string();
                    loose_btd_by_stem.insert(rel_low.clone(), rel.clone());
                    loose_btd_by_stem.insert(fname.to_string(), rel.clone());
                    loose_btd_by_stem.insert(stem, rel.clone());
                } else if rel_low.starts_with("data/map/") && rel_low.ends_with(".bin") {
                    let stem = fname.strip_suffix(".bin").unwrap_or(fname).to_string();
                    loose_map_by_stem.insert(rel_low.clone(), rel.clone());
                    loose_map_by_stem.insert(fname.to_string(), rel.clone());
                    loose_map_by_stem.insert(stem, rel.clone());
                }

                // Index `data/mp_<char>/<Common_*|variant>/*`
                if let Some(after_mp) = rel_low.strip_prefix("data/mp_") {
                    let parts: Vec<&str> = after_mp.split('/').collect();
                    if parts.len() == 3 {
                        let char_name = parts[0];
                        let subdir = parts[1];
                        let leaf = parts[2];
                        if subdir.starts_with("common") {
                            let ckey = format!("{char_name}/{subdir}");
                            let c = mp_commons.entry(ckey).or_default();
                            if leaf == "facez.tga" {
                                c.facez = Some(rel.clone());
                            } else if leaf == "hairz.tga" {
                                c.hairz = Some(rel.clone());
                            } else if leaf.ends_with(".gim") {
                                c.gims.push((leaf.to_string(), rel.clone()));
                            }
                        } else {
                            let vkey = format!("{char_name}/{subdir}");
                            let v = mp_variants.entry(vkey).or_insert_with(|| VariantDirFiles {
                                character: char_name.to_string(),
                                variant: subdir.to_string(),
                                ..Default::default()
                            });
                            if leaf.ends_with(".mpb") {
                                v.mpb = Some(rel.clone());
                            } else if leaf == "face.gim" {
                                v.face_gim = Some(rel.clone());
                            } else if leaf == "hair.gim" {
                                v.hair_gim = Some(rel.clone());
                            } else if leaf.contains("lip") && leaf.ends_with(".gim") {
                                v.lip_gim = Some(rel.clone());
                            }
                        }
                    }
                }
            }

            for v in mp_variants.into_values() {
                let Some(mpb_path) = v.mpb else {
                    continue;
                };
                // Pick Common_0 (or first available Common_* for this character)
                let common = mp_commons
                    .get(&format!("{}/common_0", v.character))
                    .or_else(|| {
                        mp_commons
                            .iter()
                            .find(|(k, _)| k.starts_with(&format!("{}/", v.character)))
                            .map(|(_, val)| val)
                    });
                mp_v1_rigs.push(MpV1RigIndex {
                    character: v.character,
                    variant: v.variant,
                    mpb_path,
                    face_gim_path: v.face_gim,
                    hair_gim_path: v.hair_gim,
                    lip_gim_path: v.lip_gim,
                    facez_tga_path: common.and_then(|c| c.facez.clone()),
                    hairz_tga_path: common.and_then(|c| c.hairz.clone()),
                    common_gim_paths: common.map(|c| c.gims.clone()).unwrap_or_default(),
                });
            }
        }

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
        let mut gen3_comment_bank = None;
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
                "comment.awb" => {
                    gen3_comment_bank = Some(AudioBankRef {
                        umd_path: f.path.clone(),
                        is_afs: false,
                    });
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
            generation: vfs.features().generation,
            containers,
            live2d_models,
            live2d_motions,
            live2d_textures,
            hit_masks,
            mp_bundles,
            mp_v1_rigs,
            funi_entries,
            funi_by_stem,
            union_csv_entries,
            union_actions_loaded: false,
            union_actions: UnionActorActionTable::default(),
            seekmap_gim_by_stem,
            loose_gim_by_stem,
            loose_bgm_by_stem,
            loose_se_by_stem,
            loose_voice_by_stem,
            loose_btd_by_stem,
            loose_map_by_stem,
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
            gen3_comment_bank,
            se_bank,
            voice_bank,
            gen3_model_bundles,
            gen3_stage_bundles,
            gen3_motion_bundles,
            gen3_script_dat_by_stem,
            gen3_model_cache: HashMap::new(),
            gen3_stage_cache: HashMap::new(),
            gen3_motion_cache: HashMap::new(),
            gen3_se_bank_cache: HashMap::new(),
            gen3_font_gf: None,
            bank_index_cache: Mutex::new(HashMap::new()),
            verified_audio_headers: Mutex::new(HashMap::new()),
            cpk_index_cache: Mutex::new(HashMap::new()),
            acb_cue_cache: Mutex::new(HashMap::new()),
            gim_cache: HashMap::new(),
            portrait_bundle_cache: HashMap::new(),
            loose_gim_cache: HashMap::new(),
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

    /// Indexed Gen 1.0 (*Yakusoku*) MotionPortrait v1 `.mpb` rigs under `data/mp_*/`.
    pub fn mp_v1_rigs(&self) -> &[MpV1RigIndex] {
        &self.mp_v1_rigs
    }

    /// Deduplicated, sorted `(stem, rel_path)` pairs for indexed Gen 1.0 `data/mp/*.btd` tables.
    pub(crate) fn loose_btd_paths(&self) -> Vec<(String, String)> {
        let mut by_path: BTreeMap<String, String> = BTreeMap::new();
        for rel_path in self.loose_btd_by_stem.values() {
            let leaf = rel_path.rsplit('/').next().unwrap_or(rel_path);
            let stem = leaf
                .strip_suffix(".btd")
                .or_else(|| leaf.strip_suffix(".BTD"))
                .unwrap_or(leaf)
                .to_ascii_lowercase();
            by_path.entry(rel_path.clone()).or_insert(stem);
        }
        by_path
            .into_iter()
            .map(|(path, stem)| (stem, path))
            .collect()
    }

    /// Indexed Gen 2.0b (*Tsuisou*) `.funi` 3D Union rig containers.
    pub fn funi_entries(&self) -> &[SeekmapEntry] {
        &self.funi_entries
    }

    /// Indexed Gen 2.0b `Actor.csv` and `Scene.csv` declarative Union binding tables.
    pub fn union_csv_entries(&self) -> &[SeekmapEntry] {
        &self.union_csv_entries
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

    /// Returns the number of indexed leaf entries in a normalized container (e.g. `"image_bg"`).
    pub fn container_len(&self, container: &str) -> usize {
        self.containers
            .get(&container.to_ascii_lowercase())
            .map_or(0, Vec::len)
    }

    /// Returns the seekmap entry name for a Gen 3.0 container index without decoding the texture.
    pub fn gen3_container_entry_name(&self, container: &str, index: usize) -> Option<&str> {
        let key = container
            .trim()
            .trim_end_matches(".dat")
            .to_ascii_lowercase();
        self.containers
            .get(&key)
            .and_then(|c| c.get(index))
            .map(|e| e.name.as_str())
    }

    /// Finds the 0-based index of a Gen 3.0 container entry matching a saved seekmap path
    /// or filename (case-insensitive).
    pub fn gen3_container_entry_index_by_path(
        &self,
        container: &str,
        path_or_name: &str,
    ) -> Option<usize> {
        let key = container
            .trim()
            .trim_end_matches(".dat")
            .to_ascii_lowercase();
        let needle = path_or_name.trim();
        if needle.is_empty() {
            return None;
        }
        let needle_file = needle.rsplit('/').next().unwrap_or(needle);
        let entries = self.containers.get(&key)?;
        entries
            .iter()
            .position(|e| e.path.eq_ignore_ascii_case(needle))
            .or_else(|| {
                entries
                    .iter()
                    .position(|e| e.name.eq_ignore_ascii_case(needle_file))
            })
    }

    /// Loads (and caches) `PS3_GAME/USRDIR/FONT.GF` (or `PSP_GAME/USRDIR/Font.gf`) into a [`FontGfAtlasSet`].
    pub fn load_gen3_font_gf(
        &mut self,
        vfs: &mut MountedVfs,
    ) -> Result<Option<Arc<FontGfAtlasSet>>> {
        if let Some(ref cached) = self.gen3_font_gf {
            return Ok(Some(Arc::clone(cached)));
        }
        let paths = [
            "PS3_GAME/USRDIR/FONT.GF",
            "PS3_GAME/USRDIR/font.gf",
            "PSP_GAME/USRDIR/Font.gf",
        ];
        for path in paths {
            if vfs.umd().exists(path) {
                let raw = vfs.umd_mut().read_file(path)?;
                let archive = FontGfArchive::parse(&raw)?;
                let set = Arc::new(FontGfAtlasSet::from_archive(&archive)?);
                self.gen3_font_gf = Some(Arc::clone(&set));
                return Ok(Some(set));
            }
        }
        Ok(None)
    }

    /// Lists available resident UI atlas names inside `first.dat/image_sharing`.
    pub fn ui_atlas_names(&self) -> &[String] {
        &self.first_dat_sharing_names
    }

    /// Clears all decoded texture caches so toggled loose `.png` overrides take effect immediately.
    pub fn clear_texture_caches(&mut self) {
        self.gim_cache.clear();
        self.portrait_bundle_cache.clear();
        self.loose_gim_cache.clear();
        self.ui_cache.clear();
        self.live2d_texture_cache.clear();
        self.rig_gim_cache.clear();
        self.gen3_model_cache.clear();
        self.gen3_stage_cache.clear();
    }

    /// Returns a cached parsed [`CpkArchive`] TOC index, reusing `MountedVfs`'s mounted index
    /// when available or opening only the header/table chunks via `CpkArchive::open_from_umd`.
    pub(crate) fn open_cached_cpk(
        &self,
        vfs: &mut MountedVfs,
        cpk_path: &str,
    ) -> Result<Option<Arc<CpkArchive>>> {
        let key = cpk_path.replace('\\', "/").to_ascii_lowercase();
        if let Ok(guard) = self.cpk_index_cache.lock() {
            if let Some(cached) = guard.get(&key) {
                return Ok(Some(Arc::clone(cached)));
            }
        }
        let archive = if let Some(mounted) = vfs.cpk_archive(cpk_path) {
            Arc::new(mounted.clone())
        } else if vfs.umd().exists(cpk_path) {
            Arc::new(CpkArchive::open_from_umd(vfs.umd_mut(), cpk_path)?)
        } else {
            return Ok(None);
        };
        if let Ok(mut guard) = self.cpk_index_cache.lock() {
            guard.insert(key, Arc::clone(&archive));
        }
        Ok(Some(archive))
    }

    /// Streams and decompresses a single CPK entry via range read without loading the archive into RAM.
    pub(crate) fn read_cpk_entry_decompressed(
        &self,
        vfs: &mut MountedVfs,
        cpk: &CpkArchive,
        cpk_path: &str,
        entry: &CpkEntry,
    ) -> Result<Vec<u8>> {
        if cpk.umd_path().is_some() {
            Ok(cpk.read_entry_decompressed_from_umd(vfs.umd_mut(), entry)?)
        } else {
            let mut reader = vfs.open_umd_reader(cpk_path)?;
            Ok(cpk.read_entry_decompressed_from_reader(&mut reader, entry)?)
        }
    }

    pub fn generation(&self) -> EngineGeneration {
        self.generation
    }
}

fn strip_usrdir_prefix(umd_path: &str) -> Option<String> {
    let norm = umd_path.replace('\\', "/");
    let low = norm.to_ascii_lowercase();
    low.find("psp_game/usrdir/")
        .map(|idx| norm[idx + "psp_game/usrdir/".len()..].to_string())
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
