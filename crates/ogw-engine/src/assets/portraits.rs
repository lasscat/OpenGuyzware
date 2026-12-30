use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ogw_gfx::{decode_psp_tex, BustUpBundle, DecodedGim, DecodedPspTex, SupRect, SupSprite};
use ogw_live2d::{HitMask, LbdBundle, MocModel, MotionClip};
use ogw_motionportrait::{
    AimScene, Fgeo2Geometry, FmdlModel, FmotClip, FsklSkeleton, FuniArchive, FuniEntryKind,
    GmoFile, ItomFaceData, MotionPortraitInstance, MpBundleAssets, MpChangeList,
    MpExpressionPreset, RigManifest, RigPart, UnionActorActionTable, ZmapDepthGrid,
};
use ogw_script::{AnoUvEntry, AnoUvTable};
use ogw_vfs::{maybe_gunzip, MountedVfs, SeekmapEntry};

use crate::fingerprint::{EngineError, Result};
use crate::portrait::{ExpressionFrameLayers, SpriteSheetLayout};

use super::textures::{
    apply_layer_png_overrides, crop_gim, decode_gim_bundle_with_layout, decode_gim_or_png, is_png,
    maybe_crop_ano_fullscreen, psp_tex_to_gim, try_read_cpk_override_png,
};
use super::{
    mp_bundle_name_for_model_id, DecodedTextureMap, MpBundleIndex, MpV1RigIndex, Resolved3dRig,
    ResolvedPortraitAsset, SceneAssetResolver,
};

impl SceneAssetResolver {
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
            let gim = Arc::new(decode_gim_or_png(&raw)?);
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
                    if let Ok(gim) = decode_gim_or_png(sub_bytes) {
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
            let gim = Arc::new(decode_gim_or_png(&dec)?);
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
                // Gen 1.1 `MP_*.dat` `face.gim` textures cut transparent eye sockets (verified 14/14
                // unique bundles), so the eye sclera/iris/reflect stack must draw behind `face_zmap`.
                eyes_behind_face: true,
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
        let gim = Arc::new(decode_gim_or_png(&dec)?);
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
        let gim = Arc::new(decode_gim_or_png(&dec)?);
        let pair = (entry.path, gim);
        self.live2d_texture_cache.insert(texture_id, pair.clone());
        Ok(Some(pair))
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
        let overridden_with_png = is_png(&raw);
        let (mut layers, layout) = decode_gim_bundle_with_layout(&entry.path, &raw)?;
        if !overridden_with_png {
            apply_layer_png_overrides(vfs, &entry.path, &mut layers);
        }
        let logical_size = if overridden_with_png && layout.is_none() {
            vfs.read_seekmap_entry_from_archive(&entry)
                .ok()
                .and_then(|orig_raw| decode_gim_bundle_with_layout(&entry.path, &orig_raw).ok())
                .and_then(|(orig_layers, _)| orig_layers.first().map(|l| [l.width, l.height]))
        } else {
            None
        };
        let asset = ResolvedPortraitAsset {
            path: entry.path,
            layers: Arc::new(layers),
            layout,
            logical_size,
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
        if let Some((leaf, gim)) = try_read_cpk_override_png(vfs, "graph", clean) {
            return Ok(Some(ResolvedPortraitAsset {
                path: format!("GRAPH.CPK/{leaf}"),
                layers: Arc::new(vec![gim]),
                layout: None,
                logical_size: None,
            }));
        }
        let Some(cpk) = self.open_cached_cpk(vfs, "PSP_GAME/USRDIR/GRAPH.CPK")? else {
            return Ok(None);
        };
        let Some(entry) = cpk.find(clean).cloned() else {
            return Ok(None);
        };
        let raw =
            self.read_cpk_entry_decompressed(vfs, &cpk, "PSP_GAME/USRDIR/GRAPH.CPK", &entry)?;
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
                logical_size: None,
            }));
        }
        let gim = decode_gim_or_png(&raw)?;
        Ok(Some(ResolvedPortraitAsset {
            path: asset_path,
            layers: Arc::new(vec![gim]),
            layout: None,
            logical_size: None,
        }))
    }

    /// Loads a Sony `OMG.00.1PSP` `.gmo` 3D model/motion file from *Anohana* `GRAPH.CPK`.
    pub fn load_ano_gmo(&mut self, vfs: &mut MountedVfs, name: &str) -> Result<Option<GmoFile>> {
        let Some(cpk) = self.open_cached_cpk(vfs, "PSP_GAME/USRDIR/GRAPH.CPK")? else {
            return Ok(None);
        };
        let Some(entry) = cpk.find(name.trim()).cloned() else {
            return Ok(None);
        };
        let raw =
            self.read_cpk_entry_decompressed(vfs, &cpk, "PSP_GAME/USRDIR/GRAPH.CPK", &entry)?;
        let gmo = GmoFile::parse(&raw)
            .map_err(|e| EngineError::Runtime(format!("GMO parse error for {name}: {e}")))?;
        Ok(Some(gmo))
    }

    /// Parses a `.lbd` Live2D 1.x bundle (`.moc` + `.mtn` + `.gim` atlases) from *Toaru* `DATA.cpk`.
    pub fn resolve_toaru_lbd(
        &mut self,
        vfs: &mut MountedVfs,
        name: &str,
    ) -> Result<Option<LbdBundle>> {
        let Some(cpk) = self.open_cached_cpk(vfs, "PSP_GAME/USRDIR/DATA.cpk")? else {
            return Ok(None);
        };
        let Some(entry) = cpk.find(name.trim()).cloned() else {
            return Ok(None);
        };
        let raw =
            self.read_cpk_entry_decompressed(vfs, &cpk, "PSP_GAME/USRDIR/DATA.cpk", &entry)?;
        let lbd = LbdBundle::parse(&raw)
            .map_err(|e| EngineError::Runtime(format!("LBD parse error for {name}: {e}")))?;
        Ok(Some(lbd))
    }

    /// Resolves a *Toaru Ensemble* `.sup` stand-up sprite or cut-in from `DATA.cpk` and crops its
    /// body canvas + eye/mouth animation frames into a layered [`ResolvedPortraitAsset`].
    pub fn resolve_toaru_sup_portrait(
        &mut self,
        vfs: &mut MountedVfs,
        name: &str,
    ) -> Result<Option<ResolvedPortraitAsset>> {
        let clean = name.trim();
        if clean.is_empty() {
            return Ok(None);
        }
        if let Some((leaf, gim)) = try_read_cpk_override_png(vfs, "data_cpk", clean) {
            return Ok(Some(ResolvedPortraitAsset {
                path: format!("DATA.cpk/{leaf}"),
                layers: Arc::new(vec![gim]),
                layout: None,
                logical_size: None,
            }));
        }
        let Some(cpk) = self.open_cached_cpk(vfs, "PSP_GAME/USRDIR/DATA.cpk")? else {
            return Ok(None);
        };
        let Some(entry) = cpk.find(clean).cloned() else {
            return Ok(None);
        };
        let raw =
            self.read_cpk_entry_decompressed(vfs, &cpk, "PSP_GAME/USRDIR/DATA.cpk", &entry)?;
        let sup = SupSprite::parse(&raw)?;
        let atlas = sup.decode_rgba()?;
        let asset_path = format!("DATA.cpk/{}", entry.file_name);
        Ok(Some(build_sup_portrait_asset(&sup, &atlas, asset_path)))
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
}

