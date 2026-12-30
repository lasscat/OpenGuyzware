use super::background_layer_slots;
use super::foreground_layer_slots;
use super::layer_source_uv;
use super::layer_source_uv_for_generation;
use super::AudioCue;
use super::CameraState;
use super::ColorGradingState;
use super::Gen3ActorState;
use super::Gen3ChatPanelState;
use super::Gen3SubsystemState;
use super::RuntimeBlock;
use super::SceneRuntime;
use super::SceneTransitionState;
use super::ScreenOverlayState;
use super::ToradoraTownMapState;
use super::VisualLayerState;
use crate::diagnostics::DiagnosticCategory as Category;
use crate::fingerprint::Result;
use crate::portrait::Live2dPortraitActor;
use crate::portrait::MotionPortraitActor;
use crate::portrait::SavedLive2dPortraitState;
use crate::portrait::SavedPortraitState;
use crate::portrait::StaticSpritePortrait;
use crate::profile::PSP_VIRTUAL_HEIGHT;
use crate::profile::PSP_VIRTUAL_WIDTH;
use crate::save::build_dialogue_preview;
use crate::save::build_dialogue_preview_clean;
use crate::save::SaveSnapshot;
use crate::save::SavedGen3ActorState;
use crate::save::SavedGen3ChatPanelState;
use crate::save::SavedGen3State;
use crate::save::SavedLayerState;
use crate::save::SAVE_THUMB_HEIGHT;
use crate::save::SAVE_THUMB_WIDTH;
use ogw_gfx::PhyreAnimEase;
use ogw_script::LayerImageCmd;
use ogw_script::LayerSlot;
use ogw_script::TownMapCsv;
use ogw_script::VmHost;
use ogw_vfs::EngineGeneration;
use std::collections::BTreeMap;

