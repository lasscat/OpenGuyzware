use super::decode_fade_rgb;
use super::default_aaa_slot;
use super::haganai_speaker_name;
use super::AudioCue;
use super::HaganaiKeywordToast;
use super::MovieHandoff;
use super::SceneHost;
use super::VisualLayerState;
use super::MAX_BACKLOG_ENTRIES;
use crate::diagnostics::DiagnosticCategory as Category;
use crate::diagnostics::DiagnosticSeverity as Severity;
use crate::fingerprint::EngineError;
use crate::portrait::Live2dPortraitActor;
use crate::portrait::StaticSpritePortrait;
use crate::profile::PortraitActor;
use crate::save::BacklogEntry;
use crate::save::HaganaiAaaBubbleState;
use crate::save::HaganaiKeywordRecord;
use crate::save::OreimoDocumentKind;
use crate::save::OreimoDocumentPopup;
use crate::save::TownMapPin;
use crate::translation::apply_translation_overrides;
use crate::translation::resolve_translation_override_file;
use crate::translation::ScriptTranslationOverrides;
use ogw_gfx::ColorFilterKind;
use ogw_gfx::TransitionKind;
use ogw_script::DialogueLine;
use ogw_script::Gen3Event;
use ogw_script::IrOp;
use ogw_script::IrScript;
use ogw_script::LayerImageCmd;
use ogw_script::LayerSlot;
use ogw_script::ObjOperands;
use ogw_script::PortraitOp;
use ogw_script::ScriptError;
use ogw_script::VmHost;
use ogw_vfs::format_disc_id;
use ogw_vfs::EngineGeneration;
use std::collections::HashMap;
use std::sync::Arc;

impl VmHost for SceneHost {
    fn on_ir_step(&mut self, script_id: usize, pc: usize, op: &IrOp) {
        if matches!(op, IrOp::ScriptHeader { .. }) && self.generation == EngineGeneration::Gen1_1b {
            self.state.ookami.alt_scene = false;
        }
        let opcode = self
            .ir_cache
            .get(&script_id)
            .and_then(|s| s.instructions.get(pc))
            .map(|i| i.opcode);
        self.diagnostics.step(script_id, pc, opcode, op);
    }

    fn on_var_write(&mut self, scope: ogw_script::VarScope, id: u32, old: i32, new: i32) {
        self.diagnostics.var_write(scope, id, old, new);
    }

    fn wants_branch_expressions(&self) -> bool {
        self.diagnostics.config().trace_vm
    }

    fn on_branch_eval(&mut self, _: usize, _: usize, expr: &str, result: bool, target: usize) {
        self.diagnostics.branch(expr, result, target);
    }

    fn on_unhandled_op(&mut self, script_id: usize, pc: usize, opcode: u16, detail: &str) {
        self.diagnostics.position(script_id, pc);
        self.diagnostics.emit_with_context(
            Severity::Warn,
            Category::Vm,
            "unhandled_op",
            format!("Unhandled OP {opcode} ({detail})"),
            Some(serde_json::json!({"opcode": opcode, "detail":detail})),
        );
    }

    fn on_invalid_target(
        &mut self,
        script_id: usize,
        pc: usize,
        kind: &str,
        target: usize,
        len: usize,
    ) {
        self.diagnostics.position(script_id, pc);
        self.diagnostics.emit_with_context(
            Severity::Error,
            Category::Vm,
            "invalid_target",
            format!("{kind} target {target} outside script (length {len})"),
            Some(serde_json::json!({"kind":kind, "target":target, "script_len":len})),
        );
    }

    fn load_script(&mut self, script_id: usize) -> ogw_script::Result<IrScript> {
        self.toradora_disabled_events.clear();
        self.toradora_spawn_override = None;
        self.pending_toradora_map_commit = false;
        self.state
            .visited_flowchart_nodes
            .insert(format!("SCRIPT_{script_id:03}"));
        if let Some(entry) = self.resolved_scripts.get(script_id) {
            self.current_script_stem = Some(entry.stem.clone());
            self.diagnostics.script(script_id, &entry.stem);
        } else {
            self.diagnostics.emit(
                Severity::Error,
                Category::Vm,
                "invalid_script",
                format!("Script #{script_id} not found"),
            );
        }
        if let Some(cached) = self.ir_cache.get(&script_id) {
            return Ok(cached.clone());
        }
        let stem = self
            .resolved_scripts
            .get(script_id)
            .map(|r| r.stem.clone())
            .ok_or_else(|| {
                ScriptError::VmError(format!(
                    "script_id {script_id} out of bounds (count={})",
                    self.resolved_scripts.len()
                ))
            })?;
        let mut ir = if self.generation == EngineGeneration::Gen1_0 {
            let v1 = self.parse_obj_v1(script_id).map_err(|e| match e {
                EngineError::Script(se) => se,
                EngineError::Vfs(ve) => ScriptError::Vfs(ve),
                other => ScriptError::VmError(other.to_string()),
            })?;
            v1.to_ir(Some(script_id), Some(stem.clone()))
        } else if self.generation == EngineGeneration::CpkAno {
            let (ano, mes) = self.parse_ano_public(script_id).map_err(|e| match e {
                EngineError::Script(se) => se,
                EngineError::Vfs(ve) => ScriptError::Vfs(ve),
                other => ScriptError::VmError(other.to_string()),
            })?;
            let lookup_map: HashMap<String, usize> = self
                .resolved_scripts
                .iter()
                .map(|r| (r.stem.to_ascii_uppercase(), r.script_id))
                .collect();
            ano.to_ir(&mes, script_id, &stem, &|target: &str| {
                lookup_map.get(&target.to_ascii_uppercase()).copied()
            })
        } else if self.generation == EngineGeneration::CpkSsb {
            let ssb = self.parse_ssb_public(script_id).map_err(|e| match e {
                EngineError::Script(se) => se,
                EngineError::Vfs(ve) => ScriptError::Vfs(ve),
                other => ScriptError::VmError(other.to_string()),
            })?;
            if let Some(ref map) = self.tables.toaru_map_data {
                if map.entries.iter().any(|e| {
                    e.ssb_name
                        .to_ascii_uppercase()
                        .starts_with(&stem.to_ascii_uppercase())
                }) {
                    self.state.toaru.current_day_hour_tag = Some(stem.clone());
                    self.state
                        .toaru
                        .unlocked_scenario_ids
                        .insert(script_id as u32);
                }
            }
            ssb.to_ir(script_id, &stem)
        } else {
            let obj = self.parse_obj(script_id).map_err(|e| match e {
                EngineError::Script(se) => se,
                EngineError::Vfs(ve) => ScriptError::Vfs(ve),
                other => ScriptError::VmError(other.to_string()),
            })?;
            IrScript::lower(&obj, Some(script_id), Some(stem.clone()))
        };

        // Apply optional loose-file script translation overrides (`<override_dir>/<GAME_ID>/translations/<stem>.json`)
        if let Some(tr_path) =
            resolve_translation_override_file(self.vfs.override_dirs(), &self.disc_id, &stem)
        {
            match std::fs::read_to_string(&tr_path)
                .map_err(|e| EngineError::Runtime(e.to_string()))
                .and_then(|json| ScriptTranslationOverrides::from_json_str(&json))
            {
                Ok(overrides) => {
                    let count = apply_translation_overrides(&mut ir, &overrides);
                    self.state.stats.translation_overrides_applied += count;
                }
                Err(err) => {
                    self.resolution_error(
                        Category::Translation,
                        format!("translation override {}: {err}", tr_path.display()),
                    );
                }
            }
        }

        // Build O(1) mapping from `insn_index -> voicepack_entry_index` for all voiced lines.
        // Companion voicepacks deduplicate repeated `voice_id`s in order of first appearance
        // (verified 0 missing across all scripts in Oreimo 2 D2, Haruhi 2, Ookami, and Haganai).
        let mut ord_map = HashMap::new();
        let mut voice_id_to_ord: HashMap<i16, usize> = HashMap::new();
        let mut next_ord = 0usize;
        for insn in &ir.instructions {
            if let IrOp::ShowDialogue { voice_id, .. } = &insn.op {
                if *voice_id >= 0 {
                    let ord = *voice_id_to_ord.entry(*voice_id).or_insert_with(|| {
                        let id = next_ord;
                        next_ord += 1;
                        id
                    });
                    ord_map.insert(insn.source_index, ord);
                }
            }
        }
        self.voiced_ordinals.insert(script_id, ord_map);

        // Load companion voicepack lazily per script.
        if !self.voicepack_cache.contains_key(&script_id) {
            match self.parse_voicepack(script_id) {
                Ok(vp) => {
                    self.voicepack_cache.insert(script_id, vp);
                }
                Err(err) => {
                    self.resolution_error(
                        Category::Audio,
                        format!("voicepack for script #{script_id}: {err}"),
                    );
                    self.voicepack_cache.insert(script_id, None);
                }
            }
        }

        self.ir_cache.insert(script_id, ir.clone());
        Ok(ir)
    }

