use super::SceneHost;
use super::VisualLayerState;
use crate::diagnostics::DiagnosticCategory as Category;
use crate::portrait::Live2dPortraitActor;
use crate::portrait::MotionPortraitActor;
use crate::portrait::MpTopicSlot;
use crate::portrait::SavedLive2dPortraitState;
use crate::portrait::SavedMotionPortraitState;
use crate::portrait::StaticSpritePortrait;
use ogw_script::LayerImageCmd;
use ogw_script::LayerSlot;
use ogw_script::ObjOperands;
use ogw_vfs::EngineGeneration;

impl SceneHost {
    pub(super) fn ensure_portrait_loaded(&mut self, slot: u16) -> &mut StaticSpritePortrait {
        let needs_load = self
            .state
            .portraits
            .get(&slot)
            .is_none_or(|p| p.layers.is_none());
        if needs_load {
            match self.assets.resolve_portrait_bundle(&mut self.vfs, slot) {
                Ok(Some(asset)) => {
                    self.state.stats.portrait_resolved += 1;
                    let entry = self
                        .state
                        .portraits
                        .entry(slot)
                        .or_insert_with(|| StaticSpritePortrait::new(slot));
                    entry.set_asset_with_layout(asset.path, asset.layers, asset.layout);
                    entry.logical_size = asset.logical_size;
                }
                Ok(None) => {
                    self.missing(
                        Category::Portrait,
                        format!("Portrait/BustUp slot {slot} not found"),
                    );
                    self.state
                        .portraits
                        .entry(slot)
                        .or_insert_with(|| StaticSpritePortrait::new(slot));
                }
                Err(err) => {
                    self.resolution_error(
                        Category::Portrait,
                        format!("Portrait/BustUp slot {slot}: {err}"),
                    );
                    self.state
                        .portraits
                        .entry(slot)
                        .or_insert_with(|| StaticSpritePortrait::new(slot));
                }
            }
        }
        self.state
            .portraits
            .entry(slot)
            .or_insert_with(|| StaticSpritePortrait::new(slot))
    }

    /// Scans resolved scripts (skipping debug `AASTARTPOINT` index 0) to locate the first scenario
    /// script containing an `OP 1500` Live2D command (useful for `ogw-cli scene-smoke`).
    pub fn find_first_live2d_script(&mut self) -> Option<usize> {
        if self.generation == EngineGeneration::Gen3_0 {
            return None;
        }
        let count = self.resolved_scripts.len();
        for sid in 1..count {
            if let Ok(obj) = self.parse_obj(sid) {
                if obj.instructions.iter().any(|i| i.opcode == 1500) {
                    return Some(sid);
                }
            }
        }
        None
    }

    /// Scans resolved scripts to locate the first scenario script containing Toradora
    /// `OP 800..823` MotionPortrait commands (e.g. `_MP_AMI1`), Gen 1.0 S.O.S. `0x20` (`SOS_TALK`),
    /// or Gen 2.0b S.O.S. II `OP 1700`/`1706` Union commands.
    pub fn find_first_motionportrait_script(&mut self) -> Option<usize> {
        if self.generation == EngineGeneration::Gen3_0 {
            return None;
        }
        let count = self.resolved_scripts.len();
        if self.generation == EngineGeneration::Gen1_0 {
            let mut fallback_sos = None;
            let mut fallback_mp = None;
            for sid in 0..count {
                if let Ok(v1) = self.parse_obj_v1(sid) {
                    let has_sos_start = v1.instructions.iter().any(|i| {
                        i.opcode == 0x20
                            && (i.text.is_some()
                                || (i.raw_args.len() >= 2
                                    && u16::from_le_bytes([i.raw_args[0], i.raw_args[1]]) != 0))
                    });
                    let has_mp_ops = v1
                        .instructions
                        .iter()
                        .any(|i| matches!(i.opcode, 0x66 | 0x67 | 0x6a | 0x6b));
                    if has_sos_start && has_mp_ops {
                        return Some(sid);
                    }
                    if fallback_sos.is_none() && has_sos_start {
                        fallback_sos = Some(sid);
                    }
                    if fallback_mp.is_none() && has_mp_ops {
                        fallback_mp = Some(sid);
                    }
                }
            }
            return fallback_sos.or(fallback_mp);
        }
        if self.generation == EngineGeneration::Gen2_0b {
            for sid in 0..count {
                if self.resolved_scripts[sid]
                    .stem
                    .to_ascii_uppercase()
                    .starts_with("A00_")
                {
                    continue;
                }
                if let Ok(obj) = self.parse_obj(sid) {
                    if obj
                        .instructions
                        .iter()
                        .any(|i| matches!(i.opcode, 1700 | 1702 | 1706))
                    {
                        return Some(sid);
                    }
                }
            }
            return None;
        }
        for sid in 0..count {
            if self.resolved_scripts[sid]
                .stem
                .to_ascii_uppercase()
                .starts_with("_MP_")
            {
                return Some(sid);
            }
        }
        for sid in 1..count {
            if let Ok(obj) = self.parse_obj(sid) {
                if obj
                    .instructions
                    .iter()
                    .any(|i| (800..=823).contains(&i.opcode))
                {
                    return Some(sid);
                }
            }
        }
        None
    }

