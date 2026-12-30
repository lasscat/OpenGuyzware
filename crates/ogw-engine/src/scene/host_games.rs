use super::AudioCue;
use super::MpTopicPresentation;
use super::SceneHost;
use super::TopicMenuDispatch;
use super::VisualLayerState;
use crate::diagnostics::DiagnosticCategory as Category;
use crate::diagnostics::DiagnosticSeverity as Severity;
use crate::portrait::MpTopicSlot;
use crate::portrait::StaticSpritePortrait;
use crate::save::InventoryItem;
use crate::save::OreimoDocumentKind;
use crate::save::OreimoDocumentPopup;
use crate::save::TownMapPin;
use ogw_motionportrait::MpEmotionLevel;
use ogw_script::BtdTopicTable;
use ogw_script::IrOp;
use ogw_script::IrScript;
use ogw_script::LayerImageCmd;
use ogw_script::LayerSlot;
use ogw_script::ObjOperands;
use ogw_script::ObjV1Script;
use ogw_script::TopicMenuOption;
use ogw_script::VoicePackEntry;
use ogw_vfs::format_disc_id;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Cached disc-level Gen 1.0 parent script graph built lazily from `data/mp/*.btd` topic tables
/// and `0x18 JMP_SCRIPT` edges so direct jumps into continuation or S.O.S. topic scripts can
/// seed their caller's active background without hardcoded filenames.
#[derive(Debug, Default)]
pub(super) struct Gen10ParentIndex {
    btd_topic_parents: HashMap<String, Vec<String>>,
    jump_parents: HashMap<String, Vec<(String, usize)>>,
}

