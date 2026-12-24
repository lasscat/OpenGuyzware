use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::dialogue::DialogueLine;
use crate::error::{Result, ScriptError};
use crate::ir::{IrOp, IrScript, LayerSlot, PortraitOp};
use crate::obj::{
    AssignOp, ChoiceOption, CompareOp, CondClause, ObjOperands, OisChoiceOption, Sos2TopicGroup,
    VarScope,
};
use crate::zz::{Zz2Table, Zz3Table};

/// Call stack frame for `CallScript` / `Return`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallFrame {
    pub script_id: usize,
    pub return_pc: usize,
}

/// Accumulated Gen 2.0c `OP 1013` Neighbor's Club AAA conversation option.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AaaChoiceEntry {
    /// Index into the matching `OP 1010::targets` array.
    pub option_idx: u32,
    pub flag0: u32,
    pub flag1: u32,
    pub target_char: u32,
    pub text: String,
}

/// Pending interactive branch awaiting player/host input.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum PendingBranch {
    Choice {
        script_id: usize,
        insn_index: usize,
        global_choice_id: Option<usize>,
        options: Vec<ChoiceOption>,
        cancel_option: Option<ChoiceOption>,
        is_debug_menu: bool,
    },
    OisChoice {
        script_id: usize,
        insn_index: usize,
        global_choice_id: Option<usize>,
        options: Vec<OisChoiceOption>,
        fallthrough_pc: usize,
    },
    OisTsukkomi {
        target_hit: usize,
        target_miss: usize,
    },
    Sos2TopicMenu {
        script_id: usize,
        insn_index: usize,
        groups: Vec<Sos2TopicGroup>,
        fallthrough_pc: usize,
    },
    /// Gen 2.0c `OP 1005` interactive destination map selection.
    MapSelect {
        script_id: usize,
        insn_index: usize,
        map_id: String,
        hide_flags: Vec<u32>,
        fallthrough_pc: usize,
    },
    /// Gen 2.2 (*Henneko*) `OP 1003` map select `(target_script_id, place_id, char_icon_id)`.
    HennekoMapSelect {
        script_id: usize,
        insn_index: usize,
        entries: Vec<(i32, i32, i32)>,
        fallthrough_pc: usize,
    },
    /// Gen 2.0c `OP 1010` Neighbor's Club AAA real-time choice prompt.
    AaaChoice {
        script_id: usize,
        insn_index: usize,
        options: Vec<AaaChoiceEntry>,
        default_target: usize,
        targets: Vec<usize>,
        mode: u32,
        flag: u32,
        voice_id: u32,
    },
}

/// Layer image update passed to `VmHost::on_layer_image`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct LayerImageCmd {
    pub layer: LayerSlot,
    pub image_id: i32,
    pub alpha_from: i32,
    pub alpha_to: i32,
    pub duration_ms: u32,
    pub mode: i32,
    pub scale_pct: i32,
}

/// Serializable VM save-state snapshot.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct VmState {
    pub script_id: usize,
    pub pc: usize,
    pub local_vars: BTreeMap<u32, i32>,
    pub global_vars: BTreeMap<u32, i32>,
    pub call_stack: Vec<CallFrame>,
    /// Global read-text flags indexed by `zz3.tmp` record index.
    pub read_messages: BTreeSet<usize>,
    /// Global visited-choice tracking indexed by `zz2.tmp` record index -> chosen option indices.
    pub visited_choices: BTreeMap<usize, BTreeSet<usize>>,
    pub chapter_title: Option<String>,
    pub active_bgm: [Option<u32>; 2],
    pub active_layers: BTreeMap<LayerSlot, i32>,
    pub window_open: bool,
    pub pending_branch: Option<PendingBranch>,
    /// Gen 2.0c `OP 1013` options accumulated for the current AAA conversation until `OP 1010`.
    #[serde(default)]
    pub pending_aaa_options: Vec<AaaChoiceEntry>,
    /// Gen 2.0c `OP 1004` unlocked keyword IDs.
    #[serde(default)]
    pub unlocked_keywords: BTreeSet<u32>,
    /// Gen 2.0c `OP 1800` most recently entered flowmap node ID (`0..441`).
    #[serde(default)]
    pub flowmap_node: Option<u32>,
    /// Active `(call_depth, then_target, else_target, end_target)` guards for Gen 2.2
    /// `OP 1` (`Gen22IfGuard`), which omits an explicit jump at the end of `then` blocks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gen22_if_ends: Vec<(usize, usize, usize, usize)>,
    pub halted: bool,
    pub steps_executed: u64,
}

impl VmState {
    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn from_json(json: &str) -> Result<Self> {
        Ok(serde_json::from_str(json)?)
    }
}

/// Yield reason returned when stepping or running `ScriptVm`.
#[derive(Debug, Clone, PartialEq)]
pub enum VmYield {
    /// Non-blocking instruction executed; caller may continue stepping immediately.
    Continue,
    /// Dialogue or notice line ready for presentation / user confirmation.
    Dialogue {
        script_id: usize,
        insn_index: usize,
        global_msg_id: Option<usize>,
        already_read: bool,
        voice_id: i16,
        speaker_id: i16,
        line: DialogueLine,
        auto_wait_ms: Option<u32>,
        is_notice: bool,
    },
    /// Player choice prompt ready (call `ScriptVm::choose` to continue).
    Choice {
        script_id: usize,
        insn_index: usize,
        global_choice_id: Option<usize>,
        options: Vec<ChoiceOption>,
        cancel_option: Option<ChoiceOption>,
        is_debug_menu: bool,
    },
    /// Oreimo O.I.S. choice prompt ready (call `ScriptVm::choose` or `choose_ois_timeout`).
    OisChoice {
        script_id: usize,
        insn_index: usize,
        global_choice_id: Option<usize>,
        options: Vec<OisChoiceOption>,
    },
    /// Oreimo O.I.S. Tsukkomi timed prompt ready (call `ScriptVm::resolve_tsukkomi`).
    OisTsukkomi {
        kind: u32,
        cutin_id: u32,
        target_hit: usize,
        target_miss: usize,
        timeout_ms: u32,
        rect: [i32; 4],
    },
    /// Gen 2.0b `OP 1700` S.O.S. II multi-group topic menu (call `ScriptVm::choose` with flat option index).
    Sos2TopicMenu {
        script_id: usize,
        insn_index: usize,
        groups: Vec<Sos2TopicGroup>,
    },
    /// Gen 2.0c `OP 1005` interactive destination map select (call `ScriptVm::resolve_map_select`).
    MapSelect {
        script_id: usize,
        insn_index: usize,
        map_id: String,
        hide_flags: Vec<u32>,
    },
    /// Gen 2.2 (*Henneko*) `OP 1003` map select (call `ScriptVm::resolve_henneko_map_select`).
    HennekoMapSelect {
        script_id: usize,
        insn_index: usize,
        entries: Vec<(i32, i32, i32)>,
    },
    /// Gen 2.0c `OP 1012` Neighbor's Club AAA timed floating speech bubble.
    AaaDialogue {
        script_id: usize,
        insn_index: usize,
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
    /// Gen 2.0c `OP 1010` Neighbor's Club AAA choice prompt (call `ScriptVm::choose` or `resolve_aaa_timeout`).
    AaaChoice {
        script_id: usize,
        insn_index: usize,
        options: Vec<AaaChoiceEntry>,
        default_target: usize,
        targets: Vec<usize>,
        mode: u32,
        flag: u32,
        voice_id: u32,
    },
    /// Timed pause requested by script (`WAIT` / `SCREEN_WAIT`).
    Wait { duration_ms: u32 },
    /// Full-screen Sony PSP `.pmf` movie playback requested.
    Movie { filename: String, skippable: bool },
    /// Script reached end / `Return` with empty call stack.
    Halted,
    /// `run_until_yield` reached its caller-specified step budget.
    StepLimitReached,
}

/// Host interface allowing Milestone 3's renderer/UI or headless test harnesses to drive `ScriptVm`.
pub trait VmHost {
    /// Loads and returns the lowered `IrScript` for `script_id`.
    fn load_script(&mut self, script_id: usize) -> Result<IrScript>;

    /// Called once before dispatching an instruction. Polling a pending yield
    /// or an already halted VM does not execute another instruction.
    fn on_ir_step(&mut self, _script_id: usize, _pc: usize, _op: &IrOp) {}

    /// A script wrote a local or global variable. Unset variables read as zero.
    fn on_var_write(&mut self, _scope: VarScope, _var_id: u32, _old_val: i32, _new_val: i32) {}

    /// Request formatted comparisons instead of static labels for binary guards.
    /// Text expressions are always passed through directly.
    fn wants_branch_expressions(&self) -> bool {
        false
    }

    /// Reports the predicate value and the actual next PC, including fallthrough
    /// and branches that jump when the predicate is false.
    fn on_branch_eval(
        &mut self,
        _script_id: usize,
        _pc: usize,
        _expr_desc: &str,
        _result: bool,
        _target_pc: usize,
    ) {
    }

    /// An unsupported operation reached the VM or fell through host dispatch.
    fn on_unhandled_op(&mut self, _script_id: usize, _pc: usize, _opcode: u16, _detail: &str) {}

    /// An instruction references a local target outside the loaded script.
    fn on_invalid_target(
        &mut self,
        _script_id: usize,
        _pc: usize,
        _kind: &str,
        _target: usize,
        _script_len: usize,
    ) {
    }

    /// Resolves a named script jump (used by Gen 1.0 `0x18 JMP_SCRIPT`, e.g. `"s_0000ess1.dat"`).
    fn resolve_script_name(&mut self, _name: &str) -> Option<usize> {
        None
    }

