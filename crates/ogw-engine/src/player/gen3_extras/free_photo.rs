use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ogw_gfx::PhyreLightingPreset;
use ogw_script::MotionKind;
use ogw_vfs::EngineGeneration;

use super::{
    FreePhotoMotionOption, FREE_PHOTO_EXPRESSIONS, FREE_PHOTO_MAX_ZOOM, FREE_PHOTO_MIN_ZOOM,
    FREE_PHOTO_ROW_COUNT,
};
use crate::assets::{SceneAssetResolver, UiSfxKind};
use crate::gen3_catalog::{match_gen3_accessory_bundle_stem, Gen3FreePhotoCatalog};
use crate::player::{AudioOutputBackend, PlayerAction, VnPlayerCore};
use crate::scene::{gen3_face_expr_alias, gen3_stage_bundle_for_name, Gen3ActorState};

/// Returns allowed stage indices for `costume_idx`, falling back to all stages when
/// `stage_allowed` is empty or contains no `true` entries.
pub(super) fn allowed_stage_indices_for_costume(
    catalog: &Gen3FreePhotoCatalog,
    costume_idx: usize,
) -> Vec<usize> {
    let total = catalog.stages.len();
    if total == 0 {
        return Vec::new();
    }
    if let Some(costume) = catalog.costumes.get(costume_idx) {
        if !costume.stage_allowed.is_empty() {
            let allowed: Vec<usize> = (0..total)
                .filter(|&i| costume.stage_allowed.get(i).copied().unwrap_or(false))
                .collect();
            if !allowed.is_empty() {
                return allowed;
            }
        }
    }
    (0..total).collect()
}

fn heroine_prefix_hint(heroine: &str, model_stem: Option<&str>) -> Option<&'static str> {
    let h = heroine.trim().to_ascii_lowercase();
    let m = model_stem.unwrap_or("").trim().to_ascii_lowercase();
    if heroine.contains("桐乃") || h.contains("kirino") || m.starts_with("kirino") {
        Some("kirino")
    } else if heroine.contains("黒猫")
        || heroine.contains("瑠璃")
        || h.contains("kuroneko")
        || h.contains("ruri")
        || m.starts_with("kuroneko")
    {
        Some("kuroneko")
    } else if heroine.contains("あやせ") || h.contains("ayase") || m.starts_with("ayase") {
        Some("ayase")
    } else if heroine.contains("加奈子") || h.contains("kanako") || m.starts_with("kanako") {
        Some("kanako")
    } else if heroine.contains("麻奈実") || h.contains("manami") || m.starts_with("manami") {
        Some("manami")
    } else {
        None
    }
}

fn motion_list_prefix_for_heroine(prefix: &str) -> &'static str {
    match prefix {
        "kirino" => "kiri",
        "kuroneko" => "kuro",
        "ayase" => "ayas",
        "kanako" => "kana",
        "manami" => "mana",
        _ => "",
    }
}

fn build_motion_options_for_costume(
    catalog: &Gen3FreePhotoCatalog,
    costume_idx: usize,
    actor: Option<&Gen3ActorState>,
) -> Vec<FreePhotoMotionOption> {
    let mut out = Vec::new();
    let costume = catalog.costumes.get(costume_idx);

    let matched_list = costume.and_then(|c| {
        if let Some(ref mb_stem) = c.motion_bundle_stem {
            let low = mb_stem.to_ascii_lowercase();
            if let Some(list) = catalog.motion_lists.get(&low) {
                return Some(list);
            }
        }
        let hero_prefix = heroine_prefix_hint(&c.heroine_name, c.model_bundle_stem.as_deref())?;
        let ml_prefix = motion_list_prefix_for_heroine(hero_prefix);
        if ml_prefix.is_empty() {
            return None;
        }
        let suffix = c
            .model_bundle_stem
            .as_deref()
            .and_then(|s| s.split_once('_').map(|(_, suf)| suf))
            .unwrap_or("");
        if !suffix.is_empty() {
            if let Some((_, list)) = catalog
                .motion_lists
                .iter()
                .find(|(k, _)| k.contains(ml_prefix) && k.ends_with(suffix))
            {
                return Some(list);
            }
        }
        catalog
            .motion_lists
            .iter()
            .find(|(k, _)| k.contains(ml_prefix))
            .map(|(_, list)| list)
    });

    if let Some(list) = matched_list {
        for entry in &list.entries {
            if matches!(entry.kind, MotionKind::Idle | MotionKind::Behave)
                && !out
                    .iter()
                    .any(|m: &FreePhotoMotionOption| m.motion_name == entry.motion_name)
            {
                out.push(FreePhotoMotionOption {
                    motion_name: entry.motion_name.clone(),
                    clip_stem: entry.clip_stem.clone(),
                });
            }
        }
    }

    // Fallback to clip names embedded in the active `.ags.phyre` body animation bundle
    if out.is_empty() {
        if let Some(body_anim) = actor
            .and_then(|a| a.motion_bundle.as_ref())
            .and_then(|mb| mb.body_anim.as_ref())
        {
            for clip in &body_anim.clips {
                let raw = clip.short_name();
                let stem = raw
                    .strip_suffix("_body")
                    .or_else(|| raw.strip_suffix("_BODY"))
                    .unwrap_or(raw);
                if !stem.is_empty() && !out.iter().any(|m| m.clip_stem == stem) {
                    out.push(FreePhotoMotionOption {
                        motion_name: stem.to_string(),
                        clip_stem: stem.to_string(),
                    });
                }
            }
        }
    }
    out
}