pub(super) fn find_ano_uv_entry<'a>(
    table: &'a AnoUvTable,
    filename: &str,
) -> Option<&'a AnoUvEntry> {
    let up = filename.to_ascii_uppercase();
    let stem = up.strip_suffix(".PSP").unwrap_or(&up);
    let mut parts = stem.split('_');
    let ch_str = parts.next()?.strip_prefix("CHR")?;
    let pose_str = parts.next()?;
    let ch = u8::from_str_radix(ch_str, 16).ok()? as u16;
    let pose = u8::from_str_radix(pose_str, 16).ok()? as u16;
    // Filename format is `CHR{ch}_{pose}_{outfit}_{variant}.PSP`; `dat_uv.dat` indexes `(ch, pose)`.
    let candidates = [(ch << 8) | pose, ch << 8];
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
        origin: None,
        expression_layers,
        default_expression: 0,
    };
    Ok(ResolvedPortraitAsset {
        path: asset_path,
        layers: Arc::new(layers),
        layout: Some(Arc::new(layout)),
        logical_size: None,
    })
}

/// Crops a *Toaru Ensemble* `.sup` stand-up sprite atlas into a layered [`ResolvedPortraitAsset`]
/// using `canvas_rect`, `origin_x/y`, `sub_rects`, and the `"eye"`, `"close"`, and `"speak"` tracks.
///
/// Static cut-in `.sup` files without sub-rects/tracks return a single cropped body layer with
/// `layout.origin` preserved so `SYS 78`/`SYS 79` positioning anchors both busts and cut-ins cleanly.
pub fn build_sup_portrait_asset(
    sup: &SupSprite,
    atlas: &DecodedGim,
    asset_path: String,
) -> ResolvedPortraitAsset {
    let atlas_w = atlas.width.max(1);
    let atlas_h = atlas.height.max(1);
    let rect = sup.canvas_rect.unwrap_or(SupRect {
        x: 0,
        y: 0,
        w: atlas_w as i32,
        h: atlas_h as i32,
    });
    let cx = rect.x.max(0).min(atlas_w.saturating_sub(1) as i32) as u32;
    let cy = rect.y.max(0).min(atlas_h.saturating_sub(1) as i32) as u32;
    let cw = rect.w.max(1).min((atlas_w - cx) as i32) as u32;
    let ch = rect.h.max(1).min((atlas_h - cy) as i32) as u32;

    let mut body = crop_gim(atlas, cx, cy, cw, ch);
    body.file_info = Some(asset_path.clone());
    let mut layers = vec![body];

    let mut push_crop = |sx: i32, sy: i32, w: i32, h: i32| -> Option<usize> {
        if sx < 0 || sy < 0 || w <= 0 || h <= 0 {
            return None;
        }
        let (sx, sy, w, h) = (sx as u32, sy as u32, w as u32, h as u32);
        if sx.saturating_add(w) > atlas.width || sy.saturating_add(h) > atlas.height {
            return None;
        }
        let idx = layers.len();
        layers.push(crop_gim(atlas, sx, sy, w, h));
        Some(idx)
    };

    let eye_sr = sup.sub_rects.iter().find(|s| s.id == 1);
    let mouth_sr = sup.sub_rects.iter().find(|s| s.id == 2);

    let mut face = [usize::MAX; 3];
    let mut face_rect = [0.0f32; 4];
    let mut has_face = false;
    if let (Some(sr), Some(track)) = (eye_sr, sup.find_track("eye")) {
        if let Some(part) = track
            .parts
            .iter()
            .find(|p| p.part_id == 1)
            .or_else(|| track.parts.first())
        {
            if !part.frames.is_empty() {
                let open = part.frames[0];
                let half = part.frames.get(1).copied().unwrap_or(open);
                let closed = part.frames.get(2).copied().unwrap_or(half);
                if let Some(i0) = push_crop(open.src_x, open.src_y, sr.w, sr.h) {
                    let i1 = push_crop(half.src_x, half.src_y, sr.w, sr.h).unwrap_or(i0);
                    let i2 = push_crop(closed.src_x, closed.src_y, sr.w, sr.h).unwrap_or(i1);
                    face = [i0, i1, i2];
                    face_rect = [
                        (sr.x - rect.x) as f32,
                        (sr.y - rect.y) as f32,
                        sr.w as f32,
                        sr.h as f32,
                    ];
                    has_face = true;
                }
            }
        }
    }

    let mut mouth = [usize::MAX; 3];
    let mut mouth_rect = [0.0f32; 4];
    let mut has_mouth = false;
    if let Some(sr) = mouth_sr {
        let speak_frames = sup
            .find_track("speak")
            .and_then(|t| {
                t.parts
                    .iter()
                    .find(|p| p.part_id == 2)
                    .or_else(|| t.parts.first())
            })
            .map(|p| p.frames.as_slice())
            .unwrap_or(&[]);
        let close_frames = sup
            .find_track("close")
            .and_then(|t| {
                t.parts
                    .iter()
                    .find(|p| p.part_id == 2)
                    .or_else(|| t.parts.first())
            })
            .map(|p| p.frames.as_slice())
            .unwrap_or(&[]);
        let f_closed = close_frames
            .first()
            .copied()
            .or_else(|| speak_frames.first().copied());
        let f_half = speak_frames.get(1).copied().or(f_closed);
        let f_open = speak_frames.get(2).copied().or(f_half);
        if let Some(fc) = f_closed {
            if let Some(i0) = push_crop(fc.src_x, fc.src_y, sr.w, sr.h) {
                let i1 = f_half
                    .and_then(|f| push_crop(f.src_x, f.src_y, sr.w, sr.h))
                    .unwrap_or(i0);
                let i2 = f_open
                    .and_then(|f| push_crop(f.src_x, f.src_y, sr.w, sr.h))
                    .unwrap_or(i1);
                mouth = [i0, i1, i2];
                mouth_rect = [
                    (sr.x - rect.x) as f32,
                    (sr.y - rect.y) as f32,
                    sr.w as f32,
                    sr.h as f32,
                ];
                has_mouth = true;
            }
        }
    }

    let mut expression_layers = BTreeMap::new();
    if has_face || has_mouth {
        expression_layers.insert(0, ExpressionFrameLayers { face, mouth });
    }

    let origin_x = (sup.origin_x - rect.x) as f32;
    let origin_y = (sup.origin_y - rect.y) as f32;
    let layout = SpriteSheetLayout {
        canvas_size: [cw as f32, ch as f32],
        base_rect: [0.0, 0.0, cw as f32, ch as f32],
        face_rect,
        mouth_rect,
        origin: Some([origin_x, origin_y]),
        expression_layers,
        default_expression: 0,
    };
    ResolvedPortraitAsset {
        path: asset_path,
        layers: Arc::new(layers),
        layout: Some(Arc::new(layout)),
        logical_size: None,
    }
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
