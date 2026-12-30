use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::moc::{BlendMode, Deformer, MocModel, PivotManager};
use crate::mtn::{MotionClip, MotionPlayer};

/// Single evaluated, draw-order-sorted textured triangle mesh in `.moc` canvas coordinates.
#[derive(Debug, Clone)]
pub struct DrawMesh {
    pub drawable_index: usize,
    pub id: String,
    pub texture_index: u32,
    pub draw_order: i32,
    pub opacity: f32,
    pub blend_mode: BlendMode,
    /// Deformed 2D vertex positions in `.moc` canvas coordinates (`0..canvas_width`, `0..canvas_height`).
    pub positions: Vec<[f32; 2]>,
    /// Normalized top-down texture UV coordinates `[u, v]` matching `positions`.
    pub uvs: Vec<[f32; 2]>,
    /// Triangle index list (`indices.len() % 3 == 0`).
    pub indices: Vec<u16>,
}

/// Canonical Oreimo `OP 1500 subcmd 6` facial expression presets (verified via `AASTARTPOINT`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum ExpressionPreset {
    Nasi = 0,
    Hohoemi = 1,
    Zyoukigen = 2,
    Warai = 3,
    Hukigen = 4,
    Ikari = 5,
    Kanasi = 6,
    Konwaku = 7,
    Naki = 8,
    Kuyasi = 9,
    Moeru = 10,
    Odoroki = 11,
    Akire = 12,
    Sinken = 13,
    Mukiryoku = 14,
    Tere = 15,
    Terekakusi = 16,
}

impl ExpressionPreset {
    pub fn from_id(id: u32) -> Self {
        match id {
            1 => Self::Hohoemi,
            2 => Self::Zyoukigen,
            3 => Self::Warai,
            4 => Self::Hukigen,
            5 => Self::Ikari,
            6 => Self::Kanasi,
            7 => Self::Konwaku,
            8 => Self::Naki,
            9 => Self::Kuyasi,
            10 => Self::Moeru,
            11 => Self::Odoroki,
            12 => Self::Akire,
            13 => Self::Sinken,
            14 => Self::Mukiryoku,
            15 => Self::Tere,
            16 => Self::Terekakusi,
            _ => Self::Nasi,
        }
    }

    pub fn from_name_or_id(s: &str) -> Self {
        if let Ok(id) = s.trim().parse::<u32>() {
            return Self::from_id(id);
        }
        match s.trim().to_ascii_uppercase().as_str() {
            "HOHOEMI" => Self::Hohoemi,
            "ZYOUKIGEN" => Self::Zyoukigen,
            "WARAI" => Self::Warai,
            "HUKIGEN" => Self::Hukigen,
            "IKARI" => Self::Ikari,
            "KANASI" => Self::Kanasi,
            "KONWAKU" => Self::Konwaku,
            "NAKI" => Self::Naki,
            "KUYASI" => Self::Kuyasi,
            "MOERU" => Self::Moeru,
            "ODOROKI" => Self::Odoroki,
            "AKIRE" => Self::Akire,
            "SINKEN" => Self::Sinken,
            "MUKIRYOKU" => Self::Mukiryoku,
            "TERE" => Self::Tere,
            "TEREKAKUSI" => Self::Terekakusi,
            _ => Self::Nasi,
        }
    }

    /// Returns lightweight facial parameter targets (`(param_id, target_value)`) representing this expression.
    fn param_targets(self) -> &'static [(&'static str, f32)] {
        match self {
            Self::Nasi => &[],
            Self::Hohoemi => &[
                ("PARAM_MOUTH_FORM", 0.7),
                ("PARAM_BROW_L_Y", 0.2),
                ("PARAM_BROW_R_Y", 0.2),
            ],
            Self::Zyoukigen => &[
                ("PARAM_MOUTH_FORM", 0.9),
                ("PARAM_BROW_L_Y", 0.4),
                ("PARAM_BROW_R_Y", 0.4),
                ("PARAM_EYE_L_SMILE", 0.6),
                ("PARAM_EYE_R_SMILE", 0.6),
            ],
            Self::Warai => &[
                ("PARAM_MOUTH_FORM", 1.0),
                ("PARAM_EYE_L_OPEN", 0.75),
                ("PARAM_EYE_R_OPEN", 0.75),
                ("PARAM_EYE_L_SMILE", 1.0),
                ("PARAM_EYE_R_SMILE", 1.0),
                ("PARAM_BROW_L_Y", 0.5),
                ("PARAM_BROW_R_Y", 0.5),
            ],
            Self::Hukigen => &[
                ("PARAM_MOUTH_FORM", -0.6),
                ("PARAM_BROW_L_Y", -0.35),
                ("PARAM_BROW_R_Y", -0.35),
                ("PARAM_BROW_L_ANGLE", -0.4),
                ("PARAM_BROW_R_ANGLE", -0.4),
            ],
            Self::Ikari => &[
                ("PARAM_MOUTH_FORM", -0.9),
                ("PARAM_BROW_L_Y", -0.7),
                ("PARAM_BROW_R_Y", -0.7),
                ("PARAM_BROW_L_ANGLE", -0.85),
                ("PARAM_BROW_R_ANGLE", -0.85),
                ("PARAM_BROW_L_FORM", -0.6),
                ("PARAM_BROW_R_FORM", -0.6),
            ],
            Self::Kanasi => &[
                ("PARAM_MOUTH_FORM", -0.5),
                ("PARAM_BROW_L_Y", -0.3),
                ("PARAM_BROW_R_Y", -0.3),
                ("PARAM_BROW_L_ANGLE", 0.7),
                ("PARAM_BROW_R_ANGLE", 0.7),
                ("PARAM_EYE_L_OPEN", 0.8),
                ("PARAM_EYE_R_OPEN", 0.8),
            ],
            Self::Konwaku => &[
                ("PARAM_MOUTH_FORM", -0.35),
                ("PARAM_BROW_L_ANGLE", 0.6),
                ("PARAM_BROW_R_ANGLE", 0.6),
                ("PARAM_BROW_L_FORM", -0.4),
                ("PARAM_BROW_R_FORM", -0.4),
            ],
            Self::Naki => &[
                ("PARAM_MOUTH_FORM", -0.7),
                ("PARAM_BROW_L_ANGLE", 0.9),
                ("PARAM_BROW_R_ANGLE", 0.9),
                ("PARAM_EYE_L_OPEN", 0.65),
                ("PARAM_EYE_R_OPEN", 0.65),
            ],
            Self::Kuyasi => &[
                ("PARAM_MOUTH_FORM", -0.8),
                ("PARAM_BROW_L_ANGLE", -0.5),
                ("PARAM_BROW_R_ANGLE", -0.5),
                ("PARAM_BROW_L_FORM", -0.8),
                ("PARAM_BROW_R_FORM", -0.8),
            ],
            Self::Moeru => &[
                ("PARAM_MOUTH_FORM", 0.8),
                ("PARAM_BROW_L_Y", 0.5),
                ("PARAM_BROW_R_Y", 0.5),
                ("PARAM_EYE_BALL_FORM_01", 1.0),
                ("PARAM_TERE", 0.5),
            ],
            Self::Odoroki => &[
                ("PARAM_BROW_L_Y", 0.85),
                ("PARAM_BROW_R_Y", 0.85),
                ("PARAM_EYE_L_OPEN", 1.0),
                ("PARAM_EYE_R_OPEN", 1.0),
                ("PARAM_MOUTH_FORM", -0.2),
            ],
            Self::Akire => &[
                ("PARAM_EYE_L_OPEN", 0.6),
                ("PARAM_EYE_R_OPEN", 0.6),
                ("PARAM_BROW_L_Y", -0.25),
                ("PARAM_BROW_R_Y", -0.25),
                ("PARAM_MOUTH_FORM", -0.3),
            ],
            Self::Sinken => &[
                ("PARAM_BROW_L_Y", -0.4),
                ("PARAM_BROW_R_Y", -0.4),
                ("PARAM_BROW_L_ANGLE", -0.35),
                ("PARAM_BROW_R_ANGLE", -0.35),
                ("PARAM_MOUTH_FORM", -0.2),
            ],
            Self::Mukiryoku => &[
                ("PARAM_EYE_L_OPEN", 0.45),
                ("PARAM_EYE_R_OPEN", 0.45),
                ("PARAM_BROW_L_Y", -0.5),
                ("PARAM_BROW_R_Y", -0.5),
                ("PARAM_MOUTH_FORM", -0.4),
            ],
            Self::Tere => &[
                ("PARAM_TERE", 1.0),
                ("PARAM_MOUTH_FORM", 0.4),
                ("PARAM_BROW_L_ANGLE", 0.35),
                ("PARAM_BROW_R_ANGLE", 0.35),
            ],
            Self::Terekakusi => &[
                ("PARAM_TERE", 1.0),
                ("PARAM_BROW_L_ANGLE", -0.35),
                ("PARAM_BROW_R_ANGLE", -0.35),
                ("PARAM_MOUTH_FORM", -0.4),
                ("PARAM_EYE_BALL_X", 0.5),
            ],
        }
    }
}