    fn resolve_script_name(&mut self, name: &str) -> Option<usize> {
        let id = self.find_script(name).map(|r| r.script_id);
        if id.is_none() {
            self.diagnostics.emit(
                Severity::Error,
                Category::Vm,
                "invalid_script",
                format!("Script {name} not found"),
            );
        }
        id
    }

    fn on_script_jump(&mut self, _target_script_id: usize) {
        if self.generation == EngineGeneration::Gen3_0 {
            self.state.portraits.clear();
            self.state.gen3.chat_mode = false;
            self.state.gen3.chat_bg_slot = None;
            self.state.gen3.chat_portrait_slot = None;
            self.state.gen3.window_face_path = None;
            self.state.gen3.window_face_texture = None;
        }
    }

    fn on_clear_message(&mut self) {
        self.state.dialogue = None;
    }

    fn on_window_transition(&mut self, open: bool, duration_ms: u32) {
        self.state.window_open = open;
        self.state.window_target_alpha = if open { 1.0 } else { 0.0 };
        if duration_ms == 0 {
            self.state.window_alpha = self.state.window_target_alpha;
            self.state.window_fade_speed = 0.0;
        } else {
            self.state.window_fade_speed = 1000.0 / duration_ms as f32;
        }
    }

    fn on_banner(&mut self, text: &str) {
        self.state.banner_text = Some(text.to_string());
        self.state.banner_remaining_secs = 4.0;
    }

    fn on_chapter_title(&mut self, title: &str) {
        self.state.chapter_title = Some(title.to_string());
        self.state.banner_text = Some(title.to_string());
        self.state.banner_remaining_secs = 3.0;
    }

    fn on_screen_fade(
        &mut self,
        color_idx: i32,
        alpha_from: i32,
        alpha_to: i32,
        duration_ms: u32,
        mode: i32,
        is_flash: bool,
    ) {
        self.state.screen_overlay.apply(
            color_idx,
            alpha_from,
            alpha_to,
            duration_ms,
            mode,
            is_flash,
        );
        // Mode 1..=6 on OP 202 drives GPU wipe / iris / curtain transition against fade color
        if !is_flash && mode > 0 && duration_ms > 0 {
            let kind = TransitionKind::from_script_mode(mode);
            self.state
                .scene_transition
                .start(kind, duration_ms, true, decode_fade_rgb(color_idx));
        }
    }

    fn on_layer_image(&mut self, cmd: &LayerImageCmd) {
        if cmd.image_id < 0 {
            self.state.layers.remove(&cmd.layer);
            self.sync_oreimo_flashback_filter(0);
            return;
        }
        match self
            .assets
            .resolve_layer_gim(&mut self.vfs, cmd.layer, cmd.image_id)
        {
            Ok(asset) => {
                if asset.is_none() {
                    self.missing(
                        Category::Asset,
                        format!("Layer {:?} image {} not found", cmd.layer, cmd.image_id),
                    );
                }
                if let Some(ref resolved) = asset {
                    if self.generation == EngineGeneration::Gen2_0c {
                        match cmd.layer {
                            LayerSlot::Background
                            | LayerSlot::BackgroundOverlay
                            | LayerSlot::BackgroundSub
                            | LayerSlot::EventCg => {
                                self.state.stats.bg_resolved += 1;
                                if cmd.layer == LayerSlot::Background {
                                    self.update_location_from_bg_path(&resolved.path);
                                }
                            }
                            LayerSlot::EventCgDiff | LayerSlot::CutIn | LayerSlot::CutInAlt => {
                                self.state.stats.cg_resolved += 1;
                                let cg_key =
                                    format!("{}:{}", format_disc_id(&self.disc_id), cmd.image_id);
                                self.state.unlocked_cgs.insert(cg_key);
                            }
                            LayerSlot::EffectOverlay | LayerSlot::Auxiliary(_) => {
                                self.state.stats.effect_resolved += 1
                            }
                        }
                    } else if matches!(
                        self.generation,
                        EngineGeneration::Gen2_0 | EngineGeneration::Gen2_1
                    ) {
                        match cmd.layer {
                            LayerSlot::Background
                            | LayerSlot::BackgroundOverlay
                            | LayerSlot::BackgroundSub
                            | LayerSlot::EventCg
                            | LayerSlot::EventCgDiff => {
                                self.state.stats.bg_resolved += 1;
                                if cmd.layer == LayerSlot::Background {
                                    self.update_location_from_bg_path(&resolved.path);
                                }
                            }
                            LayerSlot::CutIn | LayerSlot::CutInAlt => {
                                self.state.stats.cg_resolved += 1;
                                let cg_key =
                                    format!("{}:{}", format_disc_id(&self.disc_id), cmd.image_id);
                                self.state.unlocked_cgs.insert(cg_key);
                            }
                            LayerSlot::EffectOverlay | LayerSlot::Auxiliary(_) => {
                                self.state.stats.effect_resolved += 1
                            }
                        }
                    } else {
                        match cmd.layer {
                            LayerSlot::Background
                            | LayerSlot::BackgroundOverlay
                            | LayerSlot::BackgroundSub => {
                                self.state.stats.bg_resolved += 1;
                                if cmd.layer == LayerSlot::Background {
                                    self.update_location_from_bg_path(&resolved.path);
                                }
                            }
                            LayerSlot::EventCg | LayerSlot::EventCgDiff => {
                                self.state.stats.cg_resolved += 1;
                                let cg_key =
                                    format!("{}:{}", format_disc_id(&self.disc_id), cmd.image_id);
                                self.state.unlocked_cgs.insert(cg_key);
                            }
                            LayerSlot::CutIn | LayerSlot::CutInAlt => {
                                self.state.stats.cutin_resolved += 1
                            }
                            LayerSlot::EffectOverlay | LayerSlot::Auxiliary(_) => {
                                self.state.stats.effect_resolved += 1
                            }
                        }
                    }
                }
                let active_to_color =
                    self.state.scene_transition.is_active() && self.state.scene_transition.to_color;
                if !active_to_color
                    && matches!(
                        cmd.layer,
                        LayerSlot::Background | LayerSlot::EventCg | LayerSlot::EventCgDiff
                    )
                    && cmd.duration_ms > 0
                {
                    let kind = TransitionKind::from_script_mode(cmd.mode);
                    self.state.scene_transition.start(
                        kind,
                        cmd.duration_ms,
                        false,
                        [0.0, 0.0, 0.0],
                    );
                }
                let layer_state = VisualLayerState::from_cmd(cmd, asset);
                self.state.layers.insert(cmd.layer, layer_state);
                self.sync_oreimo_flashback_filter(cmd.duration_ms);
            }
            Err(err) => {
                self.resolution_error(
                    Category::Asset,
                    format!("layer {:?} img={}: {err}", cmd.layer, cmd.image_id),
                );
            }
        }
    }