fn find_clip_name_in_set(
    anim_set: &ogw_gfx::PhyreAnimationSet,
    stem: &str,
    suffix: &str,
) -> Option<String> {
    let exact_part = format!("{stem}_{suffix}").to_ascii_lowercase();
    let exact_stem = stem.to_ascii_lowercase();
    anim_set
        .clips
        .iter()
        .find(|c| {
            let sn = c.short_name().to_ascii_lowercase();
            sn == exact_part || sn == exact_stem
        })
        .map(|c| c.name.clone())
}

fn resolve_face_clip_for_preset(
    heroine_prefix: Option<&str>,
    preset_suffix: &str,
    actor: &Gen3ActorState,
) -> String {
    let base_candidate = match heroine_prefix {
        Some(prefix) => format!("{prefix}_{preset_suffix}"),
        None => preset_suffix.to_string(),
    };
    let aliased = gen3_face_expr_alias(&base_candidate).to_string();

    if let Some(face_set) = actor
        .motion_bundle
        .as_ref()
        .and_then(|mb| mb.face_anim.as_ref())
    {
        let mut suffixes = vec![preset_suffix.to_string()];
        match preset_suffix {
            "normal" => suffixes.push("nomal".to_string()),
            "laugh" => suffixes.push("laght".to_string()),
            "unique" => suffixes.push("unipue".to_string()),
            "serious" => suffixes.push("seriou".to_string()),
            _ => {}
        }
        // Prefer exact `<heroine>_<suffix>` clips (excluding `_eye` / `_mouth` sub-layers).
        for sfx in &suffixes {
            let exact = match heroine_prefix {
                Some(p) => format!("{p}_{sfx}"),
                None => sfx.clone(),
            };
            let exact_alias = gen3_face_expr_alias(&exact).to_ascii_lowercase();
            if let Some(found) = face_set
                .clips
                .iter()
                .find(|c| c.short_name().to_ascii_lowercase() == exact_alias)
            {
                return found.short_name().to_string();
            }
        }
        for sfx in &suffixes {
            if let Some(found) = face_set.clips.iter().find(|c| {
                let sn = c.short_name().to_ascii_lowercase();
                !sn.ends_with("_eye") && !sn.ends_with("_mouth") && sn.contains(sfx)
            }) {
                return found.short_name().to_string();
            }
        }
    }
    aliased
}

impl VnPlayerCore {
    pub(in crate::player) fn has_gen3_free_photo_tab(&self) -> bool {
        self.gen3_free_photo_catalog.is_some()
            || self.runtime.host().generation() == EngineGeneration::Gen3_0
    }

    pub(in crate::player) fn tick_gen3_free_photo(&mut self, dt: f32) {
        let fp = &mut self.gallery_ui.free_photo;
        if fp.auto_turntable {
            fp.yaw_deg = (fp.yaw_deg + dt * 22.0).rem_euclid(360.0);
        }
        if let Some(ref mut actor) = fp.actor {
            actor.advance_animation(dt, 0.0);
        }
    }