/// Oreimo `OP 1500 subcmd 5` O.I.S. behavioral hint tell animations (verified via `AASTARTPOINT`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
pub enum OisHintKind {
    #[default]
    NoHint = 0,
    MesenHazushi = 1,
    Sowasowa = 2,
    MayuPikupiku = 3,
    YubiTonton = 4,
    Purupuru = 5,
    Utsumuki = 6,
    UtsumukiChirami = 7,
    ManamiMojimoji = 8,
    SaoriKakikaki = 9,
    AyaseOnegai = 10,
    Migimuki = 11,
    Hidarimuki = 12,
}

impl OisHintKind {
    pub fn from_id(id: u32) -> Self {
        match id {
            1 => Self::MesenHazushi,
            2 => Self::Sowasowa,
            3 => Self::MayuPikupiku,
            4 => Self::YubiTonton,
            5 => Self::Purupuru,
            6 => Self::Utsumuki,
            7 => Self::UtsumukiChirami,
            8 => Self::ManamiMojimoji,
            9 => Self::SaoriKakikaki,
            10 => Self::AyaseOnegai,
            11 => Self::Migimuki,
            12 => Self::Hidarimuki,
            _ => Self::NoHint,
        }
    }
}

#[derive(Debug, Clone)]
enum EvaluatedDeformer {
    Warp {
        row: usize,
        col: usize,
        /// Control points in the deformer's parent local space (`(row + 1) * (col + 1)` points).
        local_points: Vec<[f32; 2]>,
    },
    Rotation {
        /// Canvas-space origin `(total_ox, total_oy)`.
        origin: [f32; 2],
        /// Composed scale `(total_sx, total_sy)`.
        scale: [f32; 2],
        /// Composed angle in degrees (clockwise in Y-down canvas space).
        angle_deg: f32,
        cos: f32,
        sin: f32,
    },
}

/// Real-time floating-point Live2D 1.x model rig evaluator.
///
/// Evaluates hierarchical warp (`BDBoxGrid`) and rotation (`BDAffine`) deformers,
/// multi-parameter pivot interpolation, `.mtn` motion blending, automatic eye blinking,
/// breathing, lip-sync (`PARAM_MOUTH_OPEN_Y`), and expression/gaze/blush/hint overlays.
pub struct Live2dModelInstance {
    model: Arc<MocModel>,
    param_values: Vec<f32>,
    param_index_map: HashMap<String, usize>,
    part_opacities: Vec<f32>,
    motion_player: MotionPlayer,

    // Procedural animation settings & state
    pub auto_blink: bool,
    pub auto_breath: bool,
    elapsed_secs: f32,
    blink_cycle_secs: f32,
    blink_interval_secs: f32,
    mouth_open: f32,

    // Script-driven facial/pose/gaze/O.I.S. overlays
    expression: ExpressionPreset,
    expression_weight: f32,
    pose_id: u32,
    pose_weight: f32,
    direction_id: u32,
    direction_weight: f32,
    hint: OisHintKind,
    blush: bool,
    yandere: bool,
    // Gen 2.0c `OP 1500` extended slot state (`sub=19`, `sub=22`, `sub=24`)
    special_state: bool,
    layer_flag: u32,
    tint_rgb: [f32; 3],
    tint_from: [f32; 3],
    tint_target: [f32; 3],
    tint_elapsed: f32,
    tint_duration: f32,
    /// When `true` (e.g. interactive slider scrubbing), suppresses motion/procedural overwrite
    /// of manually scrubbed parameters until `update` is re-enabled or motions play.
    manual_override_mask: Vec<bool>,
    /// Persistent model-variant parameter overrides (e.g. `.lbd` chunk `type=7` variant flags)
    /// that survive `play_motion`, `set_idle_motion`, and `reset_state`.
    variant_param_overrides: Vec<Option<f32>>,

    // Scratch buffers reused across frames to avoid allocations
    eval_deformers: Vec<EvaluatedDeformer>,
}