    fn on_dialogue(
        &mut self,
        _script_id: usize,
        _insn_index: usize,
        _voice_id: i16,
        _speaker_id: i16,
        _line: &DialogueLine,
        _is_notice: bool,
    ) {
    }
    fn on_clear_message(&mut self) {}
    fn on_window_transition(&mut self, _open: bool, _duration_ms: u32) {}
    fn on_banner(&mut self, _text: &str) {}
    fn on_chapter_title(&mut self, _title: &str) {}
    fn on_screen_fade(
        &mut self,
        _color_idx: i32,
        _alpha_from: i32,
        _alpha_to: i32,
        _duration_ms: u32,
        _mode: i32,
        _is_flash: bool,
    ) {
    }
    fn on_layer_image(&mut self, _cmd: &LayerImageCmd) {}
    fn on_camera_effect(&mut self, _opcode: u16, _mnemonic: &str, _words: &[u32]) {}
    fn on_portrait(&mut self, _op: &PortraitOp) {}
    fn on_play_bgm(&mut self, _channel: u8, _track_id: u32, _volume_pct: u32) {}
    fn on_stop_bgm(&mut self, _channel: u8, _fade_ms: u32) {}
    fn on_play_se(&mut self, _se_id: u32, _volume_pct: u32) {}
    fn on_stop_se(&mut self, _fade_ms: u32) {}
    fn on_play_movie(&mut self, _filename: &str, _skippable: bool) {}
    fn on_bg_preload(&mut self, _bg_id_a: i32, _bg_id_b: i32) {}
    fn on_dual_bg_effect(
        &mut self,
        _mode_a: i32,
        _mode_b: i32,
        _mode_c: i32,
        _id_a: i32,
        _id_b: i32,
    ) {
    }
    fn on_layer_fx_229(&mut self, _mode: i32, _duration_ms: u32) {}
    fn on_keyword_unlock(&mut self, _keyword_id: u32) {}
    fn on_aaa_command(&mut self, _opcode: u16, _mnemonic: &str, _operands: &ObjOperands) {}
    #[allow(clippy::too_many_arguments)]
    fn on_aaa_dialogue(
        &mut self,
        _script_id: usize,
        _insn_index: usize,
        _voice_id: u32,
        _speaker_id: i32,
        _line: &DialogueLine,
        _pos_x: u32,
        _pos_y: u32,
        _scale: f32,
        _duration_ms: u32,
        _fade_ms: u32,
    ) {
    }
    fn on_flowmap_node(&mut self, _node_id: u32) {}
    fn on_haganai_mode(&mut self, _enable: bool, _mode_id: u32) {}
    /// Returns an optional rank score written into `L[997]` (`VL_TOMO_CHECK`) on `OP 1901`.
    fn on_tomo_rank_check(&mut self) -> Option<i32> {
        None
    }
    /// Gen 1.1b `OP 222` / `OP 224`: paired layer setup group bracket begin/end.
    /// Return `true` when handled so default hosts keep reporting unhandled stubs.
    fn on_layer_group(&mut self, _begin: bool, _group_id: i32) -> bool {
        false
    }
    /// Gen 1.1b `OP 709`: Ookami Kakushi Actpedia entry unlock/update.
    fn on_actpedia_unlock(&mut self, _ap_id: u32, _update_level: u32, _message: &str) {}
    /// Gen 2.2 `OP 1009`: Henneko Manpu anime emoticon overlay (`0..18`).
    fn on_manpu(&mut self, _manpu_id: i32, _slot: i32, _ox: i32, _oy: i32, _flag: i32) {}
    /// Gen 2.2 `OP 1004/1005`: Henneko Daihinmin minigame launch/return.
    fn on_daihinmin(&mut self, _opcode: u16, _match_id: i32, _next_script_id: Option<i32>) {}
    /// String-named speaker override (*Anohana* `0x00F8`).
    fn on_speaker_name(&mut self, _name: &str) {}
    /// String-named voice cue (*Anohana* `0x00FB` / *Toaru* `.hca`).
    fn on_play_voice_by_name(&mut self, _name: &str) {}
    /// String-named BGM cue (*Anohana* `0x00FD` / *Toaru* `SYS 13`).
    fn on_play_bgm_by_name(&mut self, _name: &str, _fade_ms: u32) {}
    /// String-named SE cue (*Toaru* `SYS 19`).
    fn on_play_se_by_name(&mut self, _name: &str) {}
    /// String-named BG/CG load (*Anohana* `0x00EC` / *Toaru* `SYS 17`).
    fn on_load_bg_by_name(&mut self, _name: &str, _sub: u16) {}
    /// String-named sprite load (*Anohana* `0x00FE` / *Toaru* `.sup`/`.lbd`).
    fn on_load_sprite_by_name(&mut self, _slot: u16, _name: &str) {}
    /// *Anohana* `0x00DD` keyword unlock record.
    fn on_keyword_unlock_raw(&mut self, _raw: &[u8]) {}
    fn on_game_command(&mut self, _opcode: u16, _mnemonic: &str, _operands: &ObjOperands) {}

    /// Return true for commands implemented by the host. The legacy callback
    /// still receives commands but cannot indicate whether it handled them.
    fn dispatch_game_command(
        &mut self,
        opcode: u16,
        mnemonic: &str,
        operands: &ObjOperands,
    ) -> bool {
        self.on_game_command(opcode, mnemonic, operands);
        false
    }
}

/// Validate all explicit local destinations once, when the instruction executes.
/// Choice resolution may happen later without a host reference.
fn check_targets(host: &mut impl VmHost, script_id: usize, pc: usize, op: &IrOp, len: usize) {
    let mut check = |kind: &str, target: usize| {
        // The end PC performs an implicit return. Some tables use -1 for absent entries.
        if target > len && target != u32::MAX as usize && target != usize::MAX {
            host.on_invalid_target(script_id, pc, kind, target, len);
        }
    };
    match op {
        IrOp::Jump { target_insn } => check("jump", *target_insn),
        IrOp::CallLocal { target_insn } => check("call", *target_insn),
        IrOp::BranchIf { target_insn, .. } => check("branch", *target_insn),
        IrOp::Gen22IfGuard {
            then_target,
            else_target,
            end_target,
            ..
        } => {
            check("branch", *then_target);
            check("branch", else_target.unwrap_or(*end_target));
        }
        IrOp::Choice {
            options,
            cancel_option,
            ..
        } => {
            for opt in options.iter().chain(cancel_option) {
                check("choice", opt.target_insn as usize);
            }
        }
        IrOp::TimedChoice { options, .. } => {
            for opt in options {
                check("choice", opt.target_insn as usize);
            }
        }
        IrOp::OisChoice { options } => {
            for opt in options {
                check("choice", opt.target_insn as usize);
            }
        }
        IrOp::OisTsukkomi {
            target_hit,
            target_miss,
            ..
        } => {
            check("choice", *target_hit);
            check("choice", *target_miss);
        }
        IrOp::Sos2TopicMenu { groups } => {
            for opt in groups.iter().flat_map(|g| &g.options) {
                check("choice", opt.target_insn as usize);
            }
        }
        IrOp::AaaResult {
            default_target,
            targets,
            ..
        } => {
            check("choice", *default_target);
            for &target in targets {
                check("choice", target);
            }
        }
        IrOp::AnoMapBranch { targets, .. } => {
            for &target in targets {
                check("choice", target as usize);
            }
        }
        _ => {}
    }
}

/// Deterministic headless Virtual Machine executing Guyzware Unified IR (`IrScript`).
pub struct ScriptVm {
    state: VmState,
    current_script: Option<IrScript>,
    zz2_index: HashMap<(u32, u32), usize>,
    zz3_index: HashMap<(u32, u32), usize>,
}

impl ScriptVm {
    /// Creates a new headless `ScriptVm`, optionally wiring `zz2.tmp` (visited choices)
    /// and `zz3.tmp` (global read-text tracking).
    pub fn new(zz2: Option<&Zz2Table>, zz3: Option<&Zz3Table>) -> Self {
        Self {
            state: VmState::default(),
            current_script: None,
            zz2_index: zz2.map(Zz2Table::build_lookup_map).unwrap_or_default(),
            zz3_index: zz3.map(Zz3Table::build_lookup_map).unwrap_or_default(),
        }
    }

    pub fn state(&self) -> &VmState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut VmState {
        &mut self.state
    }

    /// Captures a serializable save-state snapshot.
    pub fn snapshot(&self) -> VmState {
        self.state.clone()
    }

    /// Restores a previously captured `VmState` and reloads its active script via `host`.
    pub fn restore(&mut self, host: &mut impl VmHost, state: VmState) -> Result<()> {
        let script = host.load_script(state.script_id)?;
        self.state = state;
        self.current_script = Some(script);
        Ok(())
    }

    /// Loads `script_id` and resets `pc` to 0 without clearing persistent `global_vars` or `read_messages`.
    pub fn start_script(&mut self, host: &mut impl VmHost, script_id: usize) -> Result<()> {
        let script = host.load_script(script_id)?;
        self.state.script_id = script_id;
        self.state.pc = 0;
        self.state.pending_branch = None;
        self.state.pending_aaa_options.clear();
        self.state.gen22_if_ends.clear();
        self.state.halted = false;
        self.current_script = Some(script);
        Ok(())
    }

    pub fn get_var(&self, scope: VarScope, var_id: u32) -> i32 {
        match scope {
            VarScope::Local => self.state.local_vars.get(&var_id).copied().unwrap_or(0),
            VarScope::Global => self.state.global_vars.get(&var_id).copied().unwrap_or(0),
            VarScope::Other(_) => 0,
        }
    }

    pub fn set_var(&mut self, scope: VarScope, var_id: u32, value: i32) {
        self.store_var(scope, var_id, value);
    }

