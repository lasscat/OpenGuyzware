use std::collections::BTreeMap;
use std::sync::Arc;

use ogw_gfx::{
    decode_gim, decode_phyre_texture_as_gim, decode_psp_tex, is_phyre, BustUpBundle, DecodedGim,
    DecodedPspTex, GimPixelFormat, SbdStrip, SupSprite, GIM_MAGIC,
};
use ogw_motionportrait::{FuniArchive, FuniEntryKind};
use ogw_script::LayerSlot;
use ogw_vfs::{maybe_gunzip, EngineGeneration, GpdaArchive, MountedVfs, SeekmapEntry, TarArchive};

use crate::fingerprint::{EngineError, Result};
use crate::portrait::{ExpressionFrameLayers, SpriteSheetLayout};

use super::{AssetCacheKey, ResolvedGimAsset, SceneAssetResolver};

impl SceneAssetResolver {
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
        let low_path = usrdir_path.to_ascii_lowercase();
        if self.generation == EngineGeneration::Gen1_0
            && (low_path.starts_with("data/bg/") || low_path.contains("/data/bg/"))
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

    /// Resolves a static background-only Gen 2.0b `.funi` (e.g. `MG_BG002A.funi`, which carries
    /// a `background` `.fmdl` quad and a `.gim` texture with no `.fskl` skeleton) into a
    /// `ResolvedGimAsset` suitable for `LayerSlot::Background`.
    pub fn load_funi_bg_gim(
        &mut self,
        vfs: &mut MountedVfs,
        entry: &SeekmapEntry,
    ) -> Result<Option<ResolvedGimAsset>> {
        let raw = vfs.read_seekmap_entry(entry)?;
        if is_png(&raw) {
            let gim = decode_gim_or_png(&raw)?;
            return Ok(Some(ResolvedGimAsset {
                path: entry.path.clone(),
                layers: Arc::new(vec![gim]),
            }));
        }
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
                    let mut gim = decode_gim_or_png(sub_bytes)?;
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
        let gim = decode_gim_or_png(&raw)?;
        let asset = ResolvedGimAsset {
            path: entry.path,
            layers: Arc::new(vec![gim]),
        };
        self.loose_gim_cache.insert(cache_key, asset.clone());
        Ok(Some(asset))
    }