    fn ensure_free_photo_resolver(&mut self) {
        if self.gallery_ui.free_photo.resolver.is_none() {
            let resolver = SceneAssetResolver::index(self.runtime.host().vfs());
            self.gallery_ui.free_photo.resolver = Some(resolver);
        }
    }

    pub(in crate::player) fn ensure_gen3_free_photo_loaded(&mut self) {
        let Some(ref cat) = self.gen3_free_photo_catalog else {
            return;
        };
        let costume_count = cat.costumes.len();
        let stage_count = cat.stages.len();
        if costume_count > 0 && self.gallery_ui.free_photo.costume_index >= costume_count {
            self.gallery_ui.free_photo.costume_index = 0;
        }
        if stage_count > 0 && self.gallery_ui.free_photo.stage_index >= stage_count {
            self.gallery_ui.free_photo.stage_index = 0;
        }

        let costume_idx = self.gallery_ui.free_photo.costume_index;
        let allowed_stages = allowed_stage_indices_for_costume(cat, costume_idx);
        if !allowed_stages.is_empty()
            && !allowed_stages.contains(&self.gallery_ui.free_photo.stage_index)
        {
            self.gallery_ui.free_photo.stage_index = allowed_stages[0];
            self.gallery_ui.free_photo.stage_loaded_for = None;
        }

        if costume_count > 0 && self.gallery_ui.free_photo.actor_loaded_for != Some(costume_idx) {
            self.load_gen3_free_photo_costume(costume_idx);
        }
        let stage_idx = self.gallery_ui.free_photo.stage_index;
        if stage_count > 0 && self.gallery_ui.free_photo.stage_loaded_for != Some(stage_idx) {
            self.load_gen3_free_photo_stage(stage_idx);
        }
    }

    fn load_gen3_free_photo_costume(&mut self, costume_idx: usize) {
        let Some(costume) = self
            .gen3_free_photo_catalog
            .as_ref()
            .and_then(|c| c.costumes.get(costume_idx))
            .cloned()
        else {
            return;
        };
        self.ensure_free_photo_resolver();

        let model_stem = costume.model_bundle_stem.clone().or_else(|| {
            let hero = heroine_prefix_hint(&costume.heroine_name, None)?;
            self.gallery_ui.free_photo.resolver.as_ref().and_then(|r| {
                let names = r.gen3_model_bundle_names();
                names.iter().find(|n| n.starts_with(hero)).cloned()
            })
        });
        let motion_stem = costume.motion_bundle_stem.clone().or_else(|| {
            let hero = heroine_prefix_hint(&costume.heroine_name, model_stem.as_deref())?;
            let ml_prefix = motion_list_prefix_for_heroine(hero);
            if ml_prefix.is_empty() {
                return None;
            }
            self.gallery_ui.free_photo.resolver.as_ref().and_then(|r| {
                r.gen3_motion_bundle_names()
                    .into_iter()
                    .find(|n| n.contains(ml_prefix))
            })
        });

        let (model_bundle, motion_bundle) = {
            let vfs = self.runtime.host_mut().vfs_mut();
            let resolver = self.gallery_ui.free_photo.resolver.as_mut().unwrap();
            let mb = model_stem
                .as_deref()
                .and_then(|s| resolver.resolve_gen3_phyre_bundle(vfs, s).ok().flatten());
            let mot = motion_stem
                .as_deref()
                .and_then(|s| resolver.resolve_gen3_motion_bundle(vfs, s).ok().flatten());
            (mb, mot)
        };

        let mut actor = Gen3ActorState {
            name: costume.heroine_name.clone(),
            visible: true,
            x_offset: 0.0,
            yaw_rad: 0.0,
            scale: 1.0,
            motion_id: Some(0),
            motion_name: None,
            motion_is_behave: false,
            idle_motion_name: None,
            motion_bundle_name: motion_stem,
            motion_bundle,
            active_body_clip: None,
            active_hair_clip: None,
            clip_time_secs: 0.0,
            prev_body_pose: None,
            prev_hair_pose: None,
            blend_elapsed_secs: 0.0,
            blend_duration_secs: 0.0,
            blend_ease: ogw_gfx::PhyreAnimEase::Linear,
            expression: None,
            face_clip_name: None,
            face_clip_time_secs: 0.0,
            blink_timer_secs: 0.0,
            costume_var: None,
            costume_labels: vec![costume.costume_name.clone()],
            bundle_name: model_stem,
            bundle: model_bundle,
            accessories: Vec::new(),
            fallback_sprite_slot: None,
        };

        let motions = self
            .gen3_free_photo_catalog
            .as_ref()
            .map(|c| build_motion_options_for_costume(c, costume_idx, Some(&actor)))
            .unwrap_or_default();
        let next_motion_idx = if motions.is_empty() {
            0
        } else {
            self.gallery_ui.free_photo.motion_index % motions.len()
        };
        if let Some(mopt) = motions.get(next_motion_idx) {
            actor.motion_name = Some(mopt.motion_name.clone());
            actor.idle_motion_name = Some(mopt.motion_name.clone());
            if let Some(ref mb) = actor.motion_bundle {
                actor.active_body_clip = mb
                    .body_anim
                    .as_ref()
                    .and_then(|s| find_clip_name_in_set(s, &mopt.clip_stem, "body"));
                actor.active_hair_clip = mb
                    .hair_anim
                    .as_ref()
                    .and_then(|s| find_clip_name_in_set(s, &mopt.clip_stem, "hair"));
            }
        }

        let hero_prefix = heroine_prefix_hint(&costume.heroine_name, actor.bundle_name.as_deref());
        let (expr_label, expr_suffix) = FREE_PHOTO_EXPRESSIONS
            [self.gallery_ui.free_photo.expression_index % FREE_PHOTO_EXPRESSIONS.len()];
        let face_clip = resolve_face_clip_for_preset(hero_prefix, expr_suffix, &actor);
        actor.expression = Some(expr_label.to_string());
        actor.face_clip_name = Some(face_clip);

        self.gallery_ui.free_photo.active_motions = motions;
        self.gallery_ui.free_photo.motion_index = next_motion_idx;
        self.gallery_ui.free_photo.actor = Some(actor);
        self.gallery_ui.free_photo.actor_loaded_for = Some(costume_idx);
        self.attach_selected_free_photo_accessory();
    }