    fn store_var(&mut self, scope: VarScope, var_id: u32, value: i32) -> Option<i32> {
        let vars = match scope {
            VarScope::Local => &mut self.state.local_vars,
            VarScope::Global => &mut self.state.global_vars,
            VarScope::Other(_) => return None,
        };
        Some(vars.insert(var_id, value).unwrap_or(0))
    }

    fn write_var(&mut self, host: &mut impl VmHost, scope: VarScope, var_id: u32, value: i32) {
        if let Some(old) = self.store_var(scope, var_id, value) {
            host.on_var_write(scope, var_id, old, value);
        }
    }

    fn game_command(
        &self,
        host: &mut impl VmHost,
        opcode: u16,
        mnemonic: &str,
        operands: &ObjOperands,
    ) {
        if !host.dispatch_game_command(opcode, mnemonic, operands) {
            host.on_unhandled_op(self.state.script_id, self.state.pc, opcode, mnemonic);
        }
    }

    /// Evaluates an optional choice condition expression (e.g. `"?L1"` -> `L[1] != 0`, `"?G5"` -> `G[5] != 0`).
    pub fn eval_choice_condition(&self, cond: &str) -> bool {
        let trimmed = cond.trim();
        let body = trimmed.strip_prefix('?').unwrap_or(trimmed);
        if let Some(rest) = body.strip_prefix('L').or_else(|| body.strip_prefix('l')) {
            if let Ok(id) = rest.parse::<u32>() {
                return self.get_var(VarScope::Local, id) != 0;
            }
        }
        if let Some(rest) = body.strip_prefix('G').or_else(|| body.strip_prefix('g')) {
            if let Ok(id) = rest.parse::<u32>() {
                return self.get_var(VarScope::Global, id) != 0;
            }
        }
        true
    }

    fn eval_guard(
        &self,
        host: &mut impl VmHost,
        opcode: u16,
        clauses: &[CondClause],
        label: &str,
        if_true: usize,
        if_false: usize,
    ) -> usize {
        let mut unsupported = false;
        let passed = clauses.iter().all(|clause| {
            unsupported |= matches!(clause.scope, VarScope::Other(_))
                || matches!(clause.cmp, CompareOp::Unknown(_));
            let lhs = self.get_var(clause.scope, clause.var_id);
            let rhs = match clause.rhs_type {
                0 => self.get_var(VarScope::Local, clause.rhs_value as u32),
                1 => self.get_var(VarScope::Global, clause.rhs_value as u32),
                _ => clause.rhs_value,
            };
            clause.cmp.eval(lhs, rhs)
        });
        let target = if passed { if_true } else { if_false };
        let script_id = self.state.script_id;
        let pc = self.state.pc;
        if unsupported {
            host.on_unhandled_op(script_id, pc, opcode, "unsupported comparison");
        }
        let expr;
        let desc = if host.wants_branch_expressions() {
            expr = crate::obj::format_clauses(clauses);
            &expr
        } else {
            label
        };
        host.on_branch_eval(script_id, pc, desc, passed, target);
        target
    }

    /// Resolves a pending `Choice` or `OisChoice` by selecting `option_index`.
    pub fn choose(&mut self, option_index: usize) -> Result<()> {
        let pending = self
            .state
            .pending_branch
            .take()
            .ok_or_else(|| ScriptError::VmError("no pending choice to resolve".into()))?;
        match pending {
            PendingBranch::Choice {
                global_choice_id,
                options,
                cancel_option,
                ..
            } => {
                let target = if let Some(opt) = options.get(option_index) {
                    opt.target_insn as usize
                } else if option_index == options.len() {
                    cancel_option
                        .map(|c| c.target_insn as usize)
                        .ok_or_else(|| {
                            ScriptError::VmError(format!(
                                "choice option {option_index} out of bounds (len={})",
                                options.len()
                            ))
                        })?
                } else {
                    return Err(ScriptError::VmError(format!(
                        "choice option {option_index} out of bounds (len={})",
                        options.len()
                    )));
                };
                if let Some(cid) = global_choice_id {
                    self.state
                        .visited_choices
                        .entry(cid)
                        .or_default()
                        .insert(option_index);
                }
                self.state.pc = target;
                Ok(())
            }
            PendingBranch::OisChoice {
                global_choice_id,
                options,
                fallthrough_pc,
                ..
            } => {
                let target = if let Some(opt) = options.get(option_index) {
                    opt.target_insn as usize
                } else {
                    fallthrough_pc
                };
                if let Some(cid) = global_choice_id {
                    self.state
                        .visited_choices
                        .entry(cid)
                        .or_default()
                        .insert(option_index);
                }
                self.state.pc = target;
                Ok(())
            }
            PendingBranch::OisTsukkomi { .. } => {
                self.state.pending_branch = Some(pending);
                Err(ScriptError::VmError(
                    "pending branch is OisTsukkomi; call resolve_tsukkomi()".into(),
                ))
            }
            PendingBranch::Sos2TopicMenu {
                groups,
                fallthrough_pc,
                ..
            } => {
                let target = groups
                    .iter()
                    .flat_map(|g| g.options.iter())
                    .nth(option_index)
                    .map(|o| o.target_insn as usize)
                    .unwrap_or(fallthrough_pc);
                self.state.pc = target;
                Ok(())
            }
            PendingBranch::MapSelect { .. } => {
                self.state.pending_branch = Some(pending);
                Err(ScriptError::VmError(
                    "pending branch is MapSelect; call resolve_map_select()".into(),
                ))
            }
            PendingBranch::HennekoMapSelect { .. } => {
                self.state.pending_branch = Some(pending);
                Err(ScriptError::VmError(
                    "pending branch is HennekoMapSelect; call resolve_henneko_map_select()".into(),
                ))
            }
            PendingBranch::AaaChoice {
                options,
                default_target,
                targets,
                ..
            } => {
                let target = options
                    .get(option_index)
                    .and_then(|opt| targets.get(opt.option_idx as usize).copied())
                    .unwrap_or(default_target);
                self.state.pc = target;
                Ok(())
            }
        }
    }

    /// Resolves a pending Gen 2.0c `AaaChoice` via timeout/default branch (`default_target`).
    pub fn resolve_aaa_timeout(&mut self) -> Result<()> {
        let pending = self
            .state
            .pending_branch
            .take()
            .ok_or_else(|| ScriptError::VmError("no pending AAA choice to resolve".into()))?;
        match pending {
            PendingBranch::AaaChoice { default_target, .. } => {
                self.state.pc = default_target;
                Ok(())
            }
            other => {
                self.state.pending_branch = Some(other);
                Err(ScriptError::VmError(
                    "pending branch is not AaaChoice".into(),
                ))
            }
        }
    }

    /// Resolves a pending Gen 2.0c `MapSelect` (`OP 1005`) by jumping to the chosen
    /// destination's `script_stem` from `map*.csv` (via `host.resolve_script_name`).
    pub fn resolve_map_select(
        &mut self,
        host: &mut impl VmHost,
        target_script_name: Option<&str>,
    ) -> Result<()> {
        let pending = self
            .state
            .pending_branch
            .take()
            .ok_or_else(|| ScriptError::VmError("no pending MapSelect to resolve".into()))?;
        match pending {
            PendingBranch::MapSelect { fallthrough_pc, .. } => {
                if let Some(name) = target_script_name {
                    if let Some(target_sid) = host.resolve_script_name(name) {
                        let next_script = host.load_script(target_sid)?;
                        self.state.script_id = target_sid;
                        self.state.pc = 0;
                        self.state.pending_aaa_options.clear();
                        self.current_script = Some(next_script);
                        return Ok(());
                    }
                }
                self.state.pc = fallthrough_pc;
                Ok(())
            }
            other => {
                self.state.pending_branch = Some(other);
                Err(ScriptError::VmError(
                    "pending branch is not MapSelect".into(),
                ))
            }
        }
    }

    /// Resolves a pending Gen 2.2 `HennekoMapSelect` (`OP 1003`) by jumping to the selected
    /// entry's `target_script_id` and returning its `place_id`.
    pub fn resolve_henneko_map_select(
        &mut self,
        host: &mut impl VmHost,
        option_index: usize,
    ) -> Result<Option<i32>> {
        let pending =
            self.state.pending_branch.take().ok_or_else(|| {
                ScriptError::VmError("no pending HennekoMapSelect to resolve".into())
            })?;
        match pending {
            PendingBranch::HennekoMapSelect {
                script_id,
                insn_index,
                entries,
                fallthrough_pc,
            } => {
                let Some(&(target_script_id, place_id, _icon)) = entries.get(option_index) else {
                    self.state.pending_branch = Some(PendingBranch::HennekoMapSelect {
                        script_id,
                        insn_index,
                        entries,
                        fallthrough_pc,
                    });
                    return Err(ScriptError::VmError(format!(
                        "Henneko map select option {option_index} out of bounds"
                    )));
                };
                if target_script_id >= 0 {
                    let target_sid = target_script_id as usize;
                    let next_script = host.load_script(target_sid)?;
                    self.state.script_id = target_sid;
                    self.state.pc = 0;
                    self.current_script = Some(next_script);
                } else {
                    self.state.pc = fallthrough_pc;
                }
                Ok(Some(place_id))
            }
            other => {
                self.state.pending_branch = Some(other);
                Err(ScriptError::VmError(
                    "pending branch is not HennekoMapSelect".into(),
                ))
            }
        }
    }