impl SceneHost {
    pub(super) fn handle_gen10_game_command(
        &mut self,
        opcode: u16,
        operands: &ObjOperands,
    ) -> bool {
        match (opcode, operands) {
            // 0x36 BG_SHOW: load loose `data/bg/<name>.gim`
            (0x36, ObjOperands::NamedStringArgs { tag, .. }) => {
                let name = tag.trim();
                if name.is_empty() {
                    return true;
                }
                self.load_gen10_bg_layer(name, true);
            }
            // 0x37 BG_HIDE
            (0x37, _) => {
                self.state.layers.remove(&LayerSlot::Background);
                self.state.layers.remove(&LayerSlot::EventCg);
            }
            // 0x39 OBJ_SHOW / 0x3a OBJ_HIDE
            (0x39, ObjOperands::NamedStringArgs { tag, .. }) => {
                let result = self.assets.resolve_loose_gim(&mut self.vfs, tag);
                if let Some(asset) =
                    self.resolved(Category::Asset, format_args!("CutIn {tag}"), result)
                {
                    self.state.stats.cutin_resolved += 1;
                    let cmd = LayerImageCmd {
                        layer: LayerSlot::CutIn,
                        image_id: 0,
                        alpha_from: 255,
                        alpha_to: 255,
                        duration_ms: 0,
                        mode: 0,
                        scale_pct: 100,
                    };
                    self.state.layers.insert(
                        LayerSlot::CutIn,
                        VisualLayerState::from_cmd(&cmd, Some(asset)),
                    );
                }
            }
            (0x3a, _) => {
                self.state.layers.remove(&LayerSlot::CutIn);
            }
            // 0x32 CHARA_SHOW: bust sprite (`data/bu/<name>.gim`) or MotionPortrait v1
            (0x32, ObjOperands::NamedStringArgs { tag, args }) => {
                let slot = args.first().copied().unwrap_or(0).clamp(0, 15) as u16;
                let low = tag.trim().to_ascii_lowercase();
                let asset = match self.assets.resolve_loose_gim(&mut self.vfs, &low) {
                    Ok(asset) => asset,
                    Err(err) => {
                        self.resolution_error(Category::Portrait, format!("BustUp {tag}: {err}"));
                        None
                    }
                };
                if let Some(asset) = asset {
                    self.state.stats.portrait_resolved += 1;
                    let p = self
                        .state
                        .portraits
                        .entry(slot)
                        .or_insert_with(|| StaticSpritePortrait::new(slot));
                    p.set_asset(asset.path, asset.layers);
                    p.show(255, 255, 0);
                } else if low.contains("haruhi")
                    || low.contains("mikuru")
                    || low.contains("nagato")
                    || low.contains("koizumi")
                    || low.contains("turuya")
                    || low.contains("shamisen")
                {
                    self.load_mp_v1_actor(&low);
                } else {
                    self.missing(Category::Portrait, format!("BustUp {tag} not found"));
                }
            }
            // 0x33 CHARA_HIDE: bytecode form packs `[sub, chara_id, ...]`
            (0x33, ObjOperands::FixedI32(args)) => {
                let chara_id = if args.len() >= 2 {
                    args[1]
                } else {
                    args.first().copied().unwrap_or(0)
                };
                let slot = chara_id.clamp(0, 15) as u16;
                if let Some(p) = self.state.portraits.get_mut(&slot) {
                    p.hide();
                }
                if let Some(ch) = yakusoku_chara_id_to_mp_name(chara_id) {
                    if let Some(ref mut mp) = self.state.motion_portrait {
                        if mp.bundle_name.to_ascii_lowercase().contains(ch) {
                            mp.instance.visible = false;
                        }
                    }
                }
            }
            // 0x5e BGM_CMD: sub=0 play `sound/bgm/<name>.adx`, sub=1 stop
            (0x5e, ObjOperands::NamedStringArgs { tag, args }) => {
                let sub = args.first().copied().unwrap_or(0);
                if sub == 1 || tag.trim().is_empty() {
                    self.state.active_bgm_label[0] = None;
                    self.state.audio_cues.push(AudioCue::StopBgm {
                        channel: 0,
                        fade_ms: 250,
                    });
                } else {
                    if self.verify_audio_headers {
                        match self.assets.inspect_loose_bgm_header(&mut self.vfs, tag) {
                            Ok(Some(hdr)) => {
                                self.state.stats.bgm_headers_ok += 1;
                                self.state.active_bgm_label[0] = Some(hdr.track_label);
                            }
                            Ok(None) => {
                                self.missing(Category::Audio, format!("BGM {tag} not found"))
                            }
                            Err(err) => self.resolution_error(
                                Category::Audio,
                                format!("Gen 1.0 BGM {tag}: {err}"),
                            ),
                        }
                    } else {
                        self.state.active_bgm_label[0] = Some(tag.clone());
                    }
                    self.state.unlocked_bgms.insert(format!(
                        "{}:{}",
                        format_disc_id(&self.disc_id),
                        tag.trim().to_ascii_lowercase()
                    ));
                    self.state.audio_cues.push(AudioCue::PlayNamedBgm {
                        path: tag.clone(),
                        volume: 0.85,
                        fade_ms: 0,
                    });
                }
            }
            (0x5e, ObjOperands::FixedI32(args)) => {
                if args.first().copied().unwrap_or(0) != 0 {
                    self.state.active_bgm_label[0] = None;
                    self.state.audio_cues.push(AudioCue::StopBgm {
                        channel: 0,
                        fade_ms: 250,
                    });
                }
            }
            // 0x5d SE_CMD: play loose `sound/se/**/<name>.adx`
            (0x5d, ObjOperands::NamedStringArgs { tag, .. }) => {
                if !tag.trim().is_empty() {
                    if self.verify_audio_headers {
                        match self.assets.inspect_loose_se_header(&mut self.vfs, tag) {
                            Ok(Some(hdr)) => {
                                self.state.stats.se_headers_ok += 1;
                                self.state.last_se_label = Some(hdr.track_label);
                            }
                            Ok(None) => {
                                self.missing(Category::Audio, format!("SE {tag} not found"))
                            }
                            Err(err) => self.resolution_error(
                                Category::Audio,
                                format!("Gen 1.0 SE {tag}: {err}"),
                            ),
                        }
                    } else {
                        self.state.last_se_label = Some(tag.clone());
                    }
                    self.state.audio_cues.push(AudioCue::PlayNamedSe {
                        path: tag.clone(),
                        volume: 0.9,
                    });
                }
            }
            // 0x03 PLAY_VOICE / 0x69 PLAY_MP_VOICE: loose `sound/voice/<name>.dat` (60 Hz lip-sync + AHX)
            (0x03 | 0x69, ObjOperands::NamedStringArgs { tag, .. }) => {
                if !tag.trim().is_empty() {
                    let lip_sync = match self.assets.inspect_loose_voice_header(&mut self.vfs, tag)
                    {
                        Ok(Some((_, env_opt))) => {
                            if self.verify_audio_headers {
                                self.state.stats.voice_headers_ok += 1;
                            }
                            if env_opt.is_none() {
                                self.diagnostics.emit(
                                    Severity::Warn,
                                    Category::Audio,
                                    "missing_lip_sync",
                                    format!("Voice {tag} has no lip envelope"),
                                );
                            }
                            env_opt.map(|env| {
                                self.state.stats.voicepack_entries_synced += 1;
                                vol_envelope_to_voicepack_entry(tag, &env)
                            })
                        }
                        Ok(None) => {
                            self.missing(Category::Audio, format!("Voice {tag} not found"));
                            None
                        }
                        Err(err) => {
                            self.resolution_error(
                                Category::Audio,
                                format!("Gen 1.0 voice {tag}: {err}"),
                            );
                            None
                        }
                    };
                    self.pending_loose_voice_lip_sync = lip_sync.clone();
                    self.pending_loose_voice_name = Some(tag.clone());
                    self.state.audio_cues.push(AudioCue::PlayNamedVoice {
                        path: tag.clone(),
                        lip_sync,
                    });
                }
            }
            // 0x66 MP_EXPR / 0x67 MP_HEAD_GAZE / 0x6a MP_MOOD_DELTA / 0x6b MP_TENSION_SET
            (0x66, ObjOperands::FixedI32(args)) => {
                self.state.stats.mp_commands_handled += 1;
                let preset = args.first().copied().unwrap_or(0).max(0) as usize;
                if self.state.motion_portrait.is_none() {
                    let ch = self.resolve_yakusoku_mp_character();
                    self.load_mp_v1_actor(&ch);
                }
                if let Some(ref mut mp) = self.state.motion_portrait {
                    mp.instance.set_preset(preset);
                }
            }
            (0x67, ObjOperands::FixedI32(args)) => {
                self.state.stats.mp_commands_handled += 1;
                let yaw = (args.first().copied().unwrap_or(0) as f32 * 0.05).clamp(-1.0, 1.0);
                let pitch = (args.get(1).copied().unwrap_or(0) as f32 * 0.05).clamp(-1.0, 1.0);
                if self.state.motion_portrait.is_none() {
                    let ch = self.resolve_yakusoku_mp_character();
                    self.load_mp_v1_actor(&ch);
                }
                if let Some(ref mut mp) = self.state.motion_portrait {
                    mp.instance.set_head_pose(pitch, yaw, 0.0, 220);
                }
            }
            (0x6a, ObjOperands::FixedI32(args)) => {
                self.state.stats.mp_commands_handled += 1;
                for (i, delta) in args.iter().take(4).enumerate() {
                    self.state.sos_state.mood[i] = self.state.sos_state.mood[i]
                        .saturating_add(*delta)
                        .clamp(-100, 100);
                }
            }
            (0x6b, ObjOperands::FixedI32(args)) => {
                self.state.stats.mp_commands_handled += 1;
                if let Some(&val) = args.first() {
                    self.state.sos_state.tension = val.clamp(0, 100);
                }
            }
            // 0x20 SOS_TALK: launch Gen 1.0 S.O.S. conversation backed by `data/mp/<stem>.btd`.
            // In retail `OBJ\0` bytecode, `0x20` takes a 0-based conversation ID (`0..=24` for the
            // 25 retail BTD tables; `0x17 RETURN_SOS` exits S.O.S. mode).
            (0x20, ObjOperands::NamedStringArgs { tag, .. }) => {
                self.launch_gen10_sos_talk(tag.trim());
            }
            (0x20, ObjOperands::FixedI32(_)) => {
                let derived = self
                    .current_script_stem
                    .as_deref()
                    .map(|s| {
                        s.strip_prefix("s_")
                            .or_else(|| s.strip_prefix("S_"))
                            .unwrap_or(s)
                            .to_string()
                    })
                    .unwrap_or_default();
                self.launch_gen10_sos_talk(&derived);
            }
            // 0x21 LOAD_MAP: School Festival map event table (`data/map/map*.bin`)
            (0x21, ObjOperands::NamedStringArgs { tag, .. }) => {
                let map_name = tag.trim();
                self.state.sos_state.active_map = Some(map_name.to_string());
                self.state.location_name = Some(format!("North High ({map_name})"));
                let result = self.assets.load_yakusoku_map(&mut self.vfs, map_name);
                if let Some(map_tbl) =
                    self.resolved(Category::Subsystem, format_args!("Map {map_name}"), result)
                {
                    self.state.map_pins = map_tbl
                        .events
                        .iter()
                        .enumerate()
                        .map(|(i, ev)| TownMapPin {
                            name: format!("Loc#{} ({})", ev.location_id, ev.script_name),
                            x: 60 + ((i % 4) as i32) * 95,
                            y: 70 + ((i / 4) as i32) * 48,
                        })
                        .collect();
                    self.state.map_overlay_active = !self.state.map_pins.is_empty();
                }
            }
            // 0x7c ENDING_UNLOCK
            (0x7c, ObjOperands::FixedI32(args)) => {
                let end_id = args.first().copied().unwrap_or(0);
                self.state
                    .cleared_endings
                    .insert(format!("{}:END_{end_id:03}", format_disc_id(&self.disc_id)));
            }
            // 0x17 RETURN_SOS: exit S.O.S. interactive conversation mode
            (0x17, _) => {
                self.state.sos_state.active = false;
            }
            // 0x1a PRELOAD_BEGIN / 0x1b PRELOAD_END: asset preload batch brackets
            (0x1a | 0x1b, _) => {}
            // 0x30 MP_POSE_CMD: MotionPortrait v1 pose/expression preset
            (0x30, ObjOperands::FixedI32(args)) => {
                self.state.stats.mp_commands_handled += 1;
                let preset = args.first().copied().unwrap_or(0).max(0) as usize;
                if let Some(ref mut mp) = self.state.motion_portrait {
                    mp.instance.set_preset(preset);
                }
            }
            // 0x32 CHARA_SHOW (bytecode packed form): `[sub, chara_id, x, ...]`
            (0x32, ObjOperands::FixedI32(args)) => {
                let chara_id = args.get(1).copied().unwrap_or(0);
                if let Some(ch) = yakusoku_chara_id_to_mp_name(chara_id) {
                    self.state.sos_state.active_character = Some(ch.to_string());
                    self.load_mp_v1_actor(ch);
                    if let Some(ref mut mp) = self.state.motion_portrait {
                        mp.instance.visible = true;
                        mp.instance.set_alpha(1.0);
                    }
                }
            }
            // 0x34 CHARA_MOVE: adjust active portrait/MP horizontal placement
            (0x34, ObjOperands::FixedI32(args)) => {
                let x = args.get(2).copied().unwrap_or(240).clamp(0, 480) as f32;
                let y = args.get(3).copied().unwrap_or(0).clamp(-120, 272) as f32;
                if let Some(ref mut p) = self.state.portraits.get_mut(&0) {
                    p.move_to(x, y, 250);
                }
                if let Some(ref mut mp) = self.state.motion_portrait {
                    let [_, vy, vw, vh] = mp.instance.viewport;
                    mp.instance.set_viewport(x - vw * 0.5, vy, vw, vh);
                }
            }
            // 0x35 CHARA_RES: preload/release character MotionPortrait resource
            (0x35, ObjOperands::FixedI32(args)) => {
                let sub = args.first().copied().unwrap_or(0);
                if sub == 2 {
                    self.state.portraits.clear();
                    self.state.motion_portrait = None;
                }
            }
            // 0x38 BG_RES / 0x3c OBJ_RES: preload or release loose GIM resource
            (0x38 | 0x3c, ObjOperands::NamedStringArgs { tag, .. }) => {
                if !tag.trim().is_empty() {
                    let _ = self.assets.resolve_loose_gim(&mut self.vfs, tag);
                }
            }
            (0x38 | 0x3c, _) => {}
            // 0x3d TEXTBOX_SPEAKER: update speaker indicator (`sub=3` clears)
            (0x3d, ObjOperands::FixedI32(args)) => {
                let sub = args.first().copied().unwrap_or(0);
                if sub == 3 {
                    self.state.sos_state.active_character = None;
                } else if let Some(&spk_id) = args.get(1) {
                    if let Some(ch) = yakusoku_chara_id_to_mp_name(spk_id) {
                        self.state.sos_state.active_character = Some(ch.to_string());
                    }
                }
            }
            // 0x40 LAYER_TIME_CMD: layer timing/clock marker
            (0x40, _) => {}
            // 0x59 SCREEN_SHAKE: `[sub, intensity, ...]` (`sub=3` stops shake)
            (0x59, ObjOperands::FixedI32(args)) => {
                let sub = args.first().copied().unwrap_or(0);
                if sub == 3 {
                    self.state.camera.start_shake(0.0, 0.0, 0);
                } else {
                    let mag = (args.get(1).copied().unwrap_or(4).abs() as f32).clamp(2.0, 16.0);
                    self.state.camera.start_shake(mag, mag * 0.5, 350);
                }
            }
            // 0x5c EFFECT_MODE / 0x76 EFFECT_CMD_76: screen effect toggle/mode
            (0x5c | 0x76, _) => {}
            // 0x5d SE_CMD (bytecode numeric form): `[sub, se_id, ...]`
            (0x5d, ObjOperands::FixedI32(args)) => {
                let sub = args.first().copied().unwrap_or(0);
                if matches!(sub, 2 | 3) {
                    self.state
                        .audio_cues
                        .push(AudioCue::StopSe { fade_ms: 200 });
                } else if let Some(&se_id) = args.get(1) {
                    let tag = format!("se{se_id:03}");
                    self.state.last_se_label = Some(tag.clone());
                    self.state.audio_cues.push(AudioCue::PlayNamedSe {
                        path: tag,
                        volume: 0.9,
                    });
                }
            }
            // 0x65 VOICE_SYNC: voice completion synchronization barrier
            (0x65, _) => {}
            // 0x68 MP_FLAG: enable/disable MotionPortrait v1 auto-blink/overlay state
            (0x68, ObjOperands::FixedI32(args)) => {
                self.state.stats.mp_commands_handled += 1;
                let enabled = args.first().copied().unwrap_or(0) != 0;
                if let Some(ref mut mp) = self.state.motion_portrait {
                    mp.instance.auto_blink = enabled;
                }
            }
            // 0x6c MP_SYNC: MotionPortrait v1 transition sync barrier
            (0x6c, _) => {
                self.state.stats.mp_commands_handled += 1;
            }
            // 0x73 CG_MODE_73: toggle EventCG framing/viewer flag
            (0x73, _) => {}
            // 0x77 MSG_READ_ID: message read-tracking index
            (0x77, _) => {}
            // 0x52 BG_SCROLL: scroll/pan background layer (`tag`, `[mode, dx, dy, frames]`)
            (0x52, ObjOperands::NamedStringArgs { tag, args }) => {
                let name = tag.trim();
                if !name.is_empty() {
                    if let Ok(Some(asset)) = self.assets.resolve_loose_gim(&mut self.vfs, name) {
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
                let dx = args.get(1).copied().unwrap_or(0) as f32;
                let dy = args.get(2).copied().unwrap_or(0) as f32;
                let frames = args.get(3).copied().unwrap_or(0).max(0) as u32;
                self.state.camera.start_pan(
                    dx.clamp(-128.0, 128.0),
                    dy.clamp(-128.0, 128.0),
                    1.0,
                    frames * 16,
                );
            }
            // 0x53 OBJ_SCROLL: scroll/display loose cut-in object (`tag`, `[mode, dx, dy, frames]`)
            (0x53, ObjOperands::NamedStringArgs { tag, .. }) => {
                let name = tag.trim();
                if !name.is_empty() {
                    if let Ok(Some(asset)) = self.assets.resolve_loose_gim(&mut self.vfs, name) {
                        self.state.stats.cutin_resolved += 1;
                        let cmd = LayerImageCmd {
                            layer: LayerSlot::CutIn,
                            image_id: 0,
                            alpha_from: 255,
                            alpha_to: 255,
                            duration_ms: 0,
                            mode: 0,
                            scale_pct: 100,
                        };
                        self.state.layers.insert(
                            LayerSlot::CutIn,
                            VisualLayerState::from_cmd(&cmd, Some(asset)),
                        );
                    }
                }
            }
            // 0x6f / 0x71 / 0x72 / 0x74 / 0x7f: Gen 1.0 UI/demo/scene-sync markers
            (0x6f | 0x71 | 0x72 | 0x74 | 0x7f, _) => {}
            // 0x63 / 0x64 / 0x78..=0x7b / 0x7d / 0x7e: scene/UI/movie sync markers
            (0x63 | 0x64 | 0x78 | 0x79 | 0x7a | 0x7b | 0x7d | 0x7e, _) => {}
            _ => return false,
        }
        true
    }

    fn resolve_yakusoku_mp_character(&self) -> String {
        self.state
            .sos_state
            .active_character
            .clone()
            .or_else(|| {
                let stem = self.current_script_stem.as_deref().unwrap_or("");
                infer_yakusoku_mp_char_strict(stem).map(str::to_string)
            })
            .unwrap_or_else(|| "haruhi".to_string())
    }

    fn load_gen10_bg_layer(&mut self, name: &str, record_stats_and_unlock: bool) {
        match self.assets.resolve_loose_gim(&mut self.vfs, name) {
            Ok(Some(asset)) => {
                let is_cg = name.to_ascii_lowercase().starts_with("cg");
                if record_stats_and_unlock {
                    if is_cg {
                        self.state.stats.cg_resolved += 1;
                        self.state.unlocked_cgs.insert(format!(
                            "{}:{}",
                            format_disc_id(&self.disc_id),
                            name.to_ascii_lowercase()
                        ));
                    } else {
                        self.state.stats.bg_resolved += 1;
                    }
                }
                let slot = if is_cg {
                    LayerSlot::EventCg
                } else {
                    LayerSlot::Background
                };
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
            }
            Ok(None) => self.missing(Category::Asset, format!("BG {name} not found")),
            Err(err) => self.resolution_error(Category::Asset, format!("Gen 1.0 BG {name}: {err}")),
        }
    }

    /// Seeds the caller script's active background when jumping directly into a Gen 1.0
    /// continuation or S.O.S. topic script that displays dialogue before its own `0x36 BG_SHOW`.
    pub(super) fn seed_gen10_inherited_bg(&mut self, script_id: usize) {
        let Some(ir) = self.ir_cache.get(&script_id) else {
            return;
        };
        if !script_needs_inherited_bg(ir) {
            return;
        }
        let Some(target_stem) = self
            .resolved_scripts
            .get(script_id)
            .map(|r| normalize_script_stem(&r.stem))
        else {
            return;
        };
        if self.gen10_parent_index.is_none() {
            self.gen10_parent_index = Some(self.build_gen10_parent_index());
        }
        let mut visited = HashSet::new();
        if let Some(bg_tag) = self.resolve_gen10_inherited_bg(&target_stem, 0, &mut visited) {
            self.load_gen10_bg_layer(&bg_tag, false);
        }
    }

    fn build_gen10_parent_index(&mut self) -> Gen10ParentIndex {
        let mut index = Gen10ParentIndex::default();
        let script_by_stem: HashMap<String, usize> = self
            .resolved_scripts
            .iter()
            .map(|r| (normalize_script_stem(&r.stem), r.script_id))
            .collect();

        for (btd_stem, rel_path) in self.assets.loose_btd_paths() {
            let parent_stem = format!("s_{btd_stem}");
            if !script_by_stem.contains_key(&parent_stem) {
                continue;
            }
            let Ok(raw) = self.vfs.read_virtual(&rel_path) else {
                continue;
            };
            let Ok(table) = BtdTopicTable::parse(&raw) else {
                continue;
            };
            for grp in table.groups {
                for ch in grp.choices {
                    let tgt = normalize_script_stem(&ch.target_script);
                    if tgt.is_empty() || tgt == parent_stem {
                        continue;
                    }
                    let parents = index.btd_topic_parents.entry(tgt).or_default();
                    if !parents.contains(&parent_stem) {
                        parents.push(parent_stem.clone());
                    }
                }
            }
        }

        let script_count = self.resolved_scripts.len();
        for sid in 0..script_count {
            let src_stem = normalize_script_stem(&self.resolved_scripts[sid].stem);
            let Ok(obj) = self.parse_obj_v1(sid) else {
                continue;
            };
            for (insn_idx, insn) in obj.instructions.iter().enumerate() {
                if insn.opcode == 0x18 {
                    if let Some(ref tgt_name) = insn.text {
                        let tgt = normalize_script_stem(tgt_name);
                        if !tgt.is_empty() && tgt != src_stem {
                            index
                                .jump_parents
                                .entry(tgt)
                                .or_default()
                                .push((src_stem.clone(), insn_idx));
                        }
                    }
                }
            }
        }
        index
    }

    fn resolve_gen10_inherited_bg(
        &mut self,
        target_stem: &str,
        depth: usize,
        visited: &mut HashSet<String>,
    ) -> Option<String> {
        const MAX_DEPTH: usize = 3;
        if depth >= MAX_DEPTH || !visited.insert(target_stem.to_string()) {
            return None;
        }
        let (btd_parents, jump_parents) = {
            let idx = self.gen10_parent_index.as_ref()?;
            (
                idx.btd_topic_parents
                    .get(target_stem)
                    .cloned()
                    .unwrap_or_default(),
                idx.jump_parents
                    .get(target_stem)
                    .cloned()
                    .unwrap_or_default(),
            )
        };

        for parent_stem in &btd_parents {
            if let Some(sid) = self.find_script_flexible(parent_stem) {
                if let Ok(obj) = self.parse_obj_v1(sid) {
                    let Some(sos_idx) = obj.instructions.iter().position(|i| i.opcode == 0x20)
                    else {
                        continue;
                    };
                    if let Some(bg) = active_bg_before_index(&obj, sos_idx) {
                        return Some(bg);
                    }
                }
            }
            if let Some(bg) = self.resolve_gen10_inherited_bg(parent_stem, depth + 1, visited) {
                return Some(bg);
            }
        }

        for (parent_stem, jmp_idx) in &jump_parents {
            if let Some(sid) = self.find_script_flexible(parent_stem) {
                if let Ok(obj) = self.parse_obj_v1(sid) {
                    if let Some(bg) = active_bg_before_index(&obj, *jmp_idx) {
                        return Some(bg);
                    }
                }
            }
            if let Some(bg) = self.resolve_gen10_inherited_bg(parent_stem, depth + 1, visited) {
                return Some(bg);
            }
        }
        None
    }

    fn launch_gen10_sos_talk(&mut self, btd_name: &str) {
        self.state.stats.mp_commands_handled += 1;
        let btd_clean = btd_name.trim();
        self.state.sos_state.active = true;
        if !btd_clean.is_empty() {
            self.state.sos_state.active_btd = Some(btd_clean.to_string());
        }
        let inferred_char = infer_yakusoku_mp_char(btd_clean);
        self.state.sos_state.active_character = Some(inferred_char.to_string());
        self.load_mp_v1_actor(inferred_char);

        if btd_clean.is_empty() {
            return;
        }
        let result = self.assets.load_btd_table(&mut self.vfs, btd_clean);
        if let Some(table) = self.resolved(
            Category::Subsystem,
            format_args!("S.O.S. BTD {btd_clean}"),
            result,
        ) {
            let mut slots = Vec::new();
            let mut targets = Vec::new();
            for (gi, grp) in table.groups.iter().enumerate() {
                let mut opts = Vec::new();
                let mut grp_targets = Vec::new();
                for ch in &grp.choices {
                    let label = if ch.text.trim().is_empty() {
                        ch.target_script.clone()
                    } else {
                        ch.text.clone()
                    };
                    opts.push(TopicMenuOption {
                        label,
                        flag: u32::from(ch.flags),
                        emotion_targets: [0; 8],
                    });
                    let deltas = [
                        ch.mood_weights[0] as i8,
                        ch.mood_weights[1] as i8,
                        ch.mood_weights[2] as i8,
                        ch.mood_weights[3] as i8,
                    ];
                    grp_targets.push((ch.target_script.clone(), deltas));
                }
                if !opts.is_empty() {
                    slots.push(MpTopicSlot {
                        slot_id: gi as u32,
                        title: if grp.category.trim().is_empty() {
                            format!("S.O.S. Topic #{}", gi + 1)
                        } else {
                            grp.category.clone()
                        },
                        options: opts,
                    });
                    targets.push(grp_targets);
                }
            }
            if !slots.is_empty() {
                let m = self.state.sos_state.mood;
                let header = format!(
                    "S.O.S. ({})  Tension:{}  Mood:{}/{}/{}/{}",
                    inferred_char, self.state.sos_state.tension, m[0], m[1], m[2], m[3]
                );
                self.pending_sos_btd_menu = Some(MpTopicPresentation {
                    character_key: inferred_char.to_string(),
                    emotion_level: MpEmotionLevel::Joy1,
                    emotion_state_index: 0,
                    custom_header: Some(header),
                    dispatch: TopicMenuDispatch::YakusokuSos { targets },
                    slots,
                    selected_topic: 0,
                    expanded_topic: None,
                    selected_option: 0,
                });
            }
        }
    }

    /// Handles `CpkAno` (*Anohana*) sprite control (`0x00E7`), window mode (`0x00F9`),
    /// layer toggle (`0x00DB`), and time-of-day (`0x00DF`) commands. Returns `true` if handled.
    pub(super) fn handle_cpk_ano_game_command(
        &mut self,
        opcode: u16,
        operands: &ObjOperands,
    ) -> bool {
        let ObjOperands::FixedI32(vals) = operands else {
            return false;
        };
        match opcode {
            // (0x00, 0xFF) Label anchor / scene header (resolved in `AnoScript::to_ir`)
            0x00FF => true,
            // (0x00, 0xD8) Chapter / transition marker
            0x00D8 => true,
            // (0x00, 0xDF) Time-of-day header marker (`0..=3`)
            0x00DF => true,
            // (0x00, 0xDB) Layer/transition toggle (`0..=2`)
            0x00DB => true,
            // (0x00, 0xE0) Scene-end toggle
            0x00E0 => true,
            // (0x00, 0xE4) Memory / event trigger
            0x00E4 => true,
            // (0x00, 0xF0) Mode toggle
            0x00F0 => true,
            // (0x00, 0xF9) Dialogue window mode `(style, open)`
            0x00F9 => {
                let open = vals.get(1).copied().unwrap_or(1) != 0;
                self.state.window_open = open;
                self.state.window_target_alpha = if open { 1.0 } else { 0.0 };
                true
            }
            // (0x00, 0xE7) Sprite control `[slot, sub, params...]`
            0x00E7 => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u16;
                let sub = vals.get(1).copied().unwrap_or(0);
                let Some(p) = self.state.portraits.get_mut(&slot) else {
                    return true;
                };
                match sub {
                    // Position `(dur_frames, x_left, y_top)` — signed 16-bit virtual PSP coords.
                    0 => {
                        let dur_ms = vals.get(2).copied().unwrap_or(0).max(0) as u32 * 16;
                        let x_left = vals.get(3).copied().unwrap_or(0) as u16 as i16 as f32;
                        let y_top = vals.get(4).copied().unwrap_or(0) as u16 as i16 as f32;
                        let body_w = p
                            .layout
                            .as_ref()
                            .map(|l| l.canvas_size[0])
                            .or_else(|| {
                                p.layers
                                    .as_ref()
                                    .and_then(|ls| ls.first())
                                    .map(|g| g.width as f32)
                            })
                            .unwrap_or(256.0);
                        p.move_to(x_left + body_w * 0.5, y_top, dur_ms);
                    }
                    // Scale/move tween `(dur, sx, sy, ex, ey)`
                    1 => {
                        let dur_ms = vals.get(2).copied().unwrap_or(0).max(0) as u32 * 16;
                        let end_x = vals.get(5).copied().unwrap_or(0) as u16 as i16 as f32;
                        let end_y = vals.get(6).copied().unwrap_or(0) as u16 as i16 as f32;
                        let body_w = p.layout.as_ref().map(|l| l.canvas_size[0]).unwrap_or(256.0);
                        p.move_to(end_x + body_w * 0.5, end_y, dur_ms);
                    }
                    // Reset/stop tween
                    2 => {}
                    // Face expression index (`1..=4` -> 0-based `0..4`)
                    3 => {
                        let expr = vals.get(2).copied().unwrap_or(1).max(1) as u32;
                        p.expression_id = (expr - 1) % 4;
                    }
                    // Hide / fade-out `(dur_frames)`
                    4 => {
                        let dur_ms = vals.get(2).copied().unwrap_or(0).max(0) as u32 * 16;
                        p.fade_out(dur_ms);
                    }
                    // Show / fade-in `(dur_frames)`
                    5 => {
                        let dur_ms = vals.get(2).copied().unwrap_or(0).max(0) as u32 * 16;
                        p.show(if dur_ms == 0 { 255 } else { 0 }, 255, dur_ms);
                    }
                    // Z-order / draw priority (`0..=9`)
                    9 => {}
                    // Flip/mode flag (`0..=1`)
                    10 => {}
                    _ => {}
                }
                true
            }
            _ => false,
        }
    }

    /// Handles Gen 2.0b (*Suzumiya Haruhi no Tsuisou*) S.O.S. II, Timeline Phase-Jump,
    /// Item/Hint, Mikuru Hint Mail, and Chapter Banner commands. Returns `true` if handled.
    pub(super) fn handle_gen20b_game_command(
        &mut self,
        opcode: u16,
        operands: &ObjOperands,
    ) -> bool {
        match (opcode, operands) {
            // OP 1100: Phase-Jump bookmark / node unlock
            (1100, ObjOperands::FixedI32(vals)) => {
                let bm_id = vals.first().copied().unwrap_or(0);
                let tag = format!("PHASE_BM_{bm_id:03}");
                self.state.visited_flowchart_nodes.insert(tag.clone());
                if !self.state.sos2_state.bookmarks.contains(&tag) {
                    self.state.sos2_state.bookmarks.push(tag);
                }
                true
            }
            // OP 1200: TIMELINE_MODE
            (1200, ObjOperands::FixedI32(vals)) => {
                let mode = vals.first().copied().unwrap_or(0);
                self.state.sos2_state.active = mode != 0;
                true
            }
            // OP 1300: SOS2_ITEM_HINT — item acquisition & clue prompt backed by `itemlist.csv`
            (
                1300,
                ObjOperands::Sos2ItemHint {
                    subcmd,
                    args,
                    label,
                },
            ) => {
                let item_id = args.first().copied().unwrap_or(0).max(0) as usize;
                if let Some(ref lbl) = label {
                    if !lbl.trim().is_empty() {
                        self.state.banner_text = Some(lbl.clone());
                        self.state.banner_remaining_secs = 3.5;
                    }
                }
                if *subcmd == 0 || *subcmd == 1 {
                    if let Some(ref tbl) = self.tables.item_list {
                        if let Some(entry) = tbl.entries.iter().find(|e| e.index == item_id) {
                            if !self.state.inventory.iter().any(|i| i.item_id == item_id) {
                                self.state.inventory.push(InventoryItem {
                                    item_id,
                                    tag: format!("SOS2_ITM_{item_id:03}"),
                                    name: entry.name.clone(),
                                    description: entry.description.clone(),
                                });
                                self.state.banner_text =
                                    Some(format!("アイテム入手: {}", entry.name));
                                self.state.banner_remaining_secs = 3.5;
                            }
                        }
                    }
                }
                true
            }
            // OP 1400: SOS2_SCENE_PHASE — timeline day/clock update & Scene Union `.funi` launch
            (
                1400,
                ObjOperands::Sos2ScenePhase {
                    subcmd,
                    param,
                    funi_name,
                    scene_name,
                },
            ) => {
                match *subcmd {
                    0 => {
                        // Verified across `ULJS-00371` scripts: packed `u32` is
                        // `(day << 24) | (hhmm << 8) | phase_sub`
                        // (e.g. `0x01038402` -> Day 1, 900 -> 09:00, sub=2).
                        let raw = *param;
                        let day = ((raw >> 24) & 0xFF).max(1) as u8;
                        let hhmm = (raw >> 8) & 0xFFFF;
                        let hour = ((hhmm / 100) as u8).min(23);
                        let minute = ((hhmm % 100) as u8).min(59);
                        self.state.sos2_state.day = day;
                        self.state.sos2_state.hour = hour;
                        self.state.sos2_state.minute = minute;
                        self.state.calendar_date = Some((day, 12, (17 + day).min(31)));
                        let phase_lbl = self.state.sos2_state.phase_id.as_deref().unwrap_or("A01");
                        self.state.location_name = Some(format!(
                            "Phase {phase_lbl} • Day {day} {hour:02}:{minute:02}"
                        ));
                    }
                    3 => {
                        let target = funi_name
                            .as_deref()
                            .or(scene_name.as_deref())
                            .unwrap_or("Union_MAP01");
                        self.state.sos2_state.active_scene_union = Some(target.to_string());
                        self.load_funi_actor(target, 0, scene_name.as_deref(), &[]);
                    }
                    4 => {
                        self.state.sos2_state.active_scene_union = None;
                    }
                    _ => {}
                }
                true
            }
            // OP 1600: Mikuru Hint Mail trigger backed by `hintmail.csv`
            (1600, ObjOperands::FixedI32(vals)) => {
                let mail_idx = vals.first().copied().unwrap_or(0).max(0) as usize;
                if let Some(mail) = self.tables.hint_mails.get(mail_idx).cloned() {
                    if !self
                        .state
                        .sos2_state
                        .received_hint_mails
                        .contains(&mail_idx)
                    {
                        self.state.sos2_state.received_hint_mails.push(mail_idx);
                    }
                    let lines: Vec<String> = mail.body.lines().map(str::to_string).collect();
                    self.state.document_popup = Some(OreimoDocumentPopup {
                        kind: OreimoDocumentKind::MailBbs,
                        visible: true,
                        title: Some(mail.subject),
                        author: Some(format!("{} -> {}", mail.sender, mail.recipient)),
                        date: Some(format!("{} {} ({})", mail.day, mail.time, mail.location)),
                        lines,
                    });
                    self.pending_document_yield = true;
                }
                true
            }
            // OP 1701..1703: S.O.S. II topic flag & session open/close
            (1701, ObjOperands::FixedI32(vals)) => {
                self.state.stats.mp_commands_handled += 1;
                let sub = vals.first().copied().unwrap_or(0);
                let topic_id = vals.get(1).copied().unwrap_or(0).max(0) as u32;
                self.state.sos2_state.topic_flags.insert(topic_id, sub);
                true
            }
            (1702, _) => {
                self.state.stats.mp_commands_handled += 1;
                self.state.sos2_state.active = true;
                true
            }
            (1703, _) => {
                self.state.stats.mp_commands_handled += 1;
                self.state.sos2_state.active = false;
                true
            }
            // OP 1800: SOS2_CHAPTER_BANNER
            (1800, ObjOperands::Sos2ChapterBanner { asset_name, .. }) => {
                if !asset_name.trim().is_empty() {
                    let clean = asset_name.trim().to_string();
                    self.state.chapter_title = Some(clean.clone());
                    match self.assets.resolve_seekmap_gim(&mut self.vfs, &clean) {
                        Ok(Some(asset)) => {
                            if let Some(gim) = asset.layers.first().cloned() {
                                self.state.banner_texture_key = Some(asset.path);
                                self.state.banner_texture = Some(Arc::new(gim));
                                self.state.banner_text = None;
                            } else {
                                self.state.banner_texture_key = None;
                                self.state.banner_texture = None;
                                self.state.banner_text = Some(clean.clone());
                            }
                        }
                        _ => {
                            self.state.banner_texture_key = None;
                            self.state.banner_texture = None;
                            self.state.banner_text = Some(clean.clone());
                        }
                    }
                    self.state.banner_remaining_secs = 3.5;
                    self.state.visited_flowchart_nodes.insert(clean);
                }
                true
            }
            // OP 1900: Gen 2.0b tutorial / overlay mode toggle (`[1, 0]` enable, `[0, 0]` disable)
            (1900, ObjOperands::FixedI32(vals)) => {
                let enabled = vals.first().copied().unwrap_or(0) != 0;
                self.state.sos2_state.active = enabled;
                true
            }
            // OP 2200: ENDING_COMPLETE
            (2200, ObjOperands::FixedI32(vals)) => {
                let end_id = vals.first().copied().unwrap_or(0);
                self.state.cleared_endings.insert(format!(
                    "{}:SOS2_END_{end_id:03}",
                    format_disc_id(&self.disc_id)
                ));
                true
            }
            _ => false,
        }
    }
}

fn vol_envelope_to_voicepack_entry(name: &str, env: &ogw_audio::VolEnvelope) -> VoicePackEntry {
    let steps: Vec<u8> = env.steps.iter().map(|&v| u8::from(v >= 0.12)).collect();
    let duration_ms = if env.duration_ms > 0 {
        env.duration_ms
    } else {
        (steps.len() as u32) * 16
    };
    VoicePackEntry {
        index: 0,
        name: Some(name.to_string()),
        duration_ms,
        steps,
    }
}

fn yakusoku_chara_id_to_mp_name(id: i32) -> Option<&'static str> {
    match id {
        2 => Some("haruhi"),
        3 => Some("mikuru"),
        4 => Some("nagato"),
        5 => Some("koizumi"),
        6 => Some("turuya"),
        7 => Some("shamisen"),
        _ => None,
    }
}