impl SceneRuntime {
    /// Captures a complete serializable `SaveSnapshot` (VM state + visual layers + portraits + backlog).
    pub fn save_snapshot(&self) -> SaveSnapshot {
        let vm_state = self.vm.snapshot();
        let script_name = self
            .host
            .resolved_scripts()
            .get(vm_state.script_id)
            .map(|r| r.stem.clone())
            .unwrap_or_else(|| format!("#{}", vm_state.script_id));
        let (last_speaker, last_dialogue, dialogue_preview) = self
            .host
            .state
            .dialogue
            .as_ref()
            .map(|d| {
                (
                    d.speaker_name.clone(),
                    d.line.plain_text(),
                    build_dialogue_preview_clean(d.speaker_name.as_deref(), &d.line),
                )
            })
            .or_else(|| {
                self.host.state.backlog.back().map(|b| {
                    (
                        b.speaker.clone(),
                        b.line.plain_text(),
                        build_dialogue_preview_clean(b.speaker.as_deref(), &b.line),
                    )
                })
            })
            .unwrap_or((None, String::new(), String::new()));

        let scene_layers: BTreeMap<LayerSlot, i32> = self
            .host
            .state
            .layers
            .iter()
            .filter(|(_, v)| v.visible)
            .map(|(&k, v)| (k, v.image_id))
            .collect();
        let scene_layer_paths: BTreeMap<LayerSlot, String> = self
            .host
            .state
            .layers
            .iter()
            .filter(|(_, v)| v.visible)
            .filter_map(|(&k, v)| v.asset_path.clone().map(|p| (k, p)))
            .collect();
        let scene_layer_states: BTreeMap<LayerSlot, SavedLayerState> = self
            .host
            .state
            .layers
            .iter()
            .filter(|(_, v)| v.visible)
            .map(|(&k, v)| {
                (
                    k,
                    SavedLayerState {
                        image_id: v.image_id,
                        alpha: v.alpha,
                        scale: v.scale,
                        mode: v.mode,
                        asset_path: v.asset_path.clone(),
                    },
                )
            })
            .collect();
        let active_bgm_paths: [Option<String>; 2] = if matches!(
            self.host.generation,
            EngineGeneration::Gen1_0 | EngineGeneration::CpkAno | EngineGeneration::CpkSsb
        ) {
            self.host.state.active_bgm_label.clone()
        } else {
            [None, None]
        };
        let gen3_state = if self.host.generation == EngineGeneration::Gen3_0 {
            let g3 = &self.host.state.gen3;
            let save_panel = |p: &Gen3ChatPanelState| SavedGen3ChatPanelState {
                slot: p.slot,
                visible: p.visible,
                image_id: p.image_id,
                center_x_1280: p.center_x_1280,
                center_y_1280: p.center_y_1280,
                native_w: p.native_w,
                native_h: p.native_h,
                scale_pct: p.scale_pct,
                alpha: p.alpha,
                texture_path: p.texture_path.clone(),
            };
            Some(SavedGen3State {
                stage_name: g3.stage_name.clone(),
                stage_bundle_name: g3.stage_bundle_name.clone(),
                actors: g3
                    .actors
                    .values()
                    .map(|a| SavedGen3ActorState {
                        name: a.name.clone(),
                        visible: a.visible,
                        x_offset: a.x_offset,
                        yaw_rad: a.yaw_rad,
                        scale: a.scale,
                        motion_id: a.motion_id,
                        motion_name: a.motion_name.clone(),
                        idle_motion_name: a.idle_motion_name.clone(),
                        expression: a.expression.clone(),
                        bundle_name: a.bundle_name.clone(),
                        motion_bundle_name: a.motion_bundle_name.clone(),
                        costume_var: a.costume_var.clone(),
                        costume_labels: a.costume_labels.clone(),
                    })
                    .collect(),
                chat_mode: g3.chat_mode,
                chat_bg_slot: g3.chat_bg_slot.as_ref().map(save_panel),
                chat_portrait_slot: g3.chat_portrait_slot.as_ref().map(save_panel),
                camera_eye: g3.camera.eye,
                camera_target: g3.camera.target,
                camera_fov_y_deg: g3.camera.fov_y_deg,
                window_face_path: g3.window_face_path.clone(),
                slot_sprites: g3.slot_sprites.clone(),
                slot_speaker_names: g3.slot_speaker_names.clone(),
                bg_offset: g3.bg_offset,
                active_route_id: g3.active_route_id,
                unlocked_scenes: g3.unlocked_scenes.clone(),
                hub_active: g3.progression.hub_active,
                hub_year: g3.progression.year,
                hub_month: g3.progression.month,
                hub_day: g3.progression.day,
                completed_scripts: g3.progression.completed_scripts.clone(),
                replied_sns_threads: g3.progression.replied_sns_threads.clone(),
                hub_tutorial_seen: g3.progression.tutorial_seen,
            })
        } else {
            None
        };

        let portraits: Vec<SavedPortraitState> = self
            .host
            .state
            .portraits
            .values()
            .filter(|p| p.visible)
            .map(StaticSpritePortrait::to_saved)
            .collect();

        let live2d_portraits: Vec<SavedLive2dPortraitState> = self
            .host
            .state
            .live2d_portraits
            .values()
            .map(Live2dPortraitActor::to_saved)
            .collect();

        let motion_portrait = self
            .host
            .state
            .motion_portrait
            .as_ref()
            .map(MotionPortraitActor::to_saved);

        let dialogue_preview = if !dialogue_preview.is_empty() {
            dialogue_preview
        } else {
            build_dialogue_preview(last_speaker.as_deref(), &last_dialogue)
        };

        SaveSnapshot {
            schema_version: 1,
            disc_id: self.host.disc_id().to_string(),
            script_name,
            chapter_title: self
                .host
                .state
                .chapter_title
                .clone()
                .or_else(|| vm_state.chapter_title.clone()),
            last_speaker,
            last_dialogue,
            dialogue_preview,
            play_time_secs: self.play_time_secs(),
            saved_at_unix: SaveSnapshot::now_unix(),
            vm_state,
            scene_layers,
            scene_layer_paths,
            scene_layer_states,
            active_bgm_paths,
            active_bgm_volumes: [0.8, 0.8],
            window_open: Some(self.host.state.window_open),
            window_alpha: Some(self.host.state.window_alpha),
            gen3_state,
            portraits,
            live2d_portraits,
            motion_portrait,
            portrait_tint: self.host.state.portrait_tint,
            backlog: self.host.state.backlog.iter().cloned().collect(),
            location_name: self.host.state.location_name.clone(),
            location_bg_id: self.host.state.location_bg_id.clone(),
            calendar_date: self.host.state.calendar_date,
            map_pins: self.host.state.map_pins.clone(),
            inventory: self.host.state.inventory.clone(),
            document_popup: self.host.state.document_popup.clone(),
            sos_state: if self.host.generation == EngineGeneration::Gen1_0 {
                Some(self.host.state.sos_state.clone())
            } else {
                None
            },
            sos2_state: if self.host.generation == EngineGeneration::Gen2_0b {
                Some(self.host.state.sos2_state.clone())
            } else {
                None
            },
            haganai_state: if self.host.generation == EngineGeneration::Gen2_0c {
                Some(self.host.state.haganai.clone())
            } else {
                None
            },
            ookami_state: if self.host.generation == EngineGeneration::Gen1_1b {
                Some(self.host.state.ookami.clone())
            } else {
                None
            },
            henneko_state: if self.host.generation == EngineGeneration::Gen2_2 {
                Some(self.host.state.henneko.clone())
            } else {
                None
            },
            anohana_state: if self.host.generation == EngineGeneration::CpkAno {
                Some(self.host.state.anohana.clone())
            } else {
                None
            },
            toaru_state: if self.host.generation == EngineGeneration::CpkSsb {
                Some(self.host.state.toaru.clone())
            } else {
                None
            },
            toradora_map_state: self.host.state.toradora_map.as_ref().map(|m| {
                let selected = self
                    .host
                    .state
                    .map_select
                    .as_ref()
                    .map_or(0, |ms| ms.selected);
                m.to_saved(selected)
            }),
        }
    }