    fn on_camera_effect(&mut self, opcode: u16, _mnemonic: &str, words: &[u32]) {
        self.state.camera.apply_effect(opcode, words);
        match opcode {
            402 => {
                // SCREEN_EFFECT_STOP resets active color-grading filters smoothly
                self.state.color_grading.clear(200);
            }
            403..=405 => {
                // Screen color-grading filter opcodes (0=off, 1=sepia, 2=monochrome, 3=tint)
                let mode = words.first().copied().unwrap_or(0);
                let color_word = words.get(1).copied().unwrap_or(0) as i32;
                let strength_raw = words.get(2).copied().unwrap_or(255);
                let strength = if strength_raw == 0 {
                    1.0
                } else {
                    (strength_raw.min(255) as f32) / 255.0
                };
                let dur_ms = words.get(3).copied().unwrap_or(250).min(5000);
                match mode {
                    0 => self.state.color_grading.clear(dur_ms),
                    1 => self.state.color_grading.set(
                        ColorFilterKind::Sepia,
                        strength,
                        [1.0, 0.9, 0.78],
                        dur_ms,
                    ),
                    2 => self.state.color_grading.set(
                        ColorFilterKind::Monochrome,
                        strength,
                        [1.0, 1.0, 1.0],
                        dur_ms,
                    ),
                    _ => {
                        let tint = if color_word > 1 {
                            decode_fade_rgb(color_word)
                        } else {
                            // Warm sunset/dream default tint
                            [1.05, 0.86, 0.74]
                        };
                        self.state
                            .color_grading
                            .set(ColorFilterKind::Tint, strength, tint, dur_ms);
                    }
                }
            }
            406 => {
                self.state.color_grading.vignette_strength =
                    (self.state.camera.blur_strength * 0.45).clamp(0.0, 1.0);
            }
            _ => {}
        }
    }

    fn on_portrait(&mut self, op: &PortraitOp) {
        match op {
            PortraitOp::Show {
                slot,
                alpha_from,
                alpha_to,
                duration_ms,
                ..
            } => {
                let p = self.ensure_portrait_loaded(*slot);
                p.show(*alpha_from, *alpha_to, *duration_ms);
            }
            PortraitOp::Position { slot, x, y } => {
                let p = self.ensure_portrait_loaded(*slot);
                p.set_position(f32::from(*x), f32::from(*y));
            }
            PortraitOp::Move {
                slot,
                x,
                y,
                duration_ms,
            } => {
                let p = self.ensure_portrait_loaded(*slot);
                p.move_to(f32::from(*x), f32::from(*y), *duration_ms);
            }
            PortraitOp::Scale { slot, scale_pct } => {
                let p = self.ensure_portrait_loaded(*slot);
                p.set_scale_pct(*scale_pct);
            }
            PortraitOp::Expression {
                slot,
                expression_id,
            } => {
                let p = self.ensure_portrait_loaded(*slot);
                p.set_expression(&expression_id.to_string());
            }
            PortraitOp::Pose { slot, pose_id } => {
                let p = self.ensure_portrait_loaded(*slot);
                p.pose_id = *pose_id;
            }
            PortraitOp::Hide { slot } => {
                if let Some(p) = self.state.portraits.get_mut(slot) {
                    p.hide();
                }
            }
            PortraitOp::FadeOut {
                slot, duration_ms, ..
            } => {
                if let Some(p) = self.state.portraits.get_mut(slot) {
                    p.fade_out(*duration_ms);
                }
            }
            PortraitOp::Tint { r, g, b } => {
                self.state.portrait_tint = [
                    (f32::from(*r) / 255.0).clamp(0.0, 2.0),
                    (f32::from(*g) / 255.0).clamp(0.0, 2.0),
                    (f32::from(*b) / 255.0).clamp(0.0, 2.0),
                ];
            }
            PortraitOp::Live2d {
                subcmd,
                slot,
                args_u32,
                args_f32,
            } => {
                self.handle_live2d_command(*subcmd, *slot, args_u32, args_f32);
            }
            PortraitOp::MotionPortrait {
                opcode, operands, ..
            } => {
                self.handle_motionportrait_command(*opcode, operands);
            }
            PortraitOp::Sync { .. } => {}
        }
    }

    fn on_play_bgm(&mut self, channel: u8, track_id: u32, volume_pct: u32) {
        let volume = (volume_pct as f32 / 100.0).clamp(0.0, 1.5);
        // Verified empirically on Gen 1.1 (*Toradora! Portable!*, ULJS-00186):
        // `bgm.afs` has 17 tracks (`OP 600` IDs 0..=16), while all 22 `OP 602`
        // (`channel == 1`) IDs (25..=195) are valid ADX ambient loops inside `se.afs` (197 entries).
        if self.generation == EngineGeneration::Gen1_1 && channel == 1 {
            self.on_play_se(track_id, volume_pct);
            if let Some(label) = self.state.last_se_label.clone() {
                if let Some(slot) = self.state.active_bgm_label.get_mut(1) {
                    *slot = Some(label);
                }
            }
            return;
        }
        if self.verify_audio_headers {
            match self.assets.inspect_bgm_header(&self.vfs, channel, track_id) {
                Ok(Some(hdr)) => {
                    self.state.stats.bgm_headers_ok += 1;
                    if let Some(slot) = self.state.active_bgm_label.get_mut(usize::from(channel)) {
                        *slot = Some(hdr.track_label);
                    }
                }
                Ok(None) => self.missing(
                    Category::Audio,
                    format!("BGM channel {channel} track {track_id} not found"),
                ),
                Err(err) => {
                    self.resolution_error(
                        Category::Audio,
                        format!("BGM ch={channel} track={track_id}: {err}"),
                    );
                }
            }
        } else if let Some(slot) = self.state.active_bgm_label.get_mut(usize::from(channel)) {
            *slot = Some(format!("BGM #{track_id}"));
        }
        let bgm_key = format!("{}:{track_id}", format_disc_id(&self.disc_id));
        self.state.unlocked_bgms.insert(bgm_key);
        self.state.audio_cues.push(AudioCue::PlayBgm {
            channel,
            track_id,
            volume,
            fade_ms: 0,
        });
    }

    fn on_stop_bgm(&mut self, channel: u8, fade_ms: u32) {
        if let Some(slot) = self.state.active_bgm_label.get_mut(usize::from(channel)) {
            *slot = None;
        }
        self.state
            .audio_cues
            .push(AudioCue::StopBgm { channel, fade_ms });
    }

    fn on_play_se(&mut self, se_id: u32, volume_pct: u32) {
        let volume = (volume_pct as f32 / 100.0).clamp(0.0, 1.5);
        if self.verify_audio_headers {
            let se_list = self.tables.se_list.as_ref();
            let result = if self.generation == EngineGeneration::Gen3_0 {
                let stem = self.current_script_stem.as_deref();
                self.assets
                    .inspect_gen3_se_header(&mut self.vfs, stem, se_id, se_list)
            } else {
                self.assets.inspect_se_header(&mut self.vfs, se_id, se_list)
            };
            match result {
                Ok(Some(hdr)) => {
                    self.state.stats.se_headers_ok += 1;
                    self.state.last_se_label = Some(hdr.track_label);
                }
                Ok(None) => self.missing(Category::Audio, format!("SE {se_id} not found")),
                Err(err) => {
                    self.resolution_error(Category::Audio, format!("SE id={se_id}: {err}"));
                }
            }
        } else {
            let label = self
                .tables
                .se_list
                .as_ref()
                .and_then(|s| s.entries.get(se_id as usize))
                .cloned()
                .unwrap_or_else(|| format!("SE #{se_id}"));
            self.state.last_se_label = Some(label);
        }
        self.state
            .audio_cues
            .push(AudioCue::PlaySe { se_id, volume });
    }

    fn on_stop_se(&mut self, fade_ms: u32) {
        self.state.audio_cues.push(AudioCue::StopSe { fade_ms });
    }

    fn on_play_movie(&mut self, filename: &str, skippable: bool) {
        self.state.movie = Some(MovieHandoff {
            filename: filename.to_string(),
            skippable,
        });
    }