    fn load_motionportrait_actor(
        &mut self,
        script_stem: Option<&str>,
        model_id: i16,
    ) -> Option<MotionPortraitActor> {
        let mut actor_opt =
            match self
                .assets
                .resolve_mp_bundle(&mut self.vfs, script_stem, model_id)
            {
                Ok(Some((bundle, textures))) => {
                    self.state.stats.mp_models_loaded += 1;
                    self.state.stats.mp_textures_loaded += textures.len();
                    Some(MotionPortraitActor::from_mp_bundle(
                        model_id,
                        script_stem.map(str::to_string),
                        bundle,
                        textures,
                    ))
                }
                Ok(None) => None,
                Err(err) => {
                    self.resolution_error(
                        Category::Portrait,
                        format!("MotionPortrait model {model_id}: {err}"),
                    );
                    None
                }
            };

        // Attach companion animated 3D `.fmdl`+`.fskl`+`.fmot` rig (or instantiate it directly
        // when no 2.5D MP_*.dat bundle exists for this model_id) and attach `.fgeo2` stage prop!
        let bundle_hint = actor_opt.as_ref().map(|a| a.bundle_name.clone());
        let rig = self.assets.resolve_3d_rig_for_mp_model(
            &mut self.vfs,
            model_id,
            bundle_hint.as_deref(),
        );
        let rig = match rig {
            Ok(rig) => rig,
            Err(err) => {
                self.resolution_error(
                    Category::Portrait,
                    format!("MotionPortrait rig {model_id}: {err}"),
                );
                None
            }
        };
        if let Some((rig_name, rig_inst, rig_textures, active_mot)) = rig {
            if let Some(ref mut actor) = actor_opt {
                if actor.active_motion_name.is_none() {
                    actor.active_motion_name = active_mot;
                }
                actor.attach_companion_3d_rig(rig_inst, rig_textures);
            } else {
                self.state.stats.mp_models_loaded += 1;
                self.state.stats.mp_textures_loaded += rig_textures.len();
                let mut rig_actor =
                    MotionPortraitActor::from_3d_rig(model_id, rig_name, rig_inst, rig_textures);
                rig_actor.active_motion_name = active_mot;
                actor_opt = Some(rig_actor);
            }
        }

        if let Some(ref mut actor) = actor_opt {
            if let Some((prop_name, geo)) =
                self.assets.resolve_default_stage_fgeo2(&mut self.vfs, None)
            {
                actor.set_stage_prop(prop_name, geo);
            }
        }
        if actor_opt.is_none() {
            self.missing(
                Category::Portrait,
                format!("MotionPortrait model {model_id} not found"),
            );
        }
        actor_opt
    }

    pub(super) fn restore_motionportrait_actor(&mut self, saved: &SavedMotionPortraitState) {
        if self.generation == EngineGeneration::Gen1_0 {
            let variant = saved
                .bundle_name
                .strip_prefix("MPV1_")
                .unwrap_or(&saved.bundle_name);
            self.load_mp_v1_actor(variant);
            if let Some(ref mut actor) = self.state.motion_portrait {
                actor.apply_saved_state(saved);
                actor.topics = self.state.mp_topics.clone();
            }
            return;
        }
        if self.generation == EngineGeneration::Gen2_0b {
            self.load_funi_actor(&saved.bundle_name, 0, None, &[]);
            if let Some(ref mut actor) = self.state.motion_portrait {
                actor.apply_saved_state(saved);
                actor.topics = self.state.mp_topics.clone();
            }
            return;
        }
        if let Some(mut actor) =
            self.load_motionportrait_actor(saved.script_stem.as_deref(), saved.model_id)
        {
            actor.apply_saved_state(saved);
            actor.topics = self.state.mp_topics.clone();
            self.state.motion_portrait = Some(actor);
        }
    }