    /// Returns the number of catalog accessories (excluding slot `0` = `None`).
    pub fn gen3_free_photo_accessory_count(&self) -> usize {
        self.gen3_free_photo_catalog
            .as_ref()
            .map_or(0, |c| c.accessories.len())
    }

    /// Shows or hides the Gen 3.0 Free Photo Studio HUD overlay.
    pub fn set_gen3_free_photo_hud_hidden(&mut self, hidden: bool) {
        self.gallery_ui.free_photo.hud_hidden = hidden;
    }

    /// Selects a Free Photo accessory slot (`0` = `None`, `1..=N` = catalog accessory) and updates
    /// `actor.accessories` immediately.
    pub fn select_gen3_free_photo_accessory(&mut self, idx: usize) {
        self.ensure_gen3_free_photo_loaded();
        let count = self.gen3_free_photo_accessory_count();
        self.gallery_ui.free_photo.accessory_index = if count == 0 { 0 } else { idx.min(count) };
        self.attach_selected_free_photo_accessory();
    }

    /// Cycles the Free Photo accessory selector across `None` (`0`) and all catalog entries (`1..=N`).
    pub fn step_gen3_free_photo_accessory(&mut self, delta: isize) {
        self.ensure_gen3_free_photo_loaded();
        let total = self.gen3_free_photo_accessory_count() + 1;
        let next = (self.gallery_ui.free_photo.accessory_index as isize + delta)
            .rem_euclid(total as isize) as usize;
        self.gallery_ui.free_photo.accessory_index = next;
        self.attach_selected_free_photo_accessory();
    }