    fn on_bg_preload(&mut self, bg_id_a: i32, bg_id_b: i32) {
        self.state.haganai.preloaded_bgs = [bg_id_a, bg_id_b];
    }

    fn on_dual_bg_effect(
        &mut self,
        _mode_a: i32,
        _mode_b: i32,
        _mode_c: i32,
        id_a: i32,
        id_b: i32,
    ) {
        self.state.haganai.last_dual_bg_ids = [id_a, id_b];
    }

    fn on_layer_fx_229(&mut self, mode: i32, duration_ms: u32) {
        self.state.haganai.last_layer_fx_229 = Some((mode, duration_ms));
    }

    fn on_keyword_unlock(&mut self, keyword_id: u32) {
        let (symbol, display_name) = self
            .tables
            .vl_flags
            .as_ref()
            .and_then(|vl| {
                vl.entries
                    .iter()
                    .find(|e| !e.is_global && e.var_id == keyword_id)
            })
            .map(|e| {
                let disp = e
                    .comment
                    .clone()
                    .filter(|c| !c.trim().is_empty())
                    .unwrap_or_else(|| e.name.clone());
                (e.name.clone(), disp)
            })
            .unwrap_or_else(|| {
                (
                    format!("VL_KEYWORD_{keyword_id}"),
                    format!("Keyword #{keyword_id}"),
                )
            });

        if !self
            .state
            .haganai
            .unlocked_keywords
            .iter()
            .any(|k| k.keyword_id == keyword_id)
        {
            self.state
                .haganai
                .unlocked_keywords
                .push(HaganaiKeywordRecord {
                    keyword_id,
                    symbol: symbol.clone(),
                    display_name: display_name.clone(),
                });
        }
        self.state.keyword_toast = Some(HaganaiKeywordToast {
            keyword_id,
            symbol,
            display_name,
            remaining_secs: 3.5,
        });
    }

