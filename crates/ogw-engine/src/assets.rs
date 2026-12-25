use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};

use ogw_audio::{
    decode_audio, decode_yakusoku_voice_dat, inspect_audio, is_yakusoku_voice_dat,
    parse_yakusoku_voice_dat, AcbCueTable, AfsEntry, AfsReader, AudioInfo, AwbEntry, AwbReader,
    DecodedAudio, VolEnvelope,
};
use ogw_gfx::{
    decode_gim, decode_phyre_anim, decode_phyre_mesh, decode_phyre_texture_as_gim, decode_psp_tex,
    is_phyre, is_phyre_anim, is_phyre_mesh, BustUpBundle, DecodedGim, DecodedPspTex,
    FontGfAtlasSet, GimPixelFormat, PhyreAnimationSet, PhyreMesh, SbdStrip, SupSprite, GIM_MAGIC,
};
use ogw_live2d::{HitMask, LbdBundle, MocModel, MotionClip};
use ogw_motionportrait::{
    AimScene, Fgeo2Geometry, FmdlModel, FmotClip, FsklSkeleton, FuniArchive, FuniEntryKind,
    GmoFile, ItomFaceData, MotionPortraitInstance, MpBundleAssets, MpChangeList, MpEmotionTable,
    MpExpressionPreset, RigManifest, RigPart, UnionActorActionTable, ZmapDepthGrid,
};
use ogw_script::{AnoUvEntry, AnoUvTable, BtdTopicTable, LayerSlot, SeList, YakusokuMapTable};
use ogw_vfs::{
    maybe_gunzip, CpkArchive, EngineGeneration, FontGfArchive, GpdaArchive, MountedVfs,
    SeekmapEntry, TarArchive,
};

use crate::fingerprint::{EngineError, Result};
use crate::portrait::{ExpressionFrameLayers, SpriteSheetLayout};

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

/// Attachment role inferred for one `.dae.phyre` mesh inside a Gen 3.0 model/stage bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gen3PhyrePartRole {
    Body,
    Hair,
    Face,
    /// Accessory mesh encoding its attachment bone after `+` (e.g. `+head_top`, `+head`, `+palm_r`).
    Accessory {
        attach_bone: String,
    },
    Stage,
    Other,
}

/// Decoded Gen 3.0 `.dae.phyre` part with per-segment texture bindings aligned with `mesh.submeshes`.
#[derive(Debug, Clone)]
pub struct Gen3PhyrePart {
    pub mesh_name: String,
    pub role: Gen3PhyrePartRole,
    pub mesh: Arc<PhyreMesh>,
    /// Resolved GPU texture key for each `PMeshSegment` (`segment_textures[i]` matches `mesh.submeshes[i]`).
    pub segment_textures: Vec<Option<String>>,
    /// Best fallback texture key for legacy single-texture callers.
    pub default_texture_key: Option<String>,
}

/// Decoded Gen 3.0 PS3 PhyreEngine 3D character or stage bundle (`model.dat` / `stage.dat`).
#[derive(Debug, Clone)]
pub struct Gen3PhyreModelBundle {
    pub bundle_name: String,
    /// Decoded `(mesh_entry_name, PhyreMesh, matched_texture_key)` triples in draw order (filtered).
    pub meshes: Vec<(String, Arc<PhyreMesh>, Option<String>)>,
    /// Filtered parts with exact per-segment texture bindings and attachment roles.
    pub parts: Vec<Gen3PhyrePart>,
    /// All decoded `.dds.phyre` textures from the bundle keyed by unique GPU texture ID.
    pub textures: HashMap<String, Arc<DecodedGim>>,
}

/// Decoded Gen 3.0 `.ags.phyre` animation bundle (`RESOURCE.DAT/motion.dat/<bundle>.dat`).
#[derive(Debug, Clone)]
pub struct Gen3PhyreMotionBundle {
    pub bundle_name: String,
    pub body_anim: Option<Arc<PhyreAnimationSet>>,
    pub hair_anim: Option<Arc<PhyreAnimationSet>>,
    pub face_anim: Option<Arc<PhyreAnimationSet>>,
}

enum CachedBankKind {
    Afs(Vec<AfsEntry>),
    Awb {
        entries: Vec<AwbEntry>,
        cue_to_idx: HashMap<u32, usize>,
    },
}

struct CachedBankIndex {
    kind: CachedBankKind,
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
/// Tsukkomi cut-ins, UI atlases, BGM, SE, voice tracks, Gen 1.0 loose files, and Gen 2.0b
/// `.funi` Union 3D rigs) across Gen 1.0 / 1.1 / 2.0 / 2.0b / 2.1 discs.
pub struct SceneAssetResolver {
    generation: EngineGeneration,
    containers: HashMap<String, Vec<SeekmapEntry>>,
    live2d_models: Vec<SeekmapEntry>,
    live2d_motions: Vec<SeekmapEntry>,
    live2d_textures: Vec<SeekmapEntry>,
    hit_masks: Vec<SeekmapEntry>,
    mp_bundles: Vec<MpBundleIndex>,
    mp_v1_rigs: Vec<MpV1RigIndex>,
    funi_entries: Vec<SeekmapEntry>,
    funi_by_stem: HashMap<String, SeekmapEntry>,
    union_csv_entries: Vec<SeekmapEntry>,
    union_actions_loaded: bool,
    union_actions: UnionActorActionTable,
    seekmap_gim_by_stem: HashMap<String, SeekmapEntry>,
    loose_gim_by_stem: HashMap<String, String>,
    loose_bgm_by_stem: HashMap<String, String>,
    loose_se_by_stem: HashMap<String, String>,
    loose_voice_by_stem: HashMap<String, String>,
    loose_btd_by_stem: HashMap<String, String>,
    loose_map_by_stem: HashMap<String, String>,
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
    gen3_comment_bank: Option<AudioBankRef>,
    se_bank: Option<AudioBankRef>,
    voice_bank: Option<AudioBankRef>,
    gen3_model_bundles: HashMap<String, SeekmapEntry>,
    gen3_stage_bundles: HashMap<String, SeekmapEntry>,
    gen3_motion_bundles: HashMap<String, SeekmapEntry>,
    gen3_script_dat_by_stem: HashMap<String, SeekmapEntry>,
    gen3_model_cache: HashMap<String, Arc<Gen3PhyreModelBundle>>,
    gen3_stage_cache: HashMap<String, Arc<Gen3PhyreModelBundle>>,
    gen3_motion_cache: HashMap<String, Arc<Gen3PhyreMotionBundle>>,
    gen3_se_bank_cache: HashMap<String, Vec<(String, Vec<u8>)>>,
    gen3_font_gf: Option<Arc<FontGfAtlasSet>>,
    bank_index_cache: Mutex<HashMap<String, Arc<CachedBankIndex>>>,
    verified_audio_headers: Mutex<HashMap<(String, u32), ResolvedAudioHeader>>,
    gim_cache: HashMap<AssetCacheKey, ResolvedGimAsset>,
    portrait_bundle_cache: HashMap<usize, ResolvedPortraitAsset>,
    loose_gim_cache: HashMap<String, ResolvedGimAsset>,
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

    /// Indexed Gen 2.0b (*Tsuisou*) `.funi` 3D Union rig containers.
    pub fn funi_entries(&self) -> &[SeekmapEntry] {
        &self.funi_entries
    }

    /// Indexed Gen 2.0b `Actor.csv` and `Scene.csv` declarative Union binding tables.
    pub fn union_csv_entries(&self) -> &[SeekmapEntry] {
        &self.union_csv_entries
    }

