use super::decode_fade_rgb;
use super::find_gen3_anim_clip;
use super::gen3::Gen3IdleClipCache;
use super::gen3_face_expr_alias;
use super::gen3_motion_name_alias;
use super::gen3_stage_bundle_for_name;
use super::Gen3ActorState;
use super::Gen3ChatPanelState;
use super::Gen3SubsystemState;
use super::SceneHost;
use super::VisualLayerState;
use super::GEN3_TO_PSP_SCALE_X;
use crate::diagnostics::DiagnosticCategory as Category;
use crate::portrait::StaticSpritePortrait;
use crate::profile::PSP_VIRTUAL_HEIGHT;
use crate::profile::PSP_VIRTUAL_WIDTH;
use crate::script_host::gen3_speaker_name_from_asset;
use ogw_gfx::PhyreAnimEase;
use ogw_gfx::TransitionKind;
use ogw_script::Gen3Event;
use ogw_script::LayerImageCmd;
use ogw_script::LayerSlot;
use ogw_script::ModelCsv;
use ogw_script::MotionChangeListCsv;
use ogw_script::VarScope;
use ogw_script::VmHost;

impl SceneHost {
    pub(super) fn gen3_parse_i32_expr(expr: &str) -> Option<i32> {
        let t = expr.trim().trim_end_matches(')').trim();
        if t.is_empty() {
            return None;
        }
        t.parse::<i32>().ok()
    }