pub(super) fn infer_yakusoku_mp_char_strict(stem: &str) -> Option<&'static str> {
    let low = stem.trim().to_ascii_lowercase();
    if low.contains("mik") {
        Some("mikuru")
    } else if low.contains("nag") || low.contains("yuk") {
        Some("nagato")
    } else if low.contains("koi") {
        Some("koizumi")
    } else if low.contains("tur") || low.contains("tsu") {
        Some("turuya")
    } else if low.contains("sha") || low.contains("shm") {
        Some("shamisen")
    } else if low.contains("har") {
        Some("haruhi")
    } else {
        None
    }
}

fn infer_yakusoku_mp_char(btd_name: &str) -> &'static str {
    infer_yakusoku_mp_char_strict(btd_name).unwrap_or("haruhi")
}

fn normalize_script_stem(name: &str) -> String {
    let low = name.trim().to_ascii_lowercase();
    low.strip_suffix(".dat").unwrap_or(&low).to_string()
}

/// Returns `true` if `ir` has at least one reachable entry path that presents dialogue
/// (`IrOp::ShowDialogue`) before displaying a background (`0x36 BG_SHOW`) or after clearing it
/// with a matching `0x37 BG_HIDE`.
pub(super) fn script_needs_inherited_bg(ir: &IrScript) -> bool {
    const MAX_VISITS: usize = 512;
    const MAX_CALL_DEPTH: usize = 4;

    let mut stack: Vec<(usize, Vec<usize>, Option<String>)> = vec![(0, Vec::new(), None)];
    let mut visited: HashSet<(usize, Vec<usize>, Option<String>)> = HashSet::new();

    while let Some((mut pc, mut call_stack, mut active_bg)) = stack.pop() {
        while let Some(insn) = ir.instructions.get(pc) {
            if visited.len() >= MAX_VISITS {
                return false;
            }
            let state_key = (pc, call_stack.clone(), active_bg.clone());
            if !visited.insert(state_key) {
                break;
            }
            match &insn.op {
                IrOp::GameCommand {
                    opcode: 0x36,
                    operands: ObjOperands::NamedStringArgs { tag, .. },
                    ..
                } => {
                    let clean = tag.trim();
                    if !clean.is_empty() {
                        active_bg = Some(clean.to_ascii_lowercase());
                    }
                    pc += 1;
                }
                IrOp::GameCommand {
                    opcode: 0x37,
                    operands: ObjOperands::NamedStringArgs { tag, .. },
                    ..
                } => {
                    let clean = tag.trim();
                    if clean.is_empty()
                        || active_bg
                            .as_deref()
                            .is_some_and(|bg| bg.eq_ignore_ascii_case(clean))
                    {
                        active_bg = None;
                    }
                    pc += 1;
                }
                IrOp::ShowDialogue { .. } => {
                    if active_bg.is_none() {
                        return true;
                    }
                    break;
                }
                IrOp::Jump { target_insn } => {
                    pc = *target_insn;
                }
                IrOp::CallLocal { target_insn } => {
                    if call_stack.len() < MAX_CALL_DEPTH {
                        call_stack.push(pc + 1);
                        pc = *target_insn;
                    } else {
                        pc += 1;
                    }
                }
                IrOp::RetLocal => {
                    if let Some(ret_pc) = call_stack.pop() {
                        pc = ret_pc;
                    } else {
                        break;
                    }
                }
                IrOp::BranchIf { target_insn, .. } => {
                    stack.push((*target_insn, call_stack.clone(), active_bg.clone()));
                    pc += 1;
                }
                IrOp::Choice { options, .. } => {
                    if options.is_empty() {
                        pc += 1;
                    } else {
                        for opt in options {
                            stack.push((
                                opt.target_insn as usize,
                                call_stack.clone(),
                                active_bg.clone(),
                            ));
                        }
                        break;
                    }
                }
                IrOp::Return | IrOp::JumpScript { .. } | IrOp::JumpScriptByName { .. } => break,
                _ => {
                    pc += 1;
                }
            }
        }
    }
    false
}