    fn on_aaa_command(&mut self, opcode: u16, _mnemonic: &str, operands: &ObjOperands) {
        self.state.haganai.aaa_active = true;
        match (opcode, operands) {
            // OP 1007: bind AAA slot -> character_id
            (1007, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let char_id = vals.get(1).copied().unwrap_or(0).max(0) as u32;
                let entry = self
                    .state
                    .haganai
                    .aaa_slots
                    .entry(slot)
                    .or_insert_with(|| default_aaa_slot(slot, char_id));
                entry.character_id = char_id;
                entry.visible = true;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.character_id = char_id;
                    actor.set_visible(true);
                }
            }
            // OP 1008: hide AAA slot
            (1008, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                if let Some(entry) = self.state.haganai.aaa_slots.get_mut(&slot) {
                    entry.visible = false;
                }
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_visible(false);
                }
            }
            // OP 1011: AAA slot alpha fade
            (1011, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let alpha = (vals.get(1).copied().unwrap_or(255).clamp(0, 255) as f32) / 255.0;
                if let Some(entry) = self.state.haganai.aaa_slots.get_mut(&slot) {
                    entry.alpha = alpha;
                    entry.visible = alpha > 0.001;
                }
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.tint[3] = alpha;
                    actor.set_visible(alpha > 0.001);
                }
            }
            // OP 1014: AAA model/texture pack preset (slot, base_model_id, tex_ids...)
            (
                1014,
                ObjOperands::HaganaiAaaExprPreset {
                    slot,
                    base_expr,
                    expr_ids,
                },
            ) => {
                let char_id = self
                    .state
                    .haganai
                    .aaa_slots
                    .get(slot)
                    .map(|s| s.character_id)
                    .unwrap_or(*slot);
                let _ = (base_expr, expr_ids);
                self.state
                    .haganai
                    .aaa_slots
                    .entry(*slot)
                    .or_insert_with(|| default_aaa_slot(*slot, char_id));
            }
            // OP 1015: AAA lip-sync / character binding
            (1015, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let char_id = vals.get(1).copied().unwrap_or(0).max(0) as u32;
                let entry = self
                    .state
                    .haganai
                    .aaa_slots
                    .entry(slot)
                    .or_insert_with(|| default_aaa_slot(slot, char_id));
                entry.character_id = char_id;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.character_id = char_id;
                }
            }
            // OP 1016: AAA slot position offset
            (1016, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let px = vals.get(1).copied().unwrap_or(0);
                let py = vals.get(2).copied().unwrap_or(0);
                let entry = self
                    .state
                    .haganai
                    .aaa_slots
                    .entry(slot)
                    .or_insert_with(|| default_aaa_slot(slot, slot));
                entry.pos_x = px;
                entry.pos_y = py;
            }
            // OP 1017: AAA slot idle motion
            (1017, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let motion_id = vals.get(1).copied().unwrap_or(0).max(0) as usize;
                let entry = self
                    .state
                    .haganai
                    .aaa_slots
                    .entry(slot)
                    .or_insert_with(|| default_aaa_slot(slot, slot));
                entry.idle_motion_id = Some(motion_id as u32);
                let result = self.assets.resolve_live2d_motion(&mut self.vfs, motion_id);
                if let Some((_p, clip)) = self.resolved(
                    Category::Portrait,
                    format_args!("Live2D motion #{motion_id}"),
                    result,
                ) {
                    if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                        actor.set_idle_motion_clip(motion_id, clip);
                    }
                }
            }
            // OP 1019: AAA slot scale (f32 bits in words 1 & 2)
            (1019, ObjOperands::MixedWords { words }) => {
                let slot = words.first().copied().unwrap_or(0);
                let sx = words.get(1).map(|&w| f32::from_bits(w)).unwrap_or(1.0);
                let sy = words.get(2).map(|&w| f32::from_bits(w)).unwrap_or(sx);
                let entry = self
                    .state
                    .haganai
                    .aaa_slots
                    .entry(slot)
                    .or_insert_with(|| default_aaa_slot(slot, slot));
                if sx.is_finite() && sy.is_finite() && sx > 0.0 && sy > 0.0 {
                    entry.scale_x = sx;
                    entry.scale_y = sy;
                }
            }
            // OP 1026: AAA timed motion cue
            (1026, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let motion_id = vals.get(1).copied().unwrap_or(0).max(0) as usize;
                let result = self.assets.resolve_live2d_motion(&mut self.vfs, motion_id);
                if let Some((path, clip)) = self.resolved(
                    Category::Portrait,
                    format_args!("Live2D motion #{motion_id}"),
                    result,
                ) {
                    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                    if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                        actor.play_motion_clip(motion_id, name, clip, false);
                    }
                }
            }
            // OP 1027: AAA timed expression cue
            (1027, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let expr_id = vals.get(1).copied().unwrap_or(0).max(0) as u32;
                if let Some(entry) = self.state.haganai.aaa_slots.get_mut(&slot) {
                    entry.expr_id = Some(expr_id);
                }
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_expression_id(expr_id, 1.0);
                }
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_aaa_dialogue(
        &mut self,
        script_id: usize,
        insn_index: usize,
        voice_id: u32,
        speaker_id: i32,
        line: &DialogueLine,
        pos_x: u32,
        pos_y: u32,
        scale: f32,
        duration_ms: u32,
        fade_ms: u32,
    ) {
        self.state.haganai.aaa_active = true;
        let speaker_name = if speaker_id >= 0 {
            haganai_speaker_name(speaker_id as i16).map(str::to_string)
        } else {
            None
        };
        let dur = duration_ms.max(800);
        let bubble = HaganaiAaaBubbleState {
            voice_id,
            speaker_id,
            speaker_name: speaker_name.clone(),
            text: line.plain_text(),
            pos_x,
            pos_y,
            scale: if scale.is_finite() && scale > 0.05 {
                scale
            } else {
                1.0
            },
            remaining_ms: dur as f32,
            duration_ms: dur,
            fade_ms,
            bubble_slot: self.state.haganai.aaa_bubbles.len() as u32,
            bubble_style: 0,
        };
        // Keep floating bubbles bounded (max 4 concurrent)
        if self.state.haganai.aaa_bubbles.len() >= 4 {
            self.state.haganai.aaa_bubbles.remove(0);
        }
        self.state.haganai.aaa_bubbles.push(bubble);

        // Record in backlog and trigger voice cue
        self.state.backlog.push_back(BacklogEntry {
            script_id,
            insn_index,
            speaker: speaker_name,
            line: line.clone(),
            voice_id: voice_id as i16,
            voice_name: None,
            voice_volume: 1.0,
        });
        while self.state.backlog.len() > MAX_BACKLOG_ENTRIES {
            self.state.backlog.pop_front();
        }
        if voice_id > 0 {
            self.state.audio_cues.push(AudioCue::PlayVoice {
                voice_id,
                script_id,
                insn_index,
                lip_sync: None,
            });
        }
    }

    fn on_flowmap_node(&mut self, node_id: u32) {
        self.state.haganai.current_flowmap_node = Some(node_id);
        self.state.haganai.visited_flowmap_nodes.insert(node_id);
        self.state
            .visited_flowchart_nodes
            .insert(format!("HAGANAI_NODE_{node_id:03}"));
    }

    fn on_haganai_mode(&mut self, enable: bool, mode_id: u32) {
        self.state.haganai.active_mode_enabled = enable;
        self.state.haganai.active_mode_id = Some(mode_id);
        if !enable && mode_id == 3 {
            self.state.haganai.aaa_active = false;
            self.state.haganai.aaa_bubbles.clear();
        }
    }

    fn on_tomo_rank_check(&mut self) -> Option<i32> {
        let rank = self.state.haganai.compute_tomo_rank();
        self.state.haganai.last_tomo_rank = Some(rank);
        Some(rank)
    }

    fn on_layer_group(&mut self, begin: bool, group_id: i32) -> bool {
        if begin {
            self.state.ookami.layer_group_stack.push(group_id);
        } else if let Some(pos) = self
            .state
            .ookami
            .layer_group_stack
            .iter()
            .rposition(|&id| id == group_id)
        {
            self.state.ookami.layer_group_stack.remove(pos);
        }
        true
    }

    fn on_actpedia_unlock(&mut self, ap_id: u32, update_level: u32, message: &str) {
        self.state
            .ookami
            .actpedia_unlocked
            .insert(ap_id, update_level);
        if !message.trim().is_empty() {
            let msg = message.replace('_', " ");
            self.state.ookami.actpedia_toast = Some(msg.clone());
            self.state.banner_text = Some(msg);
            self.state.banner_remaining_secs = 2.6;
        }
    }

    fn on_manpu(&mut self, manpu_id: i32, slot: i32, ox: i32, oy: i32, flag: i32) {
        if manpu_id < 0 || flag == 0 {
            self.state.henneko.manpu_id = None;
        } else {
            self.state.henneko.manpu_id = Some(manpu_id);
            self.state.henneko.manpu_slot = slot;
            self.state.henneko.manpu_ox = ox;
            self.state.henneko.manpu_oy = oy;
        }
    }

    fn on_daihinmin(&mut self, opcode: u16, match_id: i32, _next_script_id: Option<i32>) {
        if opcode == 1004 {
            self.state.henneko.daihinmin_match_id = Some(match_id);
            self.state.banner_text = Some(format!("大富豪 Match #{match_id}"));
            self.state.banner_remaining_secs = 2.0;
        } else if opcode == 1005 {
            self.state.henneko.daihinmin_match_id = None;
        }
    }

    fn on_speaker_name(&mut self, name: &str) {
        let trimmed = name.trim();
        self.state.anohana.current_speaker_name =
            (!trimmed.is_empty()).then(|| trimmed.to_string());
    }

    fn on_play_voice_by_name(&mut self, name: &str) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            self.pending_loose_voice_name = Some(trimmed.to_string());
            self.state.audio_cues.push(AudioCue::PlayNamedVoice {
                path: trimmed.to_string(),
                lip_sync: None,
            });
        }
    }

    fn on_play_bgm_by_name(&mut self, name: &str, fade_ms: u32) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            self.state.active_bgm_label[0] = Some(trimmed.to_string());
            let bgm_key = format!("{}:{trimmed}", format_disc_id(&self.disc_id));
            self.state.unlocked_bgms.insert(bgm_key);
            self.state.audio_cues.push(AudioCue::PlayNamedBgm {
                path: trimmed.to_string(),
                volume: 0.85,
                fade_ms,
            });
        }
    }

    fn on_play_se_by_name(&mut self, name: &str) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            self.state.last_se_label = Some(trimmed.to_string());
            self.state.audio_cues.push(AudioCue::PlayNamedSe {
                path: trimmed.to_string(),
                volume: 0.90,
            });
        }
    }

    fn on_load_bg_by_name(&mut self, name: &str, _sub: u16) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let result = match self.generation {
            EngineGeneration::CpkAno => self.assets.resolve_ano_psp_tex(&mut self.vfs, trimmed),
            EngineGeneration::CpkSsb => self.assets.resolve_toaru_gim(&mut self.vfs, trimmed),
            _ => self.assets.resolve_loose_gim(&mut self.vfs, trimmed),
        };
        let resolved = self.resolved(Category::Asset, format_args!("BG {trimmed}"), result);
        if let Some(asset) = resolved {
            self.state.stats.bg_resolved += 1;
            let cg_stem = trimmed
                .rsplit('/')
                .next()
                .unwrap_or(trimmed)
                .to_ascii_lowercase();
            if cg_stem.starts_with("eve") || cg_stem.starts_with("cg") {
                self.state
                    .unlocked_cgs
                    .insert(format!("{}:{cg_stem}", format_disc_id(&self.disc_id)));
                self.state.stats.cg_resolved += 1;
            }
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
        }
    }

    fn on_load_sprite_by_name(&mut self, slot: u16, name: &str) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            if slot == u16::MAX {
                match self.generation {
                    EngineGeneration::CpkAno => {
                        self.state.portraits.clear();
                        self.state.anohana.active_sprite_slots.clear();
                    }
                    EngineGeneration::CpkSsb => {
                        self.state.portraits.clear();
                        self.state.live2d_portraits.clear();
                        self.state.toaru.active_actors.clear();
                    }
                    _ => {}
                }
            }
            return;
        }
        match self.generation {
            EngineGeneration::CpkAno => {
                self.state
                    .anohana
                    .active_sprite_slots
                    .insert(slot, trimmed.to_string());
                if trimmed.to_ascii_lowercase().ends_with(".gmo") {
                    let model = self.assets.load_ano_gmo(&mut self.vfs, trimmed);
                    self.resolved(Category::Portrait, format_args!("Gmo {trimmed}"), model);
                    return;
                }
                let result = self.assets.resolve_ano_psp_portrait(
                    &mut self.vfs,
                    trimmed,
                    self.tables.ano_uv_table.as_ref(),
                );
                if let Some(asset) = self.resolved(
                    Category::Portrait,
                    format_args!("Sprite {trimmed} slot {slot}"),
                    result,
                ) {
                    self.state.stats.portrait_resolved += 1;
                    let p = self
                        .state
                        .portraits
                        .entry(slot)
                        .or_insert_with(|| StaticSpritePortrait::new(slot));
                    p.set_asset_with_layout(asset.path, asset.layers, asset.layout);
                    p.logical_size = asset.logical_size;
                    // `(0x00, 0xFE)` preloads the sprite slot; `(0x00, 0xE7 sub=5)` displays it.
                }
            }
            EngineGeneration::CpkSsb => {
                self.state
                    .toaru
                    .active_actors
                    .insert(slot, trimmed.to_string());
                if trimmed.to_ascii_lowercase().ends_with(".lbd") {
                    let result = self.assets.resolve_toaru_lbd(&mut self.vfs, trimmed);
                    if let Some(lbd) = self.resolved(
                        Category::Portrait,
                        format_args!("Live2D .lbd {trimmed} slot {slot}"),
                        result,
                    ) {
                        if let Ok(moc) = lbd.parse_moc() {
                            let mut textures = Vec::new();
                            let mut tex_ids = Vec::new();
                            let mut tex_paths = Vec::new();
                            for (i, gim_bytes) in lbd.gim_atlases().iter().enumerate() {
                                if let Ok(gim) = ogw_gfx::decode_gim(gim_bytes) {
                                    tex_ids.push(i);
                                    tex_paths.push(format!("{trimmed}#tex{i}"));
                                    textures.push(Arc::new(gim));
                                }
                            }
                            if !textures.is_empty() {
                                let mut actor = Live2dPortraitActor::new(
                                    u32::from(slot),
                                    0,
                                    format!("DATA.cpk/{trimmed}"),
                                    Arc::new(moc),
                                    tex_ids,
                                    tex_paths,
                                    textures,
                                );
                                apply_lbd_bundle_metadata(&mut actor, &lbd);
                                actor.visible = true;
                                self.state.live2d_portraits.insert(u32::from(slot), actor);
                                self.state.stats.live2d_models_loaded += 1;
                                self.state.stats.portrait_resolved += 1;
                            }
                        }
                    }
                    return;
                }
                if trimmed.to_ascii_lowercase().ends_with(".sup") {
                    let result = self
                        .assets
                        .resolve_toaru_sup_portrait(&mut self.vfs, trimmed);
                    if let Some(asset) = self.resolved(
                        Category::Portrait,
                        format_args!("Sup {trimmed} slot {slot}"),
                        result,
                    ) {
                        self.state.stats.portrait_resolved += 1;
                        let p = self
                            .state
                            .portraits
                            .entry(slot)
                            .or_insert_with(|| StaticSpritePortrait::new(slot));
                        p.set_asset_with_layout(asset.path, asset.layers, asset.layout);
                        p.logical_size = asset.logical_size;
                        p.show(255, 255, 0);
                    }
                    return;
                }
                let result = self.assets.resolve_toaru_gim(&mut self.vfs, trimmed);
                if let Some(asset) = self.resolved(
                    Category::Portrait,
                    format_args!("Sprite {trimmed} slot {slot}"),
                    result,
                ) {
                    self.state.stats.portrait_resolved += 1;
                    let p = self
                        .state
                        .portraits
                        .entry(slot)
                        .or_insert_with(|| StaticSpritePortrait::new(slot));
                    p.set_asset(asset.path, asset.layers);
                    p.show(255, 255, 0);
                }
            }
            _ => {}
        }
    }

    fn on_keyword_unlock_raw(&mut self, raw: &[u8]) {
        if raw.len() >= 2 {
            let kw_id = u16::from_le_bytes([raw[0], raw[1]]) as u32;
            self.state.anohana.unlocked_keywords.insert(kw_id);
            let title = self
                .tables
                .ano_key_table
                .as_ref()
                .and_then(|t| t.titles.get(kw_id as usize).cloned())
                .unwrap_or_else(|| format!("Keyword #{kw_id}"));
            self.state.banner_text = Some(format!("今日の思い出: {title}"));
            self.state.banner_remaining_secs = 2.6;
        }
    }

    fn on_gen3_event(&mut self, event: &Gen3Event) {
        self.handle_gen3_event(event);
    }

    fn on_game_command(&mut self, opcode: u16, mnemonic: &str, operands: &ObjOperands) {
        self.dispatch_game_command(opcode, mnemonic, operands);
    }

    fn dispatch_game_command(
        &mut self,
        opcode: u16,
        _mnemonic: &str,
        operands: &ObjOperands,
    ) -> bool {
        // --- Gen 1.0 (*Suzumiya Haruhi no Yakusoku*) loose-asset & S.O.S. commands ---
        if self.generation == EngineGeneration::Gen1_0 {
            return self.handle_gen10_game_command(opcode, operands);
        }
        // --- Gen 2.0b (*Suzumiya Haruhi no Tsuisou*) S.O.S. II & Phase-Jump commands ---
        if self.generation == EngineGeneration::Gen2_0b
            && self.handle_gen20b_game_command(opcode, operands)
        {
            return true;
        }
        // --- CpkAno (*Anohana*) sprite, window, layer-toggle, and time-of-day commands ---
        if self.generation == EngineGeneration::CpkAno
            && self.handle_cpk_ano_game_command(opcode, operands)
        {
            return true;
        }
        // --- CpkSsb (*Toaru Ensemble*) .SUP portrait & Live2D .lbd commands ---
        if self.generation == EngineGeneration::CpkSsb
            && self.handle_cpk_ssb_game_command(opcode, operands)
        {
            return true;
        }
        match (opcode, operands) {
            // OP 712: SLOT_MASK — Toradora multi-speaker lip-sync mask `[1, slotA, slotB, ...]`
            // or `[0, -1, ...]` to clear; also supports explicit place_id display when `mode == 2`.
            (712, ObjOperands::FixedI16(vals)) => {
                let mode = vals.first().copied().unwrap_or(0);
                if mode == 0 {
                    self.state.active_speaker_slots.clear();
                } else if mode == 1 {
                    self.state.active_speaker_slots = vals
                        .iter()
                        .skip(1)
                        .copied()
                        .filter(|&s| s >= 0)
                        .map(|s| s as u16)
                        .collect();
                } else if mode == 2 {
                    if let Some(&place_idx) = vals.get(1) {
                        self.set_location_by_place_index(i32::from(place_idx));
                    }
                }
            }
            // OP 713: PLACE_DISPLAY — explicit `placename.txt.gz` location index (`< 0` clears).
            (713, ObjOperands::FixedI32(vals)) => {
                let place_idx = vals.first().copied().unwrap_or(-1);
                self.set_location_by_place_index(place_idx);
            }
            // OP 516: CHARA_MODE_516 — Gen 2.2 (*Henneko*) Stony Cat accessory toggle `[slot, 0, enable, 0, acc_id, 0]`.
            (516, ObjOperands::FixedI16(vals)) if self.generation == EngineGeneration::Gen2_2 => {
                let slot = vals.first().copied().unwrap_or(0);
                let enable = vals.get(2).copied().unwrap_or(0) != 0;
                let acc_id = vals.get(4).copied().unwrap_or(0);
                let key = format!("slot{slot}_acc{acc_id}");
                if enable {
                    if !self.state.henneko.active_accessories.contains(&key) {
                        self.state.henneko.active_accessories.push(key);
                    }
                } else {
                    self.state.henneko.active_accessories.retain(|k| k != &key);
                }
            }
            // OP 708: ALT_SCENE_MARK — Gen 1.1b alternate-branch/variant scene marker.
            (708, _) if self.generation == EngineGeneration::Gen1_1b => {
                self.state.ookami.alt_scene = true;
            }
            // OP 900: FLOW_LINK — Toradora flowchart edge visited.
            (900, ObjOperands::DualStringTag { first, second, .. }) => {
                if !first.trim().is_empty() {
                    self.state
                        .visited_flowchart_nodes
                        .insert(first.trim().to_string());
                }
                if !second.trim().is_empty() {
                    self.state
                        .visited_flowchart_nodes
                        .insert(second.trim().to_string());
                }
            }
            // OP 900: FLOW_LINK — Gen 2.2 (*Henneko*) numeric flowchart checkpoint `[group, node]`.
            (900, ObjOperands::FixedI32(vals)) if self.generation == EngineGeneration::Gen2_2 => {
                let group = vals.first().copied().unwrap_or(0);
                let node = vals.get(1).copied().unwrap_or(-1);
                let key = if node >= 0 {
                    format!("HENNEKO_FLOW_{group}_{node}")
                } else {
                    format!("HENNEKO_FLOW_{group}")
                };
                self.state.visited_flowchart_nodes.insert(key);
            }
            // OP 901: FLOW_NODE — Toradora flowchart node reached.
            (901, ObjOperands::SingleString { text, .. }) => {
                if !text.trim().is_empty() {
                    self.state
                        .visited_flowchart_nodes
                        .insert(text.trim().to_string());
                }
            }
            // OP 902: FLOW_REQ — Toradora flowchart requirement checkpoint reached.
            (902, ObjOperands::SingleString { text, .. }) => {
                let t = text.trim();
                if let Some(stripped) = t.strip_prefix("RQ_") {
                    if !stripped.is_empty() {
                        self.state
                            .visited_flowchart_nodes
                            .insert(stripped.to_string());
                    }
                }
            }
            // OP 904: ITEM_EVENT — Toradora item acquisition (`D_ITM_NNN` -> `ItemList.csv.gz`).
            (904, ObjOperands::SingleString { text, .. }) => {
                self.record_toradora_item_event(text);
            }
            // OP 1000: SYS_TRANSITION — Gen 2.x UI/cut-in transition parameters (word[4] = f32 speed in Oreimo).
            (1000, ObjOperands::MixedWords { words }) => {
                if let Some(&bits) = words.get(4) {
                    let speed = f32::from_bits(bits);
                    if speed.is_finite() && speed > 0.0 {
                        self.state.sys_transition_speed = speed;
                    }
                }
                self.state.last_sys_transition = Some(words.clone());
            }
            (1000, ObjOperands::FixedI32(vals)) => {
                self.state.last_sys_transition = Some(vals.iter().map(|&v| v as u32).collect());
            }
            // OP 1001: SYS_CLOCK_END — Toradora room-cleaning/search step callback.
            // Signals the runtime to advance `L[125]` through the script's untried search
            // result branches with `L[120] = 1` (clock elapsed) so mandatory-hotspot loops
            // (e.g. `_0010ESS0` PC 230) complete cleanly without spinning.
            (1001, ObjOperands::FixedI32(_)) if self.generation == EngineGeneration::Gen1_1 => {
                self.pending_gen11_clock_end = true;
            }
            // OP 1002: SYS_SAVE_ALLOW — configure save/backlog/skip permission flags.
            (1002, ObjOperands::FixedI32(vals)) => {
                self.state.sys_save_flags = [
                    vals.first().copied().unwrap_or(0),
                    vals.get(1).copied().unwrap_or(1),
                    vals.get(2).copied().unwrap_or(1),
                ];
            }
            // OP 1003: SYS_MODE — Gen 2.0/2.x float transition speed (distinct from Gen 2.2 OP 1003 map select).
            (1003, ObjOperands::MixedWords { words })
                if self.generation != EngineGeneration::Gen2_2 =>
            {
                if let Some(&bits) = words.first() {
                    let speed = f32::from_bits(bits);
                    if speed.is_finite() && speed > 0.0 {
                        self.state.sys_transition_speed = speed;
                    }
                }
            }
            (1003, ObjOperands::FixedI32(vals)) if self.generation != EngineGeneration::Gen2_2 => {
                if let Some(&raw) = vals.first() {
                    let speed = f32::from_bits(raw as u32);
                    if speed.is_finite() && speed > 0.0 {
                        self.state.sys_transition_speed = speed;
                    }
                }
            }
            // OP 1004: SYS_CALENDAR — Toradora calendar date `[period, month, day, ...]`.
            (1004, ObjOperands::FixedI32(vals)) => {
                let period = vals.first().copied().unwrap_or(0).clamp(0, 255) as u8;
                let month = vals.get(1).copied().unwrap_or(0).clamp(0, 12) as u8;
                let day = vals.get(2).copied().unwrap_or(0).clamp(0, 31) as u8;
                if month > 0 && day > 0 {
                    self.state.calendar_date = Some((period, month, day));
                }
            }
            // OP 1005: SYS_ROUTE_FLAG — Toradora route/ending completion flag.
            (1005, ObjOperands::FixedI32(vals)) => {
                if let Some(&flag) = vals.first() {
                    if flag > 0 {
                        self.state
                            .cleared_endings
                            .insert(format!("{}:ROUTE_{flag:03}", format_disc_id(&self.disc_id)));
                    }
                }
            }
            // OP 1007: LIVE2D_INTERACTIVE — Gen 2.2 (*Henneko*) enter/exit Live2D interactive mode.
            (1007, ObjOperands::FixedI32(vals)) if self.generation == EngineGeneration::Gen2_2 => {
                let enable = vals.first().copied().unwrap_or(0) != 0;
                self.state.henneko.live2d_interactive_active = enable;
            }
            // OP 1008: LIVE2D_BRANCH — Gen 2.2 (*Henneko*) marks Live2D interactive branch active.
            (1008, ObjOperands::FixedI32(_)) if self.generation == EngineGeneration::Gen2_2 => {
                self.state.henneko.live2d_interactive_active = true;
            }
            // OP 1010: Henneko event/bonus checkpoint `[checkpoint_id, 0]`.
            (1010, ObjOperands::FixedI32(vals)) if self.generation == EngineGeneration::Gen2_2 => {
                let checkpoint_id = vals.first().copied().unwrap_or(0);
                if checkpoint_id >= 0 {
                    self.state
                        .visited_flowchart_nodes
                        .insert(format!("HENNEKO_CHECKPOINT_{checkpoint_id:02}"));
                }
            }
            // OP 1100: MAP_COMMIT — enters Toradora interactive town-map hub (when `<stem>.csv` exists)
            // or falls back to static town-map pin overlay.
            (1100, _) => {
                if self.generation == EngineGeneration::Gen1_1 {
                    self.pending_toradora_map_commit = true;
                }
                self.state.map_overlay_active = !self.state.map_pins.is_empty();
            }
            // OP 1101: MAP_EVENT_LABEL / MAP_DISABLE_EVENT — suppresses an event inside a Gen 1.1
            // town-map hub CSV, or records a label on other generations.
            (1101, ObjOperands::SingleString { text, .. }) => {
                if self.generation == EngineGeneration::Gen1_1 {
                    if !text.is_empty() {
                        self.toradora_disabled_events.insert(text.clone());
                    }
                } else if !text.is_empty() && !self.state.map_event_labels.contains(text) {
                    self.state.map_event_labels.push(text.clone());
                }
            }
            // OP 1102: MAP_PIN — places a Toradora town map location pin `(name, x, y)` and
            // overrides the initial hub spawn zone/coordinates on Gen 1.1.
            (1102, ObjOperands::MapLocation { name, x, y }) => {
                if self.generation == EngineGeneration::Gen1_1 {
                    self.toradora_spawn_override = Some((name.clone(), *x, *y));
                }
                if !self
                    .state
                    .map_pins
                    .iter()
                    .any(|p| p.name == *name && p.x == *x && p.y == *y)
                {
                    self.state.map_pins.push(TownMapPin {
                        name: name.clone(),
                        x: *x,
                        y: *y,
                    });
                }
                if !name.is_empty() {
                    self.state.location_name = Some(name.clone());
                }
            }
            // OP 1300: OIS_MODE — Oreimo Interactive System active state.
            (1300, ObjOperands::FixedI32(vals)) => {
                let mode = vals.first().copied().unwrap_or(0);
                // Mode 0/2/5 configure active O.I.S. topics/prompts; mode 1/3/99 end O.I.S.
                self.state.ois_active = !matches!(mode, 1 | 3 | 99);
            }
            // OP 1600 (OREIMO_CLUE_UI) & OP 1700 (OREIMO_MAIL_UI): Oreimo document popups.
            (1600 | 1700, ObjOperands::OreimoDocumentUi { subcmd, strings }) => {
                let kind = if opcode == 1700 {
                    OreimoDocumentKind::MailBbs
                } else {
                    OreimoDocumentKind::ClueChat
                };
                match *subcmd {
                    0 => {
                        let popup =
                            self.state
                                .document_popup
                                .get_or_insert_with(|| OreimoDocumentPopup {
                                    kind,
                                    visible: true,
                                    title: None,
                                    author: None,
                                    date: None,
                                    lines: Vec::new(),
                                });
                        popup.kind = kind;
                        popup.visible = true;
                        if kind == OreimoDocumentKind::MailBbs {
                            popup.title = None;
                            popup.author = None;
                            popup.date = None;
                            popup.lines.clear();
                        }
                    }
                    1 => {
                        if let Some(ref mut popup) = self.state.document_popup {
                            popup.visible = false;
                        }
                    }
                    2 => {
                        let popup =
                            self.state
                                .document_popup
                                .get_or_insert_with(|| OreimoDocumentPopup {
                                    kind,
                                    visible: true,
                                    title: None,
                                    author: None,
                                    date: None,
                                    lines: Vec::new(),
                                });
                        popup.kind = kind;
                        popup.visible = true;
                        if kind == OreimoDocumentKind::MailBbs && strings.len() >= 4 {
                            popup.title = Some(strings[0].clone());
                            popup.author = Some(strings[1].clone());
                            popup.date = Some(strings[2].clone());
                            popup.lines = strings[3..]
                                .iter()
                                .flat_map(|s| s.split(['\n', '＿']).map(str::to_string))
                                .collect();
                        } else {
                            for s in strings {
                                if !s.is_empty() {
                                    popup.lines.push(s.clone());
                                }
                            }
                        }
                        if !strings.is_empty() {
                            self.pending_document_yield = true;
                        }
                    }
                    3 => {
                        if let Some(ref mut popup) = self.state.document_popup {
                            popup.lines.clear();
                        }
                    }
                    _ => return false,
                }
            }
            // OP 1800: OREIMO_SYS_MODE — records reached Oreimo flowchart chapter node ID.
            (1800, ObjOperands::FixedI32(vals)) => {
                if let Some(&cid) = vals.first() {
                    if cid >= 0 {
                        self.state
                            .visited_flowchart_nodes
                            .insert(format!("CH_{cid:03}"));
                    }
                }
            }
            // OP 1900: OREIMO2_EXT — Gen 2.1 `[query_id, dst_local_var]` status query
            // (e.g. `_AKYO_0000A` PC 224/225 writes Disc 1/clear status into `L[13]`/`L[14]`).
            (1900, ObjOperands::FixedI32(vals)) if self.generation == EngineGeneration::Gen2_1 => {
                if let Some(&dst_var) = vals.get(1) {
                    if dst_var >= 0 {
                        self.pending_local_writes.push((dst_var as u32, 0));
                    }
                }
            }
            _ => return false,
        }
        true
    }
}

