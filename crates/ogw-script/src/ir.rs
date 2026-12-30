use ogw_vfs::EngineGeneration;
use serde::{Deserialize, Serialize};

use crate::dialogue::DialogueLine;
use crate::obj::{
    AssignOp, ChoiceOption, CondClause, ObjInstruction, ObjOperands, ObjScript, OisChoiceOption,
    Sos2TopicGroup, VarScope,
};

/// Logical visual layer targeted by `OP 204..220`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LayerSlot {
    Background,
    BackgroundOverlay,
    BackgroundSub,
    EventCg,
    EventCgDiff,
    CutIn,
    CutInAlt,
    EffectOverlay,
    Auxiliary(u16),
}

impl LayerSlot {
    pub fn from_opcode(opcode: u16) -> Self {
        match opcode {
            204 => Self::Background,
            205 => Self::BackgroundOverlay,
            206 => Self::BackgroundSub,
            208 => Self::EventCg,
            209 => Self::EventCgDiff,
            212 => Self::CutIn,
            213 => Self::CutInAlt,
            214 => Self::EffectOverlay,
            other => Self::Auxiliary(other),
        }
    }
}

/// Unified portrait animation/layout command covering 2D sprites (`5xx`),
/// Gen 1.1 MotionPortrait (`8xx`), and Gen 2.x Live2D 1.x (`1500`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum PortraitOp {
    Show {
        slot: u16,
        alpha_from: u32,
        alpha_to: u32,
        duration_ms: u32,
        mode: u32,
    },
    Position {
        slot: u16,
        x: i16,
        y: i16,
    },
    Move {
        slot: u16,
        x: i16,
        y: i16,
        duration_ms: u32,
    },
    Scale {
        slot: u16,
        scale_pct: u16,
    },
    Expression {
        slot: u16,
        expression_id: u32,
    },
    Pose {
        slot: u16,
        pose_id: u32,
    },
    Hide {
        slot: u16,
    },
    FadeOut {
        slot: u16,
        duration_ms: u32,
        wait: bool,
    },
    Sync {
        slot: u16,
        wait_ms: u32,
        mode: u16,
    },
    Tint {
        r: u16,
        g: u16,
        b: u16,
    },
    Live2d {
        subcmd: u32,
        slot: u32,
        args_u32: Vec<u32>,
        args_f32: Vec<f32>,
    },
    MotionPortrait {
        opcode: u16,
        mnemonic: String,
        operands: ObjOperands,
    },
}