    fn lookup_gen3_model_csv<'a>(csv: &'a ModelCsv, query: &str) -> Option<&'a str> {
        let q = query.trim();
        if q.is_empty() {
            return None;
        }
        if let Some(bundle) = csv.find_bundle(q) {
            return Some(bundle);
        }
        let q_norm = q.replace('＿', "_");
        csv.entries
            .iter()
            .find(|e| e.costume_name.trim().replace('＿', "_") == q_norm)
            .map(|e| e.model_bundle_stem.as_str())
    }

    fn gen3_default_bundle_for_actor(
        &self,
        actor: &str,
        costume_labels: &[String],
        costume_idx: Option<usize>,
    ) -> Option<String> {
        let raw_actor = actor.trim();
        let low = raw_actor.to_ascii_lowercase();
        // Kyosuke has no 3D Phyre bundle in `model.dat` (only the 5 heroines do).
        if low == "kyoname"
            || low == "kyo"
            || low == "kyousuke"
            || low == "kyosuke"
            || raw_actor == "京介"
        {
            return None;
        }
        let model_csv: Option<&ModelCsv> = self.tables.gen3_model_csv.as_ref();
        if let Some(csv) = model_csv {
            if let Some(idx) = costume_idx {
                if let Some(label) = costume_labels.get(idx) {
                    if let Some(bundle) = Self::lookup_gen3_model_csv(csv, label) {
                        return Some(bundle.to_string());
                    }
                }
            }
            for label in costume_labels {
                if let Some(bundle) = Self::lookup_gen3_model_csv(csv, label) {
                    return Some(bundle.to_string());
                }
            }
            if let Some(bundle) = Self::lookup_gen3_model_csv(csv, raw_actor) {
                return Some(bundle.to_string());
            }
        }
        let indexed = self.assets.gen3_model_bundle_names();
        if indexed.iter().any(|n| n == &low) {
            return Some(low);
        }
        let prefix = if raw_actor.contains("桐乃")
            || low.contains("kirino")
            || low == "kir"
            || low.starts_with("kir_")
        {
            "kirino"
        } else if raw_actor.contains("黒猫")
            || raw_actor.contains("瑠璃")
            || low.contains("kuroneko")
            || low.contains("ruri")
            || low == "kur"
            || low.starts_with("kur_")
        {
            "kuroneko"
        } else if raw_actor.contains("あやせ")
            || low.contains("ayase")
            || low == "aya"
            || low.starts_with("aya_")
        {
            "ayase"
        } else if raw_actor.contains("加奈子")
            || low.contains("kanako")
            || low == "kan"
            || low.starts_with("kan_")
        {
            "kanako"
        } else if raw_actor.contains("麻奈実")
            || low.contains("manami")
            || low == "man"
            || low.starts_with("man_")
        {
            "manami"
        } else if raw_actor.contains("沙織")
            || low.contains("saori")
            || low == "sao"
            || low.starts_with("sao_")
        {
            "saori"
        } else if raw_actor.contains("瀬菜")
            || low.contains("sena")
            || low == "sen"
            || low.starts_with("sen_")
        {
            "sena"
        } else if raw_actor.contains("赤城")
            || low.contains("akagi")
            || low == "aka"
            || low.starts_with("aka_")
        {
            "akagi"
        } else {
            return indexed
                .into_iter()
                .find(|n| !low.is_empty() && n.starts_with(&low));
        };
        let preferred_uni = format!("{prefix}_uni_a");
        let preferred_clo = format!("{prefix}_clo_a");
        if indexed.iter().any(|n| n == &preferred_uni) {
            Some(preferred_uni)
        } else if indexed.iter().any(|n| n == &preferred_clo) {
            Some(preferred_clo)
        } else {
            indexed
                .into_iter()
                .find(|n| n.starts_with(prefix))
                .or(Some(preferred_uni))
        }
    }

    fn clear_gen3_chat_mode(&mut self) {
        if self.state.gen3.chat_mode {
            self.state.gen3.chat_mode = false;
            if let Some(ref mut p) = self.state.gen3.chat_bg_slot {
                p.visible = false;
            }
            if let Some(ref mut p) = self.state.gen3.chat_portrait_slot {
                p.visible = false;
            }
        }
    }

    fn apply_gen3_chat_character(&mut self, slot: u16, id: i32) {
        if id >= 0 {
            self.state.gen3.slot_sprites.insert(slot, id as usize);
            self.apply_gen3_chat_panel_image(slot, id, "script_character");
            self.apply_gen3_window_face_for_sprite(id as usize);
            if let Some(p) = self.state.portraits.get_mut(&slot) {
                p.show(0, 0, 0);
            }
        } else if self
            .state
            .gen3
            .chat_portrait_slot
            .as_ref()
            .is_some_and(|p| p.slot == slot)
        {
            if let Some(ref mut p) = self.state.gen3.chat_portrait_slot {
                p.visible = false;
            }
        }
    }

    fn apply_gen3_bg_image(&mut self, mut cmd: LayerImageCmd) {
        if cmd.image_id < 0 {
            self.state.layers.remove(&cmd.layer);
            return;
        }
        if cmd.layer == LayerSlot::Background {
            self.clear_gen3_chat_mode();
        }
        let idx = cmd.image_id as usize;
        // Skip placeholder ERROR.dds.phyre (index 194 on BLJS-10238).
        if let Some(name) = self.assets.gen3_container_entry_name("script_bg", idx) {
            if name.to_ascii_lowercase().contains("error") {
                return;
            }
        }
        let asset = match self
            .assets
            .resolve_gen3_container_image(&mut self.vfs, "script_bg", idx)
        {
            Ok(a) => a,
            Err(err) => {
                self.resolution_error(Category::Asset, format!("Gen3 BG script_bg[{idx}]: {err}"));
                None
            }
        };
        if asset.is_some() {
            self.state.stats.bg_resolved += 1;
        }
        let (eff_from, eff_to) = if cmd.alpha_from == 0 && cmd.alpha_to == 0 {
            (255, 255)
        } else if cmd.alpha_from == 0 && cmd.alpha_to > 0 {
            // Ensure Gen 3.0 BG swaps bracketed by `OP 208` transitions are immediately visible
            // on headless yield frames instead of sitting at `alpha=0.0` before `update(dt)`.
            (cmd.alpha_to, cmd.alpha_to)
        } else {
            (cmd.alpha_from, cmd.alpha_to)
        };
        cmd.alpha_from = eff_from;
        cmd.alpha_to = eff_to;
        if cmd.scale_pct <= 0 {
            cmd.scale_pct = 100;
        }
        self.state
            .layers
            .insert(cmd.layer, VisualLayerState::from_cmd(&cmd, asset));
    }

    pub(super) fn apply_gen3_chat_panel_image(&mut self, slot: u16, img_idx: i32, container: &str) {
        let is_bg = slot == 99;
        let (default_cx, default_cy, native_w, native_h) = if is_bg {
            (300.0, 535.0, 512.0, 272.0)
        } else {
            (980.0, 520.0, 512.0, 388.0)
        };
        let target = if is_bg {
            &mut self.state.gen3.chat_bg_slot
        } else {
            &mut self.state.gen3.chat_portrait_slot
        };
        let panel = target.get_or_insert_with(|| Gen3ChatPanelState {
            slot,
            visible: false,
            image_id: -1,
            center_x_1280: default_cx,
            center_y_1280: default_cy,
            native_w,
            native_h,
            scale_pct: 100.0,
            alpha: 1.0,
            texture_path: None,
            texture: None,
        });
        if img_idx < 0 {
            panel.visible = false;
            panel.image_id = img_idx;
            return;
        }
        if !is_bg {
            panel.slot = slot;
        }
        panel.image_id = img_idx;
        if let Ok(Some(asset)) =
            self.assets
                .resolve_gen3_container_image(&mut self.vfs, container, img_idx as usize)
        {
            if let Some(first) = asset.layers.first() {
                panel.native_w = first.width as f32;
                panel.native_h = first.height as f32;
            }
            panel.texture_path = Some(asset.path);
            panel.texture = Some(asset.layers);
            panel.visible = true;
            if is_bg {
                self.state.stats.bg_resolved += 1;
            } else {
                self.state.stats.portrait_resolved += 1;
            }
        }
    }

    pub(super) fn apply_gen3_window_face_for_sprite(&mut self, sprite_idx: usize) {
        if sprite_idx >= 264 {
            return;
        }
        if let Ok(Some(asset)) = self.assets.resolve_gen3_container_image(
            &mut self.vfs,
            "script_window_face",
            sprite_idx,
        ) {
            self.state.gen3.window_face_path = Some(asset.path);
            self.state.gen3.window_face_texture = Some(asset.layers);
        }
    }

    fn lookup_gen3_motion_change_list(mcl: &MotionChangeListCsv, label: &str) -> Option<String> {
        if let Some(stem) = mcl.find_bundle(label) {
            return Some(stem.to_ascii_lowercase());
        }
        let norm = label.trim().replace('＿', "_");
        mcl.entries
            .iter()
            .find(|e| e.costume_name.trim().replace('＿', "_") == norm)
            .map(|e| e.motion_bundle_stem.to_ascii_lowercase())
    }

    pub(super) fn resolve_gen3_motion_bundle_stem(
        &self,
        actor_bundle: Option<&str>,
        costume_labels: &[String],
        costume_idx: Option<usize>,
    ) -> Option<String> {
        // 1. If `costume_idx` is known and maps via `motion_change_list.csv` to a valid
        //    motion bundle in `motion_lists`, pick that costume's exact motion bundle.
        let idx_mcl_stem = costume_idx
            .and_then(|idx| costume_labels.get(idx))
            .zip(self.tables.gen3_motion_change_list.as_ref())
            .and_then(|(label, mcl)| Self::lookup_gen3_motion_change_list(mcl, label));
        if let Some(ref stem) = idx_mcl_stem {
            if self.tables.gen3_motion_lists.contains_key(stem) {
                return Some(stem.clone());
            }
        }

        // 2. Otherwise match the active `actor_bundle` suffix (e.g. `ayase_san` -> `adv_h_ayas_san`)
        //    BEFORE blindly scanning `costume_labels[0..]`.
        let mut first_hero_candidate: Option<String> = None;
        if let Some(bn) = actor_bundle {
            let bn_low = bn.to_ascii_lowercase();
            let prefix_char = if bn_low.starts_with("kirino") {
                Some("kiri")
            } else if bn_low.starts_with("kuroneko") {
                Some("kuro")
            } else if bn_low.starts_with("ayase") {
                Some("ayas")
            } else if bn_low.starts_with("kanako") {
                Some("kana")
            } else if bn_low.starts_with("manami") {
                Some("mana")
            } else {
                None
            };
            if let Some(ch) = prefix_char {
                let mut candidates: Vec<&String> = self
                    .tables
                    .gen3_motion_lists
                    .keys()
                    .filter(|k| k.contains(ch))
                    .collect();
                candidates.sort();
                let suffix = bn_low.split_once('_').map(|(_, s)| s).unwrap_or("");
                if !suffix.is_empty() {
                    let exact_suffix = format!("_{suffix}");
                    if let Some(found) = candidates
                        .iter()
                        .find(|k| k.ends_with(&exact_suffix))
                        .or_else(|| candidates.iter().find(|k| k.ends_with(suffix)))
                    {
                        return Some((*found).clone());
                    }
                }
                first_hero_candidate = candidates.first().map(|s| (*s).clone());
            }
        }

        // 3. Fall back to `costume_idx`'s `motion_change_list.csv` entry (if any), then scan
        //    `costume_labels` from index 0 (preferring stems present in `motion_lists`), and
        //    finally fall back to the first sorted bundle matching the actor's heroine prefix.
        if let Some(stem) = idx_mcl_stem {
            return Some(stem);
        }
        if let Some(ref mcl) = self.tables.gen3_motion_change_list {
            let mut first_mcl_stem: Option<String> = None;
            for label in costume_labels {
                if let Some(stem) = Self::lookup_gen3_motion_change_list(mcl, label) {
                    if self.tables.gen3_motion_lists.contains_key(&stem) {
                        return Some(stem);
                    }
                    if first_mcl_stem.is_none() {
                        first_mcl_stem = Some(stem);
                    }
                }
            }
            if first_mcl_stem.is_some() {
                return first_mcl_stem;
            }
        }
        first_hero_candidate
    }

    fn resolve_gen3_motion_clip_stem(
        &self,
        motion_bundle_name: Option<&str>,
        motion_name: &str,
    ) -> String {
        motion_bundle_name
            .and_then(|bn| self.tables.gen3_motion_lists.get(bn))
            .and_then(|ml| {
                ml.entries
                    .iter()
                    .find(|e| e.motion_name.eq_ignore_ascii_case(motion_name))
                    .map(|e| e.clip_stem.clone())
            })
            .unwrap_or_else(|| motion_name.to_string())
    }

    pub(super) fn refresh_gen3_actor_anim_clips(&mut self, actor_key: &str) {
        let (mb_name, motion_name, idle_motion_name, has_mb) =
            match self.state.gen3.actors.get(actor_key) {
                Some(a) => (
                    a.motion_bundle_name.clone(),
                    a.motion_name.clone(),
                    a.idle_motion_name.clone(),
                    a.motion_bundle.is_some(),
                ),
                None => return,
            };
        if !has_mb {
            return;
        }
        let idle_stem = idle_motion_name
            .as_deref()
            .map(|m| self.resolve_gen3_motion_clip_stem(mb_name.as_deref(), m));
        let active_stem = motion_name
            .as_deref()
            .map(|m| self.resolve_gen3_motion_clip_stem(mb_name.as_deref(), m));

        let new_idle_cache = {
            let Some(st) = self.state.gen3.actors.get_mut(actor_key) else {
                return;
            };
            let Some(ref mb) = st.motion_bundle else {
                return;
            };

            let (idle_body, idle_hair, cache) = if let Some(ref stem) = idle_stem {
                let ib = mb
                    .body_anim
                    .as_ref()
                    .and_then(|s| find_gen3_anim_clip(s, stem, "body"))
                    .map(|c| c.name.clone());
                let ih = mb
                    .hair_anim
                    .as_ref()
                    .and_then(|s| find_gen3_anim_clip(s, stem, "hair"))
                    .map(|c| c.name.clone());
                (
                    ib.clone(),
                    ih.clone(),
                    Some(Gen3IdleClipCache {
                        clip_stem: Some(stem.clone()),
                        body_clip: ib,
                        hair_clip: ih,
                    }),
                )
            } else {
                (None, None, None)
            };

            let active_body = active_stem.as_deref().and_then(|stem| {
                mb.body_anim
                    .as_ref()
                    .and_then(|s| find_gen3_anim_clip(s, stem, "body"))
                    .map(|c| c.name.clone())
            });
            let active_hair = active_stem.as_deref().and_then(|stem| {
                mb.hair_anim
                    .as_ref()
                    .and_then(|s| find_gen3_anim_clip(s, stem, "hair"))
                    .map(|c| c.name.clone())
            });

            st.active_body_clip = active_body.or(idle_body);
            st.active_hair_clip = active_hair.or(idle_hair);
            cache
        };

        if let Some(cache) = new_idle_cache {
            self.state
                .gen3
                .idle_clips
                .insert(actor_key.to_string(), cache);
        }
    }

    fn ensure_gen3_actor_motion_bundle(&mut self, actor_key: &str) {
        let (bundle_name, costume_labels, costume_var, existing_mb_name, has_mb) =
            match self.state.gen3.actors.get(actor_key) {
                Some(a) => (
                    a.bundle_name.clone(),
                    a.costume_labels.clone(),
                    a.costume_var.clone(),
                    a.motion_bundle_name.clone(),
                    a.motion_bundle.is_some(),
                ),
                None => return,
            };
        let costume_idx = costume_var
            .as_deref()
            .and_then(Self::gen3_parse_i32_expr)
            .and_then(|i| usize::try_from(i).ok());
        let target_stem = self
            .resolve_gen3_motion_bundle_stem(bundle_name.as_deref(), &costume_labels, costume_idx)
            .or(existing_mb_name.clone());
        let Some(stem) = target_stem else {
            return;
        };
        if has_mb && existing_mb_name.as_deref() == Some(stem.as_str()) {
            return;
        }
        if let Ok(Some(mb)) = self.assets.resolve_gen3_motion_bundle(&mut self.vfs, &stem) {
            if let Some(st) = self.state.gen3.actors.get_mut(actor_key) {
                st.motion_bundle_name = Some(stem);
                st.motion_bundle = Some(mb);
            }
            self.refresh_gen3_actor_anim_clips(actor_key);
        }
    }

    pub(super) fn parse_gen3_var_expr(expr: &str) -> Option<(VarScope, u32)> {
        let s = expr.trim().trim_start_matches('?');
        if let Some(rest) = s.strip_prefix('L').or_else(|| s.strip_prefix('l')) {
            rest.parse::<u32>().ok().map(|id| (VarScope::Local, id))
        } else if let Some(rest) = s.strip_prefix('G').or_else(|| s.strip_prefix('g')) {
            rest.parse::<u32>().ok().map(|id| (VarScope::Global, id))
        } else {
            None
        }
    }

    fn apply_gen3_portrait_sprite(&mut self, slot: u16, sprite_idx: usize) {
        self.state.gen3.slot_sprites.insert(slot, sprite_idx);
        if let Some(name) = self
            .assets
            .gen3_container_entry_name("script_character", sprite_idx)
        {
            if let Some(speaker) = gen3_speaker_name_from_asset(name) {
                self.state
                    .gen3
                    .slot_speaker_names
                    .insert(slot, speaker.to_string());
            }
        }
        let asset = self
            .assets
            .resolve_gen3_container_image(&mut self.vfs, "script_character", sprite_idx)
            .ok()
            .flatten();
        if let Some(asset) = asset {
            let entry = self
                .state
                .portraits
                .entry(slot)
                .or_insert_with(|| StaticSpritePortrait::new(slot));
            entry.set_asset(asset.path, asset.layers);
            self.state.stats.portrait_resolved += 1;
        }
    }

    pub(super) fn handle_gen3_event(&mut self, event: &Gen3Event) {
        match event {
            Gen3Event::BgImage {
                expr_id,
                alpha_from,
                alpha_to,
                duration_ms,
                scale_pct,
                mode,
                ..
            } => {
                let Some(idx_i32) = Self::gen3_parse_i32_expr(expr_id) else {
                    return;
                };
                // `OP 203` (`?L203`) drives the foreground full-screen overlay/CG plane above
                // `OP 206` (`?L202`, `LayerSlot::Background`), so clearing `OP 203` with `"-1"`
                // reveals the active `OP 206` background instead of wiping it out.
                self.apply_gen3_bg_image(LayerImageCmd {
                    layer: LayerSlot::BackgroundOverlay,
                    image_id: idx_i32,
                    alpha_from: *alpha_from,
                    alpha_to: *alpha_to,
                    duration_ms: *duration_ms,
                    mode: *mode,
                    scale_pct: *scale_pct,
                });
            }
            Gen3Event::BgOffset {
                expr_id, x, y, z, ..
            } => {
                self.state.gen3.bg_offset = [*x, *y, *z];
                if let Some(idx_i32) = Self::gen3_parse_i32_expr(expr_id) {
                    if idx_i32 >= 0 {
                        let idx = idx_i32 as usize;
                        let is_error = self
                            .assets
                            .gen3_container_entry_name("script_bg", idx)
                            .is_some_and(|name| name.to_ascii_lowercase().contains("error"));
                        if is_error {
                            return;
                        }
                        self.clear_gen3_chat_mode();
                        let already_loaded = self
                            .state
                            .layers
                            .get(&LayerSlot::Background)
                            .is_some_and(|l| l.image_id == idx_i32 && l.textures.is_some());
                        if !already_loaded {
                            if let Ok(Some(asset)) = self.assets.resolve_gen3_container_image(
                                &mut self.vfs,
                                "script_bg",
                                idx,
                            ) {
                                self.state.stats.bg_resolved += 1;
                                let cmd = LayerImageCmd {
                                    layer: LayerSlot::Background,
                                    image_id: idx_i32,
                                    alpha_from: 255,
                                    alpha_to: 255,
                                    duration_ms: 0,
                                    mode: 0,
                                    scale_pct: 100,
                                };
                                self.state.layers.insert(
                                    LayerSlot::Background,
                                    VisualLayerState::from_cmd(&cmd, Some(asset)),
                                );
                            }
                        }
                    }
                }
            }
            Gen3Event::EventCg {
                mode,
                cg_id,
                duration_ms,
                ..
            } => {
                // In real Gen 3.0 scripts (`APR_NONE0000#116..118`), `OP 208` brackets `OP 203`
                // with a `script_fade` rule index in `cg_id`, rather than setting an Event CG.
                if *mode == 1 && *cg_id >= 0 {
                    let kind = TransitionKind::from_script_mode(*cg_id);
                    self.state
                        .scene_transition
                        .start(kind, *duration_ms, false, [0.0, 0.0, 0.0]);
                }
            }
            Gen3Event::FadeRule {
                flag,
                rule_id,
                duration_ms,
                color_or_mode,
            } => {
                self.state.gen3.last_fade_rule =
                    Some((*flag, *rule_id, *duration_ms, *color_or_mode));
                match *flag {
                    // Fade in / reveal — leave overlay transparent (`alpha = 0`) at completion.
                    0 => {
                        self.state.screen_overlay.apply(
                            *color_or_mode,
                            255,
                            0,
                            *duration_ms,
                            0,
                            false,
                        );
                    }
                    // Fade out to black/white per `color_or_mode`.
                    1 => {
                        self.state.screen_overlay.apply(
                            *color_or_mode,
                            0,
                            255,
                            *duration_ms,
                            0,
                            false,
                        );
                    }
                    // Hold current overlay.
                    2 => {}
                    // Crossfade rule without leaving screen stuck black.
                    3 => {
                        self.state
                            .screen_overlay
                            .apply(*color_or_mode, 0, 0, 0, 0, false);
                        if *duration_ms > 0 {
                            let kind = TransitionKind::from_script_mode(*rule_id);
                            self.state.scene_transition.start(
                                kind,
                                *duration_ms,
                                false,
                                decode_fade_rgb(*color_or_mode),
                            );
                        }
                    }
                    _ => {}
                }
            }
            Gen3Event::Portrait {
                opcode,
                slot_expr,
                img_expr,
                params,
                ..
            } => {
                let raw_slot = Self::gen3_parse_i32_expr(slot_expr).unwrap_or(0);
                let slot = if raw_slot == 99 {
                    99
                } else {
                    raw_slot.clamp(0, 63) as u16
                };
                match *opcode {
                    500 => {
                        let resolved_img = params
                            .first()
                            .copied()
                            .or_else(|| img_expr.as_deref().and_then(Self::gen3_parse_i32_expr))
                            .or_else(|| self.state.gen3.slot_sprites.get(&slot).map(|&i| i as i32));
                        if slot == 99 {
                            self.state.gen3.chat_mode = true;
                            self.state.portraits.clear();
                            let (cx, cy) = match (params.get(1), params.get(2)) {
                                (Some(&px), Some(&py)) => (px as f32, py as f32),
                                _ => (300.0, 535.0),
                            };
                            let panel =
                                self.state
                                    .gen3
                                    .chat_bg_slot
                                    .get_or_insert(Gen3ChatPanelState {
                                        slot: 99,
                                        visible: false,
                                        image_id: -1,
                                        center_x_1280: cx,
                                        center_y_1280: cy,
                                        native_w: 512.0,
                                        native_h: 272.0,
                                        scale_pct: 100.0,
                                        alpha: 1.0,
                                        texture_path: None,
                                        texture: None,
                                    });
                            panel.center_x_1280 = cx;
                            panel.center_y_1280 = cy;
                            if let Some(id) = resolved_img {
                                self.apply_gen3_chat_panel_image(99, id, "script_chat_bg");
                            }
                            return;
                        }
                        if self.state.gen3.chat_mode {
                            let (cx, cy) = match (params.get(1), params.get(2)) {
                                (Some(&px), Some(&py)) => (px as f32, py as f32),
                                _ => (980.0, 520.0),
                            };
                            let panel = self.state.gen3.chat_portrait_slot.get_or_insert(
                                Gen3ChatPanelState {
                                    slot,
                                    visible: false,
                                    image_id: -1,
                                    center_x_1280: cx,
                                    center_y_1280: cy,
                                    native_w: 512.0,
                                    native_h: 388.0,
                                    scale_pct: 100.0,
                                    alpha: 1.0,
                                    texture_path: None,
                                    texture: None,
                                },
                            );
                            panel.slot = slot;
                            panel.center_x_1280 = cx;
                            panel.center_y_1280 = cy;
                            if let Some(id) = resolved_img {
                                self.apply_gen3_chat_character(slot, id);
                            }
                            return;
                        }
                        match resolved_img {
                            Some(id) if id >= 0 => {
                                self.apply_gen3_portrait_sprite(slot, id as usize);
                                let portrait = self
                                    .state
                                    .portraits
                                    .entry(slot)
                                    .or_insert_with(|| StaticSpritePortrait::new(slot));
                                // Scale PS3 1280x720 portrait coordinates into 480x272 virtual space.
                                let (vx, vy) = match (params.get(1), params.get(2)) {
                                    (Some(&px), Some(&py)) => (
                                        (px as f32 * PSP_VIRTUAL_WIDTH as f32 / 1280.0)
                                            .clamp(24.0, PSP_VIRTUAL_WIDTH as f32 - 24.0),
                                        (py as f32 * PSP_VIRTUAL_HEIGHT as f32 / 720.0)
                                            .clamp(-20.0, PSP_VIRTUAL_HEIGHT as f32 - 40.0),
                                    ),
                                    _ => (PSP_VIRTUAL_WIDTH as f32 * 0.5, 16.0),
                                };
                                portrait.set_position(vx, vy);
                                portrait.scale = GEN3_TO_PSP_SCALE_X;
                                portrait.show(255, 255, 0);
                            }
                            _ => {
                                if let Some(p) = self.state.portraits.get_mut(&slot) {
                                    p.show(0, 0, 0);
                                }
                            }
                        }
                    }
                    503 => {
                        if let Some(&pct) = params.first() {
                            if pct > 0 {
                                if self.state.gen3.chat_mode {
                                    if slot == 99 {
                                        if let Some(ref mut p) = self.state.gen3.chat_bg_slot {
                                            p.scale_pct = pct as f32;
                                        }
                                    } else if let Some(ref mut p) =
                                        self.state.gen3.chat_portrait_slot
                                    {
                                        if p.slot == slot {
                                            p.scale_pct = pct as f32;
                                        }
                                    }
                                    return;
                                }
                                let portrait = self
                                    .state
                                    .portraits
                                    .entry(slot)
                                    .or_insert_with(|| StaticSpritePortrait::new(slot));
                                portrait.scale = (pct as f32 / 100.0) * GEN3_TO_PSP_SCALE_X;
                            }
                        }
                    }
                    506 | 508 => {
                        let resolved_img = params
                            .first()
                            .copied()
                            .or_else(|| img_expr.as_deref().and_then(Self::gen3_parse_i32_expr));
                        if let Some(id) = resolved_img {
                            if self.state.gen3.chat_mode {
                                if slot == 99 {
                                    self.apply_gen3_chat_panel_image(99, id, "script_chat_bg");
                                } else {
                                    self.apply_gen3_chat_character(slot, id);
                                }
                            } else if id >= 0 {
                                self.apply_gen3_portrait_sprite(slot, id as usize);
                                let portrait = self
                                    .state
                                    .portraits
                                    .entry(slot)
                                    .or_insert_with(|| StaticSpritePortrait::new(slot));
                                if !portrait.visible {
                                    portrait.set_position(PSP_VIRTUAL_WIDTH as f32 * 0.5, 16.0);
                                    portrait.scale = GEN3_TO_PSP_SCALE_X;
                                    portrait.show(255, 255, 0);
                                }
                            } else if let Some(p) = self.state.portraits.get_mut(&slot) {
                                p.show(0, 0, 0);
                            }
                        }
                    }
                    507 => {
                        let raw_slot = Self::gen3_parse_i32_expr(slot_expr);
                        if let Some(img_idx) =
                            img_expr.as_deref().and_then(Self::gen3_parse_i32_expr)
                        {
                            if self.state.gen3.chat_mode {
                                if img_idx >= 0 {
                                    // Inside Gen 3.0 Chat-ADV scripts (`JMINIBCH_*`, `DSCH_*`),
                                    // `OP 507` assigns `script_chat_bg` IDs even when `slot != 99`.
                                    self.apply_gen3_chat_panel_image(99, img_idx, "script_chat_bg");
                                } else if raw_slot == Some(99) || slot == 99 {
                                    if let Some(ref mut p) = self.state.gen3.chat_bg_slot {
                                        p.visible = false;
                                    }
                                } else {
                                    if let Some(ref mut p) = self.state.gen3.chat_portrait_slot {
                                        if p.slot == slot {
                                            p.visible = false;
                                        }
                                    }
                                    if let Some(p) = self.state.portraits.get_mut(&slot) {
                                        p.show(0, 0, 0);
                                    }
                                }
                            } else if img_idx < 0 {
                                if let Some(p) = self.state.portraits.get_mut(&slot) {
                                    p.show(0, 0, 0);
                                }
                            } else if raw_slot == Some(99)
                                && self.state.layers.contains_key(&LayerSlot::Background)
                            {
                                // Ignore sentinel slot 99 background reset when a real BG is loaded.
                            } else {
                                self.apply_gen3_bg_image(LayerImageCmd {
                                    layer: LayerSlot::Background,
                                    image_id: img_idx,
                                    alpha_from: 255,
                                    alpha_to: 255,
                                    duration_ms: 0,
                                    mode: 0,
                                    scale_pct: 100,
                                });
                            }
                        }
                    }
                    510 => {
                        if let Some(&alpha) = params.first() {
                            let a = alpha.clamp(0, 255) as u32;
                            if self.state.gen3.chat_mode {
                                if slot == 99 {
                                    if let Some(ref mut p) = self.state.gen3.chat_bg_slot {
                                        p.alpha = a as f32 / 255.0;
                                        p.visible = a > 0;
                                    }
                                } else if let Some(ref mut p) = self.state.gen3.chat_portrait_slot {
                                    if p.slot == slot {
                                        p.alpha = a as f32 / 255.0;
                                        p.visible = a > 0;
                                    }
                                }
                                return;
                            }
                            if let Some(p) = self.state.portraits.get_mut(&slot) {
                                p.show(a, a, 0);
                            }
                        }
                    }
                    511 => {
                        if let Some(img_idx) = img_expr
                            .as_deref()
                            .and_then(Self::gen3_parse_i32_expr)
                            .filter(|&id| id >= 0)
                        {
                            self.apply_gen3_bg_image(LayerImageCmd {
                                layer: LayerSlot::Background,
                                image_id: img_idx,
                                alpha_from: 255,
                                alpha_to: 255,
                                duration_ms: 0,
                                mode: 0,
                                scale_pct: 100,
                            });
                        } else if let Some(p) = self.state.portraits.get_mut(&slot) {
                            p.scale = GEN3_TO_PSP_SCALE_X;
                            p.show(0, 0, 0);
                        }
                    }
                    _ => {}
                }
            }
            Gen3Event::ActorCmd {
                opcode,
                actor,
                secondary,
                mode,
                floats,
                ints,
                labels,
            } => {
                let key = actor.trim().to_ascii_lowercase();
                if *opcode == 1009 {
                    if let Some(stage_raw) = event.stage_load_name() {
                        let trimmed = stage_raw.trim();
                        if trimmed.is_empty() || trimmed == "-1" {
                            self.state.gen3.stage_name = None;
                            self.state.gen3.stage_bundle_name = None;
                            self.state.gen3.stage_bundle = None;
                        } else {
                            self.clear_gen3_chat_mode();
                            let bundle_stem =
                                gen3_stage_bundle_for_name(trimmed).map(str::to_string);
                            self.state.gen3.stage_name = Some(trimmed.to_string());
                            self.state.gen3.stage_bundle_name = bundle_stem.clone();
                            self.state.gen3.stage_bundle = bundle_stem.and_then(|stem| {
                                self.assets
                                    .resolve_gen3_stage_bundle(&mut self.vfs, &stem)
                                    .ok()
                                    .flatten()
                            });
                        }
                    }
                    return;
                }
                if *opcode == 1012 {
                    let raw_slot = Self::gen3_parse_i32_expr(actor)
                        .or_else(|| ints.first().copied())
                        .unwrap_or(0);
                    let slot = if raw_slot == 99 {
                        99
                    } else {
                        raw_slot.clamp(0, 63) as u16
                    };
                    let enabled = mode.or_else(|| ints.get(1).copied()).unwrap_or(1);
                    if enabled == 0 {
                        if let Some(p) = self.state.portraits.get_mut(&slot) {
                            p.show(0, 0, 0);
                        }
                        if self.state.gen3.chat_mode {
                            if slot == 99 {
                                if let Some(ref mut p) = self.state.gen3.chat_bg_slot {
                                    p.visible = false;
                                }
                            } else if let Some(ref mut p) = self.state.gen3.chat_portrait_slot {
                                if p.slot == slot {
                                    p.visible = false;
                                }
                            }
                        }
                    }
                    return;
                }
                if key.is_empty() {
                    return;
                }
                // `OP 1004` dismisses/hides an actor (paired with clearing slot bitmasks);
                // `OP 1027` is a conditional hide cue. Handle both before `entry().or_insert_with`
                // so dismissing an unseen actor is a clean no-op and never exits Chat-ADV mode
                // or triggers Phyre bundle resolution.
                if matches!(*opcode, 1004 | 1027) {
                    if let Some(st) = self.state.gen3.actors.get_mut(&key) {
                        st.visible = false;
                        st.x_offset = 0.0;
                        st.prev_body_pose = None;
                        st.prev_hair_pose = None;
                        st.blend_elapsed_secs = 0.0;
                        st.blend_duration_secs = 0.0;
                    }
                    return;
                }
                // `OP 1005` with large offscreen sentinel coordinates (e.g. `mode=Some(1),
                // f=[-500.0, -500.0]`) parks an actor offscreen: hide without corrupting
                // `x_offset` with `-500.0`.
                if *opcode == 1005 {
                    let is_offscreen_sentinel = floats
                        .first()
                        .is_some_and(|&fx| fx.is_finite() && fx.abs() >= 100.0);
                    if is_offscreen_sentinel {
                        if let Some(st) = self.state.gen3.actors.get_mut(&key) {
                            st.visible = false;
                        }
                    }
                    return;
                }
                let (
                    existing_labels,
                    existing_costume_var,
                    prev_bundle_name,
                    prev_visible,
                    has_bundle,
                ) = self
                    .state
                    .gen3
                    .actors
                    .get(&key)
                    .map(|a| {
                        (
                            a.costume_labels.clone(),
                            a.costume_var.clone(),
                            a.bundle_name.clone(),
                            a.visible,
                            a.bundle.is_some(),
                        )
                    })
                    .unwrap_or_default();
                let mut resolve_bundle_name: Option<String> = None;
                let mut actor_visible = prev_visible;

                {
                    let st = self
                        .state
                        .gen3
                        .actors
                        .entry(key.clone())
                        .or_insert_with(|| Gen3ActorState {
                            name: actor.clone(),
                            visible: false,
                            x_offset: 0.0,
                            yaw_rad: 0.0,
                            scale: 1.0,
                            motion_id: None,
                            motion_name: None,
                            motion_is_behave: false,
                            idle_motion_name: None,
                            motion_bundle_name: None,
                            motion_bundle: None,
                            active_body_clip: None,
                            active_hair_clip: None,
                            clip_time_secs: 0.0,
                            prev_body_pose: None,
                            prev_hair_pose: None,
                            blend_elapsed_secs: 0.0,
                            blend_duration_secs: 0.0,
                            blend_ease: PhyreAnimEase::Linear,
                            expression: None,
                            face_clip_name: None,
                            face_clip_time_secs: 0.0,
                            blink_timer_secs: 0.0,
                            costume_var: None,
                            costume_labels: Vec::new(),
                            bundle_name: None,
                            bundle: None,
                            accessories: Vec::new(),
                            fallback_sprite_slot: None,
                        });
                    match *opcode {
                        1022 => {
                            let new_costume_idx = secondary
                                .as_deref()
                                .and_then(Self::gen3_parse_i32_expr)
                                .filter(|&i| i >= 0);
                            if let Some(ref var) = secondary {
                                st.costume_var = Some(var.clone());
                            }
                            let labels_changed = !labels.is_empty() && st.costume_labels != *labels;
                            if !labels.is_empty() {
                                st.costume_labels = labels.clone();
                            }
                            // Re-resolve when `secondary` supplies a numeric costume index
                            // or when `labels` changed; otherwise preserve the resolved bundle name.
                            if new_costume_idx.is_none() && !labels_changed {
                                resolve_bundle_name = st.bundle_name.clone();
                            }
                        }
                        1025 => {
                            st.visible = true;
                            actor_visible = true;
                            if let Some(&fx) = floats.first() {
                                if fx.is_finite() {
                                    st.x_offset = fx;
                                }
                            }
                            resolve_bundle_name = st.bundle_name.clone();
                        }
                        1003 => {
                            if let Some(&fx) = floats.first() {
                                if fx.is_finite() {
                                    st.x_offset = fx;
                                }
                            } else if let Some(&ix) = ints.first() {
                                st.x_offset = ix as f32 * 0.01;
                            }
                        }
                        1007 => {
                            st.motion_id = ints.first().copied().or(*mode);
                        }
                        1023 => {
                            if let Some((_, expr)) = event.face_expr_cmd() {
                                st.expression = Some(expr.to_string());
                            } else {
                                st.expression =
                                    labels.first().cloned().or_else(|| secondary.clone());
                            }
                        }
                        _ => {}
                    }
                }

                if *opcode == 1025 {
                    self.clear_gen3_chat_mode();
                }

                if matches!(*opcode, 1022 | 1025) {
                    let labels_for_lookup = if !labels.is_empty() {
                        labels.as_slice()
                    } else {
                        existing_labels.as_slice()
                    };
                    let costume_idx = secondary
                        .as_deref()
                        .or(existing_costume_var.as_deref())
                        .and_then(Self::gen3_parse_i32_expr)
                        .and_then(|i| usize::try_from(i).ok());
                    let bname = resolve_bundle_name.or_else(|| {
                        self.gen3_default_bundle_for_actor(actor, labels_for_lookup, costume_idx)
                    });
                    let bundle_changed = bname != prev_bundle_name;
                    if let Some(st) = self.state.gen3.actors.get_mut(&key) {
                        st.bundle_name = bname.clone();
                        if bundle_changed {
                            st.bundle = None;
                            st.motion_bundle_name = None;
                            st.motion_bundle = None;
                            st.active_body_clip = None;
                            st.active_hair_clip = None;
                        }
                    }
                    if bundle_changed {
                        self.state.gen3.idle_clips.remove(&key);
                    }
                    // Avoid eager 3D Phyre bundle decoding on `OP 1022` costume registration
                    // when the actor is not yet visible; decode lazily on `OP 1025`
                    // (or on `OP 1022` if the actor is already visible and changed costume).
                    if actor_visible && (bundle_changed || !has_bundle) {
                        if let Some(ref bn) = bname {
                            let loaded = self
                                .assets
                                .resolve_gen3_phyre_bundle(&mut self.vfs, bn)
                                .ok()
                                .flatten();
                            if let Some(st) = self.state.gen3.actors.get_mut(&key) {
                                if let Some(b) = loaded {
                                    if !b.meshes.is_empty() {
                                        st.bundle = Some(b);
                                    }
                                }
                            }
                        }
                    }
                    if actor_visible {
                        self.ensure_gen3_actor_motion_bundle(&key);
                    }
                }
                if *opcode == 1007 {
                    if let Some((_, raw_motion, is_behave)) = event.motion_cmd() {
                        let motion_key = gen3_motion_name_alias(raw_motion).to_string();
                        self.ensure_gen3_actor_motion_bundle(&key);
                        let prev_motion = self
                            .state
                            .gen3
                            .actors
                            .get(&key)
                            .and_then(|a| a.motion_name.clone());
                        let mb_name = self
                            .state
                            .gen3
                            .actors
                            .get(&key)
                            .and_then(|a| a.motion_bundle_name.clone());
                        let clip_stem =
                            self.resolve_gen3_motion_clip_stem(mb_name.as_deref(), &motion_key);
                        // Resolve cross-fade duration & easing from `motion_complement.dat`.
                        let (mut blend_secs, mut blend_ease) = if is_behave {
                            (0.15f32, PhyreAnimEase::EaseInOut)
                        } else {
                            (0.40f32, PhyreAnimEase::EaseInOut)
                        };
                        if let Some(ref pm) = prev_motion {
                            for comp in self.tables.gen3_motion_complements.values() {
                                if let Some(tr) = comp.find_transition(pm, &motion_key).first() {
                                    if tr.blend_ms > 0 {
                                        blend_secs = tr.blend_ms as f32 / 1000.0;
                                    }
                                    blend_ease = match tr.easing {
                                        ogw_script::MotionEasing::EaseIn => PhyreAnimEase::EaseIn,
                                        ogw_script::MotionEasing::EaseOut => PhyreAnimEase::EaseOut,
                                        ogw_script::MotionEasing::EaseInOut => {
                                            PhyreAnimEase::EaseInOut
                                        }
                                        ogw_script::MotionEasing::Linear
                                        | ogw_script::MotionEasing::Other(_) => {
                                            PhyreAnimEase::Linear
                                        }
                                    };
                                    break;
                                }
                            }
                        }
                        let new_idle_cache = if let Some(st) = self.state.gen3.actors.get_mut(&key)
                        {
                            let prev_body = st.sample_current_body_pose();
                            let prev_hair = st.sample_current_hair_pose();
                            st.prev_body_pose = prev_body;
                            st.prev_hair_pose = prev_hair;
                            st.blend_elapsed_secs = 0.0;
                            st.blend_duration_secs = blend_secs;
                            st.blend_ease = blend_ease;
                            st.clip_time_secs = 0.0;
                            st.motion_name = Some(motion_key.clone());
                            st.motion_is_behave = is_behave;
                            if !is_behave {
                                st.idle_motion_name = Some(motion_key);
                            }
                            let (resolved_body, resolved_hair) =
                                if let Some(ref mb) = st.motion_bundle {
                                    let b = mb
                                        .body_anim
                                        .as_ref()
                                        .and_then(|s| find_gen3_anim_clip(s, &clip_stem, "body"))
                                        .map(|c| c.name.clone());
                                    let h = mb
                                        .hair_anim
                                        .as_ref()
                                        .and_then(|s| find_gen3_anim_clip(s, &clip_stem, "hair"))
                                        .map(|c| c.name.clone());
                                    if b.is_some() || h.is_some() {
                                        if let Some(ref bn) = b {
                                            st.active_body_clip = Some(bn.clone());
                                        }
                                        if let Some(ref hn) = h {
                                            st.active_hair_clip = Some(hn.clone());
                                        }
                                    }
                                    (b, h)
                                } else {
                                    (None, None)
                                };
                            if !is_behave {
                                Some(Gen3IdleClipCache {
                                    clip_stem: Some(clip_stem),
                                    body_clip: resolved_body,
                                    hair_clip: resolved_hair,
                                })
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        if let Some(cache) = new_idle_cache {
                            self.state.gen3.idle_clips.insert(key.clone(), cache);
                        }
                    }
                }
                if *opcode == 1023 {
                    if let Some((_, expr_name)) = event.face_expr_cmd() {
                        if expr_name.to_ascii_uppercase().ends_with("_FACE") {
                            if let Ok(Some(asset)) = self
                                .assets
                                .resolve_gen3_window_face_by_code(&mut self.vfs, expr_name)
                            {
                                self.state.gen3.window_face_path = Some(asset.path);
                                self.state.gen3.window_face_texture = Some(asset.layers);
                            }
                        } else {
                            let aliased = gen3_face_expr_alias(expr_name).to_string();
                            self.ensure_gen3_actor_motion_bundle(&key);
                            if let Some(st) = self.state.gen3.actors.get_mut(&key) {
                                st.face_clip_name = Some(aliased);
                                st.face_clip_time_secs = 0.0;
                            }
                        }
                    }
                }
            }
            Gen3Event::Camera { subcmd, params } => {
                match *subcmd {
                    0 => {
                        if let Some(eye) = event.camera_eye() {
                            let dur_ms = event.camera_dur_ms().unwrap_or(0);
                            let g3 = &mut self.state.gen3;
                            if dur_ms > 0 {
                                g3.camera_start_eye = g3.camera.eye;
                                g3.camera_target_eye = eye;
                                g3.camera_tween_elapsed = 0.0;
                                g3.camera_tween_duration = dur_ms as f32 / 1000.0;
                            } else {
                                g3.camera.eye = eye;
                                g3.camera.target = [eye[0], eye[1], 0.0];
                                g3.camera_start_eye = eye;
                                g3.camera_target_eye = eye;
                                g3.camera_tween_duration = 0.0;
                            }
                        }
                    }
                    1 => {
                        let default_cam = Gen3SubsystemState::default().camera;
                        let g3 = &mut self.state.gen3;
                        g3.camera = default_cam;
                        g3.camera_start_eye = default_cam.eye;
                        g3.camera_target_eye = default_cam.eye;
                        g3.camera_tween_elapsed = 0.0;
                        g3.camera_tween_duration = 0.0;
                        g3.camera_shake_offset = [0.0; 3];
                        g3.camera_shake_start = [0.0; 3];
                        g3.camera_shake_target = [0.0; 3];
                        g3.camera_shake_elapsed = 0.0;
                        g3.camera_shake_duration = 0.0;
                    }
                    2 => {
                        // `subcmd == 2` carries a fixed `40.0` camera init preset followed by
                        // `subcmd == 8`; do NOT overwrite the telephoto FOV set by `subcmd == 8`.
                        let _ = params;
                    }
                    3 => {
                        if let Some(&fov) = params.first() {
                            if fov.is_finite() && (5.0..=120.0).contains(&fov) {
                                self.state.gen3.camera.fov_y_deg = fov;
                            }
                        }
                    }
                    4 => {
                        if let Some(delta) = event.camera_shake_delta() {
                            let dur_ms = event.camera_dur_ms().unwrap_or(0);
                            let g3 = &mut self.state.gen3;
                            let next = [
                                (g3.camera_shake_target[0] + delta[0]).clamp(-0.5, 0.5),
                                (g3.camera_shake_target[1] + delta[1]).clamp(-0.5, 0.5),
                                (g3.camera_shake_target[2] + delta[2]).clamp(-0.5, 0.5),
                            ];
                            if dur_ms > 0 {
                                g3.camera_shake_start = g3.camera_shake_offset;
                                g3.camera_shake_target = next;
                                g3.camera_shake_elapsed = 0.0;
                                g3.camera_shake_duration = dur_ms as f32 / 1000.0;
                            } else {
                                g3.camera_shake_offset = next;
                                g3.camera_shake_target = next;
                                g3.camera_shake_duration = 0.0;
                            }
                        }
                    }
                    8 => {
                        if let Some(fov) = event.camera_fov_deg() {
                            if fov.is_finite() && fov > 0.1 {
                                self.state.gen3.camera.fov_y_deg = fov.clamp(1.0, 90.0);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Gen3Event::SePlay {
                se_id, volume_pct, ..
            } => {
                self.on_play_se(*se_id, *volume_pct);
            }
            Gen3Event::SeStop { fade_ms, .. } => {
                self.on_stop_se(*fade_ms);
            }
            Gen3Event::SceneUnlock { scene_id } => {
                self.state.gen3.unlocked_scenes.insert(scene_id.clone());
            }
            Gen3Event::RouteSelect { route_id } => {
                self.state.gen3.active_route_id = Some(*route_id);
            }
            Gen3Event::StateOp {
                opcode,
                ints,
                strings,
                ..
            } => match *opcode {
                1008 => {
                    if let (Some(&slot_i32), Some(&sprite_i32)) = (ints.first(), ints.get(1)) {
                        if slot_i32 >= 0 && sprite_i32 >= 0 {
                            let slot = slot_i32 as u16;
                            let sprite_idx = sprite_i32 as usize;
                            self.state.gen3.slot_sprites.insert(slot, sprite_idx);
                            if let Some(name) = self
                                .assets
                                .gen3_container_entry_name("script_character", sprite_idx)
                            {
                                if let Some(speaker) = gen3_speaker_name_from_asset(name) {
                                    self.state
                                        .gen3
                                        .slot_speaker_names
                                        .insert(slot, speaker.to_string());
                                }
                            }
                        }
                    } else if let Some(s) = strings.first() {
                        if let Some(speaker) = gen3_speaker_name_from_asset(s) {
                            let slot = ints.first().copied().unwrap_or(0).max(0) as u16;
                            self.state
                                .gen3
                                .slot_speaker_names
                                .insert(slot, speaker.to_string());
                        }
                    }
                }
                303 => {
                    // Gen 3.0 `OP 303` (`BST_*0000` replay prompt): sets `L[5]` (`VL_TUTORIAL`) to
                    // `0` to skip the SNS/Calendar tutorial and jump straight into `DSCH_*0001`,
                    // or `1` to enter the interactive Calendar/SNS hub.
                    self.pending_gen3_route_ui = Some((
                        "Skip the SNS & Calendar Tutorial?".to_string(),
                        "Skip Tutorial".to_string(),
                        "?L5".to_string(),
                    ));
                }
                1010 | 1014 | 1015 | 1017 | 1018..=1021 | 1026 | 1031..=1033 | 1600 => {}
                _ => {}
            },
            Gen3Event::RouteUi { .. } => {
                if let Some(confirm) = event.route_ui_confirm() {
                    self.pending_gen3_route_ui = Some((
                        confirm.prompt.to_string(),
                        confirm.title.to_string(),
                        confirm.var_expr.to_string(),
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ogw_script::{build_synthetic_obj, IrOp, IrScript, ObjScript};
    use ogw_vfs::EngineGeneration;

    use crate::scene::ScreenOverlayState;

    #[test]
    fn gen3_op202_white_flash_and_dark_fade_behave_without_permanent_blackout() {
        // Synthetic Gen 3.0 script carrying `OP 202 [0, 0x00FFFFFF, 255, 0, 500, 0]`
        // (white flash fading out over 500ms) and `[0, 1, 0, 255, 1000, 0]` (dark fade).
        let mut p_white = Vec::new();
        for w in [0i32, 0x00FF_FFFF, 255, 0, 500, 0] {
            p_white.extend_from_slice(&w.to_le_bytes());
        }
        let mut p_dark = Vec::new();
        for w in [0i32, 1, 0, 255, 1000, 0] {
            p_dark.extend_from_slice(&w.to_le_bytes());
        }
        let raw = build_synthetic_obj(
            "2013/08/10 00:00:00",
            &[(202, p_white.as_slice()), (202, p_dark.as_slice())],
        );
        let obj = ObjScript::parse(&raw, EngineGeneration::Gen3_0).unwrap();
        let ir = IrScript::lower(&obj, None, None);

        let mut overlay = ScreenOverlayState::default();
        match ir.instructions[0].op {
            IrOp::ScreenFade {
                color_idx,
                alpha_from,
                alpha_to,
                duration_ms,
                mode,
                is_flash,
            } => {
                overlay.apply(color_idx, alpha_from, alpha_to, duration_ms, mode, is_flash);
            }
            ref other => panic!("expected ScreenFade, got {other:?}"),
        }
        assert_eq!(overlay.color_rgb, [1.0, 1.0, 1.0]);
        assert!((overlay.alpha - 1.0).abs() < 1e-5);
        overlay.update(0.6);
        assert!(overlay.alpha <= 1e-4, "white flash should end transparent");

        match ir.instructions[1].op {
            IrOp::ScreenFade {
                color_idx,
                alpha_from,
                alpha_to,
                duration_ms,
                mode,
                is_flash,
            } => {
                overlay.apply(color_idx, alpha_from, alpha_to, duration_ms, mode, is_flash);
            }
            ref other => panic!("expected ScreenFade, got {other:?}"),
        }
        assert_eq!(overlay.color_rgb, [0.0, 0.0, 0.0]);
        assert_eq!(overlay.alpha, 0.0);
        overlay.update(1.1);
        assert!((overlay.alpha - 1.0).abs() < 1e-5);
    }
}