impl Live2dModelInstance {
    /// Instantiates a live rig evaluator for `model` initialized to all default parameter values.
    pub fn new(model: Arc<MocModel>) -> Self {
        let param_values: Vec<f32> = model.params.iter().map(|p| p.default).collect();
        let param_index_map: HashMap<String, usize> = model
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.clone(), i))
            .collect();
        let part_opacities: Vec<f32> = model
            .parts
            .iter()
            .map(|p| if p.visible { 1.0 } else { 0.0 })
            .collect();
        let manual_override_mask = vec![false; model.params.len()];
        let variant_param_overrides = vec![None; model.params.len()];
        let eval_deformers = vec![
            EvaluatedDeformer::Rotation {
                origin: [0.0, 0.0],
                scale: [1.0, 1.0],
                angle_deg: 0.0,
                cos: 1.0,
                sin: 0.0,
            };
            model.deformers.len()
        ];

        Self {
            model,
            param_values,
            param_index_map,
            part_opacities,
            motion_player: MotionPlayer::new(),
            auto_blink: true,
            auto_breath: true,
            elapsed_secs: 0.0,
            blink_cycle_secs: 0.0,
            blink_interval_secs: 3.6,
            mouth_open: 0.0,
            expression: ExpressionPreset::Nasi,
            expression_weight: 0.0,
            pose_id: 0,
            pose_weight: 0.0,
            direction_id: 0,
            direction_weight: 0.0,
            hint: OisHintKind::NoHint,
            blush: false,
            yandere: false,
            special_state: false,
            layer_flag: 0,
            tint_rgb: [1.0, 1.0, 1.0],
            tint_from: [1.0, 1.0, 1.0],
            tint_target: [1.0, 1.0, 1.0],
            tint_elapsed: 0.0,
            tint_duration: 0.0,
            manual_override_mask,
            variant_param_overrides,
            eval_deformers,
        }
    }

    pub fn model(&self) -> &Arc<MocModel> {
        &self.model
    }

    pub fn param_values(&self) -> &[f32] {
        &self.param_values
    }

    pub fn get_param(&self, id: &str) -> Option<f32> {
        let idx = *self.param_index_map.get(id)?;
        Some(self.param_values[idx])
    }

    /// Sets a parameter value directly by ID (clamped to `[min, max]`) and marks it manually pinned.
    pub fn set_param(&mut self, id: &str, value: f32) -> bool {
        let Some(&idx) = self.param_index_map.get(id) else {
            return false;
        };
        self.set_param_by_index(idx, value);
        true
    }

    /// Sets a parameter value directly by index (clamped to `[min, max]`) and marks it manually pinned.
    pub fn set_param_by_index(&mut self, idx: usize, value: f32) {
        if let Some(def) = self.model.params.get(idx) {
            self.param_values[idx] = value.clamp(def.min, def.max);
            self.manual_override_mask[idx] = true;
        }
    }

    /// Sets a persistent model-variant parameter override (e.g. `.lbd` chunk `type=7` flags)
    /// that survives motion playback and `reset_state`.
    pub fn set_variant_param(&mut self, id: &str, value: f32) -> bool {
        let Some(&idx) = self.param_index_map.get(id) else {
            return false;
        };
        if let Some(def) = self.model.params.get(idx) {
            let clamped = value.clamp(def.min, def.max);
            self.variant_param_overrides[idx] = Some(clamped);
            self.param_values[idx] = clamped;
            return true;
        }
        false
    }

    /// Clears manual parameter pins and resets all parameters to their `.moc` defaults
    /// (preserving persistent model-variant overrides).
    pub fn reset_params_to_default(&mut self) {
        for (i, def) in self.model.params.iter().enumerate() {
            self.param_values[i] = self.variant_param_overrides[i].unwrap_or(def.default);
            self.manual_override_mask[i] = false;
        }
    }

    /// Releases manual parameter pins so motions and procedural animations drive all parameters again.
    pub fn clear_manual_overrides(&mut self) {
        self.manual_override_mask.fill(false);
    }

    pub fn set_part_opacity(&mut self, part_id: &str, opacity: f32) {
        if let Some(idx) = self.model.find_part_index(part_id) {
            self.part_opacities[idx] = opacity.clamp(0.0, 1.0);
        }
    }

    /// Sets normalized lip-sync mouth openness (`0.0..=1.0`, drives `PARAM_MOUTH_OPEN_Y`).
    pub fn set_mouth_open(&mut self, value: f32) {
        self.mouth_open = value.clamp(0.0, 1.0);
    }

    pub fn mouth_open(&self) -> f32 {
        self.mouth_open
    }

    /// Sets facial expression preset & blend weight (`OP 1500 subcmd 6`).
    pub fn set_expression(&mut self, preset: ExpressionPreset, weight: f32) {
        self.expression = preset;
        self.expression_weight = weight.clamp(0.0, 1.0);
    }

    /// Sets pose slot (`OP 1500 subcmd 8`, drives arm/body pose params when present on the rig).
    pub fn set_pose(&mut self, pose_id: u32, weight: f32) {
        self.pose_id = pose_id;
        self.pose_weight = weight.clamp(0.0, 1.0);
    }

    /// Sets character head/gaze facing direction (`OP 1500 subcmd 9`: `0=front, 1=left, 2=right`).
    pub fn set_direction(&mut self, direction_id: u32, weight: f32) {
        self.direction_id = direction_id;
        self.direction_weight = weight.clamp(0.0, 1.0);
    }

    /// Sets O.I.S. behavioral hint animation (`OP 1500 subcmd 5`).
    pub fn set_hint(&mut self, hint: OisHintKind) {
        self.hint = hint;
    }

    /// Toggles blush overlay (`OP 1500 subcmd 10`, drives `PARAM_TERE`).
    pub fn set_blush(&mut self, enabled: bool) {
        self.blush = enabled;
    }

    /// Toggles yandere overlay (`OP 1500 subcmd 11`, drives `PARAM_YAMI`).
    pub fn set_yandere(&mut self, enabled: bool) {
        self.yandere = enabled;
    }

    /// Resets transient per-slot overlays, motion playback, tint, and parameters (`OP 1500 subcmd 15`).
    pub fn reset_state(&mut self) {
        self.expression = ExpressionPreset::Nasi;
        self.expression_weight = 0.0;
        self.pose_id = 0;
        self.pose_weight = 0.0;
        self.direction_id = 0;
        self.direction_weight = 0.0;
        self.hint = OisHintKind::NoHint;
        self.blush = false;
        self.yandere = false;
        self.mouth_open = 0.0;
        self.special_state = false;
        self.layer_flag = 0;
        self.tint_rgb = [1.0, 1.0, 1.0];
        self.tint_from = [1.0, 1.0, 1.0];
        self.tint_target = [1.0, 1.0, 1.0];
        self.tint_elapsed = 0.0;
        self.tint_duration = 0.0;
        self.motion_player = MotionPlayer::new();
        self.reset_params_to_default();
    }

    /// Sets the Gen 2.0c special slot state flag (`OP 1500 subcmd 19`).
    pub fn set_special_state(&mut self, enabled: bool) {
        self.special_state = enabled;
    }

    pub fn special_state(&self) -> bool {
        self.special_state
    }

    /// Sets the Gen 2.0c slot layer/fade flag (`OP 1500 subcmd 22`, observed values `0..=2`).
    pub fn set_layer_flag(&mut self, flag: u32) {
        self.layer_flag = flag;
    }

    pub fn layer_flag(&self) -> u32 {
        self.layer_flag
    }

    /// Sets normalized RGB multiplicative tint (`0.0..=1.0`) with an optional linear transition duration in seconds.
    pub fn set_tint_rgb(&mut self, r: f32, g: f32, b: f32, duration_secs: f32) {
        let target = [r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)];
        if duration_secs <= 0.0 {
            self.tint_rgb = target;
            self.tint_from = target;
            self.tint_target = target;
            self.tint_elapsed = 0.0;
            self.tint_duration = 0.0;
        } else {
            self.tint_from = self.tint_rgb;
            self.tint_target = target;
            self.tint_elapsed = 0.0;
            self.tint_duration = duration_secs;
        }
    }

    /// Sets 8-bit RGB multiplicative tint (`0..=255`) with an optional transition duration in milliseconds (`OP 1500 subcmd 24`).
    pub fn set_tint_u8(&mut self, r: u8, g: u8, b: u8, duration_ms: u32) {
        self.set_tint_rgb(
            r as f32 / 255.0,
            g as f32 / 255.0,
            b as f32 / 255.0,
            duration_ms as f32 / 1000.0,
        );
    }

    pub fn tint_rgb(&self) -> [f32; 3] {
        self.tint_rgb
    }

    /// Sets the looping background idle `.mtn` clip (`OP 1500 subcmd 16`).
    pub fn set_idle_motion(&mut self, clip: Arc<MotionClip>) {
        self.clear_manual_overrides();
        self.motion_player.set_idle_motion(clip);
    }

    /// Plays a `.mtn` motion clip with smooth cross-fading (`OP 1500 subcmd 4`).
    pub fn play_motion(&mut self, clip: Arc<MotionClip>, looping: bool) {
        self.clear_manual_overrides();
        let snap = self.current_param_snapshot();
        self.motion_player.play_motion(clip, looping, snap, None);
    }

    /// Stops any active one-shot motion and smoothly blends back to idle/default.
    pub fn stop_motion(&mut self) {
        let snap = self.current_param_snapshot();
        self.motion_player.stop_active(snap, 0.35);
    }

    pub fn motion_player(&self) -> &MotionPlayer {
        &self.motion_player
    }

    fn current_param_snapshot(&self) -> HashMap<String, f32> {
        self.model
            .params
            .iter()
            .enumerate()
            .map(|(i, def)| (def.id.clone(), self.param_values[i]))
            .collect()
    }

    /// Advances active motions, cross-fades, breathing, eye blinking, lip-sync, and overlays by `dt_seconds`.
    pub fn update(&mut self, dt_seconds: f32) {
        let dt = dt_seconds.max(0.0);
        self.elapsed_secs += dt;
        self.blink_cycle_secs += dt;

        // 0. Advance RGB tint transition (`OP 1500 subcmd 24`).
        if self.tint_duration > 0.0 {
            self.tint_elapsed += dt;
            if self.tint_elapsed >= self.tint_duration {
                self.tint_rgb = self.tint_target;
                self.tint_elapsed = 0.0;
                self.tint_duration = 0.0;
            } else {
                let t = (self.tint_elapsed / self.tint_duration).clamp(0.0, 1.0);
                for c in 0..3 {
                    self.tint_rgb[c] =
                        self.tint_from[c] + (self.tint_target[c] - self.tint_from[c]) * t;
                }
            }
        }

        // 1. Reset non-pinned parameters to defaults (or persistent variant overrides) before evaluating motions + overlays.
        for (i, def) in self.model.params.iter().enumerate() {
            if !self.manual_override_mask[i] {
                self.param_values[i] = self.variant_param_overrides[i].unwrap_or(def.default);
            }
        }

        // 2. Step and apply active / idle `.mtn` motion clips.
        self.motion_player.update(dt);
        let param_map = &self.param_index_map;
        let manual = &self.manual_override_mask;
        let variant_overrides = &self.variant_param_overrides;
        let mut motion_buf = self.param_values.clone();
        let driven_indices = self
            .motion_player
            .apply(&mut motion_buf, |id| param_map.get(id).copied());
        let mut breath_driven = false;
        let mut eye_driven = false;
        for idx in driven_indices {
            if !manual[idx] && variant_overrides[idx].is_none() {
                self.param_values[idx] = motion_buf[idx];
                let pid = self.model.params[idx].id.as_str();
                if pid == "PARAM_BREATH" {
                    breath_driven = true;
                } else if pid == "PARAM_EYE_L_OPEN" || pid == "PARAM_EYE_R_OPEN" {
                    eye_driven = true;
                }
            }
        }

        // 3. Apply script-driven expression / direction / pose / hint / blush / yandere overlays.
        self.apply_overlays();

        // 4. Automatic breathing (`PARAM_BREATH` sinusoidal ~3.2s cycle when not driven by motion).
        if self.auto_breath && !breath_driven {
            if let Some(&idx) = self.param_index_map.get("PARAM_BREATH") {
                if !self.manual_override_mask[idx] {
                    let wave = 0.5 + 0.5 * (self.elapsed_secs * std::f32::consts::TAU / 3.2).sin();
                    let def = &self.model.params[idx];
                    self.param_values[idx] =
                        (def.min + (def.max - def.min) * wave).clamp(def.min, def.max);
                }
            }
        }

        // 5. Automatic eye blinking (`PARAM_EYE_L_OPEN`, `PARAM_EYE_R_OPEN`).
        if self.auto_blink {
            let blink_factor = self.sample_blink_factor();
            if blink_factor < 0.999 {
                for eye_id in ["PARAM_EYE_L_OPEN", "PARAM_EYE_R_OPEN"] {
                    if let Some(&idx) = self.param_index_map.get(eye_id) {
                        if !self.manual_override_mask[idx] {
                            let cur = if eye_driven {
                                self.param_values[idx]
                            } else {
                                self.param_values[idx].max(0.0)
                            };
                            let def = &self.model.params[idx];
                            self.param_values[idx] = (cur * blink_factor).clamp(def.min, def.max);
                        }
                    }
                }
            }
        }

        // 6. Lip-sync (`PARAM_MOUTH_OPEN_Y`).
        if self.mouth_open > 0.001 {
            if let Some(&idx) = self.param_index_map.get("PARAM_MOUTH_OPEN_Y") {
                if !self.manual_override_mask[idx] {
                    let def = &self.model.params[idx];
                    let target = def.min + (def.max - def.min) * self.mouth_open;
                    self.param_values[idx] =
                        self.param_values[idx].max(target).clamp(def.min, def.max);
                }
            }
        }

        // 7. Clamp all parameters strictly within their `.moc` bounds.
        for (i, def) in self.model.params.iter().enumerate() {
            self.param_values[i] = self.param_values[i].clamp(def.min, def.max);
        }
    }

    fn sample_blink_factor(&mut self) -> f32 {
        // Closing (0.06s) -> closed hold (0.04s) -> opening (0.10s) = 0.20s blink duration.
        const BLINK_DUR: f32 = 0.20;
        if self.blink_cycle_secs >= self.blink_interval_secs + BLINK_DUR {
            self.blink_cycle_secs -= self.blink_interval_secs + BLINK_DUR;
            // Deterministic varied interval in 2.8..5.0s without external RNG.
            let hash = ((self.elapsed_secs * 13.7).sin() * 43758.547).fract().abs();
            self.blink_interval_secs = 2.8 + hash * 2.2;
        }
        let t = self.blink_cycle_secs - self.blink_interval_secs;
        if t <= 0.0 {
            1.0
        } else if t < 0.06 {
            1.0 - (t / 0.06)
        } else if t < 0.10 {
            0.0
        } else if t < BLINK_DUR {
            (t - 0.10) / 0.10
        } else {
            1.0
        }
    }

    fn blend_param_overlay(&mut self, id: &str, target: f32, weight: f32) {
        if weight <= 0.001 {
            return;
        }
        let Some(&idx) = self.param_index_map.get(id) else {
            return;
        };
        if self.manual_override_mask[idx] {
            return;
        }
        let def = &self.model.params[idx];
        let clamped_target = target.clamp(def.min, def.max);
        let cur = self.param_values[idx];
        self.param_values[idx] = cur + (clamped_target - cur) * weight.clamp(0.0, 1.0);
    }

    fn add_param_overlay(&mut self, id: &str, delta: f32) {
        let Some(&idx) = self.param_index_map.get(id) else {
            return;
        };
        if self.manual_override_mask[idx] {
            return;
        }
        let def = &self.model.params[idx];
        self.param_values[idx] = (self.param_values[idx] + delta).clamp(def.min, def.max);
    }

    fn apply_overlays(&mut self) {
        // Expression overlay (subcmd 6)
        if self.expression != ExpressionPreset::Nasi && self.expression_weight > 0.001 {
            let w = self.expression_weight;
            for &(pid, val) in self.expression.param_targets() {
                self.blend_param_overlay(pid, val, w);
            }
        }

        // Direction / gaze overlay (subcmd 9: 0=front, 1=left, 2=right)
        if self.direction_weight > 0.001 {
            let w = self.direction_weight;
            match self.direction_id {
                1 => {
                    self.blend_param_overlay("PARAM_ANGLE_X", -18.0, w);
                    self.blend_param_overlay("PARAM_EYE_BALL_X", -0.5, w);
                }
                2 => {
                    self.blend_param_overlay("PARAM_ANGLE_X", 18.0, w);
                    self.blend_param_overlay("PARAM_EYE_BALL_X", 0.5, w);
                }
                _ => {}
            }
        }

        // Pose overlay (subcmd 8: arm/body posture presets)
        if self.pose_id > 0 && self.pose_weight > 0.001 {
            let w = self.pose_weight;
            let arm_val = match self.pose_id {
                1 => 0.0,
                2 => 1.0,
                3 => -1.0,
                4 => 0.5,
                _ => 0.0,
            };
            self.blend_param_overlay("PARAM_ARM_L", arm_val, w * 0.7);
            self.blend_param_overlay("PARAM_ARM_R", arm_val, w * 0.7);
        }

        // Blush (subcmd 10) & Yandere (subcmd 11)
        if self.blush {
            self.blend_param_overlay("PARAM_TERE", 1.0, 1.0);
        }
        if self.yandere {
            self.blend_param_overlay("PARAM_YAMI", 1.0, 1.0);
            self.blend_param_overlay("PARAM_EYE_BALL_FORM_01", -1.0, 0.8);
        }

        // O.I.S. subtle procedural hint animations (subcmd 5)
        let t = self.elapsed_secs;
        match self.hint {
            OisHintKind::NoHint => {}
            OisHintKind::MesenHazushi => {
                self.add_param_overlay("PARAM_EYE_BALL_X", 0.65);
                self.add_param_overlay("PARAM_ANGLE_X", 6.0);
            }
            OisHintKind::Sowasowa => {
                self.add_param_overlay("PARAM_EYE_BALL_X", (t * 2.4).sin() * 0.55);
                self.add_param_overlay("PARAM_ANGLE_X", (t * 1.3).sin() * 7.0);
            }
            OisHintKind::MayuPikupiku => {
                let twitch = ((t * 7.0).sin().max(0.0)).powi(4) * 0.35;
                self.add_param_overlay("PARAM_BROW_L_Y", twitch);
                self.add_param_overlay("PARAM_BROW_R_Y", twitch);
            }
            OisHintKind::YubiTonton => {
                self.add_param_overlay("PARAM_YUBI", 0.5 + 0.5 * (t * 6.0).sin());
                self.add_param_overlay("PARAM_ANGLE_Z", (t * 2.0).sin() * 3.0);
            }
            OisHintKind::Purupuru => {
                self.add_param_overlay("PARAM_ANGLE_X", (t * 28.0).sin() * 1.8);
                self.add_param_overlay("PARAM_BODY_ANGLE_X", (t * 24.0).cos() * 1.2);
            }
            OisHintKind::Utsumuki => {
                self.add_param_overlay("PARAM_ANGLE_Y", -16.0);
                self.add_param_overlay("PARAM_EYE_BALL_Y", -0.4);
            }
            OisHintKind::UtsumukiChirami => {
                self.add_param_overlay("PARAM_ANGLE_Y", -15.0);
                let glance = ((t * 1.2).sin().max(0.0)).powi(3) * 0.8;
                self.add_param_overlay("PARAM_EYE_BALL_Y", -0.3 + glance);
            }
            OisHintKind::ManamiMojimoji => {
                self.add_param_overlay("PARAM_MOJIMOJI", 0.5 + 0.5 * (t * 2.5).sin());
                self.add_param_overlay("PARAM_ANGLE_Z", (t * 1.6).sin() * 5.0);
            }
            OisHintKind::SaoriKakikaki => {
                self.add_param_overlay("PARAM_ANGLE_Z", 6.0 + (t * 4.0).sin() * 2.5);
            }
            OisHintKind::AyaseOnegai => {
                self.add_param_overlay("PARAM_ANGLE_Z", -8.0);
                self.add_param_overlay("PARAM_ANGLE_Y", 6.0);
            }
            OisHintKind::Migimuki => {
                self.add_param_overlay("PARAM_ANGLE_X", 18.0);
            }
            OisHintKind::Hidarimuki => {
                self.add_param_overlay("PARAM_ANGLE_X", -18.0);
            }
        }
    }

    /// Evaluates the entire deformer hierarchy and all visible drawables in floating-point,
    /// returning draw-order-sorted `DrawMesh` primitives in `.moc` canvas coordinates.
    pub fn evaluate_meshes(&mut self) -> Vec<DrawMesh> {
        // 1. Evaluate all deformers in topological (parent-before-child) order.
        let order = &self.model.deformer_order;
        for &def_idx in order {
            match &self.model.deformers[def_idx] {
                Deformer::Warp(warp) => {
                    let weights = compute_pivot_weights(&warp.pivots, &self.param_values);
                    let pt_count = ((warp.row as usize) + 1) * ((warp.col as usize) + 1);
                    let mut local_points = vec![[0.0f32; 2]; pt_count];
                    for &(piv_idx, w) in &weights {
                        if w <= 0.0 {
                            continue;
                        }
                        let src = &warp.pivot_points[piv_idx];
                        for (i, dst) in local_points.iter_mut().enumerate() {
                            dst[0] += src[i * 2] * w;
                            dst[1] += src[i * 2 + 1] * w;
                        }
                    }
                    self.eval_deformers[def_idx] = EvaluatedDeformer::Warp {
                        row: warp.row as usize,
                        col: warp.col as usize,
                        local_points,
                    };
                }
                Deformer::Rotation(rot) => {
                    let weights = compute_pivot_weights(&rot.pivots, &self.param_values);
                    let mut ox = 0.0f32;
                    let mut oy = 0.0f32;
                    let mut sx = 0.0f32;
                    let mut sy = 0.0f32;
                    let mut angle = 0.0f32;
                    for &(piv_idx, w) in &weights {
                        if w <= 0.0 {
                            continue;
                        }
                        let e = &rot.pivot_entries[piv_idx];
                        ox += e.origin_x * w;
                        oy += e.origin_y * w;
                        sx += e.scale_x * w;
                        sy += e.scale_y * w;
                        angle += e.angle_deg * w;
                    }

                    let (total_origin, total_scale, total_angle) = match rot.parent_index {
                        None => ([ox, oy], [sx, sy], angle),
                        Some(parent_idx) => match &self.eval_deformers[parent_idx] {
                            EvaluatedDeformer::Rotation {
                                origin: p_org,
                                scale: p_scl,
                                angle_deg: p_ang,
                                cos: p_cos,
                                sin: p_sin,
                            } => {
                                let rx = (ox * p_cos - oy * p_sin) * p_scl[0];
                                let ry = (ox * p_sin + oy * p_cos) * p_scl[1];
                                (
                                    [p_org[0] + rx, p_org[1] + ry],
                                    [p_scl[0] * sx, p_scl[1] * sy],
                                    p_ang + angle,
                                )
                            }
                            EvaluatedDeformer::Warp { .. } => {
                                // Parent is a Warp deformer: transform origin and a small local up-probe
                                // `(ox, oy - eps)` through the parent warp chain to inherit canvas position
                                // and local tangent rotation accurately.
                                let canvas_org = transform_point_chain(
                                    &self.model.deformers,
                                    &self.eval_deformers,
                                    parent_idx,
                                    [ox, oy],
                                );
                                const EPS: f32 = 0.01;
                                let canvas_up = transform_point_chain(
                                    &self.model.deformers,
                                    &self.eval_deformers,
                                    parent_idx,
                                    [ox, oy - EPS],
                                );
                                let dx = canvas_up[0] - canvas_org[0];
                                let dy = canvas_up[1] - canvas_org[1];
                                let parent_angle = if dx * dx + dy * dy > 1e-10 {
                                    dx.atan2(-dy).to_degrees()
                                } else {
                                    0.0
                                };
                                (canvas_org, [sx, sy], parent_angle + angle)
                            }
                        },
                    };

                    let rad = total_angle.to_radians();
                    self.eval_deformers[def_idx] = EvaluatedDeformer::Rotation {
                        origin: total_origin,
                        scale: total_scale,
                        angle_deg: total_angle,
                        cos: rad.cos(),
                        sin: rad.sin(),
                    };
                }
            }
        }

        // 2. Evaluate all drawables and transform vertices into `.moc` canvas coordinates.
        let mut meshes = Vec::with_capacity(self.model.drawables.len());
        for (draw_idx, dr) in self.model.drawables.iter().enumerate() {
            let part_opacity = self
                .part_opacities
                .get(dr.part_index)
                .copied()
                .unwrap_or(1.0);
            if part_opacity <= 0.001 || dr.num_points == 0 || dr.indices.is_empty() {
                continue;
            }
            let weights = compute_pivot_weights(&dr.pivots, &self.param_values);

            let mut opacity = 0.0f32;
            let mut draw_order_f = 0.0f32;
            for &(piv_idx, w) in &weights {
                if w <= 0.0 {
                    continue;
                }
                opacity += dr.pivot_opacities[piv_idx] * w;
                draw_order_f += (dr.pivot_draw_orders[piv_idx] as f32) * w;
            }
            opacity = (opacity * part_opacity).clamp(0.0, 1.0);
            if opacity <= 0.001 {
                continue;
            }

            let actual_verts = dr
                .pivot_points
                .iter()
                .map(|p| p.len() / 2)
                .min()
                .unwrap_or(dr.num_points)
                .min(dr.num_points)
                .min(dr.uvs.len() / 2);
            if actual_verts == 0 {
                continue;
            }
            let mut positions = vec![[0.0f32; 2]; actual_verts];
            for &(piv_idx, w) in &weights {
                if w <= 0.0 {
                    continue;
                }
                let src = &dr.pivot_points[piv_idx];
                for (i, dst) in positions.iter_mut().enumerate() {
                    dst[0] += src[i * 2] * w;
                    dst[1] += src[i * 2 + 1] * w;
                }
            }

            if let Some(parent_idx) = dr.parent_index {
                for pt in &mut positions {
                    *pt = transform_point_chain(
                        &self.model.deformers,
                        &self.eval_deformers,
                        parent_idx,
                        *pt,
                    );
                }
            }

            let uvs: Vec<[f32; 2]> = dr.uvs.as_chunks::<2>().0[..actual_verts].to_vec();

            meshes.push(DrawMesh {
                drawable_index: draw_idx,
                id: dr.id.clone(),
                texture_index: dr.texture_index,
                draw_order: draw_order_f.round() as i32,
                opacity,
                blend_mode: dr.blend_mode,
                positions,
                uvs,
                indices: dr.indices.clone(),
            });
        }

        // 3. Stable painter's sort by ascending draw order.
        meshes.sort_by_key(|m| (m.draw_order, m.drawable_index));
        meshes
    }
}