    /// Reads a companion file (e.g. `_0011AAA0.csv` or `map30_ab.gim`) stored alongside a
    /// script's `.obj(.gz)` inside its `<stem>.dat` container, searching the seekmap first
    /// (exact parent dir, then one level up inside the same `<stem>.dat`) and falling back
    /// to nested GPDA extraction when the bundle is not expanded in the seekmap.
    pub fn read_script_sibling_bytes(
        &mut self,
        vfs: &mut MountedVfs,
        obj_path: &str,
        filename_ci: &str,
    ) -> Result<Option<Vec<u8>>> {
        let norm_obj = obj_path.replace('\\', "/");
        let Some((parent_dir, obj_leaf)) = norm_obj.rsplit_once('/') else {
            return Ok(None);
        };
        let grandparent_dir = parent_dir.rsplit_once('/').map(|(gp, _)| gp).filter(|gp| {
            let gp_low = gp.to_ascii_lowercase();
            gp_low != "script.dat"
                && !gp_low.ends_with("/script.dat")
                && gp_low != "script"
                && !gp_low.ends_with("/script")
        });
        let parent_dir_low = parent_dir.to_ascii_lowercase();
        let parent_prefix_low = format!("{parent_dir_low}/");
        let grandparent_prefix_low =
            grandparent_dir.map(|gp| format!("{}/", gp.to_ascii_lowercase()));
        let want_gz = format!("{filename_ci}.gz");
        let name_matches = |name: &str| {
            name.eq_ignore_ascii_case(filename_ci) || name.eq_ignore_ascii_case(&want_gz)
        };

        // 1. Seekmap lookup: prefer exact parent directory, then any descendant nested inside
        //    `parent_dir/` (Gen 1.1 `*AAA0.dat/<stem>.dat/<stem>.dat/<stem>.csv` & `MAP*.gim`),
        //    then sibling/descendant inside the same script `.dat` grandparent container.
        let found_entry = vfs.seekmap().and_then(|map| {
            let mut descendant_match: Option<SeekmapEntry> = None;
            let mut gp_match: Option<SeekmapEntry> = None;
            for entry in &map.entries {
                if entry.child_count.is_some() || !name_matches(&entry.name) {
                    continue;
                }
                let entry_norm = entry.path.replace('\\', "/");
                let Some((entry_parent, _)) = entry_norm.rsplit_once('/') else {
                    continue;
                };
                let entry_parent_low = entry_parent.to_ascii_lowercase();
                if entry_parent_low == parent_dir_low {
                    return Some(entry.clone());
                }
                if descendant_match.is_none() && entry_parent_low.starts_with(&parent_prefix_low) {
                    descendant_match = Some(entry.clone());
                } else if gp_match.is_none()
                    && grandparent_dir.is_some_and(|gp| entry_parent.eq_ignore_ascii_case(gp))
                    || (gp_match.is_none()
                        && grandparent_prefix_low
                            .as_ref()
                            .is_some_and(|gpp| entry_parent_low.starts_with(gpp)))
                {
                    gp_match = Some(entry.clone());
                }
            }
            descendant_match.or(gp_match)
        });
        if let Some(entry) = found_entry {
            return Ok(Some(vfs.read_seekmap_entry_decompressed(&entry)?));
        }

        // 2. Fallback: unexpanded script `.dat` bundle parsed directly as a (possibly nested) GPDA.
        let stem_low = obj_leaf
            .to_ascii_lowercase()
            .trim_end_matches(".gz")
            .trim_end_matches(".obj")
            .trim_end_matches(".dat")
            .to_string();
        let bundle_entry = self
            .gen3_script_dat_by_stem
            .get(&stem_low)
            .or_else(|| {
                self.gen3_script_dat_by_stem
                    .get(stem_low.trim_start_matches('_'))
            })
            .cloned();
        if let Some(entry) = bundle_entry {
            let raw = vfs.read_seekmap_entry(&entry)?;
            let dec = maybe_gunzip(&raw)?;
            if GpdaArchive::is_gpda(&dec) {
                let outer = GpdaArchive::parse(&dec)?;
                for (idx, sub) in outer.entries().iter().enumerate() {
                    if name_matches(&sub.name) {
                        return Ok(Some(maybe_gunzip(outer.entry_bytes(idx)?)?.into_owned()));
                    }
                }
                for (idx, sub) in outer.entries().iter().enumerate() {
                    let sub_low = sub.name.to_ascii_lowercase();
                    if sub_low.ends_with(".dat") && !sub_low.ends_with(".gz") {
                        let inner_raw = outer.entry_bytes(idx)?;
                        if GpdaArchive::is_gpda(inner_raw) {
                            let inner = GpdaArchive::parse(inner_raw)?;
                            for (iidx, isub) in inner.entries().iter().enumerate() {
                                if name_matches(&isub.name) {
                                    return Ok(Some(
                                        maybe_gunzip(inner.entry_bytes(iidx)?)?.into_owned(),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(None)
    }

    /// Resolves and caches a script-local `.gim` asset (such as Gen 1.1 town-map `map*_*b`/`*f`
    /// artwork packed inside the hub script's `.dat`), falling back to global seekmap lookup.
    pub fn resolve_script_local_gim(
        &mut self,
        vfs: &mut MountedVfs,
        obj_path: &str,
        script_stem: &str,
        gim_stem: &str,
    ) -> Result<Option<ResolvedGimAsset>> {
        let gim_low = gim_stem.trim().to_ascii_lowercase();
        let stem_low = script_stem.trim().to_ascii_lowercase();
        if gim_low.is_empty() {
            return Ok(None);
        }
        let cache_key = format!("script_local/{stem_low}/{gim_low}");
        if let Some(cached) = self.loose_gim_cache.get(&cache_key) {
            return Ok(Some(cached.clone()));
        }
        if let Some(bytes) =
            self.read_script_sibling_bytes(vfs, obj_path, &format!("{gim_low}.gim"))?
        {
            let layers = decode_gim_or_bundle(&cache_key, &bytes)?;
            let asset = ResolvedGimAsset {
                path: cache_key.clone(),
                layers: Arc::new(layers),
            };
            self.loose_gim_cache.insert(cache_key, asset.clone());
            return Ok(Some(asset));
        }
        let global_entry = self
            .seekmap_gim_by_stem
            .get(&gim_low)
            .or_else(|| self.rig_gim_by_stem.get(&gim_low))
            .cloned();
        if let Some(entry) = global_entry {
            let raw = vfs.read_seekmap_entry(&entry)?;
            let layers = decode_gim_or_bundle(&entry.path, &raw)?;
            let asset = ResolvedGimAsset {
                path: entry.path,
                layers: Arc::new(layers),
            };
            self.loose_gim_cache.insert(cache_key, asset.clone());
            return Ok(Some(asset));
        }
        Ok(None)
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
        } else if matches!(
            self.generation,
            EngineGeneration::Gen2_0 | EngineGeneration::Gen2_1
        ) {
            // Verified empirically on ULJS-00358 (*Oreimo Portable*, all 300 scripts) and
            // NPJH-50568/50569 (*Oreimo Tsuzuku*, all 569 scripts):
            // OP 204/205/206/208/209 (`BG_SET`/`BG_OVERLAY_SET`/`BG_SUB_SET`/`EVENT_CG_SET`/
            // `EVENT_CG_DIFF`) index `image_bg` (75 entries) — `EVENT_CG_*` carries the sepia
            // flashback/memory backgrounds used by the prologue and memoir scenes.
            // OP 212/213 (`CUTIN_SET`/`CUTIN_ALT_SET`) index `image_event` (210–211 full-screen CGs),
            // not `image_cutin` (cut-in ornaments unused by story scripts).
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
        let mut layers = decode_gim_or_bundle(&entry.path, &raw)?;
        if !is_png(&raw) {
            apply_layer_png_overrides(vfs, &entry.path, &mut layers);
        }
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
        if let Some((leaf, gim)) = try_read_cpk_override_png(vfs, "graph", clean) {
            let asset = ResolvedGimAsset {
                path: format!("GRAPH.CPK/{leaf}"),
                layers: Arc::new(vec![gim]),
            };
            self.loose_gim_cache.insert(cache_key, asset.clone());
            return Ok(Some(asset));
        }
        let Some(cpk) = self.open_cached_cpk(vfs, "PSP_GAME/USRDIR/GRAPH.CPK")? else {
            return Ok(None);
        };
        let Some(entry) = cpk.find(clean).cloned() else {
            return Ok(None);
        };
        let raw =
            self.read_cpk_entry_decompressed(vfs, &cpk, "PSP_GAME/USRDIR/GRAPH.CPK", &entry)?;
        let gim = if entry.file_name.to_ascii_lowercase().ends_with(".psp") {
            let psp = decode_psp_tex(&raw)?;
            let psp = maybe_crop_ano_fullscreen(&entry.file_name, psp)?;
            psp_tex_to_gim(psp, Some(entry.file_name.clone()))
        } else {
            decode_gim_or_png(&raw)?
        };
        let asset = ResolvedGimAsset {
            path: format!("GRAPH.CPK/{}", entry.file_name),
            layers: Arc::new(vec![gim]),
        };
        self.loose_gim_cache.insert(cache_key, asset.clone());
        Ok(Some(asset))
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
        if let Some((leaf, gim)) = try_read_cpk_override_png(vfs, "data_cpk", clean) {
            let asset = ResolvedGimAsset {
                path: format!("DATA.cpk/{leaf}"),
                layers: Arc::new(vec![gim]),
            };
            self.loose_gim_cache.insert(cache_key, asset.clone());
            return Ok(Some(asset));
        }
        let Some(cpk) = self.open_cached_cpk(vfs, "PSP_GAME/USRDIR/DATA.cpk")? else {
            return Ok(None);
        };
        let Some(entry) = cpk.find(clean).cloned() else {
            return Ok(None);
        };
        let raw =
            self.read_cpk_entry_decompressed(vfs, &cpk, "PSP_GAME/USRDIR/DATA.cpk", &entry)?;
        let low = entry.file_name.to_ascii_lowercase();
        let gim = if low.ends_with(".sup") {
            let sup = SupSprite::parse(&raw)?;
            sup.decode_rgba()?
        } else if low.ends_with(".sbd") {
            let sbd = SbdStrip::parse(&raw)?;
            sbd.decode_rgba()?
        } else {
            decode_gim_or_png(&raw)?
        };
        let asset = ResolvedGimAsset {
            path: format!("DATA.cpk/{}", entry.file_name),
            layers: Arc::new(vec![gim]),
        };
        self.loose_gim_cache.insert(cache_key, asset.clone());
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

    /// Resolves the best real Title Screen backdrop from `image_title` (e.g. `id_bg.gim.gz`,
    /// `image_music.dat/ABG01.gim.gz`, `tt_bgka.gim.gz`) or falls back to `PIC1.PNG`
    /// (`PSP_GAME/PIC1.PNG` / `PS3_GAME/PIC1.PNG`). Never falls back to `first.dat/logo`, which
    /// contains publisher, CESA, and anti-piracy/warning splash cards rather than title backdrops.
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
            if let Ok(Some(cpk)) = self.open_cached_cpk(vfs, "PSP_GAME/USRDIR/DATA.cpk") {
                if let Some(te) = cpk.find("TITLE_RESOURCE.TAR").cloned() {
                    if let Ok(tar_bytes) =
                        self.read_cpk_entry_decompressed(vfs, &cpk, "PSP_GAME/USRDIR/DATA.cpk", &te)
                    {
                        if let Ok(tar) = TarArchive::parse(&tar_bytes) {
                            if let Ok(gim_bytes) = tar.read_entry("title_bg.gim") {
                                if let Ok(gim) = decode_gim_or_png(gim_bytes) {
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
            if let Some(asset) = load_pic1_backdrop(vfs) {
                return Ok(Some(asset));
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
        // Fallback: official disc wallpaper (`PSP_GAME/PIC1.PNG` / `PS3_GAME/PIC1.PNG`).
        // Never fall back to `first.dat/logo` — it contains opaque publisher, CESA, and
        // anti-piracy/warning splash cards (e.g. `tt_CESA.gim.gz`, `tt_attention.gim.gz`).
        if let Some(asset) = load_pic1_backdrop(vfs) {
            return Ok(Some(asset));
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

    /// Decodes (and caches) a GIM (or GPDA GIM bundle) by exact seekmap path (used by Gallery CG viewer, Card Album, Clock Mode).
    pub fn decode_seekmap_gim_path(
        &mut self,
        vfs: &mut MountedVfs,
        seekmap_path: &str,
    ) -> Result<Option<ResolvedGimAsset>> {
        let cache_key = format!("seekmap_path/{}", seekmap_path.trim().to_ascii_lowercase());
        if let Some(cached) = self.loose_gim_cache.get(&cache_key) {
            return Ok(Some(cached.clone()));
        }
        let Some(entry) = vfs
            .seekmap()
            .and_then(|m| m.find_flexible(seekmap_path))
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
        self.loose_gim_cache.insert(cache_key, asset.clone());
        Ok(Some(asset))
    }
}

pub(super) fn psp_tex_to_gim(tex: DecodedPspTex, file_info: Option<String>) -> DecodedGim {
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

pub(super) fn maybe_crop_ano_fullscreen(name: &str, tex: DecodedPspTex) -> Result<DecodedPspTex> {
    // Anohana full-screen `.PSP` textures are power-of-two 512×512 with 480×272
    // artwork in the top-left corner and chroma/solid padding outside it.
    if tex.width == 512 && tex.height == 512 && is_ano_fullscreen_psp(name) {
        Ok(tex.crop(0, 0, 480, 272)?)
    } else {
        Ok(tex)
    }
}

/// Returns `true` if `bytes` begins with the 8-byte PNG signature.
pub fn is_png(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n"
}

/// Decodes either a PNG image (when `raw` starts with the PNG signature) or a Sony PSP GIM texture.
pub fn decode_gim_or_png(raw: &[u8]) -> Result<DecodedGim> {
    if is_png(raw) {
        let img = ogw_gfx::decode_png_rgba(raw)?;
        Ok(DecodedGim {
            width: img.width,
            height: img.height,
            rgba: img.rgba,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        })
    } else {
        Ok(decode_gim(raw)?)
    }
}

/// Applies stacked loose `<stem>/layer_{idx:02}.png` or `<stem>_layer{idx}.png` overrides onto
/// decoded bundle layers while preserving bundle metadata such as [`SpriteSheetLayout`].
pub(super) fn apply_layer_png_overrides(
    vfs: &MountedVfs,
    virtual_path: &str,
    layers: &mut [DecodedGim],
) {
    if !vfs.allow_png_overrides() {
        return;
    }
    for (idx, layer) in layers.iter_mut().enumerate() {
        if let Some(ov_path) = vfs.resolve_override_layer_png(virtual_path, idx) {
            if let Ok(bytes) = std::fs::read(&ov_path) {
                if let Ok(decoded) = decode_gim_or_png(&bytes) {
                    *layer = decoded;
                }
            }
        }
    }
}

/// Checks for a loose `.png` override targeting an embedded CPK texture entry (`<prefix>/<stem>.png`
/// or bare `<stem>.png`) when `allow_png_overrides` is enabled.
pub(super) fn try_read_cpk_override_png(
    vfs: &MountedVfs,
    prefix: &str,
    name: &str,
) -> Option<(String, DecodedGim)> {
    if !vfs.allow_png_overrides() {
        return None;
    }
    let clean = name.trim().replace('\\', "/");
    let leaf = clean.rsplit('/').next().unwrap_or(&clean);
    let stem = ogw_vfs::strip_texture_extension(leaf)
        .or_else(|| {
            let low = leaf.to_ascii_lowercase();
            if low.ends_with(".sup") || low.ends_with(".sbd") {
                Some(&leaf[..leaf.len() - 4])
            } else {
                None
            }
        })
        .unwrap_or(leaf);
    if stem.is_empty() {
        return None;
    }
    let ov_path = vfs
        .resolve_override_png(&format!("{prefix}/{stem}"))
        .or_else(|| vfs.resolve_override_png(stem))?;
    let bytes = std::fs::read(&ov_path).ok()?;
    let gim = decode_gim_or_png(&bytes).ok()?;
    Some((leaf.to_string(), gim))
}

/// Decodes either a standalone GIM (raw or gzipped), a PNG override, a 13/22-slot nameless-GPDA
/// bust-up bundle, or a GPDA-wrapped multi-layer GIM sprite bundle.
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

/// Crops a `512×512` (or proportional square multiple such as `1024×1024`) background texture
/// (e.g. Gen 2.0b `MG_BG*.funi` textures) whose right margin (`482*k..512*k`, allowing 1–2 px
/// bilinear edge bleed past `480*k`) and/or bottom margin (`274*k..512*k`) are solid near-black
/// padding down to `480*k × 512*k` or `480*k × 272*k`.
pub(crate) fn crop_padded_512_right_black_bar(src: &DecodedGim) -> Option<DecodedGim> {
    let w = src.width as usize;
    if src.width != src.height || src.width < 512 || !src.width.is_multiple_of(512) {
        return None;
    }
    if src.rgba.len() != w * w * 4 {
        return None;
    }
    let k = w / 512;
    let right_pad_x = 482 * k;
    let content_w = 480 * k;
    let bottom_pad_y = 274 * k;
    let has_content_in_right_pad = (0..w).any(|y| {
        let row_start = (y * w + right_pad_x) * 4;
        let row_end = (y * w + w) * 4;
        src.rgba[row_start..row_end]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 4 || px[1] > 4 || px[2] > 4)
    });
    if has_content_in_right_pad {
        return None;
    }
    let has_content_in_bottom_pad = (bottom_pad_y..w).any(|y| {
        let row_start = y * w * 4;
        let row_end = (y * w + content_w) * 4;
        src.rgba[row_start..row_end]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 4 || px[1] > 4 || px[2] > 4)
    });
    let h = if has_content_in_bottom_pad {
        w
    } else {
        272 * k
    };
    Some(crop_gim(src, 0, 0, content_w as u32, h as u32))
}

/// Crops a `512×512` (or proportional square multiple such as `1024×1024`) top-aligned Gen 1.0
/// background/CG texture whose bottom rows are 100% transparent padding (e.g. `cg001_0.gim` =
/// `512×300`, `bg001_0.gim` = `512×405`). Returns `None` when the texture is not a padded square layer.
pub(crate) fn crop_padded_512_top_layer(src: &DecodedGim) -> Option<DecodedGim> {
    let w = src.width as usize;
    if src.width != src.height || src.width < 512 || !src.width.is_multiple_of(512) {
        return None;
    }
    if src.rgba.len() != w * w * 4 {
        return None;
    }
    let k = src.width / 512;
    let mut last_opaque_row: Option<u32> = None;
    for y in (0..src.height).rev() {
        let row_start = (y as usize) * w * 4;
        let row_end = row_start + w * 4;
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
    if (200 * k..508 * k).contains(&h) {
        Some(crop_gim(src, 0, 0, src.width, h))
    } else {
        None
    }
}

pub(super) fn crop_gim(src: &DecodedGim, x: u32, y: u32, w: u32, h: u32) -> DecodedGim {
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
    if !is_png(&base_dec)
        && (base_dec.len() < GIM_MAGIC.len() || &base_dec[0..GIM_MAGIC.len()] != GIM_MAGIC)
    {
        return Ok(None);
    }
    let base_gim = decode_gim_or_png(&base_dec)?;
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
        if !is_png(&sub_dec)
            && (sub_dec.len() < GIM_MAGIC.len() || &sub_dec[0..GIM_MAGIC.len()] != GIM_MAGIC)
        {
            continue;
        }
        let Ok(sheet) = decode_gim_or_png(&sub_dec) else {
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
        origin: None,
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
    if is_png(raw) {
        return Ok((vec![decode_gim_or_png(raw)?], None));
    }
    let dec = maybe_gunzip(raw)?;
    if is_png(&dec) {
        return Ok((vec![decode_gim_or_png(&dec)?], None));
    }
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
            if is_png(&sub_dec)
                || (sub_dec.len() >= GIM_MAGIC.len() && &sub_dec[0..GIM_MAGIC.len()] == GIM_MAGIC)
            {
                layers.push(decode_gim_or_png(&sub_dec)?);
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
    } else {
        Ok((vec![decode_gim_or_png(&dec)?], None))
    }
}

pub(super) fn is_excluded_title_backdrop_path(path_lower: &str) -> bool {
    path_lower.contains("image_block")
        || path_lower.contains("block_title")
        || path_lower.contains("minigame")
        || path_lower.contains("/logo/")
}

pub(super) fn is_excluded_title_logo_path(path_lower: &str) -> bool {
    path_lower.contains("image_block")
        || path_lower.contains("block_title")
        || path_lower.contains("minigame")
}

pub(super) fn is_valid_title_logo_image(img: &DecodedGim) -> bool {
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
        .as_chunks::<4>()
        .0
        .iter()
        .take(total)
        .filter(|px| px[3] >= 220)
        .count();
    opaque.saturating_mul(100) / total < 96
}

fn load_pic1_backdrop(vfs: &mut MountedVfs) -> Option<ResolvedGimAsset> {
    let png_bytes = vfs.read_pic1_png()?;
    let img = ogw_gfx::decode_png_rgba(&png_bytes).ok()?;
    let mut gim = DecodedGim {
        width: img.width,
        height: img.height,
        rgba: img.rgba,
        pixel_format: GimPixelFormat::Rgba8888,
        swizzled: false,
        file_info: None,
    };
    if !is_valid_title_backdrop_image(&gim) {
        return None;
    }
    let path = if vfs.features().is_ps3 {
        "PS3_GAME/PIC1.PNG"
    } else {
        "PSP_GAME/PIC1.PNG"
    }
    .to_string();
    gim.file_info = Some(path.clone());
    Some(ResolvedGimAsset {
        path,
        layers: Arc::new(vec![gim]),
    })
}

pub(super) fn is_excluded_title_backdrop_name(name_lower: &str) -> bool {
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
        "attention",
        "warning",
        "cesa",
        "bannamu",
        "banpre",
        "guyzware",
        "cri",
        "frontier",
        "konami",
        "bd_t_bg",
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

pub(super) fn is_valid_title_backdrop_image(img: &DecodedGim) -> bool {
    if img.width < 320 || img.height < 180 || img.width < img.height {
        return false;
    }
    let total = (img.width as usize).saturating_mul(img.height as usize);
    if total == 0 || img.rgba.len() < total * 4 {
        return false;
    }
    let mut opaque = 0usize;
    let mut pure_white = 0usize;
    for px in img.rgba.as_chunks::<4>().0.iter().take(total) {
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

#[cfg(test)]
mod title_backdrop_tests {
    use super::*;
    use ogw_gfx::encode_png_rgba;
    use ogw_vfs::build_synthetic_gpda;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn make_temp_umd(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ogw_title_backdrop_test_{tag}_{}_{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("PSP_GAME/USRDIR")).unwrap();
        dir
    }

    fn solid_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let pixels = rgba.repeat((width * height) as usize);
        encode_png_rgba(width, height, &pixels).unwrap()
    }

    fn write_first_dat_with_cesa_splash(umd_dir: &std::path::Path) {
        // Light-grey opaque 512x272 card (below RGB 245 so `is_valid_title_backdrop_image` accepts it,
        // matching real `tt_CESA.gim.gz` anti-piracy splash behavior).
        let cesa_splash = solid_png(512, 272, [220, 220, 220, 255]);
        let logo_dat = build_synthetic_gpda(&[("tt_CESA.gim", &cesa_splash)]);
        let first_dat = build_synthetic_gpda(&[("logo.dat ", &logo_dat)]);
        std::fs::write(umd_dir.join("PSP_GAME/USRDIR/first.dat"), first_dat).unwrap();
    }

    #[test]
    fn title_backdrop_name_exclusions_reject_splashes_and_minigame_bg() {
        for bad in [
            "tt_CESA.gim.gz",
            "tt_attention.gim.gz",
            "tt_warning.gim.gz",
            "tt_bannamu.gim.gz",
            "tt_banpre.gim.gz",
            "tt_guyzware.gim.gz",
            "tt_cri.gim.gz",
            "tt00_frontier.gim",
            "tt_konami.gim.gz",
            "bd_t_bg.gim.gz",
        ] {
            let low = bad.to_ascii_lowercase();
            assert!(
                is_excluded_title_backdrop_name(&low),
                "expected {bad} to be excluded as a title backdrop"
            );
        }
        for good in ["id_bg.gim.gz", "title_bg.gim", "tt_bgka.gim.gz"] {
            assert!(
                !is_excluded_title_backdrop_name(good),
                "expected {good} to remain allowed as a title backdrop"
            );
        }
    }

    #[test]
    fn resolve_title_backdrop_uses_pic1_instead_of_first_dat_logo_splash() {
        let umd_dir = make_temp_umd("prefers_pic1");
        write_first_dat_with_cesa_splash(&umd_dir);
        let pic1 = solid_png(480, 272, [40, 110, 200, 255]);
        std::fs::write(umd_dir.join("PSP_GAME/PIC1.PNG"), pic1).unwrap();

        let mut vfs = MountedVfs::open(&umd_dir).unwrap();
        let mut resolver = SceneAssetResolver::index(&vfs);
        let backdrop = resolver
            .resolve_title_backdrop(&mut vfs)
            .unwrap()
            .expect("should fall back to PSP_GAME/PIC1.PNG");
        assert_eq!(backdrop.path, "PSP_GAME/PIC1.PNG");
        assert_eq!(backdrop.layers[0].width, 480);
        assert_eq!(backdrop.layers[0].height, 272);
        assert_eq!(&backdrop.layers[0].rgba[0..4], &[40, 110, 200, 255]);

        let _ = std::fs::remove_dir_all(&umd_dir);
    }

    #[test]
    fn resolve_title_backdrop_returns_none_instead_of_first_dat_logo_without_pic1() {
        let umd_dir = make_temp_umd("no_pic1");
        write_first_dat_with_cesa_splash(&umd_dir);

        let mut vfs = MountedVfs::open(&umd_dir).unwrap();
        let mut resolver = SceneAssetResolver::index(&vfs);
        let backdrop = resolver.resolve_title_backdrop(&mut vfs).unwrap();
        assert!(
            backdrop.is_none(),
            "must never fall back to first.dat/logo splash cards, got {backdrop:?}"
        );

        let _ = std::fs::remove_dir_all(&umd_dir);
    }

    #[test]
    fn resolve_title_backdrop_rejects_mostly_white_pic1() {
        let umd_dir = make_temp_umd("white_pic1");
        write_first_dat_with_cesa_splash(&umd_dir);
        let white_pic1 = solid_png(480, 272, [255, 255, 255, 255]);
        std::fs::write(umd_dir.join("PSP_GAME/PIC1.PNG"), white_pic1).unwrap();

        let mut vfs = MountedVfs::open(&umd_dir).unwrap();
        let mut resolver = SceneAssetResolver::index(&vfs);
        let backdrop = resolver.resolve_title_backdrop(&mut vfs).unwrap();
        assert!(backdrop.is_none());

        let _ = std::fs::remove_dir_all(&umd_dir);
    }
}