    pub(super) fn handle_motionportrait_command(&mut self, opcode: u16, operands: &ObjOperands) {
        self.state.stats.mp_commands_handled += 1;
        match (opcode, operands) {
            // OP 800: MP_INIT (model_id, topic_count, _, pos_x, _, pos_y, _, width, _, height)
            (800, ObjOperands::FixedI16(vals)) => {
                let model_id = vals.first().copied().unwrap_or(0);
                let pos_x = vals.get(3).copied().unwrap_or(40) as f32;
                let pos_y = vals.get(5).copied().unwrap_or(-88) as f32;
                let width = vals.get(7).copied().unwrap_or(400).max(16) as f32;
                let height = vals.get(9).copied().unwrap_or(400).max(16) as f32;
                let stem = self.current_script_stem.clone();
                if let Some(mut actor) = self.load_motionportrait_actor(stem.as_deref(), model_id) {
                    actor.instance.set_viewport(pos_x, pos_y, width, height);
                    if let Some((min_ms, max_ms, rate)) = self.pending_mp_blink {
                        actor.instance.set_blink_params(min_ms, max_ms, rate);
                    }
                    if let Some([a, b, c]) = self.pending_mp_camera {
                        actor.instance.set_camera_mp(a, b, c);
                    }
                    if let Some([sx, sy]) = self.pending_mp_sway {
                        actor.instance.set_sway_scale(sx, sy);
                    }
                    actor.topics = self.state.mp_topics.clone();
                    actor.active_topic_slots = self.state.mp_active_slots.clone();
                    self.state.motion_portrait = Some(actor);
                }
            }
            // OP 803: MP_TOPIC_MENU
            (
                803,
                ObjOperands::ToradoraTopicMenu {
                    slot_id,
                    title,
                    options,
                    ..
                },
            ) => {
                let slot = MpTopicSlot {
                    slot_id: *slot_id,
                    title: title.clone(),
                    options: options.clone(),
                };
                self.state.mp_topics.insert(*slot_id, slot.clone());
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.topics.insert(*slot_id, slot);
                }
            }
            // OP 804: MP_SLOT_LIST (count, slot_ids[count]) -> triggers interactive OP 803 topic menu
            (804, ObjOperands::FixedI32(vals)) => {
                let count = vals.first().copied().unwrap_or(0).max(0) as usize;
                let slots: Vec<u32> = vals
                    .iter()
                    .skip(1)
                    .take(count)
                    .map(|&v| v.max(0) as u32)
                    .collect();
                self.state.mp_active_slots = slots.clone();
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.active_topic_slots = slots.clone();
                }
                let has_registered = slots.iter().any(|s| self.state.mp_topics.contains_key(s));
                if has_registered {
                    self.pending_mp_topic_yield = true;
                }
            }
            // OP 805: MP_BEGIN
            (805, _) => {
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.in_interactive_block = true;
                }
            }
            // OP 806: MP_END
            (806, _) => {
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.in_interactive_block = false;
                }
            }
            // OP 807: MP_MODEL_SET (expression preset index 0..=10)
            (807, ObjOperands::FixedI32(vals)) => {
                let preset = vals.first().copied().unwrap_or(0).max(0) as usize;
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.instance.set_preset(preset);
                }
            }
            // OP 811: MP_GAZE_TARGET (f32 lx, f32 ly, f32 rx, f32 ry, i32 dur_ms, i32 wait)
            (811, ObjOperands::MixedWords { words }) => {
                if words.len() >= 4 {
                    let lx = f32::from_bits(words[0]);
                    let ly = f32::from_bits(words[1]);
                    let rx = f32::from_bits(words[2]);
                    let ry = f32::from_bits(words[3]);
                    let dur_ms = words.get(4).copied().unwrap_or(0);
                    if let Some(ref mut actor) = self.state.motion_portrait {
                        actor.instance.set_gaze_target(lx, ly, rx, ry, dur_ms);
                    }
                }
            }
            // OP 812 (MP_EXPR_WAIT) & OP 814 (MP_MOTION_WAIT): synchronization markers
            (812 | 814, _) => {}
            // OP 813: MP_HEAD_POSE (f32 pitch, f32 yaw, f32 roll, i32 dur_ms, i32 wait)
            (813, ObjOperands::MixedWords { words }) => {
                if words.len() >= 3 {
                    let pitch = f32::from_bits(words[0]);
                    let yaw = f32::from_bits(words[1]);
                    let roll = f32::from_bits(words[2]);
                    let dur_ms = words.get(3).copied().unwrap_or(0);
                    if let Some(ref mut actor) = self.state.motion_portrait {
                        actor.instance.set_head_pose(pitch, yaw, roll, dur_ms);
                    }
                }
            }
            // OP 815: MP_CAMERA_SET (f32 a, f32 b, f32 c)
            (815, ObjOperands::MixedWords { words }) => {
                if words.len() >= 3 {
                    let a = f32::from_bits(words[0]);
                    let b = f32::from_bits(words[1]);
                    let c = f32::from_bits(words[2]);
                    self.pending_mp_camera = Some([a, b, c]);
                    if let Some(ref mut actor) = self.state.motion_portrait {
                        actor.instance.set_camera_mp(a, b, c);
                    }
                }
            }
            // OP 816: MP_BLINK_PARAM (i32 min_ms, i32 max_ms, i32 rate)
            (816, ObjOperands::FixedI32(vals)) => {
                let min_ms = vals.first().copied().unwrap_or(2000).max(200) as u32;
                let max_ms = vals.get(1).copied().unwrap_or(4000).max(min_ms as i32) as u32;
                let rate = vals.get(2).copied().unwrap_or(40).max(1) as u32;
                self.pending_mp_blink = Some((min_ms, max_ms, rate));
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.instance.set_blink_params(min_ms, max_ms, rate);
                }
            }
            // OP 818: MP_RESET
            (818, _) => {
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.instance.reset();
                }
            }
            // OP 820: MP_VISIBILITY (0 = visible, non-zero = hidden/alt)
            (820, ObjOperands::FixedI32(vals)) => {
                let flag = vals.first().copied().unwrap_or(0);
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.instance.visible = flag == 0;
                }
            }
            // OP 821: MP_SCALE_F (f32 sx, f32 sy)
            (821, ObjOperands::MixedWords { words }) => {
                if words.len() >= 2 {
                    let sx = f32::from_bits(words[0]);
                    let sy = f32::from_bits(words[1]);
                    self.pending_mp_sway = Some([sx, sy]);
                    if let Some(ref mut actor) = self.state.motion_portrait {
                        actor.instance.set_sway_scale(sx, sy);
                    }
                }
            }
            // OP 822: MP_ALPHA (0..255)
            (822, ObjOperands::FixedI32(vals)) => {
                let alpha = (vals.first().copied().unwrap_or(255).clamp(0, 255) as f32) / 255.0;
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.instance.set_alpha(alpha);
                }
            }
            // OP 823: MP_FADE (mode [1=in, 0=out], duration_ms)
            (823, ObjOperands::FixedI32(vals)) => {
                let fade_in = vals.first().copied().unwrap_or(1) != 0;
                let dur_ms = vals.get(1).copied().unwrap_or(400).max(0) as u32;
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.instance.fade(fade_in, dur_ms);
                }
            }
            // Gen 2.0b OP 1704: SOS2_ACTOR_SLOTS — actor slot binding list
            (1704, ObjOperands::FixedI32(vals)) => {
                self.state.sos2_state.active = true;
                if self.state.motion_portrait.is_none() && !vals.is_empty() {
                    self.load_funi_actor("MG_HARU", 0, None, &[]);
                }
            }
            // Gen 2.0b OP 1705: SOS2_CAMERA — indexed camera channel update
            (1705, ObjOperands::MixedWords { words }) => {
                if let Some(ref mut actor) = self.state.motion_portrait {
                    if let Some(&chan) = words.first() {
                        match chan {
                            0 if words.len() >= 4 => {
                                let fov_or_dist = f32::from_bits(words[3]);
                                if fov_or_dist.is_finite() && (1.0..=60.0).contains(&fov_or_dist) {
                                    actor.instance.camera.fov_y_deg = fov_or_dist.max(18.0);
                                }
                            }
                            1 if words.len() >= 3 => {
                                let yaw = f32::from_bits(words[2]);
                                if yaw.is_finite() {
                                    actor.instance.camera.orbit_yaw_deg = yaw.clamp(-30.0, 30.0);
                                }
                            }
                            2 | 3 if words.len() >= 2 => {
                                let dist = f32::from_bits(words[1]);
                                if dist.is_finite() && (1.0..=12.0).contains(&dist) {
                                    actor.instance.camera.distance = dist.clamp(2.2, 8.0);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            // Gen 2.0b OP 1706: SOS2_ACTOR_CMD — load/animate `.funi` 3D Union character rig
            (
                1706,
                ObjOperands::Sos2ActorCmd {
                    subcmd,
                    actor,
                    text_param,
                    floats,
                    args_u32,
                    ..
                },
            ) => {
                self.state.sos2_state.active = true;
                if !actor.is_empty() && !self.state.sos2_state.actor_slots.contains(actor) {
                    self.state.sos2_state.actor_slots.push(actor.clone());
                }
                self.load_funi_actor(actor, *subcmd, text_param.as_deref(), args_u32);
                if *subcmd == 0 && floats.len() >= 3 {
                    if let Some(ref mut mp) = self.state.motion_portrait {
                        let yaw = floats[0].clamp(-45.0, 45.0);
                        let pitch = floats[1].clamp(-25.0, 25.0);
                        mp.instance
                            .set_head_pose(pitch * 0.05, yaw * 0.05, 0.0, 180);
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn load_funi_actor(
        &mut self,
        query: &str,
        subcmd: u32,
        preferred_motion: Option<&str>,
        args_u32: &[u32],
    ) {
        let Some(entry) = self.assets.find_funi_entry(query) else {
            self.missing(
                Category::Portrait,
                format!("MotionPortrait .funi {query} not found"),
            );
            return;
        };
        // Slot declaration only (`subcmd=7`) or visibility toggle (`subcmd=6`): avoid reloading rigs.
        if subcmd == 7 {
            return;
        }
        if subcmd == 6 {
            let visible = args_u32.first().copied().unwrap_or(1) != 0;
            if let Some(ref mut mp) = self.state.motion_portrait {
                if mp.bundle_name.eq_ignore_ascii_case(&entry.name) {
                    mp.instance.visible = visible;
                    if visible && mp.instance.alpha < 0.01 {
                        mp.instance.set_alpha(1.0);
                    }
                }
            }
            return;
        }

        // Static background-only `.funi` bundles (`MG_BG*`, no `.fskl` skeleton) supply a BG GIM
        // texture and must not replace the active character actor.
        let q_up = query.trim().to_ascii_uppercase();
        if q_up.starts_with("MG_BG") || q_up.starts_with("MG_CG") {
            match self.assets.load_funi_bg_gim(&mut self.vfs, &entry) {
                Ok(Some(asset)) => {
                    let is_cg = q_up.starts_with("MG_CG");
                    let slot = if is_cg {
                        LayerSlot::EventCg
                    } else {
                        LayerSlot::Background
                    };
                    if is_cg {
                        self.state.stats.cg_resolved += 1;
                    } else {
                        self.state.stats.bg_resolved += 1;
                    }
                    let cmd = LayerImageCmd {
                        layer: slot,
                        image_id: 0,
                        alpha_from: 255,
                        alpha_to: 255,
                        duration_ms: 0,
                        mode: 0,
                        scale_pct: 100,
                    };
                    self.state
                        .layers
                        .insert(slot, VisualLayerState::from_cmd(&cmd, Some(asset)));
                    return;
                }
                Ok(None) => {}
                Err(err) => {
                    self.resolution_error(
                        Category::Asset,
                        format!("Gen 2.0b background .funi {query}: {err}"),
                    );
                    return;
                }
            }
        }

        // Reuse the already-loaded `.funi` rig when the resolved archive matches so subcmds
        // 3..=5 (play action / blink / talk expressions) don't re-decode embedded GIM textures.
        if let Some(ref mut mp) = self.state.motion_portrait {
            if mp.bundle_name.eq_ignore_ascii_case(&entry.name) {
                if let Some(mot) = preferred_motion.filter(|m| !m.trim().is_empty()) {
                    if matches!(subcmd, 4 | 5) {
                        // Blink / talk facial expression lookup in `Actor.csv`.
                        if self.assets.has_union_expression(&mut self.vfs, query, mot) {
                            return;
                        }
                        if let Ok(Some((mname, clip))) =
                            self.assets
                                .load_funi_motion_only(&mut self.vfs, &entry, query, mot)
                        {
                            mp.instance.play_fmot(clip, true);
                            mp.active_motion_name = Some(mname);
                        }
                        return;
                    }
                    let already_playing = mp
                        .active_motion_name
                        .as_deref()
                        .is_some_and(|cur| cur.eq_ignore_ascii_case(mot));
                    if !already_playing {
                        match self
                            .assets
                            .load_funi_motion_only(&mut self.vfs, &entry, query, mot)
                        {
                            Ok(Some((mname, clip))) => {
                                mp.instance.play_fmot(clip, true);
                                mp.active_motion_name = Some(mname);
                            }
                            Ok(None) => {
                                // Some Gen 2.0b scripts pass an `ON,BLINK`/`ON,TALK` expression
                                // label on `subcmd=3` instead of an `ON,ACTION` name.
                                if !self.assets.has_union_expression(&mut self.vfs, query, mot) {
                                    self.missing(
                                        Category::Portrait,
                                        format!(".funi motion {mot} not found"),
                                    );
                                }
                            }
                            Err(err) => self.resolution_error(
                                Category::Portrait,
                                format!(".funi motion {mot}: {err}"),
                            ),
                        }
                    }
                }
                return;
            }
        }
        match self
            .assets
            .load_funi_entry_rig(&mut self.vfs, &entry, preferred_motion)
        {
            Ok(Some((rig_name, mut rig_inst, rig_textures, active_mot))) => {
                self.state.stats.mp_models_loaded += 1;
                self.state.stats.mp_textures_loaded += rig_textures.len();
                rig_inst.set_viewport(40.0, 0.0, 400.0, 272.0);
                rig_inst.camera.target = [0.0, 1.72, 0.0];
                rig_inst.camera.distance = 2.85;
                let mut mp_actor =
                    MotionPortraitActor::from_3d_rig(0, rig_name, rig_inst, rig_textures);
                mp_actor.active_motion_name = active_mot;
                self.state.motion_portrait = Some(mp_actor);
            }
            Ok(None) => {
                if let Ok(Some(asset)) = self.assets.load_funi_bg_gim(&mut self.vfs, &entry) {
                    self.state.stats.bg_resolved += 1;
                    let cmd = LayerImageCmd {
                        layer: LayerSlot::Background,
                        image_id: 0,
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
                } else {
                    self.missing(
                        Category::Portrait,
                        format!("MotionPortrait .funi {query} not found"),
                    );
                }
            }
            Err(err) => {
                self.resolution_error(Category::Portrait, format!("Gen 2.0b .funi {query}: {err}"));
            }
        }
    }

    pub(super) fn load_mp_v1_actor(&mut self, query: &str) {
        if let Some(ref mp) = self.state.motion_portrait {
            let q_low = query.trim().to_ascii_lowercase();
            let q_clean = q_low
                .strip_prefix("mp_")
                .or_else(|| q_low.strip_prefix("data/mp_"))
                .unwrap_or(&q_low);
            let cur_low = mp.bundle_name.to_ascii_lowercase();
            let cur_var = cur_low.strip_prefix("mpv1_").unwrap_or(&cur_low);
            if !q_clean.is_empty() && (cur_var == q_clean || cur_var.starts_with(q_clean)) {
                return;
            }
        }
        match self.assets.resolve_mp_v1_rig(&mut self.vfs, query) {
            Ok(Some((bundle, textures))) => {
                self.state.stats.mp_models_loaded += 1;
                self.state.stats.mp_textures_loaded += textures.len();
                let mut actor = MotionPortraitActor::from_mp_bundle(
                    0,
                    self.current_script_stem.clone(),
                    bundle,
                    textures,
                );
                actor.instance.set_viewport(90.0, -32.0, 300.0, 300.0);
                self.state.motion_portrait = Some(actor);
            }
            Ok(None) => self.missing(
                Category::Portrait,
                format!("MotionPortrait v1 {query} not found"),
            ),
            Err(err) => {
                self.resolution_error(Category::Portrait, format!("Gen 1.0 MP v1 {query}: {err}"));
            }
        }
    }

    fn load_live2d_actor(
        &mut self,
        slot: u32,
        model_id: usize,
        texture_ids: &[usize],
    ) -> Option<Live2dPortraitActor> {
        let (model_path, model) = match self.assets.resolve_live2d_model(&mut self.vfs, model_id) {
            Ok(Some(pair)) => {
                self.state.stats.live2d_models_loaded += 1;
                pair
            }
            Ok(None) => {
                self.resolution_error(
                    Category::Portrait,
                    format!("Live2D model #{model_id} not found"),
                );
                return None;
            }
            Err(err) => {
                self.resolution_error(
                    Category::Portrait,
                    format!("Live2D model #{model_id}: {err}"),
                );
                return None;
            }
        };

        let mut tex_paths = Vec::with_capacity(texture_ids.len());
        let mut tex_imgs = Vec::with_capacity(texture_ids.len());
        for &tid in texture_ids {
            match self.assets.resolve_live2d_texture(&mut self.vfs, tid) {
                Ok(Some((path, img))) => {
                    self.state.stats.live2d_textures_loaded += 1;
                    tex_paths.push(path);
                    tex_imgs.push(img);
                }
                Ok(None) => {
                    self.resolution_error(
                        Category::Portrait,
                        format!("Live2D texture #{tid} not found"),
                    );
                }
                Err(err) => {
                    self.resolution_error(
                        Category::Portrait,
                        format!("Live2D texture #{tid}: {err}"),
                    );
                }
            }
        }

        Some(Live2dPortraitActor::new(
            slot,
            model_id,
            model_path,
            model,
            texture_ids.to_vec(),
            tex_paths,
            tex_imgs,
        ))
    }

    pub(super) fn restore_live2d_actor(&mut self, saved: &SavedLive2dPortraitState) {
        let Some(mut actor) =
            self.load_live2d_actor(saved.slot, saved.model_id, &saved.texture_ids)
        else {
            return;
        };
        actor.apply_saved_state(saved);
        if let Some(idle_id) = saved.idle_motion_id {
            let result = self.assets.resolve_live2d_motion(&mut self.vfs, idle_id);
            if let Some((_p, clip)) = self.resolved(
                Category::Portrait,
                format_args!("Live2D motion #{idle_id}"),
                result,
            ) {
                actor.set_idle_motion_clip(idle_id, clip);
            }
        }
        if let Some(act_id) = saved.active_motion_id {
            let result = self.assets.resolve_live2d_motion(&mut self.vfs, act_id);
            if let Some((path, clip)) = self.resolved(
                Category::Portrait,
                format_args!("Live2D motion #{act_id}"),
                result,
            ) {
                let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                actor.play_motion_clip(act_id, name, clip, false);
            }
        }
        self.state.live2d_portraits.insert(saved.slot, actor);
    }

    pub(super) fn handle_live2d_command(
        &mut self,
        subcmd: u32,
        slot: u32,
        args_u32: &[u32],
        args_f32: &[f32],
    ) {
        self.state.stats.live2d_commands_handled += 1;
        match subcmd {
            // Subcmd 2: LOAD_MODELS
            // `slot` = model_count; `args_u32` = [model_ids[mc], tex_group_count (== mc), (tex_cnt, tex_ids[tex_cnt]) * mc]
            2 => {
                let model_count = slot as usize;
                if model_count == 0 || args_u32.len() <= model_count {
                    return;
                }
                self.state.live2d_portraits.clear();
                let mut cursor = model_count;
                let _tex_group_count = args_u32[cursor] as usize;
                cursor += 1;
                for m_idx in 0..model_count {
                    let model_id = args_u32[m_idx] as usize;
                    let tex_ids: Vec<usize> = if cursor < args_u32.len() {
                        let tc = args_u32[cursor] as usize;
                        cursor += 1;
                        let end = (cursor + tc).min(args_u32.len());
                        let ids = args_u32[cursor..end].iter().map(|&v| v as usize).collect();
                        cursor = end;
                        ids
                    } else {
                        Vec::new()
                    };
                    if let Some(actor) = self.load_live2d_actor(m_idx as u32, model_id, &tex_ids) {
                        self.state.live2d_portraits.insert(m_idx as u32, actor);
                    }
                }
            }
            // Subcmd 3: SET_VISIBLE (`args_u32[0] != 0`)
            3 => {
                let visible = args_u32.first().copied().unwrap_or(0) != 0;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_visible(visible);
                }
            }
            // Subcmd 4: PLAY_MOTION (`args_u32[0]` = index in `live2d_motion`)
            4 => {
                let motion_id = args_u32.first().copied().unwrap_or(0) as usize;
                match self.assets.resolve_live2d_motion(&mut self.vfs, motion_id) {
                    Ok(Some((path, clip))) => {
                        self.state.stats.live2d_motions_loaded += 1;
                        let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                        if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                            let is_idle = name.to_ascii_lowercase().contains("idle");
                            actor.play_motion_clip(motion_id, name, clip, is_idle);
                        }
                    }
                    Ok(None) => {
                        self.resolution_error(
                            Category::Portrait,
                            format!("Live2D motion #{motion_id} not found"),
                        );
                    }
                    Err(err) => {
                        self.resolution_error(
                            Category::Portrait,
                            format!("Live2D motion #{motion_id}: {err}"),
                        );
                    }
                }
            }
            // Subcmd 5: SET_HINT (O.I.S. tell animation 0..=12)
            5 => {
                let hint_id = args_u32.first().copied().unwrap_or(0);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_hint_id(hint_id);
                }
            }
            // Subcmd 6: SET_EXPRESSION (`args_u32[0]` = expr 0..=16, `args_f32[0]` = weight)
            6 => {
                let expr_id = args_u32.first().copied().unwrap_or(0);
                let weight = args_f32
                    .first()
                    .copied()
                    .or_else(|| args_u32.get(1).map(|&w| f32::from_bits(w)))
                    .filter(|v| v.is_finite())
                    .unwrap_or(1.0);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_expression_id(expr_id, weight);
                }
            }
            // Subcmd 7: SET_CHARACTER_ID (`args_u32[0]`)
            7 => {
                let char_id = args_u32.first().copied().unwrap_or(0);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.character_id = char_id;
                }
            }
            // Subcmd 8: SET_POSE (`args_u32[0]` = pose 0..=4, `args_f32[0]` = weight)
            8 => {
                let pose_id = args_u32.first().copied().unwrap_or(0);
                let weight = args_f32
                    .first()
                    .copied()
                    .or_else(|| args_u32.get(1).map(|&w| f32::from_bits(w)))
                    .filter(|v| v.is_finite())
                    .unwrap_or(1.0);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_pose_id(pose_id, weight);
                }
            }
            // Subcmd 9: SET_DIRECTION (`args_u32[0]` = 0 front / 1 left / 2 right, `args_f32[0]` = weight)
            9 => {
                let dir_id = args_u32.first().copied().unwrap_or(0);
                let weight = args_f32
                    .first()
                    .copied()
                    .or_else(|| args_u32.get(1).map(|&w| f32::from_bits(w)))
                    .filter(|v| v.is_finite())
                    .unwrap_or(1.0);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_direction_id(dir_id, weight);
                }
            }
            // Subcmd 10: SET_BLUSH (`PARAM_TERE`)
            10 => {
                let enabled = args_u32.first().copied().unwrap_or(0) != 0;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_blush(enabled);
                }
            }
            // Subcmd 11: SET_YANDERE (`PARAM_YAMI`)
            11 => {
                let enabled = args_u32.first().copied().unwrap_or(0) != 0;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_yandere(enabled);
                }
            }
            // Subcmd 12: SET_POSITION `(x, y)` in `480×272`, optional `duration_ms` at `args_u32[2]`
            12 => {
                if args_f32.len() >= 2 {
                    let dur_ms = args_u32.get(2).copied().unwrap_or(0);
                    if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                        actor.set_position(args_f32[0], args_f32[1], dur_ms);
                    }
                }
            }
            // Subcmd 13: SET_SCALE `(sx, sy)`, optional `duration_ms` at `args_u32[2]`
            13 => {
                if args_f32.len() >= 2 {
                    let dur_ms = args_u32.get(2).copied().unwrap_or(0);
                    if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                        actor.set_scale(args_f32[0], args_f32[1], dur_ms);
                    }
                }
            }
            // Subcmd 14: SET_PIVOT `(px, py)` in `.moc` canvas coordinates
            14 => {
                if args_f32.len() >= 2 {
                    if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                        actor.set_pivot(args_f32[0], args_f32[1]);
                    }
                }
            }
            // Subcmd 15: RESET_STATE (Gen 2.0c *Haganai Portable*)
            15 => {
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.reset_state();
                }
            }
            // Subcmd 16: SET_IDLE_MOTION (`args_u32[0]` = looping idle motion in `live2d_motion`)
            16 => {
                let motion_id = args_u32.first().copied().unwrap_or(0) as usize;
                match self.assets.resolve_live2d_motion(&mut self.vfs, motion_id) {
                    Ok(Some((_path, clip))) => {
                        self.state.stats.live2d_motions_loaded += 1;
                        if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                            actor.set_idle_motion_clip(motion_id, clip);
                        }
                    }
                    Ok(None) => {
                        self.resolution_error(
                            Category::Portrait,
                            format!("Live2D idle motion #{motion_id} not found"),
                        );
                    }
                    Err(err) => {
                        self.resolution_error(
                            Category::Portrait,
                            format!("Live2D idle motion #{motion_id}: {err}"),
                        );
                    }
                }
            }
            // Subcmd 19: SET_SPECIAL_STATE (Gen 2.0c)
            19 => {
                let enabled = args_u32.first().copied().unwrap_or(0) != 0;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_special_state(enabled);
                }
            }
            // Subcmd 20: SET_TWO_SHOT_MODE
            20 => {
                let enabled = args_u32.first().copied().unwrap_or(0) != 0;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.two_shot_mode = enabled;
                }
            }
            // Subcmd 21: SET_TINT `(r, g, b, a)` in `0..=255`
            21 => {
                let r = args_u32.first().copied().unwrap_or(255);
                let g = args_u32.get(1).copied().unwrap_or(255);
                let b = args_u32.get(2).copied().unwrap_or(255);
                let a = args_u32.get(3).copied().unwrap_or(255);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_tint_rgba8(r, g, b, a);
                }
            }
            // Subcmd 22: SET_LAYER_FLAG (Gen 2.0c)
            22 => {
                let flag = args_u32.first().copied().unwrap_or(0);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_layer_flag(flag);
                }
            }
            // Subcmd 24: SET_TINT_RGB `(r, g, b, duration_ms)` (Gen 2.0c; `slot_or_all < 0` tints all active slots)
            24 => {
                let r = args_u32.first().copied().unwrap_or(255).min(255) as u8;
                let g = args_u32.get(1).copied().unwrap_or(255).min(255) as u8;
                let b = args_u32.get(2).copied().unwrap_or(255).min(255) as u8;
                let duration_ms = args_u32.get(3).copied().unwrap_or(0);
                if (slot as i32) < 0 {
                    for actor in self.state.live2d_portraits.values_mut() {
                        actor.set_tint_u8(r, g, b, duration_ms);
                    }
                } else if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_tint_u8(r, g, b, duration_ms);
                }
            }
            _ => {}
        }
    }
}