/// Computes multi-linear pivot combination `(flat_pivot_index, weight)` pairs for `pivots`.
///
/// Matches the verified `.moc` column-major stride convention (`params[0]` varies fastest).
fn compute_pivot_weights(pivots: &PivotManager, param_values: &[f32]) -> Vec<(usize, f32)> {
    if pivots.params.is_empty() {
        return vec![(0, 1.0)];
    }

    // Start with index 0, weight 1.0; expand along each parameter dimension.
    let mut acc: Vec<(usize, f32)> = Vec::with_capacity(16);
    acc.push((0, 1.0));
    let mut stride = 1usize;

    for pp in &pivots.params {
        let count = pp.values.len();
        if count <= 1 {
            continue;
        }
        let val = pp
            .param_index
            .and_then(|i| param_values.get(i).copied())
            .unwrap_or(pp.values[0]);

        let (i0, i1, t) = find_bracket(&pp.values, val);

        let prev_len = acc.len();
        if i0 == i1 || t <= 1e-6 {
            for item in &mut acc {
                item.0 += i0 * stride;
            }
        } else if t >= 1.0 - 1e-6 {
            for item in &mut acc {
                item.0 += i1 * stride;
            }
        } else {
            let w0 = 1.0 - t;
            let w1 = t;
            acc.reserve(prev_len);
            for k in 0..prev_len {
                let (base_idx, base_w) = acc[k];
                acc[k] = (base_idx + i0 * stride, base_w * w0);
                acc.push((base_idx + i1 * stride, base_w * w1));
            }
        }
        stride *= count;
    }

    acc
}