    /// Restores a previously saved `SaveSnapshot`, reloading scripts, GIM textures, portraits, and BGM.
    pub fn restore_snapshot(&mut self, snap: SaveSnapshot) -> Result<()> {
        let active_bgm = snap.vm_state.active_bgm;
        self.vm.restore(&mut self.host, snap.vm_state)?;

        // Reset Gen 3.0 state first so restoring sprites/actors never inherits stale scene data.
        self.host.state.gen3 = Gen3SubsystemState::default();
        if let Some(ref g3_saved) = snap.gen3_state {
            self.host.state.gen3.chat_mode = g3_saved.chat_mode;
            self.host.state.gen3.slot_sprites = g3_saved.slot_sprites.clone();
            self.host.state.gen3.slot_speaker_names = g3_saved.slot_speaker_names.clone();
            self.host.state.gen3.bg_offset = g3_saved.bg_offset;
            self.host.state.gen3.active_route_id = g3_saved.active_route_id;
            self.host.state.gen3.unlocked_scenes = g3_saved.unlocked_scenes.clone();
            self.host.state.gen3.progression.hub_active = g3_saved.hub_active;
            self.host.state.gen3.progression.year = g3_saved.hub_year;
            self.host.state.gen3.progression.month = g3_saved.hub_month;
            self.host.state.gen3.progression.day = g3_saved.hub_day;
            self.host.state.gen3.progression.completed_scripts = g3_saved.completed_scripts.clone();
            self.host.state.gen3.progression.replied_sns_threads =
                g3_saved.replied_sns_threads.clone();
            self.host.state.gen3.progression.tutorial_seen = g3_saved.hub_tutorial_seen;
            self.host.state.gen3.camera.eye = g3_saved.camera_eye;
            self.host.state.gen3.camera.target = g3_saved.camera_target;
            self.host.state.gen3.camera.fov_y_deg = if g3_saved.camera_fov_y_deg > 0.1 {
                g3_saved.camera_fov_y_deg
            } else {
                7.5
            };
            self.host.state.gen3.camera_start_eye = g3_saved.camera_eye;
            self.host.state.gen3.camera_target_eye = g3_saved.camera_eye;
            if let Some(ref stage_bundle_name) = g3_saved.stage_bundle_name {
                self.host.state.gen3.stage_name = g3_saved.stage_name.clone();
                self.host.state.gen3.stage_bundle_name = Some(stage_bundle_name.clone());
                self.host.state.gen3.stage_bundle = self
                    .host
                    .assets
                    .resolve_gen3_stage_bundle(&mut self.host.vfs, stage_bundle_name)
                    .ok()
                    .flatten();
            }
            for saved_actor in &g3_saved.actors {
                let bundle = saved_actor.bundle_name.as_deref().and_then(|bn| {
                    self.host
                        .assets
                        .resolve_gen3_phyre_bundle(&mut self.host.vfs, bn)
                        .ok()
                        .flatten()
                });
                let motion_bundle = saved_actor.motion_bundle_name.as_deref().and_then(|mb| {
                    self.host
                        .assets
                        .resolve_gen3_motion_bundle(&mut self.host.vfs, mb)
                        .ok()
                        .flatten()
                });
                let key = saved_actor.name.trim().to_ascii_lowercase();
                self.host.state.gen3.actors.insert(
                    key.clone(),
                    Gen3ActorState {
                        name: saved_actor.name.clone(),
                        visible: saved_actor.visible,
                        x_offset: saved_actor.x_offset,
                        yaw_rad: saved_actor.yaw_rad,
                        scale: saved_actor.scale,
                        motion_id: saved_actor.motion_id,
                        motion_name: saved_actor.motion_name.clone(),
                        motion_is_behave: false,
                        idle_motion_name: saved_actor.idle_motion_name.clone(),
                        motion_bundle_name: saved_actor.motion_bundle_name.clone(),
                        motion_bundle,
                        active_body_clip: None,
                        active_hair_clip: None,
                        clip_time_secs: 0.0,
                        prev_body_pose: None,
                        prev_hair_pose: None,
                        blend_elapsed_secs: 0.0,
                        blend_duration_secs: 0.0,
                        blend_ease: PhyreAnimEase::EaseInOut,
                        expression: saved_actor.expression.clone(),
                        face_clip_name: saved_actor.expression.clone(),
                        face_clip_time_secs: 0.0,
                        blink_timer_secs: 0.0,
                        costume_var: saved_actor.costume_var.clone(),
                        costume_labels: saved_actor.costume_labels.clone(),
                        bundle_name: saved_actor.bundle_name.clone(),
                        bundle,
                        accessories: Vec::new(),
                        fallback_sprite_slot: None,
                    },
                );
                self.host.refresh_gen3_actor_anim_clips(&key);
            }
            if let Some(ref bg_panel) = g3_saved.chat_bg_slot {
                if bg_panel.image_id >= 0 {
                    self.host.apply_gen3_chat_panel_image(
                        bg_panel.slot,
                        bg_panel.image_id,
                        "script_chat_bg",
                    );
                }
                if let Some(ref mut p) = self.host.state.gen3.chat_bg_slot {
                    p.visible = bg_panel.visible;
                    p.center_x_1280 = bg_panel.center_x_1280;
                    p.center_y_1280 = bg_panel.center_y_1280;
                    p.scale_pct = bg_panel.scale_pct;
                    p.alpha = bg_panel.alpha;
                }
            }
            if let Some(ref pr_panel) = g3_saved.chat_portrait_slot {
                if pr_panel.image_id >= 0 {
                    self.host.apply_gen3_chat_panel_image(
                        pr_panel.slot,
                        pr_panel.image_id,
                        "script_character",
                    );
                }
                if let Some(ref mut p) = self.host.state.gen3.chat_portrait_slot {
                    p.visible = pr_panel.visible;
                    p.center_x_1280 = pr_panel.center_x_1280;
                    p.center_y_1280 = pr_panel.center_y_1280;
                    p.scale_pct = pr_panel.scale_pct;
                    p.alpha = pr_panel.alpha;
                }
            }
            if let Some(ref wf_path) = g3_saved.window_face_path {
                if let Some(idx) = self
                    .host
                    .assets
                    .gen3_container_entry_index_by_path("script_window_face", wf_path)
                {
                    self.host.apply_gen3_window_face_for_sprite(idx);
                }
            }
        }

        let prev_layers = std::mem::take(&mut self.host.state.layers);
        if matches!(
            self.host.generation,
            EngineGeneration::CpkAno | EngineGeneration::CpkSsb
        ) {
            for (layer, &image_id) in &snap.scene_layers {
                let saved_meta = snap.scene_layer_states.get(layer);
                if let Some(prev) = prev_layers.get(layer) {
                    if prev.asset_path.is_some() {
                        let mut restored = prev.clone();
                        if let Some(meta) = saved_meta {
                            restored.alpha = meta.alpha;
                            restored.scale = meta.scale;
                            restored.mode = meta.mode;
                        }
                        self.host.state.layers.insert(*layer, restored);
                        continue;
                    }
                }
                if let Some(path) = saved_meta
                    .and_then(|m| m.asset_path.as_deref())
                    .or_else(|| snap.scene_layer_paths.get(layer).map(String::as_str))
                {
                    let res = if self.host.generation == EngineGeneration::CpkAno {
                        self.host
                            .assets
                            .resolve_ano_psp_tex(&mut self.host.vfs, path)
                    } else {
                        self.host.assets.resolve_toaru_gim(&mut self.host.vfs, path)
                    };
                    if let Ok(Some(asset)) = res {
                        let cmd = LayerImageCmd {
                            layer: *layer,
                            image_id,
                            alpha_from: (saved_meta.map_or(1.0, |m| m.alpha) * 255.0).round()
                                as i32,
                            alpha_to: (saved_meta.map_or(1.0, |m| m.alpha) * 255.0).round() as i32,
                            duration_ms: 0,
                            mode: saved_meta.map_or(0, |m| m.mode),
                            scale_pct: (saved_meta.map_or(1.0, |m| m.scale) * 100.0).round() as i32,
                        };
                        self.host
                            .state
                            .layers
                            .insert(*layer, VisualLayerState::from_cmd(&cmd, Some(asset)));
                    }
                }
            }
        } else if snap.toradora_map_state.is_none() {
            for (layer, image_id) in snap.scene_layers {
                let meta = snap.scene_layer_states.get(&layer);
                let alpha_u8 = (meta.map_or(1.0, |m| m.alpha) * 255.0).round() as i32;
                let scale_pct = (meta.map_or(1.0, |m| m.scale) * 100.0).round() as i32;
                let mode = meta.map_or(0, |m| m.mode);
                if self.host.generation == EngineGeneration::Gen1_0 {
                    if let Some(path) = meta
                        .and_then(|m| m.asset_path.as_deref())
                        .or_else(|| snap.scene_layer_paths.get(&layer).map(String::as_str))
                    {
                        if let Ok(Some(asset)) =
                            self.host.assets.resolve_loose_gim(&mut self.host.vfs, path)
                        {
                            let cmd = LayerImageCmd {
                                layer,
                                image_id,
                                alpha_from: alpha_u8,
                                alpha_to: alpha_u8,
                                duration_ms: 0,
                                mode,
                                scale_pct,
                            };
                            self.host
                                .state
                                .layers
                                .insert(layer, VisualLayerState::from_cmd(&cmd, Some(asset)));
                        }
                    }
                    continue;
                }
                let cmd = LayerImageCmd {
                    layer,
                    image_id,
                    alpha_from: alpha_u8,
                    alpha_to: alpha_u8,
                    duration_ms: 0,
                    mode,
                    scale_pct,
                };
                self.host.on_layer_image(&cmd);
            }
        }

        self.host.state.portraits.clear();
        self.host.state.portrait_tint = snap.portrait_tint;
        match self.host.generation {
            EngineGeneration::CpkAno => {
                let slots = snap
                    .anohana_state
                    .as_ref()
                    .map(|s| s.active_sprite_slots.clone())
                    .unwrap_or_default();
                for saved_p in &snap.portraits {
                    let mut p = StaticSpritePortrait::from_saved(saved_p);
                    if let Some(name) = slots.get(&saved_p.slot) {
                        if !name.to_ascii_lowercase().ends_with(".gmo") {
                            let result = self.host.assets.resolve_ano_psp_portrait(
                                &mut self.host.vfs,
                                name,
                                self.host.tables.ano_uv_table.as_ref(),
                            );
                            if let Some(asset) = self.host.resolved(
                                Category::Portrait,
                                format_args!("Sprite {name} slot {}", saved_p.slot),
                                result,
                            ) {
                                p.set_asset_with_layout(asset.path, asset.layers, asset.layout);
                                p.logical_size = asset.logical_size;
                            }
                        }
                    }
                    self.host.state.portraits.insert(saved_p.slot, p);
                }
            }
            EngineGeneration::CpkSsb => {
                let actors = snap
                    .toaru_state
                    .as_ref()
                    .map(|s| s.active_actors.clone())
                    .unwrap_or_default();
                for saved_p in &snap.portraits {
                    let mut p = StaticSpritePortrait::from_saved(saved_p);
                    if let Some(name) = actors.get(&saved_p.slot) {
                        if !name.to_ascii_lowercase().ends_with(".lbd") {
                            let result =
                                self.host.assets.resolve_toaru_gim(&mut self.host.vfs, name);
                            if let Some(asset) = self.host.resolved(
                                Category::Portrait,
                                format_args!("Sprite {name} slot {}", saved_p.slot),
                                result,
                            ) {
                                p.set_asset(asset.path, asset.layers);
                            }
                        }
                    }
                    self.host.state.portraits.insert(saved_p.slot, p);
                }
            }
            EngineGeneration::Gen3_0 => {
                for saved_p in &snap.portraits {
                    let mut p = StaticSpritePortrait::from_saved(saved_p);
                    let sprite_idx = saved_p
                        .asset_path
                        .as_deref()
                        .and_then(|path| {
                            self.host
                                .assets
                                .gen3_container_entry_index_by_path("script_character", path)
                        })
                        .or_else(|| {
                            self.host
                                .state
                                .gen3
                                .slot_sprites
                                .get(&saved_p.slot)
                                .copied()
                        });
                    if let Some(idx) = sprite_idx {
                        if let Ok(Some(asset)) = self.host.assets.resolve_gen3_container_image(
                            &mut self.host.vfs,
                            "script_character",
                            idx,
                        ) {
                            p.set_asset(asset.path, asset.layers);
                        }
                    }
                    self.host.state.portraits.insert(saved_p.slot, p);
                }
            }
            _ => {
                for saved_p in &snap.portraits {
                    let mut p = StaticSpritePortrait::from_saved(saved_p);
                    let result = self
                        .host
                        .assets
                        .resolve_portrait_bundle(&mut self.host.vfs, saved_p.slot);
                    if let Some(asset) = self.host.resolved(
                        Category::Portrait,
                        format_args!("Portrait/BustUp slot {}", saved_p.slot),
                        result,
                    ) {
                        p.set_asset_with_layout(asset.path, asset.layers, asset.layout);
                        p.logical_size = asset.logical_size;
                    }
                    self.host.state.portraits.insert(saved_p.slot, p);
                }
            }
        }

        self.host.state.live2d_portraits.clear();
        if self.host.generation == EngineGeneration::CpkSsb {
            let actors = snap
                .toaru_state
                .as_ref()
                .map(|s| s.active_actors.clone())
                .unwrap_or_default();
            for saved_l2d in &snap.live2d_portraits {
                if let Some(name) = actors.get(&(saved_l2d.slot as u16)) {
                    if name.to_ascii_lowercase().ends_with(".lbd") {
                        self.host
                            .on_load_sprite_by_name(saved_l2d.slot as u16, name);
                    }
                }
            }
        } else {
            for saved_l2d in &snap.live2d_portraits {
                self.host.restore_live2d_actor(saved_l2d);
            }
        }

        self.host.state.motion_portrait = None;
        if let Some(ref saved_mp) = snap.motion_portrait {
            self.host.restore_motionportrait_actor(saved_mp);
        }

        self.host.state.reset_transient_overlays();
        self.host.reset_pending_flags();
        self.host.state.screen_overlay = ScreenOverlayState::default();
        self.host.state.scene_transition = SceneTransitionState::default();
        self.host.state.color_grading = ColorGradingState::default();
        self.host.sync_oreimo_flashback_filter(0);
        self.host.state.camera = CameraState::default();
        self.host.state.chapter_title = snap.chapter_title;
        self.host.state.location_name = snap.location_name;
        self.host.state.location_bg_id = snap.location_bg_id;
        self.host.state.calendar_date = snap.calendar_date;
        self.host.state.map_pins = snap.map_pins;
        self.host.state.map_overlay_active = false;
        self.host.state.inventory = snap.inventory;
        self.host.state.document_popup = snap.document_popup;
        self.host.state.sos_state = snap.sos_state.unwrap_or_default();
        self.host.state.sos2_state = snap.sos2_state.unwrap_or_default();
        self.host.state.haganai = snap.haganai_state.unwrap_or_default();
        self.host.state.ookami = snap.ookami_state.unwrap_or_default();
        self.host.state.henneko = snap.henneko_state.unwrap_or_default();
        self.host.state.anohana = snap.anohana_state.unwrap_or_default();
        self.host.state.toaru = snap.toaru_state.unwrap_or_default();
        self.host.state.window_open = snap.window_open.unwrap_or(true);
        self.host.state.window_alpha =
            snap.window_alpha.unwrap_or(if self.host.state.window_open {
                1.0
            } else {
                0.0
            });
        self.host.state.window_target_alpha = self.host.state.window_alpha;
        self.host.state.sys_save_flags = [0, 1, 1];
        self.host.state.sys_transition_speed = 1.0;
        self.host.state.last_sys_transition = None;
        self.host.state.last_se_label = None;
        self.host.state.active_voice_label = None;
        self.auto_mode = false;
        self.skip_read_mode = false;
        self.ui_hidden = false;
        self.backlog_open = false;
        self.backlog_scroll = 0;
        self.external_voice_rms = 0.0;
        self.host.state.backlog = snap.backlog.into_iter().collect();
        self.play_time_secs = snap.play_time_secs as f64;

        // Re-emit active BGM playback cues
        self.host.state.audio_cues.push(AudioCue::StopVoice);
        for (ch, track) in active_bgm.iter().enumerate() {
            if let Some(tid) = track {
                let vol_pct = (snap.active_bgm_volumes[ch] * 100.0).round() as u32;
                self.host.on_play_bgm(ch as u8, *tid, vol_pct);
            } else if let Some(ref named_path) = snap.active_bgm_paths[ch] {
                if ch == 0 {
                    self.host.on_play_bgm_by_name(named_path, 0);
                }
            } else {
                self.host.on_stop_bgm(ch as u8, 0);
            }
        }

        self.block = RuntimeBlock::Ready;
        if let Some(ref saved_map) = snap.toradora_map_state {
            let script_id = self.vm.state().script_id;
            if let Some((stem, obj_path)) = self
                .host
                .resolved_scripts()
                .get(script_id)
                .map(|r| (r.stem.clone(), r.obj_entry.path.clone()))
            {
                if let Some(csv_bytes) = self.host.assets.read_script_sibling_bytes(
                    &mut self.host.vfs,
                    &obj_path,
                    &format!("{stem}.csv"),
                )? {
                    let csv = TownMapCsv::parse(&csv_bytes);
                    self.host.state.toradora_map = Some(ToradoraTownMapState::from_saved(
                        stem, obj_path, csv, saved_map,
                    ));
                    self.apply_toradora_map_presentation(saved_map.selected)?;
                }
            }
        }
        // Re-step once if a pending branch was active so Choice/OisChoice UI re-populates.
        if self.vm.state().pending_branch.is_some() {
            self.step_until_blocked(4)?;
        }
        Ok(())
    }