    fn attach_selected_free_photo_accessory(&mut self) {
        let acc_idx = self.gallery_ui.free_photo.accessory_index;
        if acc_idx == 0 {
            if let Some(ref mut actor) = self.gallery_ui.free_photo.actor {
                actor.accessories.clear();
            }
            return;
        }
        let Some(acc) = self
            .gen3_free_photo_catalog
            .as_ref()
            .and_then(|c| c.accessories.get(acc_idx - 1))
            .cloned()
        else {
            if let Some(ref mut actor) = self.gallery_ui.free_photo.actor {
                actor.accessories.clear();
            }
            return;
        };
        let hero_prefix = self
            .gen3_free_photo_catalog
            .as_ref()
            .and_then(|c| c.costumes.get(self.gallery_ui.free_photo.costume_index))
            .and_then(|costume| {
                heroine_prefix_hint(&costume.heroine_name, costume.model_bundle_stem.as_deref())
            })
            .or_else(|| {
                self.gallery_ui
                    .free_photo
                    .actor
                    .as_ref()
                    .and_then(|a| heroine_prefix_hint(&a.name, a.bundle_name.as_deref()))
            });

        self.ensure_free_photo_resolver();
        let resolved_stem = {
            let resolver = self.gallery_ui.free_photo.resolver.as_ref().unwrap();
            let acc_bundles: Vec<String> = resolver
                .gen3_model_bundle_names()
                .into_iter()
                .filter(|n| n.starts_with("acc_"))
                .collect();
            match_gen3_accessory_bundle_stem(
                &acc.thumbnail_name,
                &acc.label,
                hero_prefix,
                &acc_bundles,
            )
            .or(acc.bundle_stem)
        };

        let bundle = if let Some(ref stem) = resolved_stem {
            let vfs = self.runtime.host_mut().vfs_mut();
            let resolver = self.gallery_ui.free_photo.resolver.as_mut().unwrap();
            resolver.resolve_gen3_phyre_bundle(vfs, stem).ok().flatten()
        } else {
            None
        };

        if let Some(ref mut actor) = self.gallery_ui.free_photo.actor {
            actor.accessories.clear();
            if let Some(acc_bundle) = bundle {
                actor.accessories.push(acc_bundle);
            }
        }
    }

    /// Requests a single clean HUD-free PNG snap capture on the next rendered frame.
    pub fn request_free_photo_snap(&mut self) {
        if self.free_photo_snap_prev_hud_hidden.is_none() {
            self.free_photo_snap_prev_hud_hidden = Some(self.gallery_ui.free_photo.hud_hidden);
        }
        self.gallery_ui.free_photo.hud_hidden = true;
        self.free_photo_snap_requested = true;
        self.toast_message = None;
    }

    /// Returns `true` when a HUD-free Free Photo snap capture is pending for the next frame.
    pub fn has_pending_free_photo_snap(&self) -> bool {
        self.free_photo_snap_requested
    }

    /// Computes the output PNG path under `<save_dir>/photos/<disc_id>_<unix_ms>.png`.
    pub fn next_free_photo_output_path(&self) -> PathBuf {
        let raw_disc = self.runtime.host().disc_id();
        let safe_disc: String = raw_disc
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let disc_label = if safe_disc.is_empty() {
            "unknown"
        } else {
            safe_disc.as_str()
        };
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        self.save_manager
            .save_dir()
            .join("photos")
            .join(format!("{disc_label}_{ts_ms}.png"))
    }

    /// Consumes a pending snap request, restores the previous `hud_hidden` state, and returns
    /// the target photo output path.
    pub fn take_free_photo_snap_request(&mut self) -> Option<PathBuf> {
        if !self.free_photo_snap_requested {
            return None;
        }
        self.free_photo_snap_requested = false;
        if let Some(prev) = self.free_photo_snap_prev_hud_hidden.take() {
            self.gallery_ui.free_photo.hud_hidden = prev;
        }
        Some(self.next_free_photo_output_path())
    }

    fn restore_hud_after_photo_snap(&mut self) {
        self.free_photo_snap_requested = false;
        if let Some(prev) = self.free_photo_snap_prev_hud_hidden.take() {
            self.gallery_ui.free_photo.hud_hidden = prev;
        }
    }