fn find_bracket(values: &[f32], val: f32) -> (usize, usize, f32) {
    let n = values.len();
    if n <= 1 || val <= values[0] {
        return (0, 0, 0.0);
    }
    if val >= values[n - 1] {
        return (n - 1, n - 1, 0.0);
    }
    for i in 0..(n - 1) {
        let v0 = values[i];
        let v1 = values[i + 1];
        if val <= v1 {
            let span = v1 - v0;
            if span.abs() < 1e-8 {
                return (i, i, 0.0);
            }
            let t = ((val - v0) / span).clamp(0.0, 1.0);
            return (i, i + 1, t);
        }
    }
    (n - 1, n - 1, 0.0)
}

/// Transforms a point from `start_deformer`'s local coordinate space all the way into `.moc` canvas space.
fn transform_point_chain(
    deformers: &[Deformer],
    evaluated: &[EvaluatedDeformer],
    start_deformer: usize,
    mut pt: [f32; 2],
) -> [f32; 2] {
    let mut cur = Some(start_deformer);
    while let Some(idx) = cur {
        match &evaluated[idx] {
            EvaluatedDeformer::Warp {
                row,
                col,
                local_points,
            } => {
                pt = bilinear_warp(*row, *col, local_points, pt);
                cur = deformers[idx].parent_index();
            }
            EvaluatedDeformer::Rotation {
                origin,
                scale,
                cos,
                sin,
                ..
            } => {
                // `Rotation` already stores composed canvas-space transform, so we terminate immediately.
                let sx = pt[0] * scale[0];
                let sy = pt[1] * scale[1];
                return [
                    origin[0] + (sx * cos - sy * sin),
                    origin[1] + (sx * sin + sy * cos),
                ];
            }
        }
    }
    pt
}