/// Version-independent Intermediate Representation (IR) instruction lowered from `.obj` bytecode.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum IrOp {
    SetVar {
        scope: VarScope,
        var_id: u32,
        op: AssignOp,
        /// Optional RHS variable scope (Gen 2.0c 6-word `VAR_SET` var-to-var copy).
        #[serde(default)]
        rhs_scope: Option<VarScope>,
        value: i32,
    },
    /// Evaluates `clauses` (logical AND); if false, skips the immediately following IR instruction.
    CondGuard {
        clauses: Vec<CondClause>,
    },
    /// Gen 1.0 conditional jump (`0x12`/`0x1e`): jumps to `target_insn` when condition matches `jump_when_true`.
    BranchIf {
        clause: CondClause,
        target_insn: usize,
        jump_when_true: bool,
    },
    Jump {
        target_insn: usize,
    },
    /// Gen 1.0 intra-script subroutine call (`0x14`) returning via `RetLocal` (`0x15`).
    CallLocal {
        target_insn: usize,
    },
    /// Gen 1.0 intra-script subroutine return (`0x15`).
    RetLocal,
    JumpScript {
        target_script_id: usize,
    },
    /// Gen 1.0 named script jump (`0x18`, e.g. `"s_0000ess1.dat"`).
    JumpScriptByName {
        script_name: String,
    },
    CallScript {
        target_script_id: usize,
    },
    Return,
    Wait {
        duration_ms: u32,
    },
    ShowDialogue {
        voice_id: i16,
        speaker_id: i16,
        /// Optional raw Gen 3.0 speaker expression (`"-1"`, `"0"`, or `"?L182"`).
        #[serde(default)]
        speaker_expr: Option<String>,
        line: DialogueLine,
        auto_wait_ms: Option<u32>,
        is_notice: bool,
    },
    ClearMessage,
    WindowTransition {
        open: bool,
        duration_ms: u32,
    },
    ShowBanner {
        text: String,
    },
    SetChapterTitle {
        title: String,
    },
    Choice {
        options: Vec<ChoiceOption>,
        cancel_option: Option<ChoiceOption>,
        is_debug_menu: bool,
    },
    OisChoice {
        options: Vec<OisChoiceOption>,
    },
    OisTsukkomi {
        kind: u32,
        cutin_id: u32,
        target_hit: usize,
        target_miss: usize,
        timeout_ms: u32,
        rect: [i32; 4],
    },
    /// Gen 2.0b `OP 1700` S.O.S. II multi-group interactive topic menu.
    Sos2TopicMenu {
        groups: Vec<Sos2TopicGroup>,
    },
    /// Gen 2.0c `OP 226` dual background effect/transition.
    DualBgEffect {
        mode_a: i32,
        mode_b: i32,
        mode_c: i32,
        id_a: i32,
        id_b: i32,
    },
    /// Gen 2.0c `OP 227` dual background preload/clear slot IDs.
    BgPreload {
        bg_id_a: i32,
        bg_id_b: i32,
    },
    /// Gen 2.0c `OP 229` layer overlay FX transition.
    LayerFx229 {
        mode: i32,
        duration_ms: u32,
    },
    /// Gen 2.0c `OP 1004` keyword unlock notification.
    KeywordUnlock {
        keyword_id: u32,
    },
    /// Gen 2.0c `OP 1005` interactive destination map selector.
    MapSelect {
        map_id: String,
        hide_flags: Vec<u32>,
    },
    /// Gen 2.0c `OP 1012` Neighbor's Club AAA timed floating dialogue bubble.
    AaaDialogue {
        voice_id: u32,
        speaker_id: i32,
        line: DialogueLine,
        bubble_count: u32,
        pos_x: u32,
        pos_y: u32,
        scale: f32,
        duration_ms: u32,
        fade_ms: u32,
        bubble_slot: u32,
        bubble_style: u32,
    },
    /// Gen 2.0c `OP 1013` register AAA real-time choice option.
    AaaChoiceOption {
        option_idx: u32,
        flag0: u32,
        flag1: u32,
        target_char: u32,
        text: String,
    },
    /// Gen 2.0c `OP 1010` finalize AAA prompt with per-option jump targets & default target.
    AaaResult {
        mode: u32,
        default_target: usize,
        flag: u32,
        voice_id: u32,
        targets: Vec<usize>,
    },
    /// Gen 2.0c `OP 1007/1008/1011/1014..1017/1019/1026/1027` Neighbor's Club AAA rig/cue command.
    AaaCommand {
        opcode: u16,
        mnemonic: String,
        operands: ObjOperands,
    },
    /// Gen 2.0c `OP 1800` flowmap node index (`0..441`).
    FlowmapNode {
        node_id: u32,
    },
    /// Gen 2.0c `OP 1900` Haganai mode flag toggle `(enable, mode_id)`.
    HaganaiMode {
        enable: bool,
        mode_id: u32,
    },
    /// Gen 2.0c `OP 1901` Tomo-chan Zannen-do rank check (writes host score into `L[997]`).
    TomoRankCheck,
    /// Gen 1.1b `OP 709` Ookami Kakushi Actpedia entry unlock/update.
    ActpediaUnlock {
        ap_id: u32,
        update_level: u32,
        message: String,
    },
    /// Gen 1.1b `OP 222` / `OP 224` paired layer setup group bracket.
    LayerGroup {
        begin: bool,
        group_id: i32,
    },
    /// Gen 2.2 `OP 1` Henneko UTF-16LE boolean expression guard with branch targets.
    Gen22IfGuard {
        expr: String,
        then_target: usize,
        else_target: Option<usize>,
        end_target: usize,
    },
    /// Gen 2.2 `OP 1003` Henneko map select `(script_id, place_id, char_icon_id)` triples.
    MapSelectChoice {
        entries: Vec<(i32, i32, i32)>,
    },
    /// Gen 2.2 `OP 1004` Henneko Daihinmin minigame launch.
    DaihinminLaunch {
        match_id: i32,
    },
    /// Gen 2.2 `OP 1005` Henneko Daihinmin minigame return.
    DaihinminReturn {
        next_script_id: i32,
        match_id: i32,
    },
    /// Gen 2.2 `OP 1006` Henneko 6s timed choice prompt.
    TimedChoice {
        default_flag: i32,
        timeout_ms: u32,
        options: Vec<ChoiceOption>,
    },
    /// Gen 2.2 `OP 1007` / `OP 1008` Live2D interactive scene / branch.
    Live2dInteractive {
        opcode: u16,
        words: Vec<i32>,
    },
    /// Gen 2.2 `OP 1009` Henneko Manpu anime emoticon overlay (`0..18`).
    Manpu {
        manpu_id: i32,
        slot: i32,
        ox: i32,
        oy: i32,
        flag: i32,
    },
    /// Gen 3.0 `OP 203`: PS3 BG/image layer show/clear.
    Gen3BgImage {
        mode: i32,
        expr_id: String,
        param_a: i32,
        alpha_from: i32,
        alpha_to: i32,
        duration_ms: u32,
        scale_pct: i32,
        extra: Vec<i32>,
    },
    /// Gen 3.0 `OP 206`: PS3 BG/camera plane 3D offset.
    Gen3BgOffset {
        expr_id: String,
        mode: i32,
        x: f32,
        y: f32,
        z: f32,
    },
    /// Gen 3.0 `OP 207`: PS3 screen fade / transition rule.
    Gen3FadeRule {
        flag: i32,
        rule_id: i32,
        duration_ms: u32,
        color_or_mode: i32,
    },
    /// Gen 3.0 `OP 208`: PS3 Event CG / Sky overlay.
    Gen3EventCg {
        mode: i32,
        expr_id: String,
        param_a: i32,
        cg_id: i32,
        param_b: i32,
        duration_ms: u32,
    },
    /// Gen 3.0 `OP 500..=511`: PS3 2D portrait/sprite command.
    Gen3Portrait {
        opcode: u16,
        slot_expr: String,
        img_expr: Option<String>,
        var_expr: Option<String>,
        params: Vec<i32>,
    },
    /// Gen 3.0 `OP 600`: PS3 BGM play with string/var track expression.
    Gen3BgmPlay {
        track_expr: String,
        volume_pct: u32,
    },
    /// Gen 3.0 `OP 604`: PS3 SE play with channel and loop flag.
    Gen3SePlay {
        se_id: u32,
        channel: i32,
        volume_pct: u32,
        loop_flag: i32,
    },
    /// Gen 3.0 `OP 605`: PS3 SE stop with channel.
    Gen3SeStop {
        channel: i32,
        fade_ms: u32,
    },
    /// Gen 3.0 `OP 718`: PS3 12-entry season×time selector.
    Gen3TableSelect {
        out_var: String,
        idx_var: String,
        table: Vec<i32>,
    },
    /// Gen 3.0 `OP 721`: PS3 route summary / confirm UI prompt.
    Gen3RouteUi {
        text_a: String,
        text_b: String,
        var_expr: String,
        extra_i32: Vec<i32>,
    },
    /// Gen 3.0 `OP 1003..=1007, 1009, 1012, 1022, 1023, 1025, 1027, 1028`.
    Gen3ActorCmd {
        opcode: u16,
        actor: String,
        secondary: Option<String>,
        mode: Option<i32>,
        floats: Vec<f32>,
        ints: Vec<i32>,
        labels: Vec<String>,
    },
    /// Gen 3.0 `OP 1011`: PS3 scene unlock marker matching `scene_list.csv`.
    Gen3SceneUnlock {
        scene_id: String,
    },
    /// Gen 3.0 `OP 1016`: PS3 route selection (`0..=4`).
    Gen3RouteSelect {
        route_id: i32,
    },
    /// Gen 3.0 `OP 1705`: PS3 3D camera command (`subcmd`, `f32 params[5]`).
    Gen3Camera {
        subcmd: i32,
        params: [f32; 5],
    },
    /// Gen 3.0 fixed/UI state ops (`303, 1008, 1010, 1014, 1015, 1017..=1021, 1024, 1026, 1031..=1033, 1600, 2201, 2202`).
    Gen3StateOp {
        opcode: u16,
        mnemonic: String,
        ints: Vec<i32>,
        strings: Vec<String>,
    },
    /// String-named speaker override (*Anohana* `0x00F8`).
    SetSpeakerName {
        name: String,
    },
    /// String-named voice cue (*Anohana* `0x00FB` / *Toaru* `.hca`).
    PlayVoiceByName {
        name: String,
    },
    /// String-named BGM cue (*Anohana* `0x00FD` / *Toaru* `SYS 13`).
    PlayBgmByName {
        name: String,
        fade_ms: u32,
    },
    /// String-named SE cue (*Toaru* `SYS 19`).
    PlaySeByName {
        name: String,
    },
    /// String-named BG/CG load (*Anohana* `0x00EC` / *Toaru* `SYS 17`).
    LoadBgByName {
        name: String,
        sub: u16,
    },
    /// String-named sprite load (*Anohana* `0x00FE` / *Toaru* `.sup`/`.lbd`).
    LoadSpriteByName {
        slot: u16,
        name: String,
    },
    /// *Anohana* `0x00DD` keyword / "Kyou no Omoide" unlock record.
    AnoKeywordUnlock {
        raw: Vec<u8>,
    },
    /// *Anohana* `0x00F1` multi-way keyword/map branch.
    AnoMapBranch {
        count: u16,
        targets: Vec<u32>,
    },
    ScreenFade {
        color_idx: i32,
        alpha_from: i32,
        alpha_to: i32,
        duration_ms: u32,
        mode: i32,
        is_flash: bool,
    },
    SetLayerImage {
        layer: LayerSlot,
        image_id: i32,
        alpha_from: i32,
        alpha_to: i32,
        duration_ms: u32,
        mode: i32,
        scale_pct: i32,
    },
    CameraEffect {
        opcode: u16,
        mnemonic: String,
        words: Vec<u32>,
    },
    Portrait(PortraitOp),
    PlayBgm {
        channel: u8,
        track_id: u32,
        volume_pct: u32,
    },
    StopBgm {
        channel: u8,
        fade_ms: u32,
    },
    PlaySe {
        se_id: u32,
        volume_pct: u32,
    },
    StopSe {
        fade_ms: u32,
    },
    PlayMovie {
        filename: String,
        skippable: bool,
    },
    ScriptHeader {
        tag: u32,
    },
    GameCommand {
        opcode: u16,
        mnemonic: String,
        operands: ObjOperands,
    },
}