    /// Saves pre-encoded PNG bytes into `<save_dir>/photos/<disc_id>_<unix_ms>.png`, restores
    /// `hud_hidden`, and displays a toast notification.
    pub fn save_free_photo_png_bytes(
        &mut self,
        png_bytes: &[u8],
    ) -> std::result::Result<PathBuf, String> {
        let path = self.next_free_photo_output_path();
        self.restore_hud_after_photo_snap();
        if let Some(parent) = path.parent() {
            if let Err(err) = std::fs::create_dir_all(parent) {
                let msg = format!("Photo save failed: {err}");
                self.notify(msg.clone());
                return Err(msg);
            }
        }
        if let Err(err) = std::fs::write(&path, png_bytes) {
            let msg = format!("Photo save failed: {err}");
            self.notify(msg.clone());
            return Err(msg);
        }
        let filename = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "photo.png".to_string());
        self.notify(format!("Saved photo: {filename}"));
        Ok(path)
    }

    /// Encodes an RGBA8 buffer to PNG and saves it via [`Self::save_free_photo_png_bytes`].
    pub fn save_free_photo_rgba(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> std::result::Result<PathBuf, String> {
        match ogw_gfx::encode_png_rgba(width, height, rgba) {
            Ok(png) => self.save_free_photo_png_bytes(&png),
            Err(err) => {
                self.restore_hud_after_photo_snap();
                let msg = format!("Photo encode failed: {err}");
                self.notify(msg.clone());
                Err(msg)
            }
        }
    }

    fn load_gen3_free_photo_stage(&mut self, stage_idx: usize) {
        let Some(stage) = self
            .gen3_free_photo_catalog
            .as_ref()
            .and_then(|c| c.stages.get(stage_idx))
            .cloned()
        else {
            return;
        };
        self.ensure_free_photo_resolver();

        let bundle_stem = stage
            .stage_bundle_stem
            .clone()
            .or_else(|| {
                stage
                    .bg_texture
                    .as_deref()
                    .and_then(gen3_stage_bundle_for_name)
                    .map(str::to_string)
            })
            .or_else(|| gen3_stage_bundle_for_name(&stage.display_name).map(str::to_string));

        let stage_bundle = {
            let vfs = self.runtime.host_mut().vfs_mut();
            let resolver = self.gallery_ui.free_photo.resolver.as_mut().unwrap();
            bundle_stem
                .as_deref()
                .and_then(|s| resolver.resolve_gen3_stage_bundle(vfs, s).ok().flatten())
        };

        if let Some(ref bg) = stage.bg_texture {
            if !bg.trim().is_empty() && !self.gallery_ui.free_photo.stage_bg_cache.contains_key(bg)
            {
                let asset = self
                    .runtime
                    .host_mut()
                    .resolve_loose_gim_asset(bg)
                    .or_else(|| self.runtime.host_mut().decode_seekmap_gim_asset(bg));
                self.gallery_ui
                    .free_photo
                    .stage_bg_cache
                    .insert(bg.clone(), asset);
            }
        }

        self.gallery_ui.free_photo.stage_bundle = stage_bundle;
        self.gallery_ui.free_photo.stage_loaded_for = Some(stage_idx);
    }

    pub(in crate::player) fn step_gen3_free_photo_costume(&mut self, delta: isize) {
        let Some(len) = self
            .gen3_free_photo_catalog
            .as_ref()
            .map(|c| c.costumes.len())
            .filter(|&n| n > 0)
        else {
            return;
        };
        let next = (self.gallery_ui.free_photo.costume_index as isize + delta)
            .rem_euclid(len as isize) as usize;
        self.gallery_ui.free_photo.costume_index = next;
        self.gallery_ui.free_photo.motion_index = 0;
        self.gallery_ui.free_photo.actor_loaded_for = None;

        if let Some(ref cat) = self.gen3_free_photo_catalog {
            let allowed = allowed_stage_indices_for_costume(cat, next);
            if !allowed.is_empty() && !allowed.contains(&self.gallery_ui.free_photo.stage_index) {
                self.gallery_ui.free_photo.stage_index = allowed[0];
                self.gallery_ui.free_photo.stage_loaded_for = None;
            }
        }
        self.ensure_gen3_free_photo_loaded();
    }

    /// Returns the active 3D lighting preset for Gen 3.0 Free Photo Studio.
    pub fn gen3_free_photo_lighting(&self) -> PhyreLightingPreset {
        self.gallery_ui.free_photo.lighting_preset
    }

    /// Sets the active 3D lighting preset for Gen 3.0 Free Photo Studio.
    pub fn set_gen3_free_photo_lighting(&mut self, preset: PhyreLightingPreset) {
        self.gallery_ui.free_photo.lighting_preset = preset;
    }

    /// Steps the active 3D lighting preset forward or backward.
    pub fn step_gen3_free_photo_lighting(&mut self, delta: isize) {
        let cur = self.gallery_ui.free_photo.lighting_preset;
        self.gallery_ui.free_photo.lighting_preset =
            if delta >= 0 { cur.next() } else { cur.prev() };
    }

    pub(in crate::player) fn step_gen3_free_photo_stage(&mut self, delta: isize) {
        let Some(cat) = self.gen3_free_photo_catalog.as_ref() else {
            return;
        };
        let allowed =
            allowed_stage_indices_for_costume(cat, self.gallery_ui.free_photo.costume_index);
        if allowed.is_empty() {
            return;
        }
        let pos = allowed
            .iter()
            .position(|&s| s == self.gallery_ui.free_photo.stage_index)
            .unwrap_or(0);
        let next_pos = (pos as isize + delta).rem_euclid(allowed.len() as isize) as usize;
        let next_stage = allowed[next_pos];
        self.gallery_ui.free_photo.stage_index = next_stage;
        self.gallery_ui.free_photo.stage_loaded_for = None;
        self.load_gen3_free_photo_stage(next_stage);
    }

    pub(in crate::player) fn step_gen3_free_photo_motion(&mut self, delta: isize) {
        self.ensure_gen3_free_photo_loaded();
        let len = self.gallery_ui.free_photo.active_motions.len();
        if len == 0 {
            return;
        }
        let next = (self.gallery_ui.free_photo.motion_index as isize + delta)
            .rem_euclid(len as isize) as usize;
        self.gallery_ui.free_photo.motion_index = next;
        let mopt = self.gallery_ui.free_photo.active_motions[next].clone();
        if let Some(ref mut actor) = self.gallery_ui.free_photo.actor {
            actor.begin_pose_crossfade(0.30, ogw_gfx::PhyreAnimEase::EaseInOut);
            actor.motion_name = Some(mopt.motion_name.clone());
            actor.idle_motion_name = Some(mopt.motion_name);
            actor.motion_is_behave = false;
            actor.clip_time_secs = 0.0;
            if let Some(ref mb) = actor.motion_bundle {
                actor.active_body_clip = mb
                    .body_anim
                    .as_ref()
                    .and_then(|s| find_clip_name_in_set(s, &mopt.clip_stem, "body"));
                actor.active_hair_clip = mb
                    .hair_anim
                    .as_ref()
                    .and_then(|s| find_clip_name_in_set(s, &mopt.clip_stem, "hair"));
            }
        }
    }

    pub(in crate::player) fn step_gen3_free_photo_expression(&mut self, delta: isize) {
        self.ensure_gen3_free_photo_loaded();
        let len = FREE_PHOTO_EXPRESSIONS.len();
        let next = (self.gallery_ui.free_photo.expression_index as isize + delta)
            .rem_euclid(len as isize) as usize;
        self.gallery_ui.free_photo.expression_index = next;
        let (label, suffix) = FREE_PHOTO_EXPRESSIONS[next];
        let heroine_name = self
            .gen3_free_photo_catalog
            .as_ref()
            .and_then(|c| c.costumes.get(self.gallery_ui.free_photo.costume_index))
            .map(|c| c.heroine_name.clone())
            .unwrap_or_default();
        if let Some(ref mut actor) = self.gallery_ui.free_photo.actor {
            let hero_prefix = heroine_prefix_hint(&heroine_name, actor.bundle_name.as_deref());
            let clip_name = resolve_face_clip_for_preset(hero_prefix, suffix, actor);
            actor.expression = Some(label.to_string());
            actor.face_clip_name = Some(clip_name);
            actor.face_clip_time_secs = 0.0;
        }
    }

    pub(in crate::player) fn handle_gen3_free_photo_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        match action {
            PlayerAction::ToggleUiHidden => {
                self.gallery_ui.free_photo.hud_hidden = !self.gallery_ui.free_photo.hud_hidden;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::SnapFreePhoto => {
                self.request_free_photo_snap();
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
            }
            PlayerAction::CancelOrHideUi => {
                if self.gallery_ui.free_photo.hud_hidden {
                    self.gallery_ui.free_photo.hud_hidden = false;
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                } else {
                    self.exit_gallery(audio);
                }
            }
            PlayerAction::NavigateUp => {
                self.gallery_ui.free_photo.focused_row =
                    (self.gallery_ui.free_photo.focused_row + FREE_PHOTO_ROW_COUNT - 1)
                        % FREE_PHOTO_ROW_COUNT;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown => {
                self.gallery_ui.free_photo.focused_row =
                    (self.gallery_ui.free_photo.focused_row + 1) % FREE_PHOTO_ROW_COUNT;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateLeft => {
                self.cycle_focused_free_photo_row(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateRight => {
                self.cycle_focused_free_photo_row(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::Advance => {
                self.cycle_focused_free_photo_row(1);
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
            }
            _ => {}
        }
    }

    fn cycle_focused_free_photo_row(&mut self, delta: isize) {
        match self.gallery_ui.free_photo.focused_row {
            0 => self.step_gen3_free_photo_costume(delta),
            1 => self.step_gen3_free_photo_stage(delta),
            2 => self.step_gen3_free_photo_motion(delta),
            3 => self.step_gen3_free_photo_expression(delta),
            _ => self.step_gen3_free_photo_accessory(delta),
        }
    }

    pub(in crate::player) fn handle_gen3_free_photo_action_button(
        &mut self,
        hit_id: usize,
        audio: &mut impl AudioOutputBackend,
    ) {
        use ogw_gfx::hub_ui::{
            HIT_ACTION_A, HIT_ACTION_B, HIT_ACTION_C, HIT_ACTION_D, HIT_ACTION_E, HIT_ACTION_F,
            HIT_ACTION_G, HIT_ACTION_H, HIT_ACTION_I, HIT_ACTION_J, HIT_ACTION_K, HIT_ACTION_L,
            HIT_ACTION_M, HIT_ACTION_N, HIT_ACTION_O, HIT_ACTION_P, HIT_ACTION_Q, HIT_ACTION_R,
        };
        match hit_id {
            HIT_ACTION_A => {
                self.gallery_ui.free_photo.focused_row = 0;
                self.step_gen3_free_photo_costume(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_B => {
                self.gallery_ui.free_photo.focused_row = 0;
                self.step_gen3_free_photo_costume(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_C => {
                self.gallery_ui.free_photo.focused_row = 1;
                self.step_gen3_free_photo_stage(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_D => {
                self.gallery_ui.free_photo.focused_row = 1;
                self.step_gen3_free_photo_stage(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_E => {
                self.gallery_ui.free_photo.focused_row = 2;
                self.step_gen3_free_photo_motion(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_F => {
                self.gallery_ui.free_photo.focused_row = 2;
                self.step_gen3_free_photo_motion(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_G => {
                self.gallery_ui.free_photo.focused_row = 3;
                self.step_gen3_free_photo_expression(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_H => {
                self.gallery_ui.free_photo.focused_row = 3;
                self.step_gen3_free_photo_expression(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_I => {
                self.gallery_ui.free_photo.auto_turntable = false;
                self.gallery_ui.free_photo.yaw_deg =
                    (self.gallery_ui.free_photo.yaw_deg - 18.0).rem_euclid(360.0);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_J => {
                self.gallery_ui.free_photo.auto_turntable = false;
                self.gallery_ui.free_photo.yaw_deg =
                    (self.gallery_ui.free_photo.yaw_deg + 18.0).rem_euclid(360.0);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_K => {
                self.gallery_ui.free_photo.zoom_distance =
                    (self.gallery_ui.free_photo.zoom_distance + 0.35)
                        .clamp(FREE_PHOTO_MIN_ZOOM, FREE_PHOTO_MAX_ZOOM);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_L => {
                self.gallery_ui.free_photo.zoom_distance =
                    (self.gallery_ui.free_photo.zoom_distance - 0.35)
                        .clamp(FREE_PHOTO_MIN_ZOOM, FREE_PHOTO_MAX_ZOOM);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_M => {
                self.gallery_ui.free_photo.hud_hidden = !self.gallery_ui.free_photo.hud_hidden;
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
            }
            HIT_ACTION_N => {
                self.gallery_ui.free_photo.auto_turntable =
                    !self.gallery_ui.free_photo.auto_turntable;
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
            }
            HIT_ACTION_O => {
                self.gallery_ui.free_photo.reset_camera();
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
            }
            HIT_ACTION_P => {
                self.request_free_photo_snap();
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
            }
            HIT_ACTION_Q => {
                self.gallery_ui.free_photo.focused_row = 4;
                self.step_gen3_free_photo_accessory(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            HIT_ACTION_R => {
                self.gallery_ui.free_photo.focused_row = 4;
                self.step_gen3_free_photo_accessory(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            _ => {}
        }
    }
}