/// Evaluates bilinear interpolation (with linear extrapolation outside `[0, 1]`) on a `(col+1) x (row+1)` warp grid.
fn bilinear_warp(row: usize, col: usize, pts: &[[f32; 2]], uv: [f32; 2]) -> [f32; 2] {
    let fx = uv[0] * col as f32;
    let fy = uv[1] * row as f32;

    let ix = (fx.floor() as isize).clamp(0, (col as isize) - 1) as usize;
    let iy = (fy.floor() as isize).clamp(0, (row as isize) - 1) as usize;
    let tx = fx - ix as f32;
    let ty = fy - iy as f32;

    let stride = col + 1;
    let p00 = pts[iy * stride + ix];
    let p10 = pts[iy * stride + ix + 1];
    let p01 = pts[(iy + 1) * stride + ix];
    let p11 = pts[(iy + 1) * stride + ix + 1];

    let top_x = p00[0] + (p10[0] - p00[0]) * tx;
    let top_y = p00[1] + (p10[1] - p00[1]) * tx;
    let bot_x = p01[0] + (p11[0] - p01[0]) * tx;
    let bot_y = p01[1] + (p11[1] - p01[1]) * tx;

    [top_x + (bot_x - top_x) * ty, top_y + (bot_y - top_y) * ty]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moc::build_synthetic_moc;

    #[test]
    fn evaluates_warp_rotation_lip_sync_and_draw_order_sorting() {
        let bytes = build_synthetic_moc(1000, 1000, BlendMode::Multiply);
        let model = Arc::new(MocModel::parse(&bytes).unwrap());
        let mut inst = Live2dModelInstance::new(model);
        inst.auto_blink = false;
        inst.auto_breath = false;

        // Default pose: B_BODY shift=0, B_HEAD origin=(500,500) rot=0
        let meshes0 = inst.evaluate_meshes();
        assert_eq!(meshes0.len(), 2);
        assert_eq!(meshes0[0].id, "D_FACE");
        assert_eq!(meshes0[0].draw_order, 400);
        assert_eq!(meshes0[1].id, "D_MOUTH");
        assert_eq!(meshes0[1].draw_order, 500);
        assert_eq!(meshes0[1].blend_mode, BlendMode::Multiply);
        // D_FACE vertex 0 was (-50, -50) around (500, 500) -> (450, 450)
        assert!((meshes0[0].positions[0][0] - 450.0).abs() < 1e-3);
        assert!((meshes0[0].positions[0][1] - 450.0).abs() < 1e-3);

        // Shift PARAM_ANGLE_X to +30 -> B_BODY shifts +20 in X
        inst.set_param("PARAM_ANGLE_X", 30.0);
        let meshes_x = inst.evaluate_meshes();
        assert!((meshes_x[0].positions[0][0] - 470.0).abs() < 1e-3);

        // Rotate PARAM_ANGLE_Z to +30 -> rotates (-50, -50) by +30 deg CW around (520, 500)
        inst.set_param("PARAM_ANGLE_Z", 30.0);
        let meshes_z = inst.evaluate_meshes();
        let rad = 30.0f32.to_radians();
        let expected_x = 520.0 + (-50.0 * rad.cos() - (-50.0) * rad.sin());
        let expected_y = 500.0 + (-50.0 * rad.sin() + (-50.0) * rad.cos());
        assert!((meshes_z[0].positions[0][0] - expected_x).abs() < 1e-2);
        assert!((meshes_z[0].positions[0][1] - expected_y).abs() < 1e-2);

        // Lip-sync mouth open drives D_MOUTH height & opacity
        inst.clear_manual_overrides();
        inst.set_mouth_open(1.0);
        inst.update(0.016);
        let meshes_mouth = inst.evaluate_meshes();
        let mouth = meshes_mouth.iter().find(|m| m.id == "D_MOUTH").unwrap();
        assert!((mouth.opacity - 1.0).abs() < 1e-4);
        assert!((mouth.positions[2][1] - 530.0).abs() < 1e-2);
    }

    #[test]
    fn drives_auto_blink_and_breathing_over_time() {
        let bytes = build_synthetic_moc(1000, 1000, BlendMode::Alpha);
        let model = Arc::new(MocModel::parse(&bytes).unwrap());
        let mut inst = Live2dModelInstance::new(model);

        let mut saw_breath_variation = false;
        let mut saw_blink_close = false;
        for _ in 0..300 {
            inst.update(0.02); // 6 seconds total
            if inst.get_param("PARAM_BREATH").unwrap() > 0.8 {
                saw_breath_variation = true;
            }
            if inst.get_param("PARAM_EYE_L_OPEN").unwrap() < 0.2 {
                saw_blink_close = true;
            }
        }
        assert!(saw_breath_variation);
        assert!(saw_blink_close);
    }

    #[test]
    fn evaluates_orphan_vertex_drawable_and_extended_slot_state() {
        let mut out = Vec::new();
        out.extend_from_slice(crate::moc::MOC_MAGIC);
        out.push(9);
        // Minimal ModelImpl with 1 param and 1 drawable (num_points=4, uvs=8, pivot_points=6, max_idx=2)
        let write_num = |buf: &mut Vec<u8>, val: usize| {
            if val < 0x80 {
                buf.push(val as u8);
            } else {
                buf.push(((val >> 7) as u8 & 0x7F) | 0x80);
                buf.push((val as u8) & 0x7F);
            }
        };
        let write_str = |buf: &mut Vec<u8>, cno: usize, s: &str| {
            write_num(buf, cno);
            write_num(buf, s.len());
            buf.extend_from_slice(s.as_bytes());
        };
        write_num(&mut out, 136);
        write_num(&mut out, 137);
        write_num(&mut out, 15);
        write_num(&mut out, 1);
        write_num(&mut out, 131);
        out.extend_from_slice(&0.0f32.to_be_bytes());
        out.extend_from_slice(&1.0f32.to_be_bytes());
        out.extend_from_slice(&0.5f32.to_be_bytes());
        write_str(&mut out, 60, "PARAM_MOUTH_OPEN_Y");
        write_num(&mut out, 15);
        write_num(&mut out, 1);
        write_num(&mut out, 133);
        out.push(0x40);
        write_str(&mut out, 134, "PARTS_01");
        write_num(&mut out, 15);
        write_num(&mut out, 0);
        write_num(&mut out, 15);
        write_num(&mut out, 1);
        write_num(&mut out, 70);
        write_str(&mut out, 50, "D_MOUTH_UN");
        write_str(&mut out, 51, "DST_BASE");
        write_num(&mut out, 66);
        write_num(&mut out, 15);
        write_num(&mut out, 0);
        out.extend_from_slice(&500i32.to_be_bytes());
        write_num(&mut out, 1);
        out.extend_from_slice(&500i32.to_be_bytes());
        write_num(&mut out, 1);
        out.extend_from_slice(&1.0f32.to_be_bytes());
        out.extend_from_slice(&0i32.to_be_bytes());
        out.extend_from_slice(&4i32.to_be_bytes());
        out.extend_from_slice(&1i32.to_be_bytes());
        write_num(&mut out, 25);
        write_num(&mut out, 3);
        for idx in [0i32, 1, 2] {
            out.extend_from_slice(&idx.to_be_bytes());
        }
        write_num(&mut out, 15);
        write_num(&mut out, 1);
        write_num(&mut out, 27);
        write_num(&mut out, 6);
        for v in [0.0f32, 0.0, 10.0, 0.0, 5.0, 10.0] {
            out.extend_from_slice(&v.to_be_bytes());
        }
        write_num(&mut out, 27);
        write_num(&mut out, 8);
        for v in [0.0f32, 0.0, 1.0, 0.0, 0.5, 1.0, 0.0, 1.0] {
            out.extend_from_slice(&v.to_be_bytes());
        }
        out.extend_from_slice(&0i32.to_be_bytes());
        out.extend_from_slice(&128i32.to_be_bytes());
        out.extend_from_slice(&128i32.to_be_bytes());
        out.extend_from_slice(&crate::moc::MOC_EOF_SENTINEL.to_be_bytes());

        let model = Arc::new(MocModel::parse(&out).unwrap());
        let mut inst = Live2dModelInstance::new(model);
        let meshes = inst.evaluate_meshes();
        assert_eq!(meshes.len(), 1);
        assert_eq!(meshes[0].positions.len(), 3);
        assert_eq!(meshes[0].uvs.len(), 3);
        assert_eq!(meshes[0].indices, vec![0, 1, 2]);

        // Extended Gen 2.0c slot state (sub=15, 19, 22, 24)
        inst.set_special_state(true);
        inst.set_layer_flag(2);
        inst.set_tint_u8(128, 64, 255, 500);
        inst.update(0.25);
        assert!(inst.special_state());
        assert_eq!(inst.layer_flag(), 2);
        let mid_tint = inst.tint_rgb();
        assert!(mid_tint[0] > 0.5 && mid_tint[0] < 1.0);
        assert!(mid_tint[1] > 0.25 && mid_tint[1] < 1.0);
        inst.update(0.25);
        let end_tint = inst.tint_rgb();
        assert!((end_tint[0] - 128.0 / 255.0).abs() < 1e-3);
        assert!((end_tint[1] - 64.0 / 255.0).abs() < 1e-3);
        assert!((end_tint[2] - 1.0).abs() < 1e-3);

        inst.reset_state();
        assert!(!inst.special_state());
        assert_eq!(inst.layer_flag(), 0);
        assert_eq!(inst.tint_rgb(), [1.0, 1.0, 1.0]);
    }

    #[test]
    fn evaluates_multi_texture_model_and_op1080_lifecycle() {
        // Synthesize a 3-texture v9 .moc (mirroring Henneko `azusa_wedding.moc`,
        // Toaru `kanzaki_model.lbd`, and `stl_model.lbd` where texture_count == 3).
        let mut out = Vec::new();
        out.extend_from_slice(crate::moc::MOC_MAGIC);
        out.push(9);
        let write_num = |buf: &mut Vec<u8>, val: usize| {
            if val < 0x80 {
                buf.push(val as u8);
            } else {
                buf.push(((val >> 7) as u8 & 0x7F) | 0x80);
                buf.push((val as u8) & 0x7F);
            }
        };
        let write_str = |buf: &mut Vec<u8>, cno: usize, s: &str| {
            write_num(buf, cno);
            write_num(buf, s.len());
            buf.extend_from_slice(s.as_bytes());
        };
        write_num(&mut out, 136); // ModelImpl
        write_num(&mut out, 137); // ParamDefSet
        write_num(&mut out, 15);
        write_num(&mut out, 2);
        for (pid, mn, mx, df) in [
            ("PARAM_ANGLE_X", -30.0f32, 30.0f32, 0.0f32),
            ("PARAM_MOUTH_FORM", -1.0f32, 1.0f32, 0.0f32),
        ] {
            write_num(&mut out, 131);
            out.extend_from_slice(&mn.to_be_bytes());
            out.extend_from_slice(&mx.to_be_bytes());
            out.extend_from_slice(&df.to_be_bytes());
            write_str(&mut out, 60, pid);
        }
        write_num(&mut out, 15); // parts
        write_num(&mut out, 1);
        write_num(&mut out, 133); // PartsData
        out.push(0x40);
        write_str(&mut out, 134, "PARTS_MULTI_TEX");
        write_num(&mut out, 15); // base_list
        write_num(&mut out, 0);
        write_num(&mut out, 15); // draw_list: 3 drawables on texture_index 0, 1, 2
        write_num(&mut out, 3);
        for (i, tex_idx) in [0i32, 1, 2].into_iter().enumerate() {
            write_num(&mut out, 70);
            write_str(&mut out, 50, &format!("D_TEX_{tex_idx}"));
            write_str(&mut out, 51, "DST_BASE");
            write_num(&mut out, 66);
            write_num(&mut out, 15);
            write_num(&mut out, 0);
            let order = 100 + (i as i32) * 10;
            out.extend_from_slice(&order.to_be_bytes());
            write_num(&mut out, 1);
            out.extend_from_slice(&order.to_be_bytes());
            write_num(&mut out, 1);
            out.extend_from_slice(&1.0f32.to_be_bytes());
            out.extend_from_slice(&tex_idx.to_be_bytes());
            out.extend_from_slice(&3i32.to_be_bytes());
            out.extend_from_slice(&1i32.to_be_bytes());
            write_num(&mut out, 25);
            write_num(&mut out, 3);
            for idx in [0i32, 1, 2] {
                out.extend_from_slice(&idx.to_be_bytes());
            }
            write_num(&mut out, 15);
            write_num(&mut out, 1);
            write_num(&mut out, 27);
            write_num(&mut out, 6);
            for v in [0.0f32, 0.0, 20.0, 0.0, 10.0, 20.0] {
                out.extend_from_slice(&v.to_be_bytes());
            }
            write_num(&mut out, 27);
            write_num(&mut out, 6);
            for v in [0.0f32, 0.0, 1.0, 0.0, 0.5, 1.0] {
                out.extend_from_slice(&v.to_be_bytes());
            }
            out.extend_from_slice(&0i32.to_be_bytes());
        }
        out.extend_from_slice(&600i32.to_be_bytes());
        out.extend_from_slice(&700i32.to_be_bytes());
        out.extend_from_slice(&crate::moc::MOC_EOF_SENTINEL.to_be_bytes());

        let model = Arc::new(MocModel::parse(&out).unwrap());
        assert_eq!(model.texture_count, 3);

        let mut inst = Live2dModelInstance::new(model);
        let idle = Arc::new(MotionClip::parse(b"$fps=30\r\nPARAM_ANGLE_X=0,10,0\r\n").unwrap());
        let act = Arc::new(MotionClip::parse(b"$fps=30\r\nPARAM_ANGLE_X=5,15,25\r\n").unwrap());
        inst.set_idle_motion(idle);
        inst.set_expression(ExpressionPreset::from_id(3), 1.0); // Warai (sub=6)
        inst.play_motion(act, false); // sub=4
        inst.update(0.1);

        let meshes = inst.evaluate_meshes();
        assert_eq!(meshes.len(), 3);
        let tex_ids: Vec<u32> = meshes.iter().map(|m| m.texture_index).collect();
        assert_eq!(tex_ids, vec![0, 1, 2]);
        assert!((inst.get_param("PARAM_MOUTH_FORM").unwrap() - 1.0).abs() < 1e-4);

        inst.reset_state(); // sub=15
        assert_eq!(inst.get_param("PARAM_MOUTH_FORM").unwrap(), 0.0);
        assert!(inst.motion_player().idle_motion().is_none());
        assert!(inst.motion_player().active_motion().is_none());
    }
}