/// A lowered IR instruction preserving its exact 1:1 source instruction index.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IrInstruction {
    pub source_index: usize,
    pub opcode: u16,
    pub op: IrOp,
}

/// Complete lowered IR script ready for deterministic execution by `ScriptVm`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IrScript {
    pub script_id: Option<usize>,
    pub name: Option<String>,
    pub generation: EngineGeneration,
    pub compile_timestamp: String,
    pub instructions: Vec<IrInstruction>,
}

impl IrScript {
    /// Lowers a parsed `ObjScript` 1:1 into unified IR instructions, preserving instruction indices
    /// so all jump targets (`OP 702`, `OP 103`, `OP 105`, `OP 1301`, `OP 1400`) and `zz2`/`zz3`
    /// indices match identically.
    pub fn lower(obj: &ObjScript, script_id: Option<usize>, name: Option<String>) -> Self {
        let instructions = obj
            .instructions
            .iter()
            .map(|insn| IrInstruction {
                source_index: insn.index,
                opcode: insn.opcode,
                op: lower_instruction(insn, obj.generation),
            })
            .collect();

        Self {
            script_id,
            name,
            generation: obj.generation,
            compile_timestamp: obj.header.compile_timestamp.clone(),
            instructions,
        }
    }
}

fn first_u32(v: &[i32], idx: usize) -> u32 {
    v.get(idx).copied().unwrap_or(0).max(0) as u32
}