    /// Resolves and caches a loose Gen 1.0 `.gim` file by relative path (`data/bg/bg001_0.gim`)
    /// or stem (`bg001_0`, `bg/bg001_0`, `cg001_0`, etc.).
    pub fn resolve_loose_gim(
        &mut self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<ResolvedGimAsset>> {
        let q = query.trim().replace('\\', "/").to_ascii_lowercase();
        if q.is_empty() {
            return Ok(None);
        }
        let q_no_ext = q.strip_suffix(".gim").unwrap_or(&q);
        let q_leaf = q_no_ext.rsplit('/').next().unwrap_or(q_no_ext);

        let found_path = self
            .loose_gim_by_stem
            .get(&q)
            .or_else(|| self.loose_gim_by_stem.get(q_no_ext))
            .or_else(|| self.loose_gim_by_stem.get(&format!("data/bg/{q_leaf}.gim")))
            .or_else(|| self.loose_gim_by_stem.get(&format!("data/bu/{q_leaf}.gim")))
            .or_else(|| {
                self.loose_gim_by_stem
                    .get(&format!("data/obj/{q_leaf}.gim"))
            })
            .or_else(|| self.loose_gim_by_stem.get(q_leaf))
            .cloned();

        let Some(usrdir_path) = found_path else {
            return Ok(None);
        };
        if let Some(cached) = self.loose_gim_cache.get(&usrdir_path) {
            return Ok(Some(cached.clone()));
        }
        let raw = vfs.read_virtual(&usrdir_path)?;
        let mut layers = decode_gim_or_bundle(&usrdir_path, &raw)?;
        if self.generation == EngineGeneration::Gen1_0
            && usrdir_path.to_ascii_lowercase().contains("/data/bg/")
        {
            for layer in &mut layers {
                if let Some(cropped) = crop_padded_512_top_layer(layer) {
                    *layer = cropped;
                }
            }
        }
        let asset = ResolvedGimAsset {
            path: usrdir_path.clone(),
            layers: Arc::new(layers),
        };
        self.loose_gim_cache.insert(usrdir_path, asset.clone());
        Ok(Some(asset))
    }

    /// Resolves a loose Gen 1.0 `.adx` BGM track path (`sound/bgm/<name>.adx`).
    fn find_loose_bgm_path(&self, query: &str) -> Option<String> {
        let q = query.trim().replace('\\', "/").to_ascii_lowercase();
        let stem = q
            .rsplit('/')
            .next()
            .unwrap_or(&q)
            .strip_suffix(".adx")
            .unwrap_or(q.rsplit('/').next().unwrap_or(&q));
        self.loose_bgm_by_stem
            .get(&q)
            .or_else(|| self.loose_bgm_by_stem.get(stem))
            .or_else(|| {
                // Yakusoku scripts sometimes reference `bgm1001` vs `bgm_1001`
                if let Some(rest) = stem.strip_prefix("bgm") {
                    let alt = if let Some(s) = rest.strip_prefix('_') {
                        format!("bgm{s}")
                    } else {
                        format!("bgm_{rest}")
                    };
                    self.loose_bgm_by_stem.get(&alt)
                } else {
                    None
                }
            })
            .cloned()
    }

    /// Inspects header metadata for a loose Gen 1.0 BGM `.adx` track.
    pub fn inspect_loose_bgm_header(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<ResolvedAudioHeader>> {
        let Some(path) = self.find_loose_bgm_path(query) else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        let info = inspect_audio(&raw)?;
        let label = path.rsplit('/').next().unwrap_or(&path).to_string();
        Ok(Some(ResolvedAudioHeader {
            bank_path: path,
            track_label: label,
            info,
        }))
    }

    /// Decodes a loose Gen 1.0 BGM `.adx` track to PCM16.
    pub fn decode_loose_bgm(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let Some(path) = self.find_loose_bgm_path(query) else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        let decoded = decode_audio(&raw)?;
        let label = path.rsplit('/').next().unwrap_or(&path).to_string();
        Ok(Some(ResolvedAudioTrack {
            bank_path: path,
            track_label: label,
            decoded,
        }))
    }

    fn find_loose_se_path(&self, query: &str) -> Option<String> {
        let q = query.trim().replace('\\', "/").to_ascii_lowercase();
        let stem = q
            .rsplit('/')
            .next()
            .unwrap_or(&q)
            .strip_suffix(".adx")
            .unwrap_or(q.rsplit('/').next().unwrap_or(&q));
        self.loose_se_by_stem
            .get(&q)
            .or_else(|| self.loose_se_by_stem.get(stem))
            .cloned()
    }

    /// Inspects header metadata for a loose Gen 1.0 SE `.adx` track.
    pub fn inspect_loose_se_header(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<ResolvedAudioHeader>> {
        let Some(path) = self.find_loose_se_path(query) else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        let info = inspect_audio(&raw)?;
        let label = path.rsplit('/').next().unwrap_or(&path).to_string();
        Ok(Some(ResolvedAudioHeader {
            bank_path: path,
            track_label: label,
            info,
        }))
    }

    /// Decodes a loose Gen 1.0 SE `.adx` track to PCM16.
    pub fn decode_loose_se(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let Some(path) = self.find_loose_se_path(query) else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        let decoded = decode_audio(&raw)?;
        let label = path.rsplit('/').next().unwrap_or(&path).to_string();
        Ok(Some(ResolvedAudioTrack {
            bank_path: path,
            track_label: label,
            decoded,
        }))
    }

    fn find_loose_voice_path(&self, query: &str) -> Option<String> {
        let q = query.trim().replace('\\', "/").to_ascii_lowercase();
        let leaf = q.rsplit('/').next().unwrap_or(&q);
        let stem = leaf
            .strip_suffix(".dat")
            .or_else(|| leaf.strip_suffix(".ahx"))
            .unwrap_or(leaf);
        self.loose_voice_by_stem
            .get(&q)
            .or_else(|| self.loose_voice_by_stem.get(leaf))
            .or_else(|| self.loose_voice_by_stem.get(stem))
            .cloned()
    }

    /// Inspects a loose Gen 1.0 voice `.dat` (60 Hz lip-sync envelope + embedded AHX) or `.ahx`.
    pub fn inspect_loose_voice_header(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<(ResolvedAudioHeader, Option<VolEnvelope>)>> {
        let Some(path) = self.find_loose_voice_path(query) else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        let label = path.rsplit('/').next().unwrap_or(&path).to_string();
        if is_yakusoku_voice_dat(&raw) {
            let parsed = parse_yakusoku_voice_dat(&raw)?;
            let info = parsed.ahx_header.to_audio_info();
            let env = parsed.to_vol_envelope();
            return Ok(Some((
                ResolvedAudioHeader {
                    bank_path: path,
                    track_label: label,
                    info,
                },
                Some(env),
            )));
        }
        let info = inspect_audio(&raw)?;
        Ok(Some((
            ResolvedAudioHeader {
                bank_path: path,
                track_label: label,
                info,
            },
            None,
        )))
    }

    /// Decodes a loose Gen 1.0 voice `.dat` (returning both PCM16 and its 60 Hz `VolEnvelope`) or `.ahx`.
    pub fn decode_loose_voice(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<(ResolvedAudioTrack, Option<VolEnvelope>)>> {
        let Some(path) = self.find_loose_voice_path(query) else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        let label = path.rsplit('/').next().unwrap_or(&path).to_string();
        if is_yakusoku_voice_dat(&raw) {
            let (decoded, env) = decode_yakusoku_voice_dat(&raw)?;
            return Ok(Some((
                ResolvedAudioTrack {
                    bank_path: path,
                    track_label: label,
                    decoded,
                },
                Some(env),
            )));
        }
        let decoded = decode_audio(&raw)?;
        Ok(Some((
            ResolvedAudioTrack {
                bank_path: path,
                track_label: label,
                decoded,
            },
            None,
        )))
    }

    /// Loads a Gen 1.0 `BTD\0` S.O.S. conversation topic table (`data/mp/<name>.btd`).
    pub fn load_btd_table(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<BtdTopicTable>> {
        let q = query.trim().replace('\\', "/").to_ascii_lowercase();
        let leaf = q.rsplit('/').next().unwrap_or(&q);
        let stem = leaf.strip_suffix(".btd").unwrap_or(leaf);
        let found = self
            .loose_btd_by_stem
            .get(&q)
            .or_else(|| self.loose_btd_by_stem.get(leaf))
            .or_else(|| self.loose_btd_by_stem.get(stem))
            .cloned();
        let Some(path) = found else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        Ok(Some(BtdTopicTable::parse(&raw)?))
    }

    /// Loads a Gen 1.0 School Festival map event table (`data/map/map*.bin`).
    pub fn load_yakusoku_map(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<YakusokuMapTable>> {
        let q = query.trim().replace('\\', "/").to_ascii_lowercase();
        let leaf = q.rsplit('/').next().unwrap_or(&q);
        let stem = leaf.strip_suffix(".bin").unwrap_or(leaf);
        let found = self
            .loose_map_by_stem
            .get(&q)
            .or_else(|| self.loose_map_by_stem.get(leaf))
            .or_else(|| self.loose_map_by_stem.get(stem))
            .cloned();
        let Some(path) = found else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        Ok(Some(YakusokuMapTable::parse(&raw)))
    }

    /// Loads a Gen 1.0 MotionPortrait v1 rig (`ITOM` `.mpb` + grayscale TGA `facez`/`hairz`
    /// depth maps + `face.gim` / `hair.gim` / `lip_eyelash.gim` / `Common_*/*.gim`) by
    /// character or variant name (e.g. `"haruhi"`, `"haruhi0101"`, `"mikuru"`, `"nagato"`).
    pub fn resolve_mp_v1_rig(
        &mut self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<(MpBundleAssets, DecodedTextureMap)>> {
        let q = query.trim().to_ascii_lowercase();
        let q_clean = q
            .strip_prefix("mp_")
            .or_else(|| q.strip_prefix("data/mp_"))
            .unwrap_or(&q);
        let found = self
            .mp_v1_rigs
            .iter()
            .find(|r| r.variant.eq_ignore_ascii_case(q_clean))
            .or_else(|| {
                self.mp_v1_rigs.iter().find(|r| {
                    r.character.eq_ignore_ascii_case(q_clean)
                        || q_clean.contains(&r.character)
                        || r.variant.starts_with(q_clean)
                })
            })
            .or_else(|| self.mp_v1_rigs.first())
            .cloned();
        let Some(rig) = found else {
            return Ok(None);
        };
        self.load_mp_v1_rig_index(vfs, &rig).map(Some)
    }

    /// Loads and decodes a specific indexed Gen 1.0 [`MpV1RigIndex`] into [`MpBundleAssets`]
    /// compatible with [`MotionPortraitInstance::from_mp_bundle`].
    pub fn load_mp_v1_rig_index(
        &mut self,
        vfs: &mut MountedVfs,
        rig: &MpV1RigIndex,
    ) -> Result<(MpBundleAssets, DecodedTextureMap)> {
        let mpb_raw = vfs.read_virtual(&rig.mpb_path)?;
        let face = Arc::new(
            ItomFaceData::parse(&mpb_raw)
                .map_err(|e| EngineError::Runtime(format!("{}: {e}", rig.mpb_path)))?,
        );

        let facez_raw = match &rig.facez_tga_path {
            Some(p) => Some(vfs.read_virtual(p)?),
            None => None,
        };
        let hairz_raw = match &rig.hairz_tga_path {
            Some(p) => Some(vfs.read_virtual(p)?),
            None => None,
        };
        let zmap = if let Some(ref fz) = facez_raw {
            Arc::new(
                ZmapDepthGrid::from_grayscale_tgas(fz, hairz_raw.as_deref())
                    .map_err(|e| EngineError::Runtime(format!("{} depthmap: {e}", rig.variant)))?,
            )
        } else {
            Arc::new(
                ZmapDepthGrid::parse(&ogw_motionportrait::build_synthetic_zmap())
                    .map_err(|e| EngineError::Runtime(e.to_string()))?,
            )
        };

        let mut texture_keys = HashMap::new();
        let mut decoded_textures = HashMap::new();
        let mut load_tex = |fname: &str, usrdir_path: &str| -> Result<()> {
            let raw = vfs.read_virtual(usrdir_path)?;
            let gim = Arc::new(decode_gim(&raw)?);
            let gpu_key = format!("mp_v1/{}/{fname}", rig.variant);
            texture_keys.insert(fname.to_ascii_lowercase(), gpu_key.clone());
            if let Some(stem) = fname.to_ascii_lowercase().strip_suffix(".gim") {
                texture_keys.insert(stem.to_string(), gpu_key.clone());
            }
            decoded_textures.insert(gpu_key, gim);
            Ok(())
        };

        if let Some(ref p) = rig.face_gim_path {
            load_tex("face.gim", p)?;
        }
        if let Some(ref p) = rig.hair_gim_path {
            load_tex("hair.gim", p)?;
        }
        if let Some(ref p) = rig.lip_gim_path {
            load_tex("lip_eyelash.gim", p)?;
        }
        for (fname, p) in &rig.common_gim_paths {
            let _ = load_tex(fname, p);
        }

        // Build a synthetic default preset so MotionPortraitInstance renders face + lip cleanly
        // (front hair `hair.gim` is drawn last as `hair_zmap`, so do not duplicate it as backhair).
        let mut preset = MpExpressionPreset {
            preset_index: 0,
            layer_files: Default::default(),
        };
        if texture_keys.contains_key("lip_eyelash.gim") {
            preset.layer_files[7].push("lip_eyelash.gim".into());
        }
        let change_list = Arc::new(MpChangeList {
            presets: vec![preset],
        });

        Ok((
            MpBundleAssets {
                bundle_name: format!("MPV1_{}", rig.variant),
                face,
                zmap,
                change_list,
                texture_keys,
                eyes_behind_face: true,
            },
            decoded_textures,
        ))
    }

    /// Resolves a Gen 2.0b (*Tsuisou*) `.funi` 3D Union archive entry in the seekmap by
    /// actor/scene/unit name (e.g. `"MG_HARU"`, `"HARUHI"`, `"Union_MAP01"`, `"MAP01"`).
    pub fn find_funi_entry(&self, query: &str) -> Option<SeekmapEntry> {
        if self.funi_entries.is_empty() {
            return None;
        }
        let q = query.trim().to_ascii_lowercase();
        let q_no_ext = q
            .strip_suffix(".funi.gz")
            .or_else(|| q.strip_suffix(".funi"))
            .unwrap_or(&q);

        // Map friendly Haruhi character names / map codes onto MG_* / Union_MAP* stems
        let mut candidates: Vec<String> = vec![q_no_ext.to_string()];
        if !q_no_ext.starts_with("mg_") {
            candidates.push(format!("mg_{q_no_ext}"));
        }
        if !q_no_ext.starts_with("union_") {
            candidates.push(format!("union_{q_no_ext}"));
        }
        if q_no_ext.contains("haru") {
            candidates.push("mg_haru".into());
            candidates.push("mg_k_haru".into());
        } else if q_no_ext.contains("naga") || q_no_ext.contains("yuki") {
            candidates.push("mg_k_naga".into());
            candidates.push("mg_m_naga".into());
        } else if q_no_ext.contains("miku") || q_no_ext.contains("asah") {
            candidates.push("mg_asah".into());
            candidates.push("mg_m_miku".into());
        } else if q_no_ext.contains("koiz") {
            candidates.push("mg_k_koiz".into());
        } else if q_no_ext.contains("asak") {
            candidates.push("mg_asak".into());
        } else if q_no_ext.contains("tsur") || q_no_ext.contains("turu") {
            candidates.push("mg_y_tsur".into());
        }

        candidates
            .iter()
            .find_map(|cand| self.funi_by_stem.get(cand).cloned())
            .or_else(|| {
                self.funi_entries
                    .iter()
                    .find(|e| e.name.to_ascii_lowercase().contains(q_no_ext))
                    .cloned()
            })
            .or_else(|| self.funi_by_stem.get("mg_haru").cloned())
            .or_else(|| self.funi_entries.first().cloned())
    }

    /// Resolves and assembles a Gen 2.0b (*Tsuisou*) `.funi` 3D Union rig by actor/scene/unit
    /// name (e.g. `"MG_HARU"`, `"HARUHI"`, `"Union_MAP01"`, `"MAP01"`, `"jump_union"`).
    pub fn resolve_funi_rig(
        &mut self,
        vfs: &mut MountedVfs,
        query: &str,
        preferred_motion: Option<&str>,
    ) -> Result<Option<Resolved3dRig>> {
        let Some(entry) = self.find_funi_entry(query) else {
            return Ok(None);
        };
        self.load_funi_entry_rig(vfs, &entry, preferred_motion)
    }

    /// Lazily loads Gen 2.0b `Actor.csv` action & expression bindings from `union_csv_entries`.
    fn ensure_union_actions_loaded(&mut self, vfs: &mut MountedVfs) {
        if self.union_actions_loaded {
            return;
        }
        self.union_actions_loaded = true;
        let csv_entries: Vec<SeekmapEntry> = self
            .union_csv_entries
            .iter()
            .filter(|e| e.name.eq_ignore_ascii_case("actor.csv"))
            .cloned()
            .collect();
        for entry in csv_entries {
            if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                let _ = self.union_actions.merge_csv(&raw);
            }
        }
    }

    /// Returns `true` when `expr_name` is a known `ON,BLINK` / `ON,TALK` expression for `actor_id`
    /// in Gen 2.0b `Actor.csv`.
    pub fn has_union_expression(
        &mut self,
        vfs: &mut MountedVfs,
        actor_id: &str,
        expr_name: &str,
    ) -> bool {
        self.ensure_union_actions_loaded(vfs);
        self.union_actions.has_expression(actor_id, expr_name)
    }

    /// Resolves a static background-only Gen 2.0b `.funi` (e.g. `MG_BG002A.funi`, which carries
    /// a `background` `.fmdl` quad and a `.gim` texture with no `.fskl` skeleton) into a
    /// `ResolvedGimAsset` suitable for `LayerSlot::Background`.
    pub fn load_funi_bg_gim(
        &mut self,
        vfs: &mut MountedVfs,
        entry: &SeekmapEntry,
    ) -> Result<Option<ResolvedGimAsset>> {
        let raw = vfs.read_seekmap_entry(entry)?;
        let funi = FuniArchive::parse(&raw)
            .map_err(|e| EngineError::Runtime(format!(".funi {}: {e}", entry.path)))?;
        if funi
            .entries
            .iter()
            .any(|e| e.kind == FuniEntryKind::Fskl && e.size > 0)
        {
            return Ok(None);
        }
        for (idx, sub) in funi.entries.iter().enumerate() {
            if sub.size > 0 && sub.kind == FuniEntryKind::Gim {
                if let Some(sub_bytes) = funi.entry_bytes(idx) {
                    let mut gim = decode_gim(sub_bytes)?;
                    if let Some(cropped) = crop_padded_512_right_black_bar(&gim) {
                        gim = cropped;
                    }
                    return Ok(Some(ResolvedGimAsset {
                        path: format!("{}/{}", entry.path, sub.name),
                        layers: Arc::new(vec![gim]),
                    }));
                }
            }
        }
        Ok(None)
    }

    /// Resolves a named `.gim` / `.gim.gz` entry from the seekmap (e.g. Gen 2.0b `OP 1800`
    /// graphic chapter banners such as `"sg_titlename14"`), caching decoded output.
    pub fn resolve_seekmap_gim(
        &mut self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<ResolvedGimAsset>> {
        let clean = query.trim().to_ascii_lowercase();
        let stem = clean
            .strip_suffix(".gim.gz")
            .or_else(|| clean.strip_suffix(".gim"))
            .unwrap_or(&clean);
        if stem.is_empty() {
            return Ok(None);
        }
        let cache_key = format!("seekmap_gim/{stem}");
        if let Some(cached) = self.loose_gim_cache.get(&cache_key) {
            return Ok(Some(cached.clone()));
        }
        let Some(entry) = self.seekmap_gim_by_stem.get(stem).cloned() else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let gim = decode_gim(&raw)?;
        let asset = ResolvedGimAsset {
            path: entry.path,
            layers: Arc::new(vec![gim]),
        };
        self.loose_gim_cache.insert(cache_key, asset.clone());
        Ok(Some(asset))
    }

    /// Resolves and loads only a matching `.fmot` clip from an already-active `.funi` archive
    /// without re-decoding its embedded GIM textures or re-parsing its FMDL meshes.
    ///
    /// Matches embedded `.fmot` stems, `.funi` `mot_refs` logical names, and `Actor.csv`
    /// `ON,ACTION` -> `ON,MOTION` directives (preferring full-body `"全体"` tracks).
    pub fn load_funi_motion_only(
        &mut self,
        vfs: &mut MountedVfs,
        entry: &SeekmapEntry,
        actor_query: &str,
        preferred_motion: &str,
    ) -> Result<Option<(String, Arc<FmotClip>)>> {
        self.ensure_union_actions_loaded(vfs);
        let raw = vfs.read_seekmap_entry(entry)?;
        let funi = FuniArchive::parse(&raw)
            .map_err(|e| EngineError::Runtime(format!(".funi {}: {e}", entry.path)))?;
        let found =
            resolve_funi_motion_entry(&funi, &self.union_actions, actor_query, preferred_motion);
        if let Some((idx, label)) = found {
            if let Some(bytes) = funi.entry_bytes(idx) {
                if let Ok(clip) = FmotClip::parse(bytes) {
                    return Ok(Some((label, Arc::new(clip))));
                }
            }
        }
        Ok(None)
    }

    /// Parses a specific Gen 2.0b `.funi` seekmap entry into a live 3D [`MotionPortraitInstance`]
    /// with decoded embedded GIM textures and an active `.fmot` animation clip (when available).
    pub fn load_funi_entry_rig(
        &mut self,
        vfs: &mut MountedVfs,
        entry: &SeekmapEntry,
        preferred_motion: Option<&str>,
    ) -> Result<Option<Resolved3dRig>> {
        self.ensure_union_actions_loaded(vfs);
        let raw = vfs.read_seekmap_entry(entry)?;
        let funi = FuniArchive::parse(&raw)
            .map_err(|e| EngineError::Runtime(format!(".funi {}: {e}", entry.path)))?;

        // Extract first skeleton (`.fskl`), all v2 models (`.fmdl`) indexed by entry index,
        // all embedded `.gim` textures indexed by both stem and entry index, and optionally the
        // requested or first `.fmot` motion clip.
        let mut skeleton_opt: Option<Arc<FsklSkeleton>> = None;
        let mut models_by_entry: HashMap<usize, (String, Arc<FmdlModel>)> = HashMap::new();
        let mut model_order: Vec<usize> = Vec::new();
        let mut textures: DecodedTextureMap = HashMap::new();
        let mut tex_by_stem: HashMap<String, String> = HashMap::new();
        let mut tex_by_entry: HashMap<usize, String> = HashMap::new();
        let mut first_motion: Option<(String, Arc<FmotClip>)> = None;

        let stem_prefix = entry
            .name
            .strip_suffix(".funi.gz")
            .or_else(|| entry.name.strip_suffix(".funi"))
            .unwrap_or(&entry.name)
            .to_ascii_lowercase();

        let preferred_entry = preferred_motion.and_then(|mot| {
            resolve_funi_motion_entry(&funi, &self.union_actions, &stem_prefix, mot)
        });
        let mut chosen_motion: Option<(String, Arc<FmotClip>)> =
            preferred_entry.as_ref().and_then(|(idx, label)| {
                let bytes = funi.entry_bytes(*idx)?;
                let clip = FmotClip::parse(bytes).ok()?;
                Some((label.clone(), Arc::new(clip)))
            });

        for (idx, sub) in funi.entries.iter().enumerate() {
            // Skip 0-byte external/shared reference placeholders (e.g. shared body textures in `03.funi`)
            if sub.size == 0 {
                continue;
            }
            let Some(sub_bytes) = funi.entry_bytes(idx) else {
                continue;
            };
            match sub.kind {
                FuniEntryKind::Fskl if skeleton_opt.is_none() => {
                    if let Ok(skl) = FsklSkeleton::parse(sub_bytes) {
                        skeleton_opt = Some(Arc::new(skl));
                    }
                }
                FuniEntryKind::Fmdl => {
                    if let Ok(mdl) = FmdlModel::parse(sub_bytes) {
                        // Skip degenerate placeholder meshes (e.g. `NoPoly`)
                        if mdl.triangle_count() > 0 {
                            models_by_entry.insert(idx, (sub.name.clone(), Arc::new(mdl)));
                            model_order.push(idx);
                        }
                    }
                }
                FuniEntryKind::Gim => {
                    if let Ok(gim) = decode_gim(sub_bytes) {
                        let low = sub.name.to_ascii_lowercase();
                        let tstem = low.strip_suffix(".gim").unwrap_or(&low).to_string();
                        let gpu_key = format!("funi/{stem_prefix}/{tstem}");
                        tex_by_stem.insert(low, gpu_key.clone());
                        tex_by_stem.insert(tstem, gpu_key.clone());
                        tex_by_entry.insert(idx, gpu_key.clone());
                        textures.insert(gpu_key, Arc::new(gim));
                    }
                }
                FuniEntryKind::Fmot if chosen_motion.is_none() && first_motion.is_none() => {
                    let low = sub.name.to_ascii_lowercase();
                    let mstem = low.strip_suffix(".fmot").unwrap_or(&low).to_string();
                    if let Ok(clip) = FmotClip::parse(sub_bytes) {
                        first_motion = Some((mstem, Arc::new(clip)));
                    }
                }
                _ => {}
            }
        }
        if chosen_motion.is_none() {
            chosen_motion = first_motion;
        }

        let Some(skeleton) = skeleton_opt else {
            return Ok(None);
        };
        if models_by_entry.is_empty() {
            return Ok(None);
        }

        let fallback_tex_key = textures.keys().next().cloned().unwrap_or_default();
        let resolve_model_tex = |model: &FmdlModel, tex_override: Option<usize>| -> String {
            if let Some(te_idx) = tex_override {
                if let Some(gk) = tex_by_entry.get(&te_idx) {
                    return gk.clone();
                }
            }
            model
                .primary_texture_name()
                .map(|s| s.trim().to_ascii_lowercase())
                .as_deref()
                .and_then(|t| {
                    let ts = t
                        .strip_suffix(".gim")
                        .or_else(|| t.strip_suffix(".tga"))
                        .or_else(|| t.strip_suffix(".png"))
                        .unwrap_or(t);
                    tex_by_stem.get(t).or_else(|| tex_by_stem.get(ts)).cloned()
                })
                .unwrap_or_else(|| fallback_tex_key.clone())
        };

        let mut parts = Vec::new();
        if !funi.parts.is_empty() {
            // Respect `.funi` `PARTS`/`MDL_REFS`/`TEX_REFS` default visibility & draw order so
            // default-hidden overlays (`NoPoly`: half-blink lashes, tears, blush) stay hidden and
            // default texture overrides (e.g. open-eye double-lid shadow instead of closed-lid
            // opaque skin) apply automatically.
            for binding in funi.default_part_bindings() {
                if let Some((alias, model)) = models_by_entry.get(&binding.model_entry_index) {
                    let gpu_key = resolve_model_tex(model, binding.texture_entry_index);
                    parts.push(RigPart::new(
                        alias.clone(),
                        Arc::clone(model),
                        gpu_key,
                        binding.part_index as i32,
                    ));
                }
            }
        }
        if parts.is_empty() {
            for (order, entry_idx) in model_order.into_iter().enumerate() {
                if let Some((alias, model)) = models_by_entry.remove(&entry_idx) {
                    let gpu_key = resolve_model_tex(&model, None);
                    parts.push(RigPart::new(alias, model, gpu_key, order as i32));
                }
            }
        }

        let mut inst = MotionPortraitInstance::from_rig(skeleton, parts);
        let active_motion = if let Some((mname, clip)) = chosen_motion {
            inst.play_fmot(clip, true);
            Some(mname)
        } else {
            None
        };
        Ok(Some((entry.name.clone(), inst, textures, active_motion)))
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
                eyes_behind_face: false,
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

    /// Looks up the seekmap entry for a `(LayerSlot, image_id)` pair across Gen 1.1–2.1.
    pub fn locate_layer_entry(
        &self,
        layer: LayerSlot,
        image_id: i32,
    ) -> Option<(String, SeekmapEntry)> {
        if image_id < 0 {
            return None;
        }
        let idx = image_id as usize;
        let candidates: &[&str] = if self.generation == EngineGeneration::Gen2_0c {
            // Verified empirically on ULJS-00459 (_a171ess0 & all 674 scripts):
            // OP 204/205/206/208 index into `image_bg.dat` (114 entries);
            // OP 212/213 index into `image_event.dat` (119 entries; `image_cutin.dat` has only 1 file).
            match layer {
                LayerSlot::Background
                | LayerSlot::BackgroundOverlay
                | LayerSlot::BackgroundSub
                | LayerSlot::EventCg => &["image_bg"],
                LayerSlot::EventCgDiff | LayerSlot::CutIn | LayerSlot::CutInAlt => {
                    &["image_event", "image_cutin"]
                }
                LayerSlot::EffectOverlay => &["image_main", "image_event"],
                LayerSlot::Auxiliary(_) => &["image_main", "image_event", "image_bg"],
            }
        } else if self.generation == EngineGeneration::Gen2_2 {
            // Verified empirically on ULJM-06305 (*Henneko*): `script_bg`, `script_event`, `script_eye_catch`, `script_free`.
            match layer {
                LayerSlot::Background | LayerSlot::BackgroundOverlay | LayerSlot::BackgroundSub => {
                    &["script_bg", "image_bg"]
                }
                LayerSlot::EventCg | LayerSlot::EventCgDiff => &["script_event", "image_event"],
                LayerSlot::CutIn | LayerSlot::CutInAlt => {
                    &["script_eye_catch", "script_free", "script_event"]
                }
                LayerSlot::EffectOverlay => &["main_image", "system_image", "script_free"],
                LayerSlot::Auxiliary(_) => &["main_image", "script_free", "script_bg"],
            }
        } else if self.generation == EngineGeneration::Gen3_0 {
            // Gen 3.0 PS3 (*Oreimo Happy End*): exact 0-based GPDA/seekmap entry order.
            match layer {
                LayerSlot::Background | LayerSlot::BackgroundOverlay | LayerSlot::BackgroundSub => {
                    &["script_bg", "script_chat_bg"]
                }
                LayerSlot::EventCg => &["script_event", "old_image_event"],
                LayerSlot::EventCgDiff => &["old_image_event", "script_event"],
                LayerSlot::CutIn | LayerSlot::CutInAlt => &["script_event", "extra"],
                LayerSlot::EffectOverlay => &["script_fade", "logo", "extra"],
                LayerSlot::Auxiliary(_) => &["script_window_face", "script_chat_bg", "title"],
            }
        } else if self.generation == EngineGeneration::Gen2_1 {
            // Verified empirically on NPJH-50568/50569 (*Oreimo Tsuzuku*, all 569 scripts):
            // OP 204/205/206/208/209 (`BG_SET`/`BG_OVERLAY_SET`/`BG_SUB_SET`/`EVENT_CG_SET`/
            // `EVENT_CG_DIFF`) index `image_bg` (75 entries) — `EVENT_CG_*` carries the sepia
            // flashback/memory backgrounds used by the prologue and memoir scenes.
            // OP 212/213 (`CUTIN_SET`/`CUTIN_ALT_SET`) index `image_event` (211 full-screen CGs),
            // not `image_cutin` (69 cut-in ornaments unused by story scripts).
            match layer {
                LayerSlot::Background
                | LayerSlot::BackgroundOverlay
                | LayerSlot::BackgroundSub
                | LayerSlot::EventCg
                | LayerSlot::EventCgDiff => &["image_bg"],
                LayerSlot::CutIn | LayerSlot::CutInAlt => &["image_event"],
                LayerSlot::EffectOverlay => &["image_ornament", "image_main"],
                LayerSlot::Auxiliary(_) => {
                    &["image_ornament", "image_main", "image_event", "image_bg"]
                }
            }
        } else if matches!(
            self.generation,
            EngineGeneration::Gen1_1 | EngineGeneration::Gen1_1b
        ) {
            // Toradora / Ookami Kakushi: no `image_cutin`/`image_ornament` containers.
            // `OP 214` (`EFFECT_IMG_SET`, e.g. img=0 = birdcage cover `BG017E`) and
            // `OP 215` (`BG_EXTRA_TD`, e.g. CG090A/EF06..EF17) index `image_event.dat`.
            match layer {
                LayerSlot::Background | LayerSlot::BackgroundOverlay | LayerSlot::BackgroundSub => {
                    &["image_bg"]
                }
                LayerSlot::EventCg
                | LayerSlot::EventCgDiff
                | LayerSlot::CutIn
                | LayerSlot::CutInAlt
                | LayerSlot::EffectOverlay
                | LayerSlot::Auxiliary(_) => &["image_event"],
            }
        } else {
            match layer {
                LayerSlot::Background | LayerSlot::BackgroundOverlay | LayerSlot::BackgroundSub => {
                    &["image_bg"]
                }
                LayerSlot::EventCg | LayerSlot::EventCgDiff => &["image_event"],
                LayerSlot::CutIn | LayerSlot::CutInAlt => &["image_cutin", "image_event"],
                LayerSlot::EffectOverlay => &["image_ornament", "image_main"],
                LayerSlot::Auxiliary(_) => {
                    &["image_ornament", "image_main", "image_event", "image_bg"]
                }
            }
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

    fn load_indexed_gim(
        &mut self,
        vfs: &mut MountedVfs,
        container: &str,
        index: usize,
        entry: &SeekmapEntry,
    ) -> Result<ResolvedGimAsset> {
        let key = AssetCacheKey {
            container: container.to_string(),
            index,
        };
        if let Some(cached) = self.gim_cache.get(&key) {
            return Ok(cached.clone());
        }
        let raw = vfs.read_seekmap_entry(entry)?;
        let layers = decode_gim_or_bundle(&entry.path, &raw)?;
        let asset = ResolvedGimAsset {
            path: entry.path.clone(),
            layers: Arc::new(layers),
        };
        self.gim_cache.insert(key, asset.clone());
        Ok(asset)
    }

    /// Resolves a full-screen event CG from `image_event` (or Gen 3.0 `script_event`) by 0-based index,
    /// independent of generation-specific gameplay layer remapping (used by CG gallery full-screen viewer).
    pub fn resolve_image_event_gim(
        &mut self,
        vfs: &mut MountedVfs,
        image_id: i32,
    ) -> Result<Option<ResolvedGimAsset>> {
        if image_id < 0 {
            return Ok(None);
        }
        let idx = image_id as usize;
        let container_candidates: &[&str] = if self.generation == EngineGeneration::Gen3_0 {
            &["script_event", "image_event", "old_image_event"]
        } else {
            &["image_event", "script_event"]
        };
        for &container in container_candidates {
            if let Some(entry) = self
                .containers
                .get(container)
                .and_then(|c| c.get(idx))
                .cloned()
            {
                return self.load_indexed_gim(vfs, container, idx, &entry).map(Some);
            }
        }
        Ok(None)
    }

    /// Resolves a Gen 3.0 image entry by exact 0-based GPDA/seekmap index inside one of
    /// `script_bg`, `script_event`, `old_image_event`, `script_character`, `script_window_face`,
    /// `script_fade`, `script_chat_bg`, `title`, `logo`, or `extra`.
    pub fn resolve_gen3_container_image(
        &mut self,
        vfs: &mut MountedVfs,
        container: &str,
        index: usize,
    ) -> Result<Option<ResolvedGimAsset>> {
        let key = container
            .trim()
            .trim_end_matches(".dat")
            .to_ascii_lowercase();
        let Some(entry) = self
            .containers
            .get(&key)
            .and_then(|c| c.get(index))
            .cloned()
        else {
            return Ok(None);
        };
        self.load_indexed_gim(vfs, &key, index, &entry).map(Some)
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

    /// Lists available Gen 3.0 3D model bundle stems indexed from `RESOURCE.DAT/model.dat`.
    pub fn gen3_model_bundle_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.gen3_model_bundles.keys().cloned().collect();
        names.sort();
        names
    }

    /// Lists available Gen 3.0 3D stage bundle stems indexed from `RESOURCE.DAT/stage.dat`.
    pub fn gen3_stage_bundle_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.gen3_stage_bundles.keys().cloned().collect();
        names.sort();
        names
    }

    /// Lists available Gen 3.0 `.ags.phyre` motion bundle stems indexed from `RESOURCE.DAT/motion.dat`.
    pub fn gen3_motion_bundle_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.gen3_motion_bundles.keys().cloned().collect();
        names.sort();
        names
    }

    /// Resolves a Gen 3.0 `script_window_face.dat` entry matching an `OP 1023` `*_FACE` label
    /// such as `KYO_01_FACE` -> `ADV_KYO_01.dds.phyre`.
    pub fn resolve_gen3_window_face_by_code(
        &mut self,
        vfs: &mut MountedVfs,
        expr_name: &str,
    ) -> Result<Option<ResolvedGimAsset>> {
        let stem = expr_name.trim().to_ascii_lowercase();
        let trimmed = stem.strip_suffix("_face").unwrap_or(&stem);
        let candidate = format!("adv_{trimmed}");
        let found = self
            .containers
            .get("script_window_face")
            .and_then(|entries| {
                entries.iter().enumerate().find(|(_, e)| {
                    let en = e
                        .name
                        .trim()
                        .to_ascii_lowercase()
                        .trim_end_matches(".phyre")
                        .trim_end_matches(".dds")
                        .to_string();
                    en == candidate || en == trimmed
                })
            })
            .map(|(idx, e)| (idx, e.clone()));
        let Some((idx, entry)) = found else {
            return Ok(None);
        };
        self.load_indexed_gim(vfs, "script_window_face", idx, &entry)
            .map(Some)
    }

    /// Loads and caches a Gen 3.0 3D PhyreEngine character bundle from `RESOURCE.DAT/model.dat/<bundle>.dat`.
    ///
    /// Filters `.dae.phyre` entries to the requested costume (`<bundle>_body`, `<bundle>_hair`,
    /// `<prefix>_base_face`, or accessory `+<bone>`) so embedded fallback costumes (e.g. `uni_b`
    /// inside `kirino_uni_a.dat` or `kanako_whi` inside `kanako_bla.dat`) are never stacked.
    /// Textures are bound per `PMeshSegment` using `sub.resolved_texture_ref` matched against
    /// each decompressed `.dds.phyre` header subpath (disambiguating duplicate `*_base_face` entries).
    pub fn resolve_gen3_phyre_bundle(
        &mut self,
        vfs: &mut MountedVfs,
        bundle_name: &str,
    ) -> Result<Option<Arc<Gen3PhyreModelBundle>>> {
        let norm = bundle_name
            .trim()
            .trim_end_matches(".dat")
            .to_ascii_lowercase();
        if norm.is_empty() {
            return Ok(None);
        }
        if let Some(cached) = self.gen3_model_cache.get(&norm) {
            return Ok(Some(Arc::clone(cached)));
        }
        let entry = self
            .gen3_model_bundles
            .get(&norm)
            .or_else(|| {
                // Fuzzy prefix fallback (e.g. "kirino_uni" -> "kirino_uni_a")
                self.gen3_model_bundles
                    .iter()
                    .find(|(k, _)| k.starts_with(&norm))
                    .map(|(_, v)| v)
            })
            .cloned();
        let Some(bundle_entry) = entry else {
            return Ok(None);
        };
        let raw_bundle = vfs.read_seekmap_entry(&bundle_entry)?;
        let dec_bundle = maybe_gunzip(&raw_bundle)?;
        if !GpdaArchive::is_gpda(&dec_bundle) {
            return Ok(None);
        }
        let bundle = decode_gen3_phyre_gpda_bundle(&norm, &dec_bundle, false)?;
        let Some(bundle) = bundle else {
            return Ok(None);
        };
        let bundle = Arc::new(bundle);
        self.gen3_model_cache.insert(norm, Arc::clone(&bundle));
        Ok(Some(bundle))
    }

    /// Loads and caches a Gen 3.0 3D stage bundle from `RESOURCE.DAT/stage.dat/<stage>.dat`.
    pub fn resolve_gen3_stage_bundle(
        &mut self,
        vfs: &mut MountedVfs,
        stage_name: &str,
    ) -> Result<Option<Arc<Gen3PhyreModelBundle>>> {
        let norm = stage_name
            .trim()
            .trim_end_matches(".dat")
            .to_ascii_lowercase();
        if norm.is_empty() {
            return Ok(None);
        }
        if let Some(cached) = self.gen3_stage_cache.get(&norm) {
            return Ok(Some(Arc::clone(cached)));
        }
        let entry = self
            .gen3_stage_bundles
            .get(&norm)
            .or_else(|| {
                self.gen3_stage_bundles
                    .iter()
                    .find(|(k, _)| k.starts_with(&norm))
                    .map(|(_, v)| v)
            })
            .cloned();
        let Some(bundle_entry) = entry else {
            return Ok(None);
        };
        let raw_bundle = vfs.read_seekmap_entry(&bundle_entry)?;
        let dec_bundle = maybe_gunzip(&raw_bundle)?;
        if !GpdaArchive::is_gpda(&dec_bundle) {
            return Ok(None);
        }
        let bundle = decode_gen3_phyre_gpda_bundle(&norm, &dec_bundle, true)?;
        let Some(bundle) = bundle else {
            return Ok(None);
        };
        let bundle = Arc::new(bundle);
        self.gen3_stage_cache.insert(norm, Arc::clone(&bundle));
        Ok(Some(bundle))
    }

    /// Loads and caches a Gen 3.0 `.ags.phyre` motion bundle from `RESOURCE.DAT/motion.dat/<bundle>.dat`.
    pub fn resolve_gen3_motion_bundle(
        &mut self,
        vfs: &mut MountedVfs,
        motion_bundle_name: &str,
    ) -> Result<Option<Arc<Gen3PhyreMotionBundle>>> {
        let norm = motion_bundle_name
            .trim()
            .trim_end_matches(".dat")
            .to_ascii_lowercase();
        if norm.is_empty() {
            return Ok(None);
        }
        if let Some(cached) = self.gen3_motion_cache.get(&norm) {
            return Ok(Some(Arc::clone(cached)));
        }
        let Some(bundle_entry) = self.gen3_motion_bundles.get(&norm).cloned() else {
            return Ok(None);
        };
        let raw_bundle = vfs.read_seekmap_entry(&bundle_entry)?;
        let dec_bundle = maybe_gunzip(&raw_bundle)?;
        if !GpdaArchive::is_gpda(&dec_bundle) {
            return Ok(None);
        }
        let gpda = GpdaArchive::parse(&dec_bundle)?;
        let mut body_anim = None;
        let mut hair_anim = None;
        let mut face_anim = None;
        for (idx, e) in gpda.entries().iter().enumerate() {
            let low = e.name.to_ascii_lowercase();
            if !low.ends_with(".ags.phyre") {
                continue;
            }
            let payload = gpda.entry_bytes(idx)?;
            if payload.is_empty() {
                continue;
            }
            let dec = maybe_gunzip(payload)?;
            if !is_phyre_anim(&dec) {
                continue;
            }
            if let Ok(set) = decode_phyre_anim(&dec) {
                let arc = Arc::new(set);
                if low.contains("_body") {
                    body_anim = Some(arc);
                } else if low.contains("_hair") {
                    hair_anim = Some(arc);
                } else if low.contains("_face") {
                    face_anim = Some(arc);
                }
            }
        }
        let bundle = Arc::new(Gen3PhyreMotionBundle {
            bundle_name: norm.clone(),
            body_anim,
            hair_anim,
            face_anim,
        });
        self.gen3_motion_cache.insert(norm, Arc::clone(&bundle));
        Ok(Some(bundle))
    }

    /// Reads and caches the per-script SE bank (`RESOURCE.DAT/script.dat/<STEM>.dat/<STEM>.dat`)
    /// containing `.hca` entries for Gen 3.0 `OP 604`.
    fn read_gen3_script_se(
        &mut self,
        vfs: &mut MountedVfs,
        script_stem: &str,
        se_id: u32,
        selist_name: Option<&str>,
    ) -> Result<Option<(String, Vec<u8>)>> {
        let stem_low = script_stem.trim().to_ascii_lowercase();
        if stem_low.is_empty() {
            return Ok(None);
        }
        if !self.gen3_se_bank_cache.contains_key(&stem_low) {
            let mut extracted: Vec<(String, Vec<u8>)> = Vec::new();
            if let Some(bundle_entry) = self.gen3_script_dat_by_stem.get(&stem_low).cloned() {
                if let Ok(raw) = vfs.read_seekmap_entry(&bundle_entry) {
                    if let Ok(outer) = GpdaArchive::parse(&raw) {
                        let inner_se_name = format!("{stem_low}.dat");
                        if let Some((idx, _)) = outer.entries().iter().enumerate().find(|(_, e)| {
                            let low = e.name.to_ascii_lowercase();
                            low == inner_se_name || (low.ends_with(".dat") && !low.ends_with(".gz"))
                        }) {
                            if let Ok(inner_bytes) = outer.entry_bytes(idx) {
                                if let Ok(se_gpda) = GpdaArchive::parse(inner_bytes) {
                                    for (sidx, se) in se_gpda.entries().iter().enumerate() {
                                        if let Ok(sb) = se_gpda.entry_bytes(sidx) {
                                            if !sb.is_empty() {
                                                extracted.push((se.name.clone(), sb.to_vec()));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            self.gen3_se_bank_cache.insert(stem_low.clone(), extracted);
        }
        let Some(entries) = self.gen3_se_bank_cache.get(&stem_low) else {
            return Ok(None);
        };
        if entries.is_empty() {
            return Ok(None);
        }
        let target_low = selist_name.map(|s| s.trim().to_ascii_lowercase());
        let fallback_stem = format!("se{se_id:03}");
        let found = entries.iter().find(|(name, _)| {
            let low = name.to_ascii_lowercase();
            if let Some(ref t) = target_low {
                let t_stem = t.split('.').next().unwrap_or(t);
                let l_stem = low.split('.').next().unwrap_or(&low);
                if low == *t || l_stem == t_stem {
                    return true;
                }
            }
            let stem = low.split('.').next().unwrap_or(&low);
            stem == fallback_stem
        });
        Ok(found.cloned())
    }

    /// Inspects a Gen 3.0 sound effect following exact resolution order:
    /// per-script `<STEM>.dat` -> `FIRST.DAT/systemse.dat` -> `SE.AWB`.
    pub fn inspect_gen3_se_header(
        &mut self,
        vfs: &mut MountedVfs,
        script_stem: Option<&str>,
        se_id: u32,
        se_list: Option<&SeList>,
    ) -> Result<Option<ResolvedAudioHeader>> {
        let label = se_list
            .and_then(|list| list.entries.get(se_id as usize))
            .cloned();
        if let Some(stem) = script_stem {
            if let Some((name, bytes)) =
                self.read_gen3_script_se(vfs, stem, se_id, label.as_deref())?
            {
                let info = inspect_audio(&bytes)?;
                return Ok(Some(ResolvedAudioHeader {
                    bank_path: format!("RESOURCE.DAT/script.dat/{stem}.dat"),
                    track_label: name,
                    info,
                }));
            }
        }
        if let Some((name, bytes)) = self.read_system_se(vfs, se_id, label.as_deref())? {
            let info = inspect_audio(&bytes)?;
            return Ok(Some(ResolvedAudioHeader {
                bank_path: "FIRST.DAT/systemse.dat".to_string(),
                track_label: name,
                info,
            }));
        }
        if let Some(ref bank) = self.se_bank {
            return inspect_bank_entry_cached(
                vfs,
                bank,
                se_id as usize,
                label.as_deref(),
                &self.bank_index_cache,
                &self.verified_audio_headers,
            );
        }
        Ok(None)
    }

    /// Decodes a Gen 3.0 sound effect following exact resolution order:
    /// per-script `<STEM>.dat` -> `FIRST.DAT/systemse.dat` -> `SE.AWB`.
    pub fn decode_gen3_se(
        &mut self,
        vfs: &mut MountedVfs,
        script_stem: Option<&str>,
        se_id: u32,
        se_list: Option<&SeList>,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let label = se_list
            .and_then(|list| list.entries.get(se_id as usize))
            .cloned();
        if let Some(stem) = script_stem {
            if let Some((name, bytes)) =
                self.read_gen3_script_se(vfs, stem, se_id, label.as_deref())?
            {
                let decoded = decode_audio(&bytes)?;
                return Ok(Some(ResolvedAudioTrack {
                    bank_path: format!("RESOURCE.DAT/script.dat/{stem}.dat"),
                    track_label: name,
                    decoded,
                }));
            }
        }
        if let Some((name, bytes)) = self.read_system_se(vfs, se_id, label.as_deref())? {
            let decoded = decode_audio(&bytes)?;
            return Ok(Some(ResolvedAudioTrack {
                bank_path: "FIRST.DAT/systemse.dat".to_string(),
                track_label: name,
                decoded,
            }));
        }
        if let Some(ref bank) = self.se_bank {
            return decode_bank_entry_cached(
                vfs,
                bank,
                se_id as usize,
                label.as_deref(),
                &self.bank_index_cache,
            );
        }
        Ok(None)
    }

    /// Decodes a Gen 3.0 cast commentary track from `PS3_GAME/USRDIR/COMMENT.AWB`.
    pub fn decode_gen3_comment_track(
        &self,
        vfs: &MountedVfs,
        track_id: u32,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let Some(ref bank) = self.gen3_comment_bank else {
            return Ok(None);
        };
        decode_bank_entry_cached(vfs, bank, track_id as usize, None, &self.bank_index_cache)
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
            let idx = image_id as usize;
            let asset = self.load_indexed_gim(vfs, &container, idx, &entry)?;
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
    ) -> Result<Option<ResolvedPortraitAsset>> {
        let idx = usize::from(slot);
        if let Some(cached) = self.portrait_bundle_cache.get(&idx) {
            return Ok(Some(cached.clone()));
        }
        let Some(entry) = self
            .containers
            .get("image_charactor")
            .or_else(|| self.containers.get("script_charactor"))
            .and_then(|v| v.get(idx))
            .cloned()
        else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let (layers, layout) = decode_gim_bundle_with_layout(&entry.path, &raw)?;
        let asset = ResolvedPortraitAsset {
            path: entry.path,
            layers: Arc::new(layers),
            layout,
        };
        self.portrait_bundle_cache.insert(idx, asset.clone());
        Ok(Some(asset))
    }

    /// Parses a 13-slot (*Ookami Kakushi*) or 22-slot (*Henneko*) nameless-GPDA bust-up sprite bundle.
    pub fn resolve_bustup_bundle(
        &mut self,
        vfs: &mut MountedVfs,
        slot: u16,
    ) -> Result<Option<BustUpBundle>> {
        let idx = usize::from(slot);
        let Some(entry) = self
            .containers
            .get("image_charactor")
            .or_else(|| self.containers.get("script_charactor"))
            .and_then(|v| v.get(idx))
            .cloned()
        else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        if BustUpBundle::is_bustup_bundle(&raw) {
            let bundle = BustUpBundle::parse(&raw)?;
            Ok(Some(bundle))
        } else {
            Ok(None)
        }
    }

    /// Resolves and decodes a `.PSP` or `.gim` texture by filename from *Anohana* `GRAPH.CPK`.
    pub fn resolve_ano_psp_tex(
        &mut self,
        vfs: &mut MountedVfs,
        name: &str,
    ) -> Result<Option<ResolvedGimAsset>> {
        let clean = name.trim();
        if clean.is_empty() {
            return Ok(None);
        }
        let cache_key = format!("ano_graph/{}", clean.to_ascii_lowercase());
        if let Some(cached) = self.loose_gim_cache.get(&cache_key) {
            return Ok(Some(cached.clone()));
        }
        if !vfs.umd().exists("PSP_GAME/USRDIR/GRAPH.CPK") {
            return Ok(None);
        }
        let cpk_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/GRAPH.CPK")?;
        let cpk = CpkArchive::parse(&cpk_bytes)?;
        let Some(entry) = cpk.find(clean) else {
            return Ok(None);
        };
        let raw = cpk.read_entry_decompressed(&cpk_bytes, entry)?;
        let gim = if entry.file_name.to_ascii_lowercase().ends_with(".psp") {
            let psp = decode_psp_tex(&raw)?;
            let psp = maybe_crop_ano_fullscreen(&entry.file_name, psp)?;
            psp_tex_to_gim(psp, Some(entry.file_name.clone()))
        } else {
            decode_gim(&raw)?
        };
        let asset = ResolvedGimAsset {
            path: format!("GRAPH.CPK/{}", entry.file_name),
            layers: Arc::new(vec![gim]),
        };
        self.loose_gim_cache.insert(cache_key, asset.clone());
        Ok(Some(asset))
    }

    /// Resolves an *Anohana* character `.PSP` sprite sheet from `GRAPH.CPK` and slices its
    /// body + 4×3/3×4 eye/blink + mouth frames using `dat_uv.dat` when a record matches.
    pub fn resolve_ano_psp_portrait(
        &mut self,
        vfs: &mut MountedVfs,
        name: &str,
        uv_table: Option<&AnoUvTable>,
    ) -> Result<Option<ResolvedPortraitAsset>> {
        let clean = name.trim();
        if clean.is_empty() {
            return Ok(None);
        }
        if !vfs.umd().exists("PSP_GAME/USRDIR/GRAPH.CPK") {
            return Ok(None);
        }
        let cpk_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/GRAPH.CPK")?;
        let cpk = CpkArchive::parse(&cpk_bytes)?;
        let Some(entry) = cpk.find(clean) else {
            return Ok(None);
        };
        let raw = cpk.read_entry_decompressed(&cpk_bytes, entry)?;
        let asset_path = format!("GRAPH.CPK/{}", entry.file_name);
        if entry.file_name.to_ascii_lowercase().ends_with(".psp") {
            let psp = decode_psp_tex(&raw)?;
            if let Some(uv) = uv_table.and_then(|t| find_ano_uv_entry(t, &entry.file_name)) {
                return Ok(Some(build_ano_portrait_asset(&psp, uv, asset_path)?));
            }
            let psp = maybe_crop_ano_fullscreen(&entry.file_name, psp)?;
            let gim = psp_tex_to_gim(psp, Some(entry.file_name.clone()));
            return Ok(Some(ResolvedPortraitAsset {
                path: asset_path,
                layers: Arc::new(vec![gim]),
                layout: None,
            }));
        }
        let gim = decode_gim(&raw)?;
        Ok(Some(ResolvedPortraitAsset {
            path: asset_path,
            layers: Arc::new(vec![gim]),
            layout: None,
        }))
    }

    /// Loads a Sony `OMG.00.1PSP` `.gmo` 3D model/motion file from *Anohana* `GRAPH.CPK`.
    pub fn load_ano_gmo(&mut self, vfs: &mut MountedVfs, name: &str) -> Result<Option<GmoFile>> {
        if !vfs.umd().exists("PSP_GAME/USRDIR/GRAPH.CPK") {
            return Ok(None);
        }
        let cpk_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/GRAPH.CPK")?;
        let cpk = CpkArchive::parse(&cpk_bytes)?;
        let Some(entry) = cpk.find(name.trim()) else {
            return Ok(None);
        };
        let raw = cpk.read_entry_decompressed(&cpk_bytes, entry)?;
        let gmo = GmoFile::parse(&raw)
            .map_err(|e| EngineError::Runtime(format!("GMO parse error for {name}: {e}")))?;
        Ok(Some(gmo))
    }

    /// Decodes an *Anohana* BGM track by cue name via `BGM.acb` + `BGM.AWB`.
    pub fn decode_ano_bgm(
        &mut self,
        vfs: &mut MountedVfs,
        cue_name: &str,
    ) -> Result<Option<ResolvedAudioTrack>> {
        decode_acb_awb_cue(
            vfs,
            "PSP_GAME/USRDIR/BGM.acb",
            "PSP_GAME/USRDIR/BGM.AWB",
            cue_name,
        )
    }

    /// Decodes an *Anohana* voice clip by cue name via `VOICE.acb` + `VOICE.AWB`.
    pub fn decode_ano_voice(
        &mut self,
        vfs: &mut MountedVfs,
        cue_name: &str,
    ) -> Result<Option<ResolvedAudioTrack>> {
        decode_acb_awb_cue(
            vfs,
            "PSP_GAME/USRDIR/VOICE.acb",
            "PSP_GAME/USRDIR/VOICE.AWB",
            cue_name,
        )
    }

    /// Inspects the audio header for an *Anohana* SE track by CPK entry ID (`0..=222`) in `SE.CPK`.
    pub fn inspect_ano_se_header(
        &self,
        vfs: &mut MountedVfs,
        se_id: u32,
    ) -> Result<Option<ResolvedAudioHeader>> {
        if !vfs.umd().exists("PSP_GAME/USRDIR/SE.CPK") {
            return Ok(None);
        }
        let cpk_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/SE.CPK")?;
        let cpk = CpkArchive::parse(&cpk_bytes)?;
        let Some(entry) = cpk.find_by_id(se_id) else {
            return Ok(None);
        };
        let raw = cpk.read_entry_decompressed(&cpk_bytes, entry)?;
        let info = inspect_audio(&raw)?;
        Ok(Some(ResolvedAudioHeader {
            bank_path: "PSP_GAME/USRDIR/SE.CPK".to_string(),
            track_label: entry.file_name.clone(),
            info,
        }))
    }

    /// Decodes an *Anohana* SE track by CPK entry ID (`0..=222`) from `SE.CPK`.
    pub fn decode_ano_se(
        &mut self,
        vfs: &mut MountedVfs,
        se_id: u32,
    ) -> Result<Option<ResolvedAudioTrack>> {
        if !vfs.umd().exists("PSP_GAME/USRDIR/SE.CPK") {
            return Ok(None);
        }
        let cpk_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/SE.CPK")?;
        let cpk = CpkArchive::parse(&cpk_bytes)?;
        let Some(entry) = cpk.find_by_id(se_id) else {
            return Ok(None);
        };
        let raw = cpk.read_entry_decompressed(&cpk_bytes, entry)?;
        let decoded = decode_audio(&raw)?;
        Ok(Some(ResolvedAudioTrack {
            bank_path: "PSP_GAME/USRDIR/SE.CPK".to_string(),
            track_label: entry.file_name.clone(),
            decoded,
        }))
    }

    /// Resolves and decodes a `.gim`, `.sup` stand-up sprite, or `.sbd` strip from *Toaru* `DATA.cpk`.
    pub fn resolve_toaru_gim(
        &mut self,
        vfs: &mut MountedVfs,
        name: &str,
    ) -> Result<Option<ResolvedGimAsset>> {
        let clean = name.trim();
        if clean.is_empty() {
            return Ok(None);
        }
        let cache_key = format!("toaru_data/{}", clean.to_ascii_lowercase());
        if let Some(cached) = self.loose_gim_cache.get(&cache_key) {
            return Ok(Some(cached.clone()));
        }
        if !vfs.umd().exists("PSP_GAME/USRDIR/DATA.cpk") {
            return Ok(None);
        }
        let cpk_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/DATA.cpk")?;
        let cpk = CpkArchive::parse(&cpk_bytes)?;
        let Some(entry) = cpk.find(clean) else {
            return Ok(None);
        };
        let raw = cpk.read_entry_decompressed(&cpk_bytes, entry)?;
        let low = entry.file_name.to_ascii_lowercase();
        let gim = if low.ends_with(".sup") {
            let sup = SupSprite::parse(&raw)?;
            sup.decode_rgba()?
        } else if low.ends_with(".sbd") {
            let sbd = SbdStrip::parse(&raw)?;
            sbd.decode_rgba()?
        } else {
            decode_gim(&raw)?
        };
        let asset = ResolvedGimAsset {
            path: format!("DATA.cpk/{}", entry.file_name),
            layers: Arc::new(vec![gim]),
        };
        self.loose_gim_cache.insert(cache_key, asset.clone());
        Ok(Some(asset))
    }

    /// Parses a `.lbd` Live2D 1.x bundle (`.moc` + `.mtn` + `.gim` atlases) from *Toaru* `DATA.cpk`.
    pub fn resolve_toaru_lbd(
        &mut self,
        vfs: &mut MountedVfs,
        name: &str,
    ) -> Result<Option<LbdBundle>> {
        if !vfs.umd().exists("PSP_GAME/USRDIR/DATA.cpk") {
            return Ok(None);
        }
        let cpk_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/DATA.cpk")?;
        let cpk = CpkArchive::parse(&cpk_bytes)?;
        let Some(entry) = cpk.find(name.trim()) else {
            return Ok(None);
        };
        let raw = cpk.read_entry_decompressed(&cpk_bytes, entry)?;
        let lbd = LbdBundle::parse(&raw)
            .map_err(|e| EngineError::Runtime(format!("LBD parse error for {name}: {e}")))?;
        Ok(Some(lbd))
    }

    /// Decodes a BGM/SE `.adx` or voice `.hca` stream by filename from *Toaru* `STRM.cpk`.
    pub fn decode_toaru_stream_audio(
        &mut self,
        vfs: &mut MountedVfs,
        name: &str,
    ) -> Result<Option<ResolvedAudioTrack>> {
        if !vfs.umd().exists("PSP_GAME/USRDIR/STRM.cpk") {
            return Ok(None);
        }
        let cpk_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/STRM.cpk")?;
        let cpk = CpkArchive::parse(&cpk_bytes)?;
        let clean = name.trim();
        let entry = cpk
            .find(clean)
            .or_else(|| cpk.find(&format!("{clean}.adx")))
            .or_else(|| cpk.find(&format!("{clean}.hca")));
        let Some(entry) = entry else {
            return Ok(None);
        };
        let raw = cpk.read_entry_decompressed(&cpk_bytes, entry)?;
        let decoded = decode_audio(&raw)?;
        Ok(Some(ResolvedAudioTrack {
            bank_path: "PSP_GAME/USRDIR/STRM.cpk".to_string(),
            track_label: entry.file_name.clone(),
            decoded,
        }))
    }

    /// Decodes a UI/system sound effect from *Toaru* `DATA.cpk/systemSE.awb` (`AFS2` v1).
    pub fn decode_toaru_system_se(
        &mut self,
        vfs: &mut MountedVfs,
        id: usize,
    ) -> Result<Option<ResolvedAudioTrack>> {
        if !vfs.umd().exists("PSP_GAME/USRDIR/DATA.cpk") {
            return Ok(None);
        }
        let cpk_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/DATA.cpk")?;
        let cpk = CpkArchive::parse(&cpk_bytes)?;
        let Some(entry) = cpk.find("systemSE.awb") else {
            return Ok(None);
        };
        let awb_bytes = cpk.read_entry_decompressed(&cpk_bytes, entry)?;
        let mut awb = AwbReader::open(std::io::Cursor::new(&awb_bytes))?;
        let Some(idx) = resolve_awb_index(&awb, id) else {
            return Ok(None);
        };
        let raw = awb.read_entry(idx)?;
        let decoded = decode_audio(&raw)?;
        Ok(Some(ResolvedAudioTrack {
            bank_path: "DATA.cpk/systemSE.awb".to_string(),
            track_label: format!("systemSE_{:02}", awb.entries()[idx].cue_id),
            decoded,
        }))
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

    /// Loads (and caches) a resident UI atlas GIM or Phyre texture from `first.dat/image_sharing`
    /// (e.g. `sg_megwin.gim`, `*.dds.phyre`, `*.tga.phyre`).
    pub fn load_ui_atlas(
        &mut self,
        vfs: &mut MountedVfs,
        name: &str,
    ) -> Result<Option<Arc<DecodedGim>>> {
        fn strip_tex_ext(s: &str) -> &str {
            s.strip_suffix(".gim.gz")
                .or_else(|| s.strip_suffix(".gim"))
                .or_else(|| s.strip_suffix(".dds.phyre"))
                .or_else(|| s.strip_suffix(".tga.phyre"))
                .unwrap_or(s)
        }
        let low = name.to_ascii_lowercase();
        let stem = strip_tex_ext(&low).to_string();
        if let Some(cached) = self.ui_cache.get(&stem) {
            return Ok(Some(Arc::clone(cached)));
        }

        let matched = self.first_dat_sharing_names.iter().find(|n| {
            let nl = n.to_ascii_lowercase();
            let ns = strip_tex_ext(&nl);
            nl == low || ns == stem
        });
        let Some(actual_name) = matched.cloned() else {
            return Ok(None);
        };
        let vpath = format!("first.dat/image_sharing/{actual_name}");
        let raw = vfs.read_virtual(&vpath)?;
        let layers = decode_gim_or_bundle(&actual_name, &raw)?;
        let Some(first_layer) = layers.into_iter().next() else {
            return Ok(None);
        };
        let img = Arc::new(first_layer);
        self.ui_cache.insert(stem, Arc::clone(&img));
        Ok(Some(img))
    }

    /// Lists available resident UI atlas names inside `first.dat/image_sharing`.
    pub fn ui_atlas_names(&self) -> &[String] {
        &self.first_dat_sharing_names
    }

    /// Resolves the best real Title Screen backdrop GIM from `image_title` (e.g. `id_bg.gim.gz`,
    /// `image_music.dat/ABG01.gim.gz`, `tt_bgka.gim.gz`) or landscape opaque `first.dat/logo` fallback.
    /// Excludes minigame/block-breaker containers, portrait/narrow UI sprites, and alpha masks.
    pub fn resolve_title_backdrop(
        &mut self,
        vfs: &mut MountedVfs,
    ) -> Result<Option<ResolvedGimAsset>> {
        // Gen 1.0 loose filesystem title backdrop (`data/title/*.gim` or opening `data/bg/bg001_0.gim`)
        if vfs.features().is_loose_filesystem {
            for cand in [
                "data/title/title_bg.gim",
                "data/bg/cg001_0.gim",
                "data/bg/bg001_0.gim",
            ] {
                if let Some(asset) = self.resolve_loose_gim(vfs, cand)? {
                    return Ok(Some(asset));
                }
            }
            if let Some(any_bg) = self
                .loose_gim_by_stem
                .values()
                .find(|p| p.to_ascii_lowercase().starts_with("data/bg/"))
                .cloned()
            {
                if let Some(asset) = self.resolve_loose_gim(vfs, &any_bg)? {
                    return Ok(Some(asset));
                }
            }
        }

        // `CpkAno` (*Anohana*): check `GRAPH.CPK` for `TITLE*.PSP` / `BG*.PSP`.
        if self.generation == EngineGeneration::CpkAno {
            for cand in ["TITLE_BG.PSP", "TITLE.PSP", "BG000_00_00.PSP"] {
                if let Ok(Some(asset)) = self.resolve_ano_psp_tex(vfs, cand) {
                    return Ok(Some(asset));
                }
            }
            return Ok(None);
        }

        // `CpkSsb` (*Toaru Ensemble*): check `DATA.cpk/TITLE_RESOURCE.TAR` for `title_bg.gim`.
        if self.generation == EngineGeneration::CpkSsb {
            if vfs.umd().exists("PSP_GAME/USRDIR/DATA.cpk") {
                if let Ok(cpk_bytes) = vfs.umd_mut().read_file("PSP_GAME/USRDIR/DATA.cpk") {
                    if let Ok(cpk) = CpkArchive::parse(&cpk_bytes) {
                        if let Some(te) = cpk.find("TITLE_RESOURCE.TAR") {
                            if let Ok(tar_bytes) = cpk.read_entry_decompressed(&cpk_bytes, te) {
                                if let Ok(tar) = TarArchive::parse(&tar_bytes) {
                                    if let Ok(gim_bytes) = tar.read_entry("title_bg.gim") {
                                        if let Ok(gim) = decode_gim(gim_bytes) {
                                            return Ok(Some(ResolvedGimAsset {
                                                path: "DATA.cpk/TITLE_RESOURCE.TAR/title_bg.gim"
                                                    .to_string(),
                                                layers: Arc::new(vec![gim]),
                                            }));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            return Ok(None);
        }

        // `Gen3_0` (*Oreimo Happy End*): check `title.dat` container or `PS3_GAME/PIC1.PNG`.
        if self.generation == EngineGeneration::Gen3_0 {
            if let Some(entries) = self.containers.get("title").cloned() {
                if let Some((idx, entry)) = entries.iter().enumerate().find(|(_, e)| {
                    let low = e.name.to_ascii_lowercase();
                    low.contains("bg")
                        && (low.ends_with(".phyre")
                            || low.ends_with(".dds")
                            || low.ends_with(".gim"))
                }) {
                    if let Ok(asset) = self.load_indexed_gim(vfs, "title", idx, entry) {
                        return Ok(Some(asset));
                    }
                }
                if let Some(entry) = entries.first() {
                    if let Ok(asset) = self.load_indexed_gim(vfs, "title", 0, entry) {
                        return Ok(Some(asset));
                    }
                }
            }
            if let Some(png_bytes) = vfs.read_pic1_png() {
                if let Ok(img) = ogw_gfx::decode_png_rgba(&png_bytes) {
                    return Ok(Some(ResolvedGimAsset {
                        path: "PS3_GAME/PIC1.PNG".to_string(),
                        layers: Arc::new(vec![DecodedGim {
                            width: img.width,
                            height: img.height,
                            rgba: img.rgba,
                            pixel_format: GimPixelFormat::Rgba8888,
                            swizzled: false,
                            file_info: Some("PS3_GAME/PIC1.PNG".to_string()),
                        }]),
                    }));
                }
            }
            return Ok(None);
        }

        let preferred_names = [
            "id_bg.gim.gz",
            "abg01.gim.gz",
            "tt_bgka.gim.gz",
            "tt_bgro.gim.gz",
            "tt_bgky1.gim.gz",
            "tt_bgak.gim.gz",
            "tt_bg.gim.gz",
            "et_bg.gim.gz",
        ];
        let mut candidate_entries: Vec<SeekmapEntry> = Vec::new();
        if let Some(map) = vfs.seekmap() {
            for want in preferred_names {
                if let Some(e) = map
                    .leaf_entries()
                    .find(|e| {
                        let pl = e.path.to_ascii_lowercase();
                        e.name.eq_ignore_ascii_case(want) && !is_excluded_title_backdrop_path(&pl)
                    })
                    .cloned()
                {
                    candidate_entries.push(e);
                }
            }
            for e in map.leaf_entries() {
                let pl = e.path.to_ascii_lowercase();
                let nl = e.name.to_ascii_lowercase();
                if pl.contains("title")
                    && (nl.ends_with(".gim") || nl.ends_with(".gim.gz"))
                    && !is_excluded_title_backdrop_path(&pl)
                    && !is_excluded_title_backdrop_name(&nl)
                    && !candidate_entries.iter().any(|c| c.path == e.path)
                {
                    candidate_entries.push(e.clone());
                }
            }
        }
        for entry in candidate_entries {
            if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                if let Ok(layers) = decode_gim_or_bundle(&entry.path, &raw) {
                    if layers.first().is_some_and(is_valid_title_backdrop_image) {
                        return Ok(Some(ResolvedGimAsset {
                            path: entry.path,
                            layers: Arc::new(layers),
                        }));
                    }
                }
            }
        }
        // Fallback: first landscape opaque GIM in `first.dat/logo`
        if let Ok(first) = vfs.first_dat() {
            if let Ok(logo) = first.open_nested("logo") {
                for (i, e) in logo.entries().iter().enumerate() {
                    let low = e.name.to_ascii_lowercase();
                    if low.ends_with(".gim") || low.ends_with(".gim.gz") {
                        let raw = logo.entry_bytes(i)?.to_vec();
                        if let Ok(layers) = decode_gim_or_bundle(&e.name, &raw) {
                            if layers.first().is_some_and(is_valid_title_backdrop_image) {
                                return Ok(Some(ResolvedGimAsset {
                                    path: format!("first.dat/logo/{}", e.name),
                                    layers: Arc::new(layers),
                                }));
                            }
                        }
                    }
                }
            }
        }
        Ok(None)
    }

    /// Resolves the real Title Screen logo GIM (`sg_title_logo.gim.gz`, `image_block_title.dat/logo.gim.gz`,
    /// `first.dat/image_sharing/sg_logo.gim.gz`, `first.dat/logo/tt_guyzware.gim`, or Gen 3.0 `title.dat/title_unique_image.dat/title_logo_*.dds.phyre`).
    pub fn resolve_title_logo(&mut self, vfs: &mut MountedVfs) -> Result<Option<ResolvedGimAsset>> {
        if self.generation == EngineGeneration::Gen3_0 {
            let found_title_logo: Option<SeekmapEntry> = vfs.seekmap().and_then(|map| {
                let mut candidates: Vec<SeekmapEntry> = map
                    .leaf_entries()
                    .filter(|e| {
                        let path = e.path.to_ascii_lowercase();
                        let name = e.name.to_ascii_lowercase();
                        path.contains("title.dat/")
                            && name.starts_with("title_logo")
                            && (name.ends_with(".dds.phyre") || name.ends_with(".tga.phyre"))
                    })
                    .cloned()
                    .collect();
                candidates.sort_by(|a, b| a.name.cmp(&b.name));
                candidates
                    .iter()
                    .find(|e| e.name.eq_ignore_ascii_case("title_logo_1.dds.phyre"))
                    .cloned()
                    .or_else(|| candidates.into_iter().next())
            });
            if let Some(entry) = found_title_logo {
                if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                    if let Ok(layers) = decode_gim_or_bundle(&entry.name, &raw) {
                        if layers.first().is_some_and(is_valid_title_logo_image) {
                            return Ok(Some(ResolvedGimAsset {
                                path: entry.path,
                                layers: Arc::new(layers),
                            }));
                        }
                    }
                }
            }
            // Never fall back to `first.dat/logo` on Gen 3.0 — it contains opaque splash/warning
            // cards (`cero`, `tt00_bannamu`, ..., `tt04_attention`) rather than a game logo.
            return Ok(None);
        }
        let preferred_seekmap = ["sg_title_logo.gim.gz", "logo.gim.gz"];
        let mut candidate_entries: Vec<SeekmapEntry> = Vec::new();
        if let Some(map) = vfs.seekmap() {
            for want in preferred_seekmap {
                for entry in map.leaf_entries() {
                    let pl = entry.path.to_ascii_lowercase();
                    if entry.name.eq_ignore_ascii_case(want)
                        && pl.contains("title")
                        && !is_excluded_title_logo_path(&pl)
                        && !candidate_entries.iter().any(|c| c.path == entry.path)
                    {
                        candidate_entries.push(entry.clone());
                    }
                }
            }
        }
        for entry in candidate_entries {
            if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                if let Ok(layers) = decode_gim_or_bundle(&entry.path, &raw) {
                    if layers.first().is_some_and(is_valid_title_logo_image) {
                        return Ok(Some(ResolvedGimAsset {
                            path: entry.path,
                            layers: Arc::new(layers),
                        }));
                    }
                }
            }
        }
        if let Some(img) = self.load_ui_atlas(vfs, "sg_logo")? {
            if is_valid_title_logo_image(&img) {
                return Ok(Some(ResolvedGimAsset {
                    path: "first.dat/image_sharing/sg_logo".into(),
                    layers: Arc::new(vec![(*img).clone()]),
                }));
            }
        }
        if let Ok(first) = vfs.first_dat() {
            if let Ok(logo) = first.open_nested("logo") {
                for (i, e) in logo.entries().iter().enumerate() {
                    let low = e.name.to_ascii_lowercase();
                    if low.contains("guyzware")
                        && (low.ends_with(".gim") || low.ends_with(".gim.gz"))
                    {
                        let raw = logo.entry_bytes(i)?.to_vec();
                        if let Ok(layers) = decode_gim_or_bundle(&e.name, &raw) {
                            if layers.first().is_some_and(is_valid_title_logo_image) {
                                return Ok(Some(ResolvedGimAsset {
                                    path: format!("first.dat/logo/{}", e.name),
                                    layers: Arc::new(layers),
                                }));
                            }
                        }
                    }
                }
            }
        }
        Ok(None)
    }

    /// Decodes a UI sound effect (`Cursor` / `Confirm` / `Cancel`) directly from `first.dat/systemse`
    /// or Gen 1.0 loose `sound/se/` ADX files.
    pub fn decode_ui_sfx(
        &self,
        vfs: &mut MountedVfs,
        kind: UiSfxKind,
    ) -> Result<Option<DecodedAudio>> {
        if self.first_dat_systemse_names.is_empty() {
            if vfs.features().is_loose_filesystem && !self.loose_se_by_stem.is_empty() {
                let candidates: &[&str] = match kind {
                    UiSfxKind::Cursor => &["se0001", "se1001", "se001"],
                    UiSfxKind::Confirm => &["se0002", "se1002", "se002"],
                    UiSfxKind::Cancel => &["se0003", "se1003", "se003"],
                };
                for c in candidates {
                    if let Some(track) = self.decode_loose_se(vfs, c)? {
                        return Ok(Some(track.decoded));
                    }
                }
            }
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
        decode_bank_entry_cached(vfs, &bank, index, label, &self.bank_index_cache)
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
        inspect_bank_entry_cached(
            vfs,
            bank,
            track_id as usize,
            None,
            &self.bank_index_cache,
            &self.verified_audio_headers,
        )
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
        decode_bank_entry_cached(vfs, bank, track_id as usize, None, &self.bank_index_cache)
    }

    /// Inspects the CRI audio header for a sound effect (`OP 604`) via `selist.txt` + `se.afs`/`se.awb`/`first.dat/systemse` (or `SE.CPK` for `CpkAno`).
    pub fn inspect_se_header(
        &self,
        vfs: &mut MountedVfs,
        se_id: u32,
        se_list: Option<&SeList>,
    ) -> Result<Option<ResolvedAudioHeader>> {
        if self.generation == EngineGeneration::CpkAno {
            return self.inspect_ano_se_header(vfs, se_id);
        }
        let label = se_list
            .and_then(|list| list.entries.get(se_id as usize))
            .cloned();

        if let Some(ref bank) = self.se_bank {
            if let Some(hdr) = inspect_bank_entry_cached(
                vfs,
                bank,
                se_id as usize,
                label.as_deref(),
                &self.bank_index_cache,
                &self.verified_audio_headers,
            )? {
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

    /// Decodes a sound effect (`OP 604`) to PCM16 (or `SE.CPK` for `CpkAno`).
    pub fn decode_se(
        &mut self,
        vfs: &mut MountedVfs,
        se_id: u32,
        se_list: Option<&SeList>,
    ) -> Result<Option<ResolvedAudioTrack>> {
        if self.generation == EngineGeneration::CpkAno {
            return self.decode_ano_se(vfs, se_id);
        }
        let label = se_list
            .and_then(|list| list.entries.get(se_id as usize))
            .cloned();

        if let Some(ref bank) = self.se_bank {
            if let Some(track) = decode_bank_entry_cached(
                vfs,
                bank,
                se_id as usize,
                label.as_deref(),
                &self.bank_index_cache,
            )? {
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
        inspect_bank_entry_cached(
            vfs,
            bank,
            voice_id as usize,
            None,
            &self.bank_index_cache,
            &self.verified_audio_headers,
        )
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
        decode_bank_entry_cached(vfs, bank, voice_id as usize, None, &self.bank_index_cache)
    }

    fn pick_bgm_bank(&self, channel: u8) -> Option<&AudioBankRef> {
        if channel == 1 {
            // Verified empirically on Gen 1.1b (*Ookami Kakushi*, ULJM-05413),
            // Gen 2.0b (*Haruhi no Tsuisou*, ULJS-00371), Gen 2.0c (*Haganai Portable*,
            // ULJS-00459), and Gen 2.2 (*Henneko*, ULJM-06305): OP 602 carries track IDs
            // matching `se.afs`/`se.awb` ambient/looping SE.
            if matches!(
                self.generation,
                EngineGeneration::Gen1_1b
                    | EngineGeneration::Gen2_0b
                    | EngineGeneration::Gen2_0c
                    | EngineGeneration::Gen2_2
            ) {
                return self.se_bank.as_ref().or(self.bgm_bank_secondary.as_ref());
            }
            self.bgm_bank_secondary
                .as_ref()
                .or(self.bgm_bank_primary.as_ref())
        } else {
            self.bgm_bank_primary.as_ref()
        }
    }

    #[cfg(test)]
    pub(crate) fn bgm_bank_path(&self, channel: u8) -> Option<&str> {
        self.pick_bgm_bank(channel).map(|b| b.umd_path.as_str())
    }

    pub fn generation(&self) -> EngineGeneration {
        self.generation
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

fn psp_tex_to_gim(tex: DecodedPspTex, file_info: Option<String>) -> DecodedGim {
    DecodedGim {
        width: tex.width,
        height: tex.height,
        rgba: tex.rgba,
        pixel_format: GimPixelFormat::Rgba8888,
        swizzled: true,
        file_info,
    }
}

fn is_ano_fullscreen_psp(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    [
        "BG", "EVE", "SUB", "END", "LOG", "MEM", "OMA", "TITLE_0", "TODAY_BG", "HOME", "MAP_BG",
        "EMOTION",
    ]
    .iter()
    .any(|prefix| up.starts_with(prefix))
}

fn maybe_crop_ano_fullscreen(name: &str, tex: DecodedPspTex) -> Result<DecodedPspTex> {
    // Anohana full-screen `.PSP` textures are power-of-two 512×512 with 480×272
    // artwork in the top-left corner and chroma/solid padding outside it.
    if tex.width == 512 && tex.height == 512 && is_ano_fullscreen_psp(name) {
        Ok(tex.crop(0, 0, 480, 272)?)
    } else {
        Ok(tex)
    }
}

fn find_ano_uv_entry<'a>(table: &'a AnoUvTable, filename: &str) -> Option<&'a AnoUvEntry> {
    let up = filename.to_ascii_uppercase();
    let stem = up.strip_suffix(".PSP").unwrap_or(&up);
    let mut parts = stem.split('_');
    let ch_str = parts.next()?.strip_prefix("CHR")?;
    let v_str = parts.next()?;
    let pose_str = parts.next()?;
    let ch = u8::from_str_radix(ch_str, 16).ok()? as u16;
    let v = u8::from_str_radix(v_str, 16).ok()? as u16;
    let pose = u8::from_str_radix(pose_str, 16).ok()? as u16;
    let candidates = [(ch << 8) | pose, (ch << 8) | v, ch << 8];
    candidates
        .iter()
        .find_map(|&id| table.entries.iter().find(|e| e.tex_id == id))
}

/// Slices an *Anohana* `256×512` character `.PSP` sprite sheet into a layered
/// [`ResolvedPortraitAsset`] using its `dat_uv.dat` entry.
pub fn build_ano_portrait_asset(
    tex: &DecodedPspTex,
    uv: &AnoUvEntry,
    asset_path: String,
) -> Result<ResolvedPortraitAsset> {
    let body_w = if uv.layout_flag == 0 {
        tex.width.min(256)
    } else {
        tex.width.min(224)
    };
    let body_h = tex.height.min(288);
    let body = psp_tex_to_gim(tex.crop(0, 0, body_w, body_h)?, Some(asset_path.clone()));

    let [eu, ev, ew, eh] = uv.eye_rect;
    let [mu, mv, mw, mh] = uv.mouth_rect;
    let mut layers = Vec::with_capacity(1 + 4 * 6);
    layers.push(body);

    let mut expression_layers = BTreeMap::new();
    for expr in 0u32..4 {
        let mut face = [0usize; 3];
        let mut mouth = [0usize; 3];
        for blink in 0u32..3 {
            let (sx, sy) = if uv.layout_flag == 2 {
                // 3×4 grid: column = blink (0..3), row = expression (0..4)
                (eu as u32 + blink * ew as u32, ev as u32 + expr * eh as u32)
            } else {
                // 4×3 grid: column = expression (0..4), row = blink (0..3)
                (eu as u32 + expr * ew as u32, ev as u32 + blink * eh as u32)
            };
            if ew > 0 && eh > 0 && sx + ew as u32 <= tex.width && sy + eh as u32 <= tex.height {
                face[blink as usize] = layers.len();
                layers.push(psp_tex_to_gim(
                    tex.crop(sx, sy, ew as u32, eh as u32)?,
                    None,
                ));
            }
        }
        for open in 0u32..3 {
            let (sx, sy) = if uv.layout_flag == 0 {
                // 4×3 mouth grid with horizontal column stride equal to `eye_w`
                (mu as u32 + expr * ew as u32, mv as u32 + open * mh as u32)
            } else {
                // 1×12 vertical mouth strip at `(mu, mv)`
                (mu as u32, mv as u32 + (expr * 3 + open) * mh as u32)
            };
            if mw > 0 && mh > 0 && sx + mw as u32 <= tex.width && sy + mh as u32 <= tex.height {
                mouth[open as usize] = layers.len();
                layers.push(psp_tex_to_gim(
                    tex.crop(sx, sy, mw as u32, mh as u32)?,
                    None,
                ));
            }
        }
        expression_layers.insert(expr, ExpressionFrameLayers { face, mouth });
    }

    let layout = SpriteSheetLayout {
        canvas_size: [body_w as f32, body_h as f32],
        base_rect: [0.0, 0.0, body_w as f32, body_h as f32],
        face_rect: [
            uv.eye_dst[0] as f32,
            uv.eye_dst[1] as f32,
            ew as f32,
            eh as f32,
        ],
        mouth_rect: [
            uv.mouth_dst[0] as f32,
            uv.mouth_dst[1] as f32,
            mw as f32,
            mh as u32 as f32,
        ],
        expression_layers,
        default_expression: 0,
    };
    Ok(ResolvedPortraitAsset {
        path: asset_path,
        layers: Arc::new(layers),
        layout: Some(Arc::new(layout)),
    })
}

fn decode_acb_awb_cue(
    vfs: &mut MountedVfs,
    acb_path: &str,
    awb_path: &str,
    cue_name: &str,
) -> Result<Option<ResolvedAudioTrack>> {
    if !vfs.umd().exists(acb_path) || !vfs.umd().exists(awb_path) {
        return Ok(None);
    }
    let acb_bytes = vfs.umd_mut().read_file(acb_path)?;
    let acb = AcbCueTable::parse(&acb_bytes)?;
    let Some(awb_id) = acb.awb_id_for_name(cue_name.trim()) else {
        return Ok(None);
    };
    let reader = vfs.open_umd_reader(awb_path)?;
    let mut awb = AwbReader::open(reader)?;
    let Some(entry_idx) = resolve_awb_index(&awb, awb_id as usize) else {
        return Ok(None);
    };
    let raw = awb.read_entry(entry_idx)?;
    let decoded = decode_audio(&raw)?;
    Ok(Some(ResolvedAudioTrack {
        bank_path: awb_path.to_string(),
        track_label: cue_name.trim().to_string(),
        decoded,
    }))
}

/// Decodes either a standalone GIM (raw or gzipped), a 13/22-slot nameless-GPDA bust-up bundle,
/// or a GPDA-wrapped multi-layer GIM sprite bundle.
pub fn decode_gim_or_bundle(label: &str, raw: &[u8]) -> Result<Vec<DecodedGim>> {
    Ok(decode_gim_bundle_with_layout(label, raw)?.0)
}

/// Parses `x,y,w,h` comma-separated lines from a layered character-sprite metadata entry.
fn parse_rect_list(text: &str) -> Vec<[f32; 4]> {
    text.lines()
        .filter_map(|line| {
            let vals: Vec<f32> = line
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .filter_map(|s| s.parse::<f32>().ok())
                .collect();
            if vals.len() >= 4
                && vals[0].is_finite()
                && vals[1].is_finite()
                && vals[2].is_finite()
                && vals[3].is_finite()
                && vals[2] > 0.0
                && vals[3] > 0.0
            {
                Some([vals[0], vals[1], vals[2], vals[3]])
            } else {
                None
            }
        })
        .collect()
}

fn resolve_funi_motion_entry(
    funi: &FuniArchive,
    union_actions: &UnionActorActionTable,
    actor_query: &str,
    preferred_motion: &str,
) -> Option<(usize, String)> {
    let pref = preferred_motion.trim();
    if pref.is_empty() {
        return None;
    }
    if let Some(e) = funi.find_motion_entry(pref, None) {
        return Some((e.index, pref.to_string()));
    }
    for directives in union_actions.action_motion_candidates(actor_query, pref) {
        // Prefer full-body movement track (`"全体"`) before secondary tracks (hair/ribbon/chest)
        for pass in 0..2 {
            for dir in directives {
                let is_body = dir.movement_name == "全体";
                if (pass == 0 && !is_body) || (pass == 1 && is_body) {
                    continue;
                }
                if let Some(e) = funi.find_motion_entry(&dir.motion_name, Some(&dir.movement_name))
                {
                    return Some((e.index, pref.to_string()));
                }
            }
        }
    }
    None
}

/// Crops a `512×512` background `.gim` (e.g. Gen 2.0b `MG_BG*.funi` textures) whose right
/// margin (`482..512`, allowing 1–2 px bilinear edge bleed past `480`) and/or bottom margin
/// (`274..512`) are solid near-black padding down to `480×512` or `480×272`.
pub(crate) fn crop_padded_512_right_black_bar(src: &DecodedGim) -> Option<DecodedGim> {
    if src.width != 512 || src.height != 512 || src.rgba.len() != 512 * 512 * 4 {
        return None;
    }
    let has_content_in_right_pad = (0..512usize).any(|y| {
        let row_start = (y * 512 + 482) * 4;
        let row_end = (y * 512 + 512) * 4;
        src.rgba[row_start..row_end]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 4 || px[1] > 4 || px[2] > 4)
    });
    if has_content_in_right_pad {
        return None;
    }
    let has_content_in_bottom_pad = (274..512usize).any(|y| {
        let row_start = y * 512 * 4;
        let row_end = (y * 512 + 480) * 4;
        src.rgba[row_start..row_end]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 4 || px[1] > 4 || px[2] > 4)
    });
    let h = if has_content_in_bottom_pad { 512 } else { 272 };
    Some(crop_gim(src, 0, 0, 480, h))
}

/// Crops a `512×512` top-aligned Gen 1.0 background/CG texture whose bottom rows are 100%
/// transparent padding (e.g. `cg001_0.gim` = `512×300`, `bg001_0.gim` = `512×405`).
/// Returns `None` when the texture is not a padded `512×512` layer.
pub(crate) fn crop_padded_512_top_layer(src: &DecodedGim) -> Option<DecodedGim> {
    if src.width != 512 || src.height != 512 || src.rgba.len() != 512 * 512 * 4 {
        return None;
    }
    let mut last_opaque_row: Option<u32> = None;
    for y in (0..src.height).rev() {
        let row_start = (y as usize) * 512 * 4;
        let row_end = row_start + 512 * 4;
        if src.rgba[row_start..row_end]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[3] > 0)
        {
            last_opaque_row = Some(y);
            break;
        }
    }
    let h = last_opaque_row? + 1;
    if (200..508).contains(&h) {
        Some(crop_gim(src, 0, 0, 512, h))
    } else {
        None
    }
}

fn crop_gim(src: &DecodedGim, x: u32, y: u32, w: u32, h: u32) -> DecodedGim {
    let w = w.max(1);
    let h = h.max(1);
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    for row in 0..h {
        let sy = y + row;
        if sy >= src.height {
            break;
        }
        for col in 0..w {
            let sx = x + col;
            if sx >= src.width {
                break;
            }
            let si = ((sy as usize) * (src.width as usize) + (sx as usize)) * 4;
            let di = ((row as usize) * (w as usize) + (col as usize)) * 4;
            rgba[di..di + 4].copy_from_slice(&src.rgba[si..si + 4]);
        }
    }
    DecodedGim {
        width: w,
        height: h,
        rgba,
        pixel_format: src.pixel_format,
        swizzled: src.swizzled,
        file_info: src.file_info.clone(),
    }
}

/// Attempts to parse a Gen 1.1 Toradora-style layered character GPDA sprite bundle:
/// entry 0 = base placement rect, entry 1 = face + mouth frame rects, entry 2 = base body GIM,
/// entries `3 + k` = expression `k` face/blink/mouth atlas GIMs (some may be empty padding slots).
/// Each base/frame is pre-cropped into its own texture so sub-rect sampling never bleeds
/// adjacent atlas frames or transparent padding into visible sprite seams.
fn try_decode_layered_character_sprite(
    bundle: &GpdaArchive<'_>,
) -> Result<Option<(Vec<DecodedGim>, SpriteSheetLayout)>> {
    if bundle.entries().len() < 4 {
        return Ok(None);
    }
    let meta0 = match std::str::from_utf8(bundle.entry_bytes(0)?) {
        Ok(s) => s,
        Err(_) => return Ok(None),
    };
    let meta1 = match std::str::from_utf8(bundle.entry_bytes(1)?) {
        Ok(s) => s,
        Err(_) => return Ok(None),
    };
    let base_rects = parse_rect_list(meta0);
    let frame_rects = parse_rect_list(meta1);
    if base_rects.is_empty() || frame_rects.len() < 2 {
        return Ok(None);
    }
    let base_rect = base_rects[0];
    let face_rect = frame_rects[0];
    let mouth_rect = frame_rects[1];
    let base_w = base_rect[2].round().max(1.0) as u32;
    let base_h = base_rect[3].round().max(1.0) as u32;
    let face_w = face_rect[2].round().max(1.0) as u32;
    let face_h = face_rect[3].round().max(1.0) as u32;
    let mouth_w = mouth_rect[2].round().max(1.0) as u32;
    let mouth_h = mouth_rect[3].round().max(1.0) as u32;

    let base_raw = bundle.entry_bytes(2)?;
    if base_raw.is_empty() {
        return Ok(None);
    }
    let base_dec = maybe_gunzip(base_raw)?;
    if base_dec.len() < GIM_MAGIC.len() || &base_dec[0..GIM_MAGIC.len()] != GIM_MAGIC {
        return Ok(None);
    }
    let base_gim = decode_gim(&base_dec)?;
    if base_gim.width < base_w || base_gim.height < base_h {
        return Ok(None);
    }
    let cropped_base = crop_gim(
        &base_gim,
        base_rect[0].round().max(0.0) as u32,
        base_rect[1].round().max(0.0) as u32,
        base_w,
        base_h,
    );
    let mut layers = vec![cropped_base];
    let mut expression_layers = BTreeMap::new();
    let min_sheet_w = face_w.max(mouth_w);
    let min_sheet_h = face_h * 3 + mouth_h * 3;
    for entry_idx in 3..bundle.entries().len() {
        let raw = bundle.entry_bytes(entry_idx)?;
        if raw.is_empty() {
            continue;
        }
        let sub_dec = maybe_gunzip(raw)?;
        if sub_dec.len() < GIM_MAGIC.len() || &sub_dec[0..GIM_MAGIC.len()] != GIM_MAGIC {
            continue;
        }
        let Ok(sheet) = decode_gim(&sub_dec) else {
            continue;
        };
        if sheet.width < min_sheet_w || sheet.height < min_sheet_h {
            continue;
        }
        let mut face = [0usize; 3];
        for (row, slot) in face.iter_mut().enumerate() {
            let frame = crop_gim(&sheet, 0, row as u32 * face_h, face_w, face_h);
            *slot = layers.len();
            layers.push(frame);
        }
        let mut mouth = [0usize; 3];
        for (row, slot) in mouth.iter_mut().enumerate() {
            let frame = crop_gim(
                &sheet,
                0,
                face_h * 3 + row as u32 * mouth_h,
                mouth_w,
                mouth_h,
            );
            *slot = layers.len();
            layers.push(frame);
        }
        expression_layers.insert(
            (entry_idx - 3) as u32,
            ExpressionFrameLayers { face, mouth },
        );
    }
    if expression_layers.is_empty() {
        return Ok(None);
    }
    let default_expression = if expression_layers.contains_key(&0) {
        0
    } else {
        expression_layers.keys().next().copied().unwrap_or(0)
    };
    let layout = SpriteSheetLayout {
        canvas_size: [base_rect[2], base_rect[3]],
        base_rect,
        face_rect,
        mouth_rect,
        expression_layers,
        default_expression,
    };
    Ok(Some((layers, layout)))
}

/// Decodes a GIM / sprite bundle and returns optional layered character-sheet layout metadata
/// (`image_charactor/*.gim` GPDA bundles with base + face/mouth expression atlas sheets).
pub fn decode_gim_bundle_with_layout(
    label: &str,
    raw: &[u8],
) -> Result<(Vec<DecodedGim>, Option<Arc<SpriteSheetLayout>>)> {
    let dec = maybe_gunzip(raw)?;
    if GpdaArchive::is_gpda(&dec) {
        let bundle = GpdaArchive::parse(&dec)?;
        if let Some((layers, layout)) = try_decode_layered_character_sprite(&bundle)? {
            return Ok((layers, Some(Arc::new(layout))));
        }
    }
    if is_phyre(&dec) {
        return Ok((vec![decode_phyre_texture_as_gim(&dec)?], None));
    }
    if BustUpBundle::is_bustup_bundle(&dec) {
        let bundle = BustUpBundle::parse(&dec)?;
        let mut layers = vec![bundle.decode_base()?];
        for slot in bundle.non_empty_patch_slots() {
            if let Some(patch) = bundle.decode_patch(slot)? {
                layers.push(patch);
            }
        }
        return Ok((layers, None));
    }
    if GpdaArchive::is_gpda(&dec) {
        let bundle = GpdaArchive::parse(&dec)?;
        let mut layers = Vec::new();
        for idx in 0..bundle.entries().len() {
            let sub_raw = bundle.entry_bytes(idx)?;
            if sub_raw.is_empty() {
                continue;
            }
            let sub_dec = maybe_gunzip(sub_raw)?;
            if sub_dec.len() >= GIM_MAGIC.len() && &sub_dec[0..GIM_MAGIC.len()] == GIM_MAGIC {
                layers.push(decode_gim(&sub_dec)?);
            } else if is_phyre(&sub_dec) {
                layers.push(decode_phyre_texture_as_gim(&sub_dec)?);
            }
        }
        if layers.is_empty() {
            return Err(EngineError::Runtime(format!(
                "GPDA sprite bundle {label} contains 0 GIM layers"
            )));
        }
        Ok((layers, None))
    } else if is_phyre(&dec) {
        Ok((vec![decode_phyre_texture_as_gim(&dec)?], None))
    } else {
        Ok((vec![decode_gim(&dec)?], None))
    }
}

struct DecodedBundleTex {
    key: String,
    name_low: String,
    header_low: String,
    raw_len: usize,
    img: Arc<DecodedGim>,
}

fn infer_gen3_part_role(mesh_name: &str, is_stage: bool) -> Gen3PhyrePartRole {
    if is_stage {
        return Gen3PhyrePartRole::Stage;
    }
    let stem = mesh_name
        .trim()
        .trim_end_matches(".phyre")
        .trim_end_matches(".dae");
    if let Some((_, bone)) = stem.split_once('+') {
        let bone = bone.trim();
        if !bone.is_empty() {
            return Gen3PhyrePartRole::Accessory {
                attach_bone: bone.to_string(),
            };
        }
    }
    let low = stem.to_ascii_lowercase();
    if low.ends_with("_body") || low.contains("_body_") {
        Gen3PhyrePartRole::Body
    } else if low.ends_with("_hair") || low.contains("_hair_") {
        Gen3PhyrePartRole::Hair
    } else if low.ends_with("_face") || low.contains("_base_face") {
        Gen3PhyrePartRole::Face
    } else {
        Gen3PhyrePartRole::Other
    }
}

fn should_keep_gen3_mesh(bundle_norm: &str, mesh_name: &str, is_stage: bool) -> bool {
    if is_stage {
        return true;
    }
    let stem = mesh_name
        .trim()
        .to_ascii_lowercase()
        .trim_end_matches(".phyre")
        .trim_end_matches(".dae")
        .to_string();
    if stem.contains('+') {
        return true;
    }
    // Exact bundle prefix matches (e.g. `kirino_uni_a_body`, `kirino_uni_a_hair`).
    if stem == format!("{bundle_norm}_body") || stem == format!("{bundle_norm}_hair") {
        return true;
    }
    // Bare-foot `_h` suffix bundles (e.g. `kanako_clo_b_h` matching `kanako_clo_b_body`/`_hair`).
    if let Some(base) = bundle_norm.strip_suffix("_h") {
        if stem == format!("{base}_body") || stem == format!("{base}_hair") {
            return true;
        }
    }
    // Shared heroine face mesh (e.g. `kirino_base_face` for `kirino_*`).
    if let Some(heroine_prefix) = bundle_norm.split('_').next() {
        if stem == format!("{heroine_prefix}_base_face") || stem == format!("{heroine_prefix}_face")
        {
            return true;
        }
    }
    false
}

fn match_gen3_texture_key(tex_ref: &str, tex_entries: &[DecodedBundleTex]) -> Option<String> {
    let ref_norm = tex_ref.trim().replace('\\', "/").to_ascii_lowercase();
    let ref_clean = ref_norm.trim_start_matches("./").trim_start_matches("../");
    if ref_clean.is_empty() {
        return None;
    }
    // 1. Exact embedded subpath match (disambiguates duplicate `kirino_base_face.dds.phyre`).
    if let Some(found) = tex_entries
        .iter()
        .filter(|t| t.header_low.contains(ref_clean))
        .max_by_key(|t| t.raw_len)
    {
        return Some(found.key.clone());
    }
    // 2. Match trailing filename + parent dir hint (e.g. `kirino_face/sourceimages/kirino_base_face.dds`).
    let ref_tail = ref_clean
        .rsplit_once('/')
        .map(|(dir, file)| {
            let parent = dir.rsplit('/').next().unwrap_or(dir);
            format!("{parent}/{file}")
        })
        .unwrap_or_else(|| ref_clean.to_string());
    if let Some(found) = tex_entries
        .iter()
        .filter(|t| t.header_low.contains(&ref_tail))
        .max_by_key(|t| t.raw_len)
    {
        return Some(found.key.clone());
    }
    // 3. Stem match, preferring highest-resolution/mip count entry when duplicated.
    let ref_stem = ref_clean
        .rsplit('/')
        .next()
        .unwrap_or(ref_clean)
        .trim_end_matches(".phyre")
        .trim_end_matches(".dds")
        .trim_end_matches(".tga")
        .trim_end_matches(".png");
    if let Some(found) = tex_entries
        .iter()
        .filter(|t| {
            let t_stem = t
                .name_low
                .trim_end_matches(".phyre")
                .trim_end_matches(".dds")
                .trim_end_matches(".tga")
                .trim_end_matches(".png");
            t_stem == ref_stem
        })
        .max_by_key(|t| t.raw_len)
    {
        return Some(found.key.clone());
    }
    tex_entries
        .iter()
        .filter(|t| t.header_low.contains(ref_stem))
        .max_by_key(|t| t.raw_len)
        .map(|t| t.key.clone())
}

fn decode_gen3_phyre_gpda_bundle(
    norm: &str,
    dec_bundle: &[u8],
    is_stage: bool,
) -> Result<Option<Gen3PhyreModelBundle>> {
    let gpda = GpdaArchive::parse(dec_bundle)?;
    let mut tex_entries: Vec<DecodedBundleTex> = Vec::new();
    let mut all_meshes: Vec<(String, Arc<PhyreMesh>)> = Vec::new();

    for (idx, e) in gpda.entries().iter().enumerate() {
        let payload = gpda.entry_bytes(idx)?;
        if payload.is_empty() {
            continue;
        }
        let dec = maybe_gunzip(payload)?;
        let name_low = e.name.to_ascii_lowercase();
        if name_low.ends_with(".dds.phyre") || name_low.ends_with(".tga.phyre") {
            if let Ok(gim) = decode_phyre_texture_as_gim(&dec) {
                let meta_len = dec.len().min(8192);
                let header_low = String::from_utf8_lossy(&dec[..meta_len])
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                let key = format!("phyre:{norm}:{idx}:{}", e.name);
                tex_entries.push(DecodedBundleTex {
                    key,
                    name_low,
                    header_low,
                    raw_len: dec.len(),
                    img: Arc::new(gim),
                });
            }
        } else if name_low.ends_with(".dae.phyre") || is_phyre_mesh(&dec) {
            if let Ok(mesh) = decode_phyre_mesh(&dec) {
                if !mesh.submeshes.is_empty() {
                    all_meshes.push((e.name.clone(), Arc::new(mesh)));
                }
            }
        } else if is_phyre(&dec) {
            if let Ok(gim) = decode_phyre_texture_as_gim(&dec) {
                let meta_len = dec.len().min(8192);
                let header_low = String::from_utf8_lossy(&dec[..meta_len])
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                let key = format!("phyre:{norm}:{idx}:{}", e.name);
                tex_entries.push(DecodedBundleTex {
                    key,
                    name_low,
                    header_low,
                    raw_len: dec.len(),
                    img: Arc::new(gim),
                });
            } else if let Ok(mesh) = decode_phyre_mesh(&dec) {
                if !mesh.submeshes.is_empty() {
                    all_meshes.push((e.name.clone(), Arc::new(mesh)));
                }
            }
        }
    }

    if all_meshes.is_empty() {
        return Ok(None);
    }

    // Filter out embedded fallback costumes (e.g. `uni_b` in `kirino_uni_a.dat`, `whi` in `kanako_bla.dat`).
    let mut raw_meshes: Vec<(String, Arc<PhyreMesh>)> = all_meshes
        .iter()
        .filter(|(name, _)| should_keep_gen3_mesh(norm, name, is_stage))
        .cloned()
        .collect();
    if raw_meshes.is_empty() {
        raw_meshes = all_meshes;
    }

    // Ensure deterministic draw order: Body -> Hair -> Face -> Accessory -> Stage -> Other.
    raw_meshes.sort_by_key(|(name, _)| match infer_gen3_part_role(name, is_stage) {
        Gen3PhyrePartRole::Stage => 0u8,
        Gen3PhyrePartRole::Body => 1,
        Gen3PhyrePartRole::Hair => 2,
        Gen3PhyrePartRole::Face => 3,
        Gen3PhyrePartRole::Accessory { .. } => 4,
        Gen3PhyrePartRole::Other => 5,
    });

    let mut meshes = Vec::with_capacity(raw_meshes.len());
    let mut parts = Vec::with_capacity(raw_meshes.len());
    for (mesh_name, mesh) in raw_meshes {
        let role = infer_gen3_part_role(&mesh_name, is_stage);
        let mesh_low = mesh_name.to_ascii_lowercase();

        // Fallback default texture key for legacy callers or segments missing resolved refs.
        let mut default_texture_key: Option<String> = None;
        for tex_ref in &mesh.texture_refs {
            if let Some(k) = match_gen3_texture_key(tex_ref, &tex_entries) {
                default_texture_key = Some(k);
                break;
            }
        }
        if default_texture_key.is_none() {
            for kw in ["hair", "face", "eye", "body", "cloth", "uni", "clo"] {
                if mesh_low.contains(kw) {
                    if let Some(found) = tex_entries
                        .iter()
                        .filter(|t| t.name_low.contains(kw))
                        .max_by_key(|t| t.raw_len)
                    {
                        default_texture_key = Some(found.key.clone());
                        break;
                    }
                }
            }
        }
        if default_texture_key.is_none() {
            default_texture_key = tex_entries.first().map(|t| t.key.clone());
        }

        // Exact per-segment texture binding via `sub.resolved_texture_ref`.
        let mut segment_textures = Vec::with_capacity(mesh.submeshes.len());
        for sub in &mesh.submeshes {
            let seg_key = sub
                .resolved_texture_ref
                .as_deref()
                .and_then(|r| match_gen3_texture_key(r, &tex_entries))
                .or_else(|| {
                    mesh.materials
                        .iter()
                        .find(|m| m.material_index == sub.material_index)
                        .and_then(|m| m.texture_ref.as_deref())
                        .and_then(|r| match_gen3_texture_key(r, &tex_entries))
                })
                .or_else(|| default_texture_key.clone());
            segment_textures.push(seg_key);
        }

        meshes.push((
            mesh_name.clone(),
            Arc::clone(&mesh),
            default_texture_key.clone(),
        ));
        parts.push(Gen3PhyrePart {
            mesh_name,
            role,
            mesh,
            segment_textures,
            default_texture_key,
        });
    }

    let textures: HashMap<String, Arc<DecodedGim>> =
        tex_entries.into_iter().map(|t| (t.key, t.img)).collect();

    Ok(Some(Gen3PhyreModelBundle {
        bundle_name: norm.to_string(),
        meshes,
        parts,
        textures,
    }))
}

fn load_cached_bank_index(
    vfs: &MountedVfs,
    bank: &AudioBankRef,
    cache: &Mutex<HashMap<String, Arc<CachedBankIndex>>>,
) -> Result<Arc<CachedBankIndex>> {
    if let Ok(guard) = cache.lock() {
        if let Some(idx) = guard.get(&bank.umd_path) {
            return Ok(Arc::clone(idx));
        }
    }
    let reader = vfs.open_umd_reader(&bank.umd_path)?;
    let kind = if bank.is_afs {
        let afs = AfsReader::open(reader)?;
        CachedBankKind::Afs(afs.entries().to_vec())
    } else {
        let awb = AwbReader::open(reader)?;
        let entries = awb.entries().to_vec();
        let mut cue_to_idx = HashMap::with_capacity(entries.len());
        for (i, e) in entries.iter().enumerate() {
            cue_to_idx.entry(e.cue_id).or_insert(i);
        }
        CachedBankKind::Awb {
            entries,
            cue_to_idx,
        }
    };
    let index = Arc::new(CachedBankIndex { kind });
    if let Ok(mut guard) = cache.lock() {
        guard.insert(bank.umd_path.clone(), Arc::clone(&index));
    }
    Ok(index)
}

fn read_reader_range<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    len: usize,
) -> std::io::Result<Vec<u8>> {
    reader.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(buf)
}

fn resolve_cached_awb_index(
    entries: &[AwbEntry],
    cue_to_idx: &HashMap<u32, usize>,
    id: usize,
) -> Option<usize> {
    if id < entries.len() && entries[id].cue_id as usize == id {
        return Some(id);
    }
    if let Ok(cue) = u32::try_from(id) {
        if let Some(&idx) = cue_to_idx.get(&cue) {
            return Some(idx);
        }
    }
    if id < entries.len() {
        Some(id)
    } else {
        None
    }
}

fn inspect_bank_entry_cached(
    vfs: &MountedVfs,
    bank: &AudioBankRef,
    id: usize,
    override_label: Option<&str>,
    index_cache: &Mutex<HashMap<String, Arc<CachedBankIndex>>>,
    header_cache: &Mutex<HashMap<(String, u32), ResolvedAudioHeader>>,
) -> Result<Option<ResolvedAudioHeader>> {
    if let Ok(cue_u32) = u32::try_from(id) {
        if let Ok(guard) = header_cache.lock() {
            if let Some(cached) = guard.get(&(bank.umd_path.clone(), cue_u32)) {
                return Ok(Some(cached.clone()));
            }
        }
    }
    let idx = load_cached_bank_index(vfs, bank, index_cache)?;
    let (offset, read_len, label) = match &idx.kind {
        CachedBankKind::Afs(entries) => {
            let Some(e) = entries.get(id) else {
                return Ok(None);
            };
            let label = override_label
                .map(str::to_string)
                .or_else(|| e.name.clone())
                .unwrap_or_else(|| format!("track_{id:05}"));
            (e.offset as u64, (e.size as usize).min(2048), label)
        }
        CachedBankKind::Awb {
            entries,
            cue_to_idx,
        } => {
            let Some(entry_idx) = resolve_cached_awb_index(entries, cue_to_idx, id) else {
                return Ok(None);
            };
            let e = &entries[entry_idx];
            let label = override_label
                .map(str::to_string)
                .unwrap_or_else(|| format!("cue_{:05}", e.cue_id));
            (e.offset, (e.size as usize).min(2048), label)
        }
    };
    let mut reader = vfs.open_umd_reader(&bank.umd_path)?;
    let prefix = read_reader_range(&mut reader, offset, read_len)?;
    let info = inspect_audio(&prefix)?;
    let resolved = ResolvedAudioHeader {
        bank_path: bank.umd_path.clone(),
        track_label: label,
        info,
    };
    if let Ok(cue_u32) = u32::try_from(id) {
        if let Ok(mut guard) = header_cache.lock() {
            guard.insert((bank.umd_path.clone(), cue_u32), resolved.clone());
        }
    }
    Ok(Some(resolved))
}

fn decode_bank_entry_cached(
    vfs: &MountedVfs,
    bank: &AudioBankRef,
    id: usize,
    override_label: Option<&str>,
    index_cache: &Mutex<HashMap<String, Arc<CachedBankIndex>>>,
) -> Result<Option<ResolvedAudioTrack>> {
    let idx = load_cached_bank_index(vfs, bank, index_cache)?;
    let (offset, read_len, label) = match &idx.kind {
        CachedBankKind::Afs(entries) => {
            let Some(e) = entries.get(id) else {
                return Ok(None);
            };
            let label = override_label
                .map(str::to_string)
                .or_else(|| e.name.clone())
                .unwrap_or_else(|| format!("track_{id:05}"));
            (e.offset as u64, e.size as usize, label)
        }
        CachedBankKind::Awb {
            entries,
            cue_to_idx,
        } => {
            let Some(entry_idx) = resolve_cached_awb_index(entries, cue_to_idx, id) else {
                return Ok(None);
            };
            let e = &entries[entry_idx];
            let label = override_label
                .map(str::to_string)
                .unwrap_or_else(|| format!("cue_{:05}", e.cue_id));
            (e.offset, e.size as usize, label)
        }
    };
    let mut reader = vfs.open_umd_reader(&bank.umd_path)?;
    let raw = read_reader_range(&mut reader, offset, read_len)?;
    let decoded = decode_audio(&raw)?;
    Ok(Some(ResolvedAudioTrack {
        bank_path: bank.umd_path.clone(),
        track_label: label,
        decoded,
    }))
}

fn is_excluded_title_backdrop_path(path_lower: &str) -> bool {
    path_lower.contains("image_block")
        || path_lower.contains("block_title")
        || path_lower.contains("minigame")
        || path_lower.contains("/logo/")
}

fn is_excluded_title_logo_path(path_lower: &str) -> bool {
    path_lower.contains("image_block")
        || path_lower.contains("block_title")
        || path_lower.contains("minigame")
}

fn is_valid_title_logo_image(img: &DecodedGim) -> bool {
    if img.width == 0 || img.height == 0 {
        return false;
    }
    if img.height > img.width && img.height as f32 > img.width as f32 * 1.15 {
        return false;
    }
    let total = (img.width as usize).saturating_mul(img.height as usize);
    if total == 0 || img.rgba.len() < total * 4 {
        return false;
    }
    // Reject opaque full-rectangle splash cards (require meaningful alpha transparency).
    let opaque = img
        .rgba
        .chunks_exact(4)
        .take(total)
        .filter(|px| px[3] >= 220)
        .count();
    opaque.saturating_mul(100) / total < 96
}

fn is_excluded_title_backdrop_name(name_lower: &str) -> bool {
    const EXCLUDED_SUBSTRS: &[&str] = &[
        "logo",
        "cursor",
        "cursol",
        "icon",
        "slider",
        "thumb",
        "help",
        "menu",
        "button",
        "pointer",
        "bar.",
        "line.",
        "star.",
        "plus.",
        "select",
        "copyright",
        "chara",
        "empty",
        "blank",
        "focus",
        "item",
        "window",
        "disc",
        "new.",
        "page.",
        "start.",
        "go.",
        "scg",
        "ex_",
    ];
    EXCLUDED_SUBSTRS.iter().any(|s| name_lower.contains(s))
}

fn is_valid_title_backdrop_image(img: &DecodedGim) -> bool {
    if img.width < 320 || img.height < 180 || img.width < img.height {
        return false;
    }
    let total = (img.width as usize).saturating_mul(img.height as usize);
    if total == 0 || img.rgba.len() < total * 4 {
        return false;
    }
    let mut opaque = 0usize;
    let mut pure_white = 0usize;
    for px in img.rgba.chunks_exact(4).take(total) {
        if px[3] >= 220 {
            opaque += 1;
            if px[0] >= 245 && px[1] >= 245 && px[2] >= 245 {
                pure_white += 1;
            }
        }
    }
    let opaque_ratio = opaque as f32 / total as f32;
    let white_ratio = pure_white as f32 / total as f32;
    // Reject alpha-mask overlays (<75% opaque) and blank/nearly-white cutout canvases (>80% pure white).
    opaque_ratio >= 0.75 && white_ratio <= 0.80
}

#[allow(dead_code)]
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

#[allow(dead_code)]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crops_padded_512x512_top_aligned_layers_and_preserves_full_frames() {
        let mut rgba = vec![0u8; 512 * 512 * 4];
        for y in 0..300 {
            for x in 0..512 {
                let i = (y * 512 + x) * 4;
                rgba[i] = 120;
                rgba[i + 1] = 180;
                rgba[i + 2] = 220;
                rgba[i + 3] = 255;
            }
        }
        let padded = DecodedGim {
            width: 512,
            height: 512,
            rgba,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        let cropped = crop_padded_512_top_layer(&padded).expect("crops 512x300 content");
        assert_eq!(cropped.width, 512);
        assert_eq!(cropped.height, 300);
        assert_eq!(cropped.rgba.len(), 512 * 300 * 4);

        let full = DecodedGim {
            width: 512,
            height: 512,
            rgba: vec![255u8; 512 * 512 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(crop_padded_512_top_layer(&full).is_none());
    }

    #[test]
    fn crops_padded_512x512_right_black_bar() {
        let mut rgba = vec![0u8; 512 * 512 * 4];
        for y in 0..512 {
            for x in 0..480 {
                let i = (y * 512 + x) * 4;
                rgba[i..i + 4].copy_from_slice(&[120, 90, 60, 255]);
            }
            for x in 480..512 {
                let i = (y * 512 + x) * 4;
                rgba[i..i + 4].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
        let padded = DecodedGim {
            width: 512,
            height: 512,
            rgba,
            pixel_format: ogw_gfx::GimPixelFormat::Rgba5650,
            swizzled: false,
            file_info: None,
        };
        let cropped = crop_padded_512_right_black_bar(&padded).expect("crops 480x512");
        assert_eq!((cropped.width, cropped.height), (480, 512));

        // 480x272 content embedded in 512x512 with 1px bleed at x=480 crops to 480x272
        let mut rgba272 = vec![0u8; 512 * 512 * 4];
        for y in 0..272 {
            for x in 0..=480 {
                let i = (y * 512 + x) * 4;
                rgba272[i..i + 4].copy_from_slice(&[80, 120, 160, 255]);
            }
        }
        let padded272 = DecodedGim {
            width: 512,
            height: 512,
            rgba: rgba272,
            pixel_format: ogw_gfx::GimPixelFormat::Rgba5650,
            swizzled: false,
            file_info: None,
        };
        let cropped272 = crop_padded_512_right_black_bar(&padded272).expect("crops 480x272");
        assert_eq!((cropped272.width, cropped272.height), (480, 272));

        let mut non_black = padded;
        let idx = (10 * 512 + 500) * 4;
        non_black.rgba[idx] = 200;
        assert!(crop_padded_512_right_black_bar(&non_black).is_none());
    }
}

#[cfg(test)]
mod ano_tests {
    use super::*;
    use ogw_gfx::PspTexFormat;

    fn make_solid_psp(w: u32, h: u32) -> DecodedPspTex {
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                rgba[off] = (x & 0xFF) as u8;
                rgba[off + 1] = (y & 0xFF) as u8;
                rgba[off + 2] = 0xAA;
                rgba[off + 3] = 0xFF;
            }
        }
        DecodedPspTex {
            width: w,
            height: h,
            format: PspTexFormat::Index8Rgba8888,
            id_or_hash: 0,
            pad0: 0,
            pad1: 0,
            rgba,
        }
    }

    #[test]
    fn crops_fullscreen_ano_bg_only() {
        let bg = make_solid_psp(512, 512);
        let cropped = maybe_crop_ano_fullscreen("BG051_01_00.PSP", bg.clone()).unwrap();
        assert_eq!((cropped.width, cropped.height), (480, 272));
        let ui = maybe_crop_ano_fullscreen("ADV_00.PSP", bg).unwrap();
        assert_eq!((ui.width, ui.height), (512, 512));
    }

    #[test]
    fn slices_ano_portrait_for_all_three_uv_layouts() {
        let tex = make_solid_psp(256, 512);
        let uv_table = AnoUvTable {
            entries: vec![
                AnoUvEntry {
                    tex_id: 0x0100,
                    mouth_rect: [0, 396, 24, 20],
                    mouth_dst: [101, 84],
                    eye_rect: [0, 288, 52, 36],
                    eye_dst: [86, 59],
                    layout_flag: 0,
                },
                AnoUvEntry {
                    tex_id: 0x2100,
                    mouth_rect: [224, 0, 28, 24],
                    mouth_dst: [96, 108],
                    eye_rect: [0, 288, 64, 44],
                    eye_dst: [77, 73],
                    layout_flag: 1,
                },
                AnoUvEntry {
                    tex_id: 0x2500,
                    mouth_rect: [224, 0, 24, 20],
                    mouth_dst: [98, 113],
                    eye_rect: [0, 288, 76, 56],
                    eye_dst: [72, 71],
                    layout_flag: 2,
                },
            ],
        };

        assert_eq!(
            find_ano_uv_entry(&uv_table, "CHR01_00_00_01.PSP")
                .unwrap()
                .tex_id,
            0x0100
        );
        // Layout 0: body 256x288, expression 1 eye starts at x=52, y=288; mouth starts at x=52, y=396
        let p0 = build_ano_portrait_asset(&tex, &uv_table.entries[0], "CHR01.PSP".into()).unwrap();
        let l0 = p0.layout.as_ref().unwrap();
        assert_eq!(l0.canvas_size, [256.0, 288.0]);
        let e1 = &l0.expression_layers[&1];
        assert_eq!(
            &p0.layers[e1.face[0]].rgba[0..4],
            &[52, 288u32 as u8, 0xAA, 0xFF]
        );
        assert_eq!(
            &p0.layers[e1.mouth[0]].rgba[0..4],
            &[52, 396u32 as u8, 0xAA, 0xFF]
        );

        // Layout 1: body 224x288, expression 1 mouth 2 is at x=224, y=(1*3+2)*24=120
        let p1 = build_ano_portrait_asset(&tex, &uv_table.entries[1], "CHR21.PSP".into()).unwrap();
        let l1 = p1.layout.as_ref().unwrap();
        assert_eq!(l1.canvas_size, [224.0, 288.0]);
        let e1_m2 = l1.expression_layers[&1].mouth[2];
        assert_eq!(&p1.layers[e1_m2].rgba[0..4], &[224, 120, 0xAA, 0xFF]);

        // Layout 2: body 224x288, expression 1 blink 2 is at x=2*76=152, y=288+56=344
        let p2 = build_ano_portrait_asset(&tex, &uv_table.entries[2], "CHR25.PSP".into()).unwrap();
        let l2 = p2.layout.as_ref().unwrap();
        assert_eq!(l2.canvas_size, [224.0, 288.0]);
        let e1_b2 = l2.expression_layers[&1].face[2];
        assert_eq!(
            &p2.layers[e1_b2].rgba[0..4],
            &[152, 344u32 as u8, 0xAA, 0xFF]
        );
    }

    #[test]
    fn gen3_bundle_filter_and_duplicate_face_texture_disambiguation() {
        // Fallback costumes embedded inside `kirino_uni_a.dat` and `kanako_bla.dat` must be excluded.
        assert!(should_keep_gen3_mesh(
            "kirino_uni_a",
            "kirino_uni_a_body.dae.phyre",
            false
        ));
        assert!(should_keep_gen3_mesh(
            "kirino_uni_a",
            "kirino_uni_a_hair.dae.phyre",
            false
        ));
        assert!(should_keep_gen3_mesh(
            "kirino_uni_a",
            "kirino_base_face.dae.phyre",
            false
        ));
        assert!(!should_keep_gen3_mesh(
            "kirino_uni_a",
            "kirino_uni_b_body.dae.phyre",
            false
        ));
        assert!(!should_keep_gen3_mesh(
            "kirino_uni_a",
            "kirino_uni_b_hair.dae.phyre",
            false
        ));
        assert!(should_keep_gen3_mesh(
            "kanako_bla",
            "kanako_bla_body.dae.phyre",
            false
        ));
        assert!(!should_keep_gen3_mesh(
            "kanako_bla",
            "kanako_whi_body.dae.phyre",
            false
        ));
        assert!(should_keep_gen3_mesh(
            "kanako_clo_b_h",
            "kanako_clo_b_body.dae.phyre",
            false
        ));
        assert!(should_keep_gen3_mesh(
            "kirino_uni_a",
            "kirino_acce_headphone+head_top.dae.phyre",
            false
        ));
        assert_eq!(
            infer_gen3_part_role("kanako_mel_stick+palm_r.dae.phyre", false),
            Gen3PhyrePartRole::Accessory {
                attach_bone: "palm_r".to_string()
            }
        );

        let dummy_img = Arc::new(DecodedGim {
            width: 1,
            height: 1,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            rgba: vec![255, 255, 255, 255],
            file_info: None,
        });
        let textures = vec![
            DecodedBundleTex {
                key: "uni_b_face".into(),
                name_low: "kirino_base_face.dds.phyre".into(),
                header_low: "mysis/chara/kirino/kirino_uni_b/sourceimages/kirino_base_face.dds"
                    .into(),
                raw_len: 10_000,
                img: Arc::clone(&dummy_img),
            },
            DecodedBundleTex {
                key: "main_face".into(),
                name_low: "kirino_base_face.dds.phyre".into(),
                header_low: "mysis/chara/kirino/kirino_face/sourceimages/kirino_base_face.dds"
                    .into(),
                raw_len: 1_000_000,
                img: Arc::clone(&dummy_img),
            },
            DecodedBundleTex {
                key: "facial_face".into(),
                name_low: "kirino_base_face.dds.phyre".into(),
                header_low: "mysis/chara/kirino/kirino_facial/sourceimages/kirino_base_face.dds"
                    .into(),
                raw_len: 10_000,
                img: dummy_img,
            },
        ];
        assert_eq!(
            match_gen3_texture_key(
                "mysis/chara/kirino/kirino_face/sourceimages/kirino_base_face.dds",
                &textures
            )
            .as_deref(),
            Some("main_face")
        );
        // Stem fallback prefers highest-resolution entry.
        assert_eq!(
            match_gen3_texture_key("kirino_base_face.dds", &textures).as_deref(),
            Some("main_face")
        );
    }

    #[test]
    fn cached_awb_index_lookup_matches_cue_id_and_positional_fallback() {
        let entries = vec![
            AwbEntry {
                index: 0,
                cue_id: 10,
                offset: 128,
                size: 64,
            },
            AwbEntry {
                index: 1,
                cue_id: 25,
                offset: 192,
                size: 64,
            },
        ];
        let mut cue_to_idx = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            cue_to_idx.entry(e.cue_id).or_insert(i);
        }
        assert_eq!(resolve_cached_awb_index(&entries, &cue_to_idx, 25), Some(1));
        assert_eq!(resolve_cached_awb_index(&entries, &cue_to_idx, 10), Some(0));
        assert_eq!(resolve_cached_awb_index(&entries, &cue_to_idx, 1), Some(1));
        assert_eq!(resolve_cached_awb_index(&entries, &cue_to_idx, 99), None);
    }

    #[test]
    fn title_backdrop_filters_reject_minigames_masks_and_portrait_sprites() {
        assert!(is_excluded_title_backdrop_path(
            "resource.dat/image_block.dat/image_block_title.dat/title_chara.gim.gz"
        ));
        assert!(!is_excluded_title_backdrop_path(
            "res.dat/image_title/image_title/id_bg.gim.gz"
        ));
        assert!(is_excluded_title_backdrop_name("sg_title_logo.gim.gz"));
        assert!(is_excluded_title_backdrop_name("ex_thu_01.gim.gz"));
        assert!(!is_excluded_title_backdrop_name("id_bg.gim.gz"));

        let portrait = DecodedGim {
            width: 128,
            height: 256,
            rgba: vec![255; 128 * 256 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(!is_valid_title_backdrop_image(&portrait));

        let mask = DecodedGim {
            width: 512,
            height: 272,
            rgba: vec![0; 512 * 272 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(!is_valid_title_backdrop_image(&mask));

        let mut landscape = DecodedGim {
            width: 512,
            height: 272,
            rgba: vec![255; 512 * 272 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        // Give it a dark sky color so it isn't mostly flat white.
        for px in landscape.rgba.as_chunks_mut::<4>().0 {
            *px = [64, 140, 220, 255];
        }
        assert!(is_valid_title_backdrop_image(&landscape));
    }

    #[test]
    fn title_logo_filters_reject_minigame_and_vertical_sprites() {
        assert!(is_excluded_title_logo_path(
            "resource.dat/image_block.dat/image_block_title.dat/logo.gim.gz"
        ));
        assert!(is_excluded_title_logo_path(
            "resource.dat/minigame/title/logo.gim.gz"
        ));
        assert!(!is_excluded_title_logo_path(
            "res.dat/image_title/sg_title_logo.gim.gz"
        ));

        let make_logo_rgba = |w: u32, h: u32, fill_ratio_pct: usize| -> Vec<u8> {
            let total = (w as usize) * (h as usize);
            let opaque_count = total * fill_ratio_pct / 100;
            let mut rgba = vec![0u8; total * 4];
            for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
                if i < opaque_count {
                    px.copy_from_slice(&[255, 255, 255, 255]);
                }
            }
            rgba
        };

        let vertical = DecodedGim {
            width: 128,
            height: 256,
            rgba: make_logo_rgba(128, 256, 35),
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(!is_valid_title_logo_image(&vertical));

        let opaque_splash = DecodedGim {
            width: 480,
            height: 272,
            rgba: make_logo_rgba(480, 272, 100),
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(!is_valid_title_logo_image(&opaque_splash));

        let horizontal = DecodedGim {
            width: 320,
            height: 120,
            rgba: make_logo_rgba(320, 120, 35),
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(is_valid_title_logo_image(&horizontal));

        let near_square = DecodedGim {
            width: 100,
            height: 110,
            rgba: make_logo_rgba(100, 110, 50),
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(is_valid_title_logo_image(&near_square));
    }
}