    /// Resolves a pending `OisTsukkomi` interactive cut-in (true = player hit, false = timed out).
    pub fn resolve_tsukkomi(&mut self, hit: bool) -> Result<()> {
        let pending =
            self.state.pending_branch.take().ok_or_else(|| {
                ScriptError::VmError("no pending Tsukkomi prompt to resolve".into())
            })?;
        match pending {
            PendingBranch::OisTsukkomi {
                target_hit,
                target_miss,
            } => {
                self.state.pc = if hit { target_hit } else { target_miss };
                Ok(())
            }
            other => {
                self.state.pending_branch = Some(other);
                Err(ScriptError::VmError(
                    "pending branch is not OisTsukkomi".into(),
                ))
            }
        }
    }

    /// Executes a single IR instruction and returns its `VmYield`.
    pub fn step(&mut self, host: &mut impl VmHost) -> Result<VmYield> {
        if self.state.halted {
            return Ok(VmYield::Halted);
        }
        if let Some(ref pending) = self.state.pending_branch {
            return Ok(match pending.clone() {
                PendingBranch::Choice {
                    script_id,
                    insn_index,
                    global_choice_id,
                    options,
                    cancel_option,
                    is_debug_menu,
                } => VmYield::Choice {
                    script_id,
                    insn_index,
                    global_choice_id,
                    options,
                    cancel_option,
                    is_debug_menu,
                },
                PendingBranch::OisChoice {
                    script_id,
                    insn_index,
                    global_choice_id,
                    options,
                    ..
                } => VmYield::OisChoice {
                    script_id,
                    insn_index,
                    global_choice_id,
                    options,
                },
                PendingBranch::OisTsukkomi {
                    target_hit,
                    target_miss,
                } => VmYield::OisTsukkomi {
                    kind: 0,
                    cutin_id: 0,
                    target_hit,
                    target_miss,
                    timeout_ms: 0,
                    rect: [0; 4],
                },
                PendingBranch::Sos2TopicMenu {
                    script_id,
                    insn_index,
                    groups,
                    ..
                } => VmYield::Sos2TopicMenu {
                    script_id,
                    insn_index,
                    groups,
                },
                PendingBranch::MapSelect {
                    script_id,
                    insn_index,
                    map_id,
                    hide_flags,
                    ..
                } => VmYield::MapSelect {
                    script_id,
                    insn_index,
                    map_id,
                    hide_flags,
                },
                PendingBranch::HennekoMapSelect {
                    script_id,
                    insn_index,
                    entries,
                    ..
                } => VmYield::HennekoMapSelect {
                    script_id,
                    insn_index,
                    entries,
                },
                PendingBranch::AaaChoice {
                    script_id,
                    insn_index,
                    options,
                    default_target,
                    targets,
                    mode,
                    flag,
                    voice_id,
                } => VmYield::AaaChoice {
                    script_id,
                    insn_index,
                    options,
                    default_target,
                    targets,
                    mode,
                    flag,
                    voice_id,
                },
            });
        }

        let script = self
            .current_script
            .as_ref()
            .ok_or_else(|| ScriptError::VmError("no script loaded; call start_script()".into()))?;

        // Unwind any Gen 2.2 `if/else` guards whose `then` block fell straight into `else_target`.
        loop {
            let redirect =
                self.state
                    .gen22_if_ends
                    .last()
                    .copied()
                    .and_then(|(depth, _, else_t, end_t)| {
                        if depth == self.state.call_stack.len() && self.state.pc == else_t {
                            Some(end_t)
                        } else {
                            None
                        }
                    });
            let Some(end_t) = redirect else {
                break;
            };
            self.state.gen22_if_ends.pop();
            self.state.pc = end_t;
        }

        if self.state.pc >= script.instructions.len() {
            if let Some(frame) = self.state.call_stack.pop() {
                let caller = host.load_script(frame.script_id)?;
                self.state.script_id = frame.script_id;
                self.state.pc = frame.return_pc;
                self.current_script = Some(caller);
                return Ok(VmYield::Continue);
            }
            self.state.halted = true;
            return Ok(VmYield::Halted);
        }

        let insn = script.instructions[self.state.pc].clone();
        let cur_script_id = self.state.script_id;
        let cur_pc = self.state.pc;
        self.state.steps_executed += 1;
        host.on_ir_step(cur_script_id, cur_pc, &insn.op);
        check_targets(
            host,
            cur_script_id,
            cur_pc,
            &insn.op,
            script.instructions.len(),
        );

        match insn.op {
            IrOp::SetVar {
                scope,
                var_id,
                op,
                rhs_scope,
                value,
            } => {
                let cur = self.get_var(scope, var_id);
                let rhs = match rhs_scope {
                    Some(rs) => self.get_var(rs, value as u32),
                    None => value,
                };
                let next = match op {
                    AssignOp::Set => rhs,
                    AssignOp::Add => cur.saturating_add(rhs),
                    AssignOp::Sub => cur.saturating_sub(rhs),
                    AssignOp::Unknown(_) => cur,
                };
                if matches!(op, AssignOp::Unknown(_))
                    || matches!(scope, VarScope::Other(_))
                    || matches!(rhs_scope, Some(VarScope::Other(_)))
                {
                    host.on_unhandled_op(
                        cur_script_id,
                        cur_pc,
                        insn.opcode,
                        "unsupported assignment",
                    );
                }
                self.write_var(host, scope, var_id, next);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::CondGuard { clauses } => {
                self.state.pc = self.eval_guard(
                    host,
                    insn.opcode,
                    &clauses,
                    "IF_GUARD",
                    cur_pc + 1,
                    cur_pc + 2,
                );
                Ok(VmYield::Continue)
            }
            IrOp::BranchIf {
                clause,
                target_insn,
                jump_when_true,
            } => {
                let (if_true, if_false) = if jump_when_true {
                    (target_insn, cur_pc + 1)
                } else {
                    (cur_pc + 1, target_insn)
                };
                self.state.pc =
                    self.eval_guard(host, insn.opcode, &[clause], "BRANCH_IF", if_true, if_false);
                Ok(VmYield::Continue)
            }
            IrOp::Jump { target_insn } => {
                let depth = self.state.call_stack.len();
                while let Some(&(d, then_t, else_t, _)) = self.state.gen22_if_ends.last() {
                    if d == depth && (target_insn >= else_t || target_insn < then_t) {
                        self.state.gen22_if_ends.pop();
                    } else {
                        break;
                    }
                }
                self.state.pc = target_insn;
                Ok(VmYield::Continue)
            }
            IrOp::CallLocal { target_insn } => {
                self.state.call_stack.push(CallFrame {
                    script_id: cur_script_id,
                    return_pc: cur_pc + 1,
                });
                self.state.pc = target_insn;
                Ok(VmYield::Continue)
            }
            IrOp::RetLocal => {
                if let Some(frame) = self.state.call_stack.pop() {
                    let depth = self.state.call_stack.len();
                    self.state.gen22_if_ends.retain(|&(d, _, _, _)| d <= depth);
                    if frame.script_id != cur_script_id {
                        let caller = host.load_script(frame.script_id)?;
                        self.state.script_id = frame.script_id;
                        self.current_script = Some(caller);
                    }
                    self.state.pc = frame.return_pc;
                    Ok(VmYield::Continue)
                } else {
                    self.state.pc = cur_pc + 1;
                    Ok(VmYield::Continue)
                }
            }
            IrOp::JumpScript { target_script_id } => {
                let next_script = host.load_script(target_script_id)?;
                self.state.script_id = target_script_id;
                self.state.pc = 0;
                self.state.gen22_if_ends.clear();
                self.current_script = Some(next_script);
                Ok(VmYield::Continue)
            }
            IrOp::JumpScriptByName { script_name } => {
                if let Some(target_script_id) = host.resolve_script_name(&script_name) {
                    let next_script = host.load_script(target_script_id)?;
                    self.state.script_id = target_script_id;
                    self.state.pc = 0;
                    self.state.call_stack.clear();
                    self.state.gen22_if_ends.clear();
                    self.current_script = Some(next_script);
                    Ok(VmYield::Continue)
                } else {
                    self.state.halted = true;
                    Ok(VmYield::Halted)
                }
            }
            IrOp::CallScript { target_script_id } => {
                let next_script = host.load_script(target_script_id)?;
                self.state.call_stack.push(CallFrame {
                    script_id: cur_script_id,
                    return_pc: cur_pc + 1,
                });
                self.state.script_id = target_script_id;
                self.state.pc = 0;
                self.current_script = Some(next_script);
                Ok(VmYield::Continue)
            }
            IrOp::Return => {
                if let Some(frame) = self.state.call_stack.pop() {
                    let caller = host.load_script(frame.script_id)?;
                    self.state.script_id = frame.script_id;
                    self.state.pc = frame.return_pc;
                    self.current_script = Some(caller);
                    Ok(VmYield::Continue)
                } else {
                    self.state.halted = true;
                    Ok(VmYield::Halted)
                }
            }
            IrOp::Wait { duration_ms } => {
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Wait { duration_ms })
            }
            IrOp::ShowDialogue {
                voice_id,
                speaker_id,
                line,
                auto_wait_ms,
                is_notice,
            } => {
                let global_msg_id = if !is_notice {
                    self.zz3_index
                        .get(&(cur_script_id as u32, insn.source_index as u32))
                        .copied()
                } else {
                    None
                };
                let already_read = global_msg_id
                    .map(|gid| !self.state.read_messages.insert(gid))
                    .unwrap_or(false);
                host.on_dialogue(
                    cur_script_id,
                    insn.source_index,
                    voice_id,
                    speaker_id,
                    &line,
                    is_notice,
                );
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Dialogue {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_msg_id,
                    already_read,
                    voice_id,
                    speaker_id,
                    line,
                    auto_wait_ms,
                    is_notice,
                })
            }
            IrOp::ClearMessage => {
                host.on_clear_message();
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::WindowTransition { open, duration_ms } => {
                self.state.window_open = open;
                host.on_window_transition(open, duration_ms);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::ShowBanner { text } => {
                host.on_banner(&text);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::SetChapterTitle { title } => {
                self.state.chapter_title = Some(title.clone());
                host.on_chapter_title(&title);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::Choice {
                options,
                cancel_option,
                is_debug_menu,
            } => {
                let global_choice_id = if !is_debug_menu {
                    self.zz2_index
                        .get(&(cur_script_id as u32, insn.source_index as u32))
                        .copied()
                } else {
                    None
                };
                self.state.pending_branch = Some(PendingBranch::Choice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id,
                    options: options.clone(),
                    cancel_option: cancel_option.clone(),
                    is_debug_menu,
                });
                Ok(VmYield::Choice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id,
                    options,
                    cancel_option,
                    is_debug_menu,
                })
            }
            IrOp::OisChoice { options } => {
                let global_choice_id = self
                    .zz2_index
                    .get(&(cur_script_id as u32, insn.source_index as u32))
                    .copied();
                self.state.pending_branch = Some(PendingBranch::OisChoice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id,
                    options: options.clone(),
                    fallthrough_pc: cur_pc + 1,
                });
                Ok(VmYield::OisChoice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id,
                    options,
                })
            }
            IrOp::OisTsukkomi {
                kind,
                cutin_id,
                target_hit,
                target_miss,
                timeout_ms,
                rect,
            } => {
                self.state.pending_branch = Some(PendingBranch::OisTsukkomi {
                    target_hit,
                    target_miss,
                });
                Ok(VmYield::OisTsukkomi {
                    kind,
                    cutin_id,
                    target_hit,
                    target_miss,
                    timeout_ms,
                    rect,
                })
            }
            IrOp::Sos2TopicMenu { groups } => {
                self.state.pending_branch = Some(PendingBranch::Sos2TopicMenu {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    groups: groups.clone(),
                    fallthrough_pc: cur_pc + 1,
                });
                Ok(VmYield::Sos2TopicMenu {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    groups,
                })
            }
            IrOp::DualBgEffect {
                mode_a,
                mode_b,
                mode_c,
                id_a,
                id_b,
            } => {
                host.on_dual_bg_effect(mode_a, mode_b, mode_c, id_a, id_b);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::BgPreload { bg_id_a, bg_id_b } => {
                host.on_bg_preload(bg_id_a, bg_id_b);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::LayerFx229 { mode, duration_ms } => {
                host.on_layer_fx_229(mode, duration_ms);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::KeywordUnlock { keyword_id } => {
                self.state.unlocked_keywords.insert(keyword_id);
                host.on_keyword_unlock(keyword_id);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::MapSelect { map_id, hide_flags } => {
                self.state.pending_branch = Some(PendingBranch::MapSelect {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    map_id: map_id.clone(),
                    hide_flags: hide_flags.clone(),
                    fallthrough_pc: cur_pc + 1,
                });
                Ok(VmYield::MapSelect {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    map_id,
                    hide_flags,
                })
            }
            IrOp::AaaDialogue {
                voice_id,
                speaker_id,
                line,
                bubble_count,
                pos_x,
                pos_y,
                scale,
                duration_ms,
                fade_ms,
                bubble_slot,
                bubble_style,
            } => {
                host.on_aaa_dialogue(
                    cur_script_id,
                    insn.source_index,
                    voice_id,
                    speaker_id,
                    &line,
                    pos_x,
                    pos_y,
                    scale,
                    duration_ms,
                    fade_ms,
                );
                self.state.pc = cur_pc + 1;
                Ok(VmYield::AaaDialogue {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    voice_id,
                    speaker_id,
                    line,
                    bubble_count,
                    pos_x,
                    pos_y,
                    scale,
                    duration_ms,
                    fade_ms,
                    bubble_slot,
                    bubble_style,
                })
            }
            IrOp::AaaChoiceOption {
                option_idx,
                flag0,
                flag1,
                target_char,
                text,
            } => {
                self.state.pending_aaa_options.push(AaaChoiceEntry {
                    option_idx,
                    flag0,
                    flag1,
                    target_char,
                    text,
                });
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::AaaResult {
                mode,
                default_target,
                flag,
                voice_id,
                targets,
            } => {
                let options = std::mem::take(&mut self.state.pending_aaa_options);
                self.state.pending_branch = Some(PendingBranch::AaaChoice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    options: options.clone(),
                    default_target,
                    targets: targets.clone(),
                    mode,
                    flag,
                    voice_id,
                });
                Ok(VmYield::AaaChoice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    options,
                    default_target,
                    targets,
                    mode,
                    flag,
                    voice_id,
                })
            }
            IrOp::AaaCommand {
                opcode,
                mnemonic,
                operands,
            } => {
                host.on_aaa_command(opcode, &mnemonic, &operands);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::FlowmapNode { node_id } => {
                self.state.flowmap_node = Some(node_id);
                host.on_flowmap_node(node_id);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::HaganaiMode { enable, mode_id } => {
                host.on_haganai_mode(enable, mode_id);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::TomoRankCheck => {
                // Empirically verified in _tomo_aruaru@159: checks L[997] (VL_TOMO_CHECK).
                if let Some(score) = host.on_tomo_rank_check() {
                    self.write_var(host, VarScope::Local, 997, score);
                } else {
                    host.on_unhandled_op(cur_script_id, cur_pc, insn.opcode, "TOMO_RANK_CHECK");
                }
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::ActpediaUnlock {
                ap_id,
                update_level,
                message,
            } => {
                host.on_actpedia_unlock(ap_id, update_level, &message);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::LayerGroup { begin, group_id } => {
                if !host.on_layer_group(begin, group_id) {
                    host.on_unhandled_op(cur_script_id, cur_pc, insn.opcode, "LAYER_GROUP");
                }
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::Gen22IfGuard {
                expr,
                then_target,
                else_target,
                end_target,
            } => {
                let cond = crate::obj::eval_gen22_expr(&expr, &self.state);
                self.state.pc = if cond {
                    if let Some(else_t) = else_target {
                        if else_t > then_target && end_target > else_t {
                            let frame =
                                (self.state.call_stack.len(), then_target, else_t, end_target);
                            if self.state.gen22_if_ends.last().copied() != Some(frame) {
                                self.state.gen22_if_ends.push(frame);
                            }
                        }
                    }
                    then_target
                } else {
                    else_target.unwrap_or(end_target)
                };
                host.on_branch_eval(cur_script_id, cur_pc, &expr, cond, self.state.pc);
                Ok(VmYield::Continue)
            }
            IrOp::MapSelectChoice { entries } => {
                self.state.pending_branch = Some(PendingBranch::HennekoMapSelect {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    entries: entries.clone(),
                    fallthrough_pc: cur_pc + 1,
                });
                Ok(VmYield::HennekoMapSelect {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    entries,
                })
            }
            IrOp::DaihinminLaunch { match_id } => {
                host.on_daihinmin(1004, match_id, None);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::DaihinminReturn {
                next_script_id,
                match_id,
            } => {
                host.on_daihinmin(1005, match_id, Some(next_script_id));
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::TimedChoice { options, .. } => {
                let global_choice_id = self
                    .zz2_index
                    .get(&(cur_script_id as u32, insn.source_index as u32))
                    .copied();
                self.state.pending_branch = Some(PendingBranch::Choice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id,
                    options: options.clone(),
                    cancel_option: None,
                    is_debug_menu: false,
                });
                Ok(VmYield::Choice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id,
                    options,
                    cancel_option: None,
                    is_debug_menu: false,
                })
            }
            IrOp::Live2dInteractive { opcode, words } => {
                self.game_command(
                    host,
                    opcode,
                    if opcode == 1007 {
                        "LIVE2D_INTERACTIVE"
                    } else {
                        "LIVE2D_BRANCH"
                    },
                    &ObjOperands::FixedI32(words.clone()),
                );
                if opcode == 1008 {
                    let count = words.first().copied().unwrap_or(0).max(0) as usize;
                    let max_items = count.min(words.len().saturating_sub(1));
                    let script_len = self
                        .current_script
                        .as_ref()
                        .map_or(usize::MAX, |s| s.instructions.len());
                    let options: Vec<ChoiceOption> = words
                        .get(1..1 + max_items)
                        .unwrap_or(&[])
                        .iter()
                        .copied()
                        .filter(|&t| t >= 0 && (t as usize) < script_len)
                        .enumerate()
                        .map(|(i, t)| ChoiceOption {
                            target_insn: t as u32,
                            text: format!("反応 {}", i + 1),
                            condition: None,
                        })
                        .collect();
                    if !options.is_empty() {
                        let global_choice_id = self
                            .zz2_index
                            .get(&(cur_script_id as u32, insn.source_index as u32))
                            .copied();
                        self.state.pending_branch = Some(PendingBranch::Choice {
                            script_id: cur_script_id,
                            insn_index: insn.source_index,
                            global_choice_id,
                            options: options.clone(),
                            cancel_option: None,
                            is_debug_menu: false,
                        });
                        return Ok(VmYield::Choice {
                            script_id: cur_script_id,
                            insn_index: insn.source_index,
                            global_choice_id,
                            options,
                            cancel_option: None,
                            is_debug_menu: false,
                        });
                    }
                }
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::Manpu {
                manpu_id,
                slot,
                ox,
                oy,
                flag,
            } => {
                host.on_manpu(manpu_id, slot, ox, oy, flag);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::SetSpeakerName { name } => {
                host.on_speaker_name(&name);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::PlayVoiceByName { name } => {
                host.on_play_voice_by_name(&name);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::PlayBgmByName { name, fade_ms } => {
                host.on_play_bgm_by_name(&name, fade_ms);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::PlaySeByName { name } => {
                host.on_play_se_by_name(&name);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::LoadBgByName { name, sub } => {
                host.on_load_bg_by_name(&name, sub);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::LoadSpriteByName { slot, name } => {
                host.on_load_sprite_by_name(slot, &name);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::AnoKeywordUnlock { raw } => {
                host.on_keyword_unlock_raw(&raw);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::AnoMapBranch { targets, .. } => {
                let options: Vec<ChoiceOption> = targets
                    .iter()
                    .enumerate()
                    .map(|(i, &t)| ChoiceOption {
                        target_insn: t,
                        text: format!("target:{i}"),
                        condition: None,
                    })
                    .collect();
                self.state.pending_branch = Some(PendingBranch::Choice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id: None,
                    options: options.clone(),
                    cancel_option: None,
                    is_debug_menu: false,
                });
                Ok(VmYield::Choice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id: None,
                    options,
                    cancel_option: None,
                    is_debug_menu: false,
                })
            }
            IrOp::ScreenFade {
                color_idx,
                alpha_from,
                alpha_to,
                duration_ms,
                mode,
                is_flash,
            } => {
                host.on_screen_fade(color_idx, alpha_from, alpha_to, duration_ms, mode, is_flash);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::SetLayerImage {
                layer,
                image_id,
                alpha_from,
                alpha_to,
                duration_ms,
                mode,
                scale_pct,
            } => {
                if image_id < 0 {
                    self.state.active_layers.remove(&layer);
                } else {
                    self.state.active_layers.insert(layer, image_id);
                }
                host.on_layer_image(&LayerImageCmd {
                    layer,
                    image_id,
                    alpha_from,
                    alpha_to,
                    duration_ms,
                    mode,
                    scale_pct,
                });
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::CameraEffect {
                opcode,
                mnemonic,
                words,
            } => {
                host.on_camera_effect(opcode, &mnemonic, &words);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::Portrait(pop) => {
                host.on_portrait(&pop);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::PlayBgm {
                channel,
                track_id,
                volume_pct,
            } => {
                if let Some(slot) = self.state.active_bgm.get_mut(channel as usize) {
                    *slot = Some(track_id);
                }
                host.on_play_bgm(channel, track_id, volume_pct);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::StopBgm { channel, fade_ms } => {
                if let Some(slot) = self.state.active_bgm.get_mut(channel as usize) {
                    *slot = None;
                }
                host.on_stop_bgm(channel, fade_ms);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::PlaySe { se_id, volume_pct } => {
                host.on_play_se(se_id, volume_pct);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::StopSe { fade_ms } => {
                host.on_stop_se(fade_ms);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::PlayMovie {
                filename,
                skippable,
            } => {
                host.on_play_movie(&filename, skippable);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Movie {
                    filename,
                    skippable,
                })
            }
            IrOp::ScriptHeader { .. } => {
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::GameCommand {
                opcode,
                mnemonic,
                operands,
            } => {
                self.game_command(host, opcode, &mnemonic, &operands);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
        }
    }

    /// Runs instructions until the VM yields (dialogue, choice, wait, movie, halt) or hits `max_steps`.
    pub fn run_until_yield(&mut self, host: &mut impl VmHost, max_steps: usize) -> Result<VmYield> {
        for _ in 0..max_steps {
            match self.step(host)? {
                VmYield::Continue => continue,
                other => return Ok(other),
            }
        }
        Ok(VmYield::StepLimitReached)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::obj::{build_synthetic_obj, ObjScript};
    use ogw_vfs::EngineGeneration;

    struct MapHost {
        scripts: HashMap<usize, IrScript>,
        bgm_events: Vec<(u8, u32)>,
        movie_events: Vec<String>,
    }

    impl VmHost for MapHost {
        fn load_script(&mut self, script_id: usize) -> Result<IrScript> {
            self.scripts
                .get(&script_id)
                .cloned()
                .ok_or_else(|| ScriptError::VmError(format!("missing script {script_id}")))
        }

        fn on_play_bgm(&mut self, channel: u8, track_id: u32, _volume_pct: u32) {
            self.bgm_events.push((channel, track_id));
        }

        fn on_play_movie(&mut self, filename: &str, _skippable: bool) {
            self.movie_events.push(filename.to_string());
        }
    }

    fn utf16_prefixed(s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut b = Vec::new();
        b.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            b.extend_from_slice(&u.to_le_bytes());
        }
        b
    }

    #[test]
    fn executes_ir_with_vars_guards_choices_read_tracking_and_save_restore() {
        // Script 0:
        // [0] L[1] = 10
        // [1] IF L[1] >= 10 -> next (true)
        // [2] BGM_PLAY(3, 80)
        // [3] IF L[1] < 5 -> next (false -> skip [4])
        // [4] BGM_PLAY(99, 100)  (skipped!)
        // [5] MSG "Hello" (zz3 global id = 0)
        // [6] CHOICE ("Go" -> @7, "Skip" -> @8) (zz2 global id = 0)
        // [7] MOVIE "OP.pmf"
        // [8] RETURN
        let mut s0_set = Vec::new();
        for w in [0i32, 1, 0, 10] {
            s0_set.extend_from_slice(&w.to_le_bytes());
        }
        let mut s0_if_true = Vec::new();
        for w in [1i32, 0, 1, 4, 2, 10] {
            s0_if_true.extend_from_slice(&w.to_le_bytes());
        }
        let mut s0_bgm = Vec::new();
        for w in [3i32, 80] {
            s0_bgm.extend_from_slice(&w.to_le_bytes());
        }
        let mut s0_if_false = Vec::new();
        for w in [1i32, 0, 1, 5, 2, 5] {
            s0_if_false.extend_from_slice(&w.to_le_bytes());
        }
        let mut s0_bgm_skip = Vec::new();
        for w in [99i32, 100] {
            s0_bgm_skip.extend_from_slice(&w.to_le_bytes());
        }
        let mut s0_msg = vec![0u8];
        s0_msg.extend_from_slice(&(-1i16).to_le_bytes());
        s0_msg.extend_from_slice(&(-1i16).to_le_bytes());
        s0_msg.extend_from_slice(&utf16_prefixed("Hello"));

        let mut s0_choice = Vec::new();
        s0_choice.extend_from_slice(&2u32.to_le_bytes());
        s0_choice.extend_from_slice(&7u32.to_le_bytes());
        s0_choice.extend_from_slice(&utf16_prefixed("Go"));
        s0_choice.extend_from_slice(&0u32.to_le_bytes());
        s0_choice.extend_from_slice(&8u32.to_le_bytes());
        s0_choice.extend_from_slice(&utf16_prefixed("Skip"));
        s0_choice.extend_from_slice(&0u32.to_le_bytes());

        let mut s0_movie = utf16_prefixed("OP.pmf");
        s0_movie.extend_from_slice(&1u32.to_le_bytes());

        let raw = build_synthetic_obj(
            "2012/01/01",
            &[
                (0, &s0_set),
                (1, &s0_if_true),
                (600, &s0_bgm),
                (1, &s0_if_false),
                (600, &s0_bgm_skip),
                (100, &s0_msg),
                (103, &s0_choice),
                (706, &s0_movie),
                (705, &[0; 4]),
            ],
        );
        let obj = ObjScript::parse(&raw, EngineGeneration::Gen2_1).unwrap();
        let ir = IrScript::lower(&obj, Some(0), Some("START".into()));

        let zz2 = Zz2Table {
            records: vec![[0, 6, 2]],
        };
        let zz3 = Zz3Table {
            records: vec![(0, 5)],
        };

        let mut host = MapHost {
            scripts: HashMap::from([(0, ir)]),
            bgm_events: Vec::new(),
            movie_events: Vec::new(),
        };

        let mut vm = ScriptVm::new(Some(&zz2), Some(&zz3));
        vm.start_script(&mut host, 0).unwrap();

        let y1 = vm.run_until_yield(&mut host, 100).unwrap();
        assert!(matches!(
            y1,
            VmYield::Dialogue {
                global_msg_id: Some(0),
                already_read: false,
                ..
            }
        ));
        assert_eq!(host.bgm_events, vec![(0, 3)]); // bgm 99 was skipped!

        let y2 = vm.run_until_yield(&mut host, 100).unwrap();
        assert!(matches!(
            y2,
            VmYield::Choice {
                global_choice_id: Some(0),
                ..
            }
        ));

        // Save-state JSON round-trip right at the choice prompt
        let json = vm.snapshot().to_json().unwrap();
        let restored_state = VmState::from_json(&json).unwrap();
        let mut vm2 = ScriptVm::new(Some(&zz2), Some(&zz3));
        vm2.restore(&mut host, restored_state).unwrap();
        assert!(vm2.state().read_messages.contains(&0));

        // Choose option 0 ("Go" -> @7 MOVIE)
        vm2.choose(0).unwrap();
        assert!(vm2.state().visited_choices.get(&0).unwrap().contains(&0));

        let y3 = vm2.run_until_yield(&mut host, 100).unwrap();
        assert!(matches!(
            y3,
            VmYield::Movie {
                ref filename,
                skippable: true
            } if filename == "OP.pmf"
        ));
        assert_eq!(host.movie_events, vec!["OP.pmf"]);

        let y4 = vm2.run_until_yield(&mut host, 100).unwrap();
        assert_eq!(y4, VmYield::Halted);
    }

    #[test]
    fn executes_haganai_var_copy_map_select_aaa_and_tomo_rank() {
        struct HaganaiTestHost {
            scripts: HashMap<usize, IrScript>,
            names: HashMap<String, usize>,
            keywords: Vec<u32>,
            flownodes: Vec<u32>,
            modes: Vec<(bool, u32)>,
            aaa_cmds: Vec<u16>,
            tomo_rank: i32,
        }

        impl VmHost for HaganaiTestHost {
            fn load_script(&mut self, script_id: usize) -> Result<IrScript> {
                self.scripts
                    .get(&script_id)
                    .cloned()
                    .ok_or_else(|| ScriptError::VmError(format!("missing {script_id}")))
            }
            fn resolve_script_name(&mut self, name: &str) -> Option<usize> {
                self.names.get(name).copied()
            }
            fn on_keyword_unlock(&mut self, keyword_id: u32) {
                self.keywords.push(keyword_id);
            }
            fn on_flowmap_node(&mut self, node_id: u32) {
                self.flownodes.push(node_id);
            }
            fn on_haganai_mode(&mut self, enable: bool, mode_id: u32) {
                self.modes.push((enable, mode_id));
            }
            fn on_aaa_command(&mut self, opcode: u16, _mnemonic: &str, _operands: &ObjOperands) {
                self.aaa_cmds.push(opcode);
            }
            fn on_tomo_rank_check(&mut self) -> Option<i32> {
                Some(self.tomo_rank)
            }
        }

        // Script 0: VAR_SET L[704] = 5, L[703] = L[704], KEYWORD(9), FLOWMAP(42),
        //           MODE(1, 2), TOMO_RANK_CHECK, IF L[997] >= 85 -> JMP @8, MAP_SELECT("0", [0])
        let op0_a: Vec<u8> = [0i32, 704, 0, -1, 5, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let op0_b: Vec<u8> = [0i32, 703, 0, 0, 704, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let op1004: Vec<u8> = [9i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
        let op1800: Vec<u8> = [42i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
        let op1900: Vec<u8> = [1i32, 2].into_iter().flat_map(i32::to_le_bytes).collect();
        let op1901: Vec<u8> = [0i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
        let op1_rank: Vec<u8> = [1i32, 0, 997, 4, 2, 85]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let mut op1005 = utf16_prefixed("0");
        op1005.extend_from_slice(&1u32.to_le_bytes());
        op1005.extend_from_slice(&0u32.to_le_bytes());
        let op705 = [0u8; 4];

        let raw0 = build_synthetic_obj(
            "2012/01/12",
            &[
                (0, &op0_a),
                (0, &op0_b),
                (1004, &op1004),
                (1800, &op1800),
                (1900, &op1900),
                (1901, &op1901),
                (1, &op1_rank),
                (1005, &op1005),
                (705, &op705),
            ],
        );
        let ir0 = IrScript::lower(
            &ObjScript::parse(&raw0, EngineGeneration::Gen2_0c).unwrap(),
            Some(0),
            Some("START".into()),
        );

        // Script 1: AAA conversation
        let p_1007: Vec<u8> = [0i32, 4].into_iter().flat_map(i32::to_le_bytes).collect();
        let mut p_1013_a = Vec::new();
        for w in [0u32, 0, 0, 4] {
            p_1013_a.extend_from_slice(&w.to_le_bytes());
        }
        p_1013_a.extend_from_slice(&utf16_prefixed("OptA"));
        let mut p_1013_b = Vec::new();
        for w in [2u32, 1, 0, 1] {
            p_1013_b.extend_from_slice(&w.to_le_bytes());
        }
        p_1013_b.extend_from_slice(&utf16_prefixed("OptB"));

        let mut p_1012 = Vec::new();
        p_1012.extend_from_slice(&13996u32.to_le_bytes());
        p_1012.extend_from_slice(&3i32.to_le_bytes());
        p_1012.extend_from_slice(&utf16_prefixed("Bubble!"));
        for w in [1u32, 100, 120, 0.6f32.to_bits(), 2000, 200, 0, 1] {
            p_1012.extend_from_slice(&w.to_le_bytes());
        }
        // OP 1010: targets = [5, 6, 7], default = 8
        let p_1010: Vec<u8> = [0u32, 8, 0, 16959, 3, 5, 6, 7]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let raw1 = build_synthetic_obj(
            "2012/01/12",
            &[
                (1007, &p_1007),
                (1013, &p_1013_a),
                (1013, &p_1013_b),
                (1012, &p_1012),
                (1010, &p_1010),
                (705, &[0; 4]),                    // @5
                (705, &[0; 4]),                    // @6
                (1004, &[7, 0, 0, 0, 0, 0, 0, 0]), // @7 (opt 2 target!)
                (705, &[0; 4]),                    // @8 (default)
            ],
        );
        let ir1 = IrScript::lower(
            &ObjScript::parse(&raw1, EngineGeneration::Gen2_0c).unwrap(),
            Some(1),
            Some("_0021yoz0".into()),
        );

        let mut host = HaganaiTestHost {
            scripts: HashMap::from([(0, ir0), (1, ir1)]),
            names: HashMap::from([("_0021yoz0".into(), 1)]),
            keywords: Vec::new(),
            flownodes: Vec::new(),
            modes: Vec::new(),
            aaa_cmds: Vec::new(),
            tomo_rank: 90,
        };

        let mut vm = ScriptVm::new(None, None);
        vm.start_script(&mut host, 0).unwrap();

        let y_map = vm.run_until_yield(&mut host, 50).unwrap();
        assert_eq!(vm.get_var(VarScope::Local, 703), 5);
        assert_eq!(vm.get_var(VarScope::Local, 997), 90);
        assert_eq!(host.keywords, vec![9]);
        assert_eq!(host.flownodes, vec![42]);
        assert_eq!(host.modes, vec![(true, 2)]);
        assert!(matches!(
            y_map,
            VmYield::MapSelect {
                ref map_id,
                ref hide_flags,
                ..
            } if map_id == "0" && hide_flags == &[0]
        ));

        // JSON snapshot round-trip while paused at MapSelect
        let snap_json = vm.snapshot().to_json().unwrap();
        let mut vm2 = ScriptVm::new(None, None);
        vm2.restore(&mut host, VmState::from_json(&snap_json).unwrap())
            .unwrap();
        assert!(vm2.state().unlocked_keywords.contains(&9));
        assert_eq!(vm2.state().flowmap_node, Some(42));

        // Pick map destination -> jumps to _0021yoz0 (script 1)
        vm2.resolve_map_select(&mut host, Some("_0021yoz0"))
            .unwrap();
        let y_dlg = vm2.run_until_yield(&mut host, 50).unwrap();
        assert!(matches!(
            y_dlg,
            VmYield::AaaDialogue {
                voice_id: 13996,
                speaker_id: 3,
                ..
            }
        ));
        assert_eq!(host.aaa_cmds, vec![1007]);

        let y_aaa = vm2.run_until_yield(&mut host, 50).unwrap();
        assert!(matches!(
            y_aaa,
            VmYield::AaaChoice { ref options, default_target: 8, .. } if options.len() == 2
        ));

        // JSON snapshot round-trip while paused at AaaChoice
        let snap2 = VmState::from_json(&vm2.snapshot().to_json().unwrap()).unwrap();
        vm2.restore(&mut host, snap2).unwrap();

        // Pick second collected option (option_idx=2 -> targets[2] = @7 which unlocks keyword 7)
        vm2.choose(1).unwrap();
        let y_end = vm2.run_until_yield(&mut host, 50).unwrap();
        assert_eq!(y_end, VmYield::Halted);
        assert_eq!(host.keywords, vec![9, 7]);
    }

    #[test]
    fn executes_gen11b_actpedia_and_gen22_guard_timed_choice_manpu_daihinmin() {
        struct M11Host {
            scripts: HashMap<usize, IrScript>,
            actpedia: Vec<(u32, u32, String)>,
            manpu: Vec<(i32, i32)>,
            daihinmin: Vec<(u16, i32, Option<i32>)>,
        }
        impl VmHost for M11Host {
            fn load_script(&mut self, script_id: usize) -> Result<IrScript> {
                self.scripts
                    .get(&script_id)
                    .cloned()
                    .ok_or_else(|| ScriptError::VmError(format!("missing {script_id}")))
            }
            fn on_actpedia_unlock(&mut self, ap_id: u32, update_level: u32, message: &str) {
                self.actpedia
                    .push((ap_id, update_level, message.to_string()));
            }
            fn on_manpu(&mut self, manpu_id: i32, slot: i32, _ox: i32, _oy: i32, _flag: i32) {
                self.manpu.push((manpu_id, slot));
            }
            fn on_daihinmin(&mut self, opcode: u16, match_id: i32, next_script_id: Option<i32>) {
                self.daihinmin.push((opcode, match_id, next_script_id));
            }
        }

        let ir = IrScript {
            script_id: Some(0),
            name: Some("M11".into()),
            generation: EngineGeneration::Gen2_2,
            compile_timestamp: String::new(),
            instructions: vec![
                crate::ir::IrInstruction {
                    source_index: 0,
                    opcode: 709,
                    op: IrOp::ActpediaUnlock {
                        ap_id: 1,
                        update_level: 3,
                        message: "AP1".into(),
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 1,
                    opcode: 0,
                    op: IrOp::SetVar {
                        scope: VarScope::Local,
                        var_id: 310,
                        op: AssignOp::Set,
                        rhs_scope: None,
                        value: 1,
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 2,
                    opcode: 1,
                    op: IrOp::Gen22IfGuard {
                        expr: "?L310==1".into(),
                        then_target: 3,
                        else_target: None,
                        end_target: 6,
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 3,
                    opcode: 1009,
                    op: IrOp::Manpu {
                        manpu_id: 4,
                        slot: 2,
                        ox: 10,
                        oy: -5,
                        flag: 1,
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 4,
                    opcode: 1004,
                    op: IrOp::DaihinminLaunch { match_id: 8 },
                },
                crate::ir::IrInstruction {
                    source_index: 5,
                    opcode: 1006,
                    op: IrOp::TimedChoice {
                        default_flag: -1,
                        timeout_ms: 6000,
                        options: vec![
                            ChoiceOption {
                                target_insn: 7,
                                text: "Timeout".into(),
                                condition: None,
                            },
                            ChoiceOption {
                                target_insn: 6,
                                text: "Pick".into(),
                                condition: None,
                            },
                        ],
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 6,
                    opcode: 1005,
                    op: IrOp::DaihinminReturn {
                        next_script_id: 276,
                        match_id: 8,
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 7,
                    opcode: 705,
                    op: IrOp::Return,
                },
            ],
        };
        let mut host = M11Host {
            scripts: HashMap::from([(0, ir)]),
            actpedia: Vec::new(),
            manpu: Vec::new(),
            daihinmin: Vec::new(),
        };
        let mut vm = ScriptVm::new(None, None);
        vm.start_script(&mut host, 0).unwrap();
        let y = vm.run_until_yield(&mut host, 50).unwrap();
        assert!(matches!(y, VmYield::Choice { ref options, .. } if options.len() == 2));
        vm.choose(1).unwrap();
        assert_eq!(vm.run_until_yield(&mut host, 50).unwrap(), VmYield::Halted);
        assert_eq!(host.actpedia, vec![(1, 3, "AP1".into())]);
        assert_eq!(host.manpu, vec![(4, 2)]);
        assert_eq!(host.daihinmin, vec![(1004, 8, None), (1005, 8, Some(276))]);
    }

    #[test]
    fn henneko_map_select_and_live2d_branch_and_layer_group() {
        struct BranchHost {
            scripts: HashMap<usize, IrScript>,
            layer_groups: Vec<(bool, i32)>,
            game_cmds: Vec<u16>,
            unhandled: Vec<u16>,
        }
        impl VmHost for BranchHost {
            fn load_script(&mut self, script_id: usize) -> Result<IrScript> {
                self.scripts
                    .get(&script_id)
                    .cloned()
                    .ok_or_else(|| ScriptError::VmError(format!("missing script {script_id}")))
            }
            fn on_layer_group(&mut self, begin: bool, group_id: i32) -> bool {
                self.layer_groups.push((begin, group_id));
                true
            }
            fn dispatch_game_command(
                &mut self,
                opcode: u16,
                _mnemonic: &str,
                _operands: &ObjOperands,
            ) -> bool {
                self.game_cmds.push(opcode);
                matches!(opcode, 1007 | 1008)
            }
            fn on_unhandled_op(
                &mut self,
                _script_id: usize,
                _pc: usize,
                opcode: u16,
                _detail: &str,
            ) {
                self.unhandled.push(opcode);
            }
        }

        let s0 = IrScript {
            script_id: Some(0),
            name: Some("MAP".into()),
            generation: EngineGeneration::Gen2_2,
            compile_timestamp: String::new(),
            instructions: vec![
                crate::ir::IrInstruction {
                    source_index: 0,
                    opcode: 222,
                    op: IrOp::LayerGroup {
                        begin: true,
                        group_id: 26,
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 1,
                    opcode: 224,
                    op: IrOp::LayerGroup {
                        begin: false,
                        group_id: 26,
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 2,
                    opcode: 1003,
                    op: IrOp::MapSelectChoice {
                        entries: vec![(1, 3, -1), (2, 7, 1)],
                    },
                },
            ],
        };
        let s1 = IrScript {
            script_id: Some(1),
            name: Some("DST".into()),
            generation: EngineGeneration::Gen2_2,
            compile_timestamp: String::new(),
            instructions: vec![
                crate::ir::IrInstruction {
                    source_index: 0,
                    opcode: 1007,
                    op: IrOp::Live2dInteractive {
                        opcode: 1007,
                        words: vec![1, 1, 2, 0, 0, 0],
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 1,
                    opcode: 1008,
                    op: IrOp::Live2dInteractive {
                        opcode: 1008,
                        words: vec![2, 2, 3, 0, 0, 0],
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 2,
                    opcode: 705,
                    op: IrOp::Return,
                },
                crate::ir::IrInstruction {
                    source_index: 3,
                    opcode: 705,
                    op: IrOp::Return,
                },
            ],
        };
        let mut host = BranchHost {
            scripts: HashMap::from([(0, s0), (1, s1)]),
            layer_groups: Vec::new(),
            game_cmds: Vec::new(),
            unhandled: Vec::new(),
        };
        let mut vm = ScriptVm::new(None, None);
        vm.start_script(&mut host, 0).unwrap();
        let y = vm.run_until_yield(&mut host, 20).unwrap();
        assert_eq!(
            y,
            VmYield::HennekoMapSelect {
                script_id: 0,
                insn_index: 2,
                entries: vec![(1, 3, -1), (2, 7, 1)],
            }
        );
        assert!(vm.choose(0).is_err());
        assert_eq!(
            vm.resolve_henneko_map_select(&mut host, 0).unwrap(),
            Some(3)
        );
        assert_eq!(vm.state().script_id, 1);
        assert_eq!(vm.state().pc, 0);

        let y2 = vm.run_until_yield(&mut host, 20).unwrap();
        assert!(matches!(
            y2,
            VmYield::Choice { ref options, .. }
                if options.len() == 2 && options[0].target_insn == 2 && options[1].target_insn == 3
        ));
        vm.choose(1).unwrap();
        assert_eq!(vm.state().pc, 3);
        assert_eq!(vm.run_until_yield(&mut host, 20).unwrap(), VmYield::Halted);
        assert_eq!(host.layer_groups, vec![(true, 26), (false, 26)]);
        assert_eq!(host.game_cmds, vec![1007, 1008]);
        assert!(host.unhandled.is_empty());
    }

    #[test]
    fn gen22_if_guard_skips_else_block_when_then_falls_through() {
        struct IfHost(IrScript);
        impl VmHost for IfHost {
            fn load_script(&mut self, _script_id: usize) -> Result<IrScript> {
                Ok(self.0.clone())
            }
        }
        let script = IrScript {
            script_id: Some(0),
            name: Some("GEN22_IF_TEST".into()),
            generation: EngineGeneration::Gen2_2,
            compile_timestamp: String::new(),
            instructions: vec![
                // 0: if (?L400 < 2) { L400 += 1; } else { L400 = 99; }
                crate::ir::IrInstruction {
                    source_index: 0,
                    opcode: 1,
                    op: IrOp::Gen22IfGuard {
                        expr: "?L400<2".into(),
                        then_target: 1,
                        else_target: Some(2),
                        end_target: 3,
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 1,
                    opcode: 0,
                    op: IrOp::SetVar {
                        scope: VarScope::Local,
                        var_id: 400,
                        op: AssignOp::Add,
                        rhs_scope: None,
                        value: 1,
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 2,
                    opcode: 0,
                    op: IrOp::SetVar {
                        scope: VarScope::Local,
                        var_id: 400,
                        op: AssignOp::Set,
                        rhs_scope: None,
                        value: 99,
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 3,
                    opcode: 705,
                    op: IrOp::Return,
                },
            ],
        };
        let mut host = IfHost(script);
        let mut vm = ScriptVm::new(None, None);
        vm.start_script(&mut host, 0).unwrap();
        assert_eq!(vm.run_until_yield(&mut host, 20).unwrap(), VmYield::Halted);
        assert_eq!(vm.get_var(VarScope::Local, 400), 1);
        assert!(vm.state().gen22_if_ends.is_empty());

        // When condition is false, the else branch executes normally.
        vm.start_script(&mut host, 0).unwrap();
        vm.set_var(VarScope::Local, 400, 2);
        assert_eq!(vm.run_until_yield(&mut host, 20).unwrap(), VmYield::Halted);
        assert_eq!(vm.get_var(VarScope::Local, 400), 99);
    }

    #[test]
    fn gen22_if_guard_explicit_jump_out_clears_guard_frame() {
        struct IfHost(IrScript);
        impl VmHost for IfHost {
            fn load_script(&mut self, _script_id: usize) -> Result<IrScript> {
                Ok(self.0.clone())
            }
        }
        let script = IrScript {
            script_id: Some(0),
            name: Some("GEN22_IF_JUMP_TEST".into()),
            generation: EngineGeneration::Gen2_2,
            compile_timestamp: String::new(),
            instructions: vec![
                // 0: if (?L1 == 0) { L1 = 1; jump 4; } else { L1 = 50; }
                crate::ir::IrInstruction {
                    source_index: 0,
                    opcode: 1,
                    op: IrOp::Gen22IfGuard {
                        expr: "?L1==0".into(),
                        then_target: 1,
                        else_target: Some(3),
                        end_target: 4,
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 1,
                    opcode: 0,
                    op: IrOp::SetVar {
                        scope: VarScope::Local,
                        var_id: 1,
                        op: AssignOp::Set,
                        rhs_scope: None,
                        value: 1,
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 2,
                    opcode: 702,
                    op: IrOp::Jump { target_insn: 4 },
                },
                crate::ir::IrInstruction {
                    source_index: 3,
                    opcode: 0,
                    op: IrOp::SetVar {
                        scope: VarScope::Local,
                        var_id: 1,
                        op: AssignOp::Set,
                        rhs_scope: None,
                        value: 50,
                    },
                },
                crate::ir::IrInstruction {
                    source_index: 4,
                    opcode: 705,
                    op: IrOp::Return,
                },
            ],
        };
        let mut host = IfHost(script);
        let mut vm = ScriptVm::new(None, None);
        vm.start_script(&mut host, 0).unwrap();
        assert_eq!(vm.run_until_yield(&mut host, 20).unwrap(), VmYield::Halted);
        assert_eq!(vm.get_var(VarScope::Local, 1), 1);
        assert!(vm.state().gen22_if_ends.is_empty());
    }
}