fn lower_instruction(insn: &ObjInstruction, generation: EngineGeneration) -> IrOp {
    let is_gen20c = matches!(generation, EngineGeneration::Gen2_0c);
    let is_gen30 = matches!(generation, EngineGeneration::Gen3_0);
    match (insn.opcode, &insn.operands) {
        (
            203,
            ObjOperands::Gen3BgImage {
                mode,
                expr_id,
                param_a,
                alpha_from,
                alpha_to,
                duration_ms,
                scale_pct,
                extra,
            },
        ) => IrOp::Gen3BgImage {
            mode: *mode,
            expr_id: expr_id.clone(),
            param_a: *param_a,
            alpha_from: *alpha_from,
            alpha_to: *alpha_to,
            duration_ms: (*duration_ms).max(0) as u32,
            scale_pct: *scale_pct,
            extra: extra.clone(),
        },
        (
            206,
            ObjOperands::Gen3BgOffset {
                expr_id,
                mode,
                x,
                y,
                z,
            },
        ) => IrOp::Gen3BgOffset {
            expr_id: expr_id.clone(),
            mode: *mode,
            x: *x,
            y: *y,
            z: *z,
        },
        (207, ObjOperands::FixedI32(v)) if is_gen30 => IrOp::Gen3FadeRule {
            flag: v.first().copied().unwrap_or(0),
            rule_id: v.get(1).copied().unwrap_or(0),
            duration_ms: first_u32(v, 2),
            color_or_mode: v.get(3).copied().unwrap_or(0),
        },
        (
            208,
            ObjOperands::Gen3EventCg {
                mode,
                expr_id,
                param_a,
                cg_id,
                param_b,
                duration_ms,
            },
        ) => IrOp::Gen3EventCg {
            mode: *mode,
            expr_id: expr_id.clone(),
            param_a: *param_a,
            cg_id: *cg_id,
            param_b: *param_b,
            duration_ms: (*duration_ms).max(0) as u32,
        },
        (
            _,
            ObjOperands::Gen3Portrait {
                opcode,
                slot_expr,
                img_expr,
                var_expr,
                params,
            },
        ) => IrOp::Gen3Portrait {
            opcode: *opcode,
            slot_expr: slot_expr.clone(),
            img_expr: img_expr.clone(),
            var_expr: var_expr.clone(),
            params: params.clone(),
        },
        (
            600,
            ObjOperands::Gen3BgmPlay {
                track_expr,
                volume_pct,
            },
        ) => IrOp::Gen3BgmPlay {
            track_expr: track_expr.clone(),
            volume_pct: (*volume_pct).max(0) as u32,
        },
        (604, ObjOperands::FixedI32(v)) if is_gen30 => IrOp::Gen3SePlay {
            se_id: first_u32(v, 0),
            channel: v.get(1).copied().unwrap_or(0),
            volume_pct: v.get(2).copied().unwrap_or(100).max(0) as u32,
            loop_flag: v.get(3).copied().unwrap_or(0),
        },
        (605, ObjOperands::FixedI32(v)) if is_gen30 => IrOp::Gen3SeStop {
            channel: v.first().copied().unwrap_or(0),
            fade_ms: first_u32(v, 1),
        },
        (
            718,
            ObjOperands::Gen3TableSelect {
                out_var,
                idx_var,
                table,
            },
        ) => IrOp::Gen3TableSelect {
            out_var: out_var.clone(),
            idx_var: idx_var.clone(),
            table: table.clone(),
        },
        (
            721,
            ObjOperands::Gen3RouteUi {
                text_a,
                text_b,
                var_expr,
                extra_i32,
            },
        ) => IrOp::Gen3RouteUi {
            text_a: text_a.clone(),
            text_b: text_b.clone(),
            var_expr: var_expr.clone(),
            extra_i32: extra_i32.clone(),
        },
        (1011, ObjOperands::Gen3ActorCmd { actor, .. }) if is_gen30 => IrOp::Gen3SceneUnlock {
            scene_id: actor.clone(),
        },
        (1016, ObjOperands::FixedI32(v)) if is_gen30 => IrOp::Gen3RouteSelect {
            route_id: v.first().copied().unwrap_or(0),
        },
        (
            _,
            ObjOperands::Gen3ActorCmd {
                opcode,
                actor,
                secondary,
                mode,
                floats,
                ints,
                labels,
            },
        ) => IrOp::Gen3ActorCmd {
            opcode: *opcode,
            actor: actor.clone(),
            secondary: secondary.clone(),
            mode: *mode,
            floats: floats.clone(),
            ints: ints.clone(),
            labels: labels.clone(),
        },
        (1705, ObjOperands::MixedWords { words }) if is_gen30 => {
            let subcmd = words.first().copied().unwrap_or(0) as i32;
            let mut params = [0.0f32; 5];
            for (i, slot) in params.iter_mut().enumerate() {
                if let Some(&w) = words.get(i + 1) {
                    *slot = f32::from_bits(w);
                }
            }
            IrOp::Gen3Camera { subcmd, params }
        }
        (
            303
            | 1008
            | 1010
            | 1014
            | 1015
            | 1017
            | 1018
            | 1019
            | 1020
            | 1021
            | 1024
            | 1026
            | 1031..=1033
            | 1600,
            ObjOperands::FixedI32(v),
        ) if is_gen30 => IrOp::Gen3StateOp {
            opcode: insn.opcode,
            mnemonic: insn.mnemonic.clone(),
            ints: v.clone(),
            strings: Vec::new(),
        },
        (
            2201 | 2202,
            ObjOperands::Gen3InstallUi {
                opcode,
                strings,
                ints,
            },
        ) => IrOp::Gen3StateOp {
            opcode: *opcode,
            mnemonic: insn.mnemonic.clone(),
            ints: ints.clone(),
            strings: strings.clone(),
        },
        (
            0,
            ObjOperands::VarAssign {
                scope,
                var_id,
                op,
                rhs_scope,
                value,
            },
        ) => IrOp::SetVar {
            scope: *scope,
            var_id: *var_id,
            op: *op,
            rhs_scope: *rhs_scope,
            value: *value,
        },
        (
            1,
            ObjOperands::Gen22IfGuard {
                expr,
                then_target,
                else_target,
                end_target,
            },
        ) => IrOp::Gen22IfGuard {
            expr: expr.clone(),
            then_target: *then_target as usize,
            else_target: if *else_target >= 0 {
                Some(*else_target as usize)
            } else {
                None
            },
            end_target: *end_target as usize,
        },
        (1, ObjOperands::CondGuard { clauses }) => IrOp::CondGuard {
            clauses: clauses.clone(),
        },
        (
            100 | 104,
            ObjOperands::Dialogue {
                voice_id,
                speaker_id,
                speaker_expr,
                parsed,
                auto_wait_ms,
                ..
            },
        ) => IrOp::ShowDialogue {
            voice_id: *voice_id,
            speaker_id: *speaker_id,
            speaker_expr: speaker_expr.clone(),
            line: parsed.clone(),
            auto_wait_ms: *auto_wait_ms,
            is_notice: insn.opcode == 104,
        },
        (
            101 | 103 | 105 | 107,
            ObjOperands::ChoiceMenu {
                options,
                cancel_option,
            },
        ) => IrOp::Choice {
            options: options.clone(),
            cancel_option: cancel_option.clone(),
            is_debug_menu: insn.opcode == 105,
        },
        (102, _) => IrOp::Wait { duration_ms: 0 },
        (106, _) => IrOp::ClearMessage,
        (200 | 201, ObjOperands::FixedI32(v)) => IrOp::Wait {
            duration_ms: first_u32(v, 0),
        },
        (202 | 203, ObjOperands::FixedI32(v)) if is_gen30 => IrOp::ScreenFade {
            // Verified across all 1,086 OP 202 instructions in BLJS-10238:
            // 6-word layout [mode, color, alpha_from, alpha_to, duration_ms, trailing_flag].
            // `color == 1` encodes dark fades in Gen 3.0 (while `0x00FFFFFF` encodes white).
            color_idx: match v.get(1).copied().unwrap_or(0) {
                1 => 0,
                c => c,
            },
            alpha_from: v.get(2).copied().unwrap_or(0),
            alpha_to: v.get(3).copied().unwrap_or(0),
            duration_ms: first_u32(v, 4),
            mode: v.first().copied().unwrap_or(0),
            is_flash: insn.opcode == 203,
        },
        (202 | 203, ObjOperands::FixedI32(v)) => IrOp::ScreenFade {
            color_idx: v.first().copied().unwrap_or(0),
            alpha_from: v.get(1).copied().unwrap_or(0),
            alpha_to: v.get(2).copied().unwrap_or(0),
            duration_ms: first_u32(v, 3),
            mode: v.get(4).copied().unwrap_or(0),
            is_flash: insn.opcode == 203,
        },
        (
            204..=220,
            ObjOperands::ImageLayer {
                image_id,
                alpha_from,
                alpha_to,
                duration_ms,
                mode,
                scale_pct,
            },
        ) => IrOp::SetLayerImage {
            layer: LayerSlot::from_opcode(insn.opcode),
            image_id: *image_id,
            alpha_from: *alpha_from,
            alpha_to: *alpha_to,
            duration_ms: (*duration_ms).max(0) as u32,
            mode: *mode,
            scale_pct: *scale_pct,
        },
        (300, ObjOperands::FixedI32(v)) => IrOp::WindowTransition {
            open: true,
            duration_ms: first_u32(v, 0),
        },
        (301, ObjOperands::FixedI32(v)) => IrOp::WindowTransition {
            open: false,
            duration_ms: first_u32(v, 0),
        },
        (302, ObjOperands::SingleString { text, .. }) => IrOp::ShowBanner { text: text.clone() },
        (222, ObjOperands::FixedI32(v)) => IrOp::LayerGroup {
            begin: true,
            group_id: v.first().copied().unwrap_or(0),
        },
        (224, ObjOperands::FixedI32(v)) => IrOp::LayerGroup {
            begin: false,
            group_id: v.first().copied().unwrap_or(0),
        },
        (400..=408 | 450, ObjOperands::FixedI32(v)) => IrOp::CameraEffect {
            opcode: insn.opcode,
            mnemonic: insn.mnemonic.clone(),
            words: v.iter().map(|&x| x as u32).collect(),
        },
        (400..=408, ObjOperands::MixedWords { words }) => IrOp::CameraEffect {
            opcode: insn.opcode,
            mnemonic: insn.mnemonic.clone(),
            words: words.clone(),
        },
        (512, ObjOperands::PortraitTint { r, g, b }) => IrOp::Portrait(PortraitOp::Tint {
            r: *r,
            g: *g,
            b: *b,
        }),
        (513, ObjOperands::PortraitParam { slot, .. }) => {
            IrOp::Portrait(PortraitOp::Hide { slot: *slot })
        }
        (515, ObjOperands::FixedI32(v)) => IrOp::Portrait(PortraitOp::Pose {
            slot: v.get(1).copied().unwrap_or(0).max(0) as u16,
            pose_id: v.get(2).copied().unwrap_or(0).max(0) as u32,
        }),
        (516, ObjOperands::FixedI16(v)) => IrOp::GameCommand {
            opcode: insn.opcode,
            mnemonic: insn.mnemonic.clone(),
            operands: ObjOperands::FixedI16(v.clone()),
        },
        (
            709,
            ObjOperands::ActpediaUnlock {
                ap_id,
                update_level,
                message,
            },
        ) => IrOp::ActpediaUnlock {
            ap_id: *ap_id,
            update_level: *update_level,
            message: message.clone(),
        },
        (714, ObjOperands::FixedI32(v)) => IrOp::CameraEffect {
            opcode: insn.opcode,
            mnemonic: insn.mnemonic.clone(),
            words: v.iter().map(|&x| x as u32).collect(),
        },
        // --- Gen 2.0c (Haganai Portable) ---
        (226, ObjOperands::FixedI32(v)) => IrOp::DualBgEffect {
            mode_a: v.first().copied().unwrap_or(0),
            mode_b: v.get(1).copied().unwrap_or(0),
            mode_c: v.get(2).copied().unwrap_or(0),
            id_a: v.get(3).copied().unwrap_or(-1),
            id_b: v.get(4).copied().unwrap_or(-1),
        },
        (227, ObjOperands::FixedI32(v)) => IrOp::BgPreload {
            bg_id_a: v.first().copied().unwrap_or(-1),
            bg_id_b: v.get(1).copied().unwrap_or(-1),
        },
        (229, ObjOperands::FixedI32(v)) => IrOp::LayerFx229 {
            mode: v.first().copied().unwrap_or(0),
            duration_ms: first_u32(v, 1),
        },
        (1003, ObjOperands::MapSelectChoice { entries }) => IrOp::MapSelectChoice {
            entries: entries.clone(),
        },
        (1004, ObjOperands::FixedI32(v)) if matches!(generation, EngineGeneration::Gen2_2) => {
            IrOp::DaihinminLaunch {
                match_id: v.first().copied().unwrap_or(0),
            }
        }
        (1005, ObjOperands::FixedI32(v)) if matches!(generation, EngineGeneration::Gen2_2) => {
            IrOp::DaihinminReturn {
                next_script_id: v.first().copied().unwrap_or(0),
                match_id: v.get(4).copied().unwrap_or(0),
            }
        }
        (
            1006,
            ObjOperands::TimedChoice {
                default_flag,
                timeout_ms,
                options,
            },
        ) => IrOp::TimedChoice {
            default_flag: *default_flag,
            timeout_ms: *timeout_ms,
            options: options
                .iter()
                .map(|(target_insn, _, text)| ChoiceOption {
                    target_insn: *target_insn,
                    text: text.clone(),
                    condition: None,
                })
                .collect(),
        },
        (1007 | 1008, ObjOperands::FixedI32(v))
            if matches!(generation, EngineGeneration::Gen2_2) =>
        {
            IrOp::Live2dInteractive {
                opcode: insn.opcode,
                words: v.clone(),
            }
        }
        (
            1009,
            ObjOperands::Manpu {
                manpu_id,
                slot,
                ox,
                oy,
                flag,
            },
        ) => IrOp::Manpu {
            manpu_id: *manpu_id,
            slot: *slot,
            ox: *ox,
            oy: *oy,
            flag: *flag,
        },
        (
            1080 | 1500,
            ObjOperands::Live2dCommand {
                subcmd,
                slot,
                args_u32,
                args_f32,
            },
        ) => IrOp::Portrait(PortraitOp::Live2d {
            subcmd: *subcmd,
            slot: *slot,
            args_u32: args_u32.clone(),
            args_f32: args_f32.clone(),
        }),
        (
            500,
            ObjOperands::PortraitShow {
                slot,
                alpha_from,
                alpha_to,
                duration_ms,
                mode,
            },
        ) => IrOp::Portrait(PortraitOp::Show {
            slot: *slot,
            alpha_from: *alpha_from,
            alpha_to: *alpha_to,
            duration_ms: *duration_ms,
            mode: *mode,
        }),
        (501, ObjOperands::PortraitPos { slot, x, y }) => IrOp::Portrait(PortraitOp::Position {
            slot: *slot,
            x: *x,
            y: *y,
        }),
        (
            502,
            ObjOperands::PortraitMove {
                slot,
                x,
                y,
                duration_ms,
            },
        ) => IrOp::Portrait(PortraitOp::Move {
            slot: *slot,
            x: *x,
            y: *y,
            duration_ms: *duration_ms,
        }),
        (503, ObjOperands::PortraitScale { slot, scale_pct }) => {
            IrOp::Portrait(PortraitOp::Scale {
                slot: *slot,
                scale_pct: *scale_pct,
            })
        }
        (504, ObjOperands::PortraitParam { slot, param_a, .. }) => {
            IrOp::Portrait(PortraitOp::Expression {
                slot: *slot,
                expression_id: *param_a,
            })
        }
        (505, ObjOperands::PortraitParam { slot, param_a, .. }) => {
            IrOp::Portrait(PortraitOp::Pose {
                slot: *slot,
                pose_id: *param_a,
            })
        }
        (506, ObjOperands::PortraitParam { slot, .. }) => {
            IrOp::Portrait(PortraitOp::Hide { slot: *slot })
        }
        (
            507,
            ObjOperands::PortraitParam {
                slot,
                param_a,
                param_b,
            },
        ) => IrOp::Portrait(PortraitOp::FadeOut {
            slot: *slot,
            duration_ms: *param_a,
            wait: *param_b != 0,
        }),
        (
            508,
            ObjOperands::PortraitParam {
                slot,
                param_a,
                param_b,
            },
        ) => IrOp::Portrait(PortraitOp::Sync {
            slot: *slot,
            wait_ms: *param_a,
            mode: *param_b,
        }),
        (511, ObjOperands::PortraitTint { r, g, b }) => IrOp::Portrait(PortraitOp::Tint {
            r: *r,
            g: *g,
            b: *b,
        }),
        (600, ObjOperands::FixedI32(v)) => IrOp::PlayBgm {
            channel: 0,
            track_id: first_u32(v, 0),
            volume_pct: v.get(1).copied().unwrap_or(100).max(0) as u32,
        },
        (601, ObjOperands::FixedI32(v)) => IrOp::StopBgm {
            channel: 0,
            fade_ms: first_u32(v, 0),
        },
        (602, ObjOperands::FixedI32(v)) => IrOp::PlayBgm {
            channel: 1,
            track_id: first_u32(v, 0),
            volume_pct: v.get(1).copied().unwrap_or(100).max(0) as u32,
        },
        (603, ObjOperands::FixedI32(v)) => IrOp::StopBgm {
            channel: 1,
            fade_ms: first_u32(v, 0),
        },
        (604, ObjOperands::FixedI32(v)) => IrOp::PlaySe {
            se_id: first_u32(v, 0),
            volume_pct: v.get(1).copied().unwrap_or(100).max(0) as u32,
        },
        (605, ObjOperands::FixedI32(v)) => IrOp::StopSe {
            fade_ms: first_u32(v, 0),
        },
        (700, ObjOperands::SingleString { text, .. }) => IrOp::SetChapterTitle {
            title: text.clone(),
        },
        (701, ObjOperands::SingleU32(tag)) => IrOp::ScriptHeader { tag: *tag },
        (702, ObjOperands::SingleU32(target)) => IrOp::Jump {
            target_insn: *target as usize,
        },
        (703, ObjOperands::SingleU32(target_script_id)) => IrOp::JumpScript {
            target_script_id: *target_script_id as usize,
        },
        (704, ObjOperands::SingleU32(ms)) => IrOp::Wait { duration_ms: *ms },
        (705 | 707, _) => IrOp::Return,
        (
            706,
            ObjOperands::MovieCall {
                filename,
                skippable,
            },
        ) => IrOp::PlayMovie {
            filename: filename.clone(),
            skippable: *skippable,
        },
        (800..=823, _) | (1704..=1706, _) => IrOp::Portrait(PortraitOp::MotionPortrait {
            opcode: insn.opcode,
            mnemonic: insn.mnemonic.clone(),
            operands: insn.operands.clone(),
        }),
        (1700, ObjOperands::Sos2TopicMenu { groups }) => IrOp::Sos2TopicMenu {
            groups: groups.clone(),
        },
        (1301, ObjOperands::OisChoice { options }) => IrOp::OisChoice {
            options: options.clone(),
        },
        (
            1400,
            ObjOperands::OisTsukkomi {
                kind,
                cutin_id,
                target_hit,
                target_miss,
                timeout_ms,
                rect,
                ..
            },
        ) => IrOp::OisTsukkomi {
            kind: *kind,
            cutin_id: *cutin_id,
            target_hit: *target_hit as usize,
            target_miss: *target_miss as usize,
            timeout_ms: *timeout_ms,
            rect: *rect,
        },
        (1004, ObjOperands::FixedI32(v)) if is_gen20c => IrOp::KeywordUnlock {
            keyword_id: first_u32(v, 0),
        },
        (1005, ObjOperands::HaganaiMapSelect { map_id, hide_flags }) => IrOp::MapSelect {
            map_id: map_id.clone(),
            hide_flags: hide_flags.clone(),
        },
        (
            1010,
            ObjOperands::HaganaiAaaResult {
                mode,
                default_target,
                flag,
                voice_id,
                targets,
            },
        ) => IrOp::AaaResult {
            mode: *mode,
            default_target: *default_target as usize,
            flag: *flag,
            voice_id: *voice_id,
            targets: targets.iter().map(|&t| t as usize).collect(),
        },
        (
            1012,
            ObjOperands::HaganaiAaaDialogue {
                voice_id,
                speaker_id,
                parsed,
                bubble_count,
                pos_x,
                pos_y,
                scale,
                duration_ms,
                fade_ms,
                bubble_slot,
                bubble_style,
                ..
            },
        ) => IrOp::AaaDialogue {
            voice_id: *voice_id,
            speaker_id: *speaker_id,
            line: parsed.clone(),
            bubble_count: *bubble_count,
            pos_x: *pos_x,
            pos_y: *pos_y,
            scale: *scale,
            duration_ms: *duration_ms,
            fade_ms: *fade_ms,
            bubble_slot: *bubble_slot,
            bubble_style: *bubble_style,
        },
        (
            1013,
            ObjOperands::HaganaiAaaChoice {
                option_idx,
                flag0,
                flag1,
                target_char,
                text,
            },
        ) => IrOp::AaaChoiceOption {
            option_idx: *option_idx,
            flag0: *flag0,
            flag1: *flag1,
            target_char: *target_char,
            text: text.clone(),
        },
        (1007 | 1008 | 1011 | 1014..=1017 | 1019 | 1026 | 1027, _) => IrOp::AaaCommand {
            opcode: insn.opcode,
            mnemonic: insn.mnemonic.clone(),
            operands: insn.operands.clone(),
        },
        (1800, ObjOperands::FixedI32(v)) if is_gen20c => IrOp::FlowmapNode {
            node_id: first_u32(v, 0),
        },
        (1900, ObjOperands::FixedI32(v)) if is_gen20c => IrOp::HaganaiMode {
            enable: v.first().copied().unwrap_or(0) != 0,
            mode_id: first_u32(v, 1),
        },
        (1901, _) => IrOp::TomoRankCheck,
        _ => IrOp::GameCommand {
            opcode: insn.opcode,
            mnemonic: insn.mnemonic.clone(),
            operands: insn.operands.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::obj::ObjInstruction;

    fn make_op202(values: Vec<i32>) -> ObjInstruction {
        ObjInstruction {
            index: 0,
            offset: 0,
            size: 6 + values.len() as u32 * 4,
            opcode: 202,
            mnemonic: "SCREEN_FADE".into(),
            operands: ObjOperands::FixedI32(values),
        }
    }

    #[test]
    fn lowers_gen30_op202_with_gen3_operand_order_and_dark_color_one() {
        let white_flash = lower_instruction(
            &make_op202(vec![0, 0x00FF_FFFF, 255, 0, 500, 0]),
            EngineGeneration::Gen3_0,
        );
        assert!(matches!(
            white_flash,
            IrOp::ScreenFade {
                color_idx: 0x00FF_FFFF,
                alpha_from: 255,
                alpha_to: 0,
                duration_ms: 500,
                mode: 0,
                is_flash: false,
            }
        ));

        let dark_fade = lower_instruction(
            &make_op202(vec![0, 1, 0, 255, 1000, 0]),
            EngineGeneration::Gen3_0,
        );
        assert!(matches!(
            dark_fade,
            IrOp::ScreenFade {
                color_idx: 0,
                alpha_from: 0,
                alpha_to: 255,
                duration_ms: 1000,
                mode: 0,
                is_flash: false,
            }
        ));

        // Non-Gen 3.0 keeps legacy `[color_idx, alpha_from, alpha_to, duration_ms, mode]` order.
        let legacy = lower_instruction(
            &make_op202(vec![1, 0, 255, 350, 2]),
            EngineGeneration::Gen2_2,
        );
        assert!(matches!(
            legacy,
            IrOp::ScreenFade {
                color_idx: 1,
                alpha_from: 0,
                alpha_to: 255,
                duration_ms: 350,
                mode: 2,
                is_flash: false,
            }
        ));
    }
}
