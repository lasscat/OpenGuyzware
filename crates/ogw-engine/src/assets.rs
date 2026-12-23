use std::collections::HashMap;
use std::sync::Arc;

use ogw_audio::{decode_audio, inspect_audio, AfsReader, AudioInfo, AwbReader, DecodedAudio};
use ogw_gfx::{decode_gim, DecodedGim, GIM_MAGIC};
use ogw_live2d::{MocModel, MotionClip};
use ogw_script::{LayerSlot, SeList};
use ogw_vfs::{maybe_gunzip, GpdaArchive, MountedVfs, SeekmapEntry};

use crate::fingerprint::{EngineError, Result};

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

        if let Some(map) = vfs.seekmap() {
            // Collect depth-2 leaf entries directly under each depth-1 container, plus depth-3
            // Live2D asset entries (`live2d/live2d_model`, `live2d_motion`, `live2d_texture`)
            // and `hit*.txt` interaction masks.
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
                }
            }
        }

        let mut first_dat_sharing_names = Vec::new();
        let mut first_dat_systemse_names = Vec::new();
        if let Ok(first) = vfs.first_dat() {
            if let Ok(sharing) = first.open_nested("image_sharing") {
                first_dat_sharing_names =
                    sharing.entries().iter().map(|e| e.name.clone()).collect();
            }
            if let Ok(sysse) = first.open_nested("systemse") {
                first_dat_systemse_names = sysse.entries().iter().map(|e| e.name.clone()).collect();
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
        }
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