/// Walks `obj` control flow from instruction 0 and returns the active `0x36 BG_SHOW` tag
/// carried along a reachable path into `limit_idx`, ignoring dead/terminated branches
/// (`0x00 END`, `0x16 END_SCENE`, `0x31 RETURN_TITLE`, and other `0x18 JMP_SCRIPT` exits)
/// and clearing on empty or tag-matching `0x37 BG_HIDE`.
pub(super) fn active_bg_before_index(obj: &ObjV1Script, limit_idx: usize) -> Option<String> {
    const MAX_VISITS: usize = 4096;

    let mut stack: Vec<(usize, Option<String>)> = vec![(0, None)];
    let mut visited: HashSet<(usize, Option<String>)> = HashSet::new();

    while let Some((mut pc, mut active_bg)) = stack.pop() {
        while let Some(insn) = obj.instructions.get(pc) {
            if pc == limit_idx {
                if active_bg.is_some() {
                    return active_bg;
                }
                break;
            }
            if visited.len() >= MAX_VISITS {
                return None;
            }
            if !visited.insert((pc, active_bg.clone())) {
                break;
            }
            match insn.opcode {
                0x36 => {
                    if let Some(ref tag) = insn.text {
                        let clean = tag.trim();
                        if !clean.is_empty() {
                            active_bg = Some(clean.to_string());
                        }
                    }
                    pc += 1;
                }
                0x37 => {
                    let clean = insn.text.as_deref().map(str::trim).unwrap_or("");
                    if clean.is_empty()
                        || active_bg
                            .as_deref()
                            .is_some_and(|bg| bg.eq_ignore_ascii_case(clean))
                    {
                        active_bg = None;
                    }
                    pc += 1;
                }
                0x13 => {
                    if let Some(tgt) = insn.target_index {
                        pc = tgt;
                    } else {
                        break;
                    }
                }
                0x12 | 0x1e => {
                    if let Some(tgt) = insn.target_index {
                        stack.push((tgt, active_bg.clone()));
                    }
                    pc += 1;
                }
                0x1c => {
                    let mut k = pc + 1;
                    let mut had_option = false;
                    while let Some(next) = obj.instructions.get(k) {
                        if next.opcode == 0x11 {
                            had_option = true;
                            if let Some(tgt) = next.target_index {
                                stack.push((tgt, active_bg.clone()));
                            }
                            k += 1;
                        } else {
                            break;
                        }
                    }
                    if had_option {
                        break;
                    }
                    pc = k;
                }
                0x00 | 0x16 | 0x18 | 0x31 => break,
                _ => {
                    pc += 1;
                }
            }
        }
    }
    None
}