impl SceneHost {
    fn handle_cpk_ssb_game_command(&mut self, opcode: u16, operands: &ObjOperands) -> bool {
        match (opcode, operands) {
            // SYS 74: show/fade-in `.SUP` portrait `(slot, duration_ms)`
            (74, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u16;
                let dur_ms = vals.get(1).copied().unwrap_or(0).max(0) as u32;
                if let Some(p) = self.state.portraits.get_mut(&slot) {
                    let from = if p.visible {
                        (p.alpha * 255.0).round() as u32
                    } else {
                        0
                    };
                    p.show(from, 255, dur_ms);
                }
            }
            // SYS 75: hide/fade-out `.SUP` portrait `(slot, duration_ms)`
            (75, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u16;
                let dur_ms = vals.get(1).copied().unwrap_or(0);
                if let Some(p) = self.state.portraits.get_mut(&slot) {
                    if dur_ms <= 0 {
                        p.hide();
                    } else {
                        p.fade_out(dur_ms as u32);
                    }
                }
            }
            // SYS 78: position `.SUP` portrait `(slot, x, y, duration_ms)`
            (78, ObjOperands::FixedI32(vals)) => {
                if vals.len() >= 3 {
                    let slot = vals[0].max(0) as u16;
                    let x = vals[1] as f32;
                    let y = vals[2] as f32;
                    let dur_ms = vals.get(3).copied().unwrap_or(0).max(0) as u32;
                    if let Some(p) = self.state.portraits.get_mut(&slot) {
                        p.move_to(x, y, dur_ms);
                    }
                }
            }
            // SYS 79: move `.SUP` portrait `(slot, x, y, _, duration_ms)`
            (79, ObjOperands::FixedI32(vals)) => {
                if vals.len() >= 3 {
                    let slot = vals[0].max(0) as u16;
                    let x = vals[1] as f32;
                    let y = vals[2] as f32;
                    let dur_ms = vals.get(4).copied().unwrap_or(0).max(0) as u32;
                    if let Some(p) = self.state.portraits.get_mut(&slot) {
                        p.move_to(x, y, dur_ms);
                    }
                }
            }
            // SYS 122 / 123: Live2D init / show `(slot)`
            (122 | 123, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.visible = true;
                }
            }
            // SYS 124: Live2D position `(slot, x, y, z, duration_ms)`
            // In Toaru's PSP Live2D scripts, `y == -136` centers vertically on the 272px screen.
            (124, ObjOperands::FixedI32(vals)) => {
                if vals.len() >= 3 {
                    let slot = vals[0].max(0) as u32;
                    let x = vals[1] as f32;
                    let y_offset = (vals[2] + 136) as f32;
                    let y = crate::profile::PSP_VIRTUAL_HEIGHT as f32 * 0.32 + y_offset;
                    let dur_ms = vals.get(4).copied().unwrap_or(0).max(0) as u32;
                    if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                        let onscreen =
                            (-240.0..=720.0).contains(&x) && (-240.0..=720.0).contains(&y);
                        if dur_ms == 0 && !onscreen {
                            // Initial offscreen staging (e.g. x=1200) must not render or emit
                            // spurious `offscreen_portrait` diagnostics before its slide-in tween.
                            actor.visible = false;
                        } else {
                            actor.visible = true;
                        }
                        actor.set_position(x, y, dur_ms);
                    }
                }
            }
            // SYS 125: play embedded `.lbd` motion `(slot, motion_name)`
            (125, ObjOperands::NamedStringArgs { tag, args }) => {
                let slot = args.first().copied().unwrap_or(0).max(0) as u32;
                let key = tag.trim().to_ascii_lowercase();
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    if let Some((idx, clip, looping)) = actor.lbd_motions.get(&key).cloned() {
                        if looping {
                            actor.set_idle_motion_clip(idx, clip);
                        } else {
                            actor.play_motion_clip(idx, tag.trim().to_string(), clip, false);
                        }
                    }
                }
            }
            // SYS 126: Live2D expression `(slot, expr_id, fade_ms)`
            (126, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let expr_id = vals.get(1).copied().unwrap_or(0).max(0) as u32;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_expression_id(expr_id, if expr_id == 0 { 0.0 } else { 1.0 });
                }
            }
            // SYS 128: Live2D motion/expression sync marker (must not hide active speaker)
            (128, _) => {}
            // SYS 129: wait for Live2D position tween on `slot` (175/177 callers follow SYS 124)
            (129, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                if let Some(actor) = self.state.live2d_portraits.get(&slot) {
                    let rem_ms = (actor.remaining_pos_duration_secs() * 1000.0).ceil() as u32;
                    if rem_ms > 0 {
                        self.pending_wait_ms = Some(self.pending_wait_ms.unwrap_or(0).max(rem_ms));
                    }
                }
            }
            _ => return false,
        }
        true
    }
}

/// Caches embedded `.lbd` motion clips on `actor` and applies `type=7` variant parameter flags
/// (e.g. `*_no_wanshou_model.lbd` pins `PARAM_WANSHO` to `param_b as f32` = `0.0` to hide the
/// Judgement armband whose default is `1.0`).
pub(crate) fn apply_lbd_bundle_metadata(
    actor: &mut Live2dPortraitActor,
    lbd: &ogw_live2d::LbdBundle,
) {
    actor.lbd_motions.clear();
    for (idx, entry) in lbd.motions().iter().enumerate() {
        if let Ok(clip) = ogw_live2d::MotionClip::parse(&entry.bytes) {
            actor.lbd_motions.insert(
                entry.name.to_ascii_lowercase(),
                (idx, Arc::new(clip), entry.flags != 0),
            );
        }
    }
    for vf in lbd.variant_flags() {
        if let Some(ref pname) = vf.resolved_name {
            actor.instance.set_variant_param(pname, vf.param_b as f32);
        }
    }
}