    /// Software-composites a `160×90` RGBA8888 scene thumbnail directly from active layers,
    /// portraits, and screen overlays (used as an instant headless / background-pause fallback
    /// whenever GPU readback isn't available).
    pub fn capture_thumbnail_rgba(&self) -> Vec<u8> {
        let tw = SAVE_THUMB_WIDTH as usize;
        let th = SAVE_THUMB_HEIGHT as usize;
        let mut fb = vec![0u8; tw * th * 4];
        // Deep navy default backdrop
        for px in fb.as_chunks_mut::<4>().0 {
            *px = [14, 18, 30, 255];
        }

        let state = &self.host.state;
        let blit_layer = |fb: &mut [u8],
                          src_w: u32,
                          src_h: u32,
                          src_rgba: &[u8],
                          src_uv: [f32; 4],
                          dest_virtual: [f32; 4],
                          tint: [f32; 4]| {
            if src_w == 0 || src_h == 0 || tint[3] <= 0.005 {
                return;
            }
            let sx_scale = tw as f32 / PSP_VIRTUAL_WIDTH as f32;
            let sy_scale = th as f32 / PSP_VIRTUAL_HEIGHT as f32;
            let dx0 = (dest_virtual[0] * sx_scale).floor().max(0.0) as usize;
            let dy0 = (dest_virtual[1] * sy_scale).floor().max(0.0) as usize;
            let dx1 = ((dest_virtual[0] + dest_virtual[2]) * sx_scale)
                .ceil()
                .clamp(0.0, tw as f32) as usize;
            let dy1 = ((dest_virtual[1] + dest_virtual[3]) * sy_scale)
                .ceil()
                .clamp(0.0, th as f32) as usize;
            if dx1 <= dx0 || dy1 <= dy0 || dest_virtual[2] <= 0.0 || dest_virtual[3] <= 0.0 {
                return;
            }
            for py in dy0..dy1 {
                let vy = (py as f32 + 0.5) / sy_scale;
                let v = ((vy - dest_virtual[1]) / dest_virtual[3]).clamp(0.0, 0.9999);
                let sv = src_uv[1] + v * (src_uv[3] - src_uv[1]);
                let src_y = ((sv * src_h as f32) as usize).min(src_h as usize - 1);
                for px in dx0..dx1 {
                    let vx = (px as f32 + 0.5) / sx_scale;
                    let u = ((vx - dest_virtual[0]) / dest_virtual[2]).clamp(0.0, 0.9999);
                    let su = src_uv[0] + u * (src_uv[2] - src_uv[0]);
                    let src_x = ((su * src_w as f32) as usize).min(src_w as usize - 1);
                    let soff = (src_y * src_w as usize + src_x) * 4;
                    if soff + 3 >= src_rgba.len() {
                        continue;
                    }
                    let sr = (f32::from(src_rgba[soff]) * tint[0]).clamp(0.0, 255.0);
                    let sg = (f32::from(src_rgba[soff + 1]) * tint[1]).clamp(0.0, 255.0);
                    let sb = (f32::from(src_rgba[soff + 2]) * tint[2]).clamp(0.0, 255.0);
                    let sa = ((f32::from(src_rgba[soff + 3]) / 255.0) * tint[3]).clamp(0.0, 1.0);
                    let doff = (py * tw + px) * 4;
                    let inv = 1.0 - sa;
                    fb[doff] = (sr * sa + f32::from(fb[doff]) * inv).clamp(0.0, 255.0) as u8;
                    fb[doff + 1] =
                        (sg * sa + f32::from(fb[doff + 1]) * inv).clamp(0.0, 255.0) as u8;
                    fb[doff + 2] =
                        (sb * sa + f32::from(fb[doff + 2]) * inv).clamp(0.0, 255.0) as u8;
                    fb[doff + 3] = 255;
                }
            }
        };

        let generation = self.host.generation();
        // 1. Background & Event CG layers
        for slot in background_layer_slots(generation) {
            if let Some(layer) = state.layers.get(&slot) {
                if layer.visible && layer.alpha > 0.005 {
                    if let Some(img) = layer.textures.as_ref().and_then(|t| t.first()) {
                        let w = PSP_VIRTUAL_WIDTH as f32 * layer.scale;
                        let h = PSP_VIRTUAL_HEIGHT as f32 * layer.scale;
                        let x = (PSP_VIRTUAL_WIDTH as f32 - w) * 0.5;
                        let y = (PSP_VIRTUAL_HEIGHT as f32 - h) * 0.5;
                        blit_layer(
                            &mut fb,
                            img.width,
                            img.height,
                            &img.rgba,
                            layer_source_uv_for_generation(generation, img),
                            [x, y, w, h],
                            [1.0, 1.0, 1.0, layer.alpha],
                        );
                    }
                }
            }
        }

        // 2. Static character portraits
        let tint = state.portrait_tint;
        for portrait in state.portraits.values() {
            if !portrait.visible || portrait.alpha <= 0.005 {
                continue;
            }
            if let Some(composed) = portrait.composed_sprite() {
                blit_layer(
                    &mut fb,
                    composed.image.width,
                    composed.image.height,
                    &composed.image.rgba,
                    composed.src_uv,
                    composed.dest_rect,
                    [tint[0], tint[1], tint[2], portrait.alpha],
                );
            } else if let Some(ref layers) = portrait.layers {
                for part in portrait.render_parts() {
                    if let Some(img) = layers.get(part.layer_index) {
                        blit_layer(
                            &mut fb,
                            img.width,
                            img.height,
                            &img.rgba,
                            part.src_uv,
                            part.dest_rect,
                            [tint[0], tint[1], tint[2], portrait.alpha],
                        );
                    }
                }
            }
        }

        // 3. Foreground Cut-Ins / Effect overlays
        for slot in foreground_layer_slots(generation) {
            if let Some(layer) = state.layers.get(&slot) {
                if layer.visible && layer.alpha > 0.005 {
                    if let Some(img) = layer.textures.as_ref().and_then(|t| t.first()) {
                        let w = PSP_VIRTUAL_WIDTH as f32 * layer.scale;
                        let h = PSP_VIRTUAL_HEIGHT as f32 * layer.scale;
                        let x = (PSP_VIRTUAL_WIDTH as f32 - w) * 0.5;
                        let y = (PSP_VIRTUAL_HEIGHT as f32 - h) * 0.5;
                        blit_layer(
                            &mut fb,
                            img.width,
                            img.height,
                            &img.rgba,
                            layer_source_uv(img),
                            [x, y, w, h],
                            [1.0, 1.0, 1.0, layer.alpha],
                        );
                    }
                }
            }
        }

        // 4. Screen fade/flash overlay tint
        if state.screen_overlay.alpha > 0.005 {
            let a = state.screen_overlay.alpha.clamp(0.0, 1.0);
            let inv = 1.0 - a;
            let [r, g, b] = state.screen_overlay.color_rgb;
            for px in fb.as_chunks_mut::<4>().0 {
                px[0] = (r * 255.0 * a + f32::from(px[0]) * inv).clamp(0.0, 255.0) as u8;
                px[1] = (g * 255.0 * a + f32::from(px[1]) * inv).clamp(0.0, 255.0) as u8;
                px[2] = (b * 255.0 * a + f32::from(px[2]) * inv).clamp(0.0, 255.0) as u8;
                px[3] = 255;
            }
        }

        fb
    }
}
