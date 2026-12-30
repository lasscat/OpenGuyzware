mod dispatch;
mod expr;
mod gen3;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::dialogue::DialogueLine;
use crate::error::Result;
use crate::ir::{IrOp, IrScript, LayerSlot, PortraitOp};
use crate::obj::{ChoiceOption, ObjOperands, OisChoiceOption, Sos2TopicGroup, VarScope};
use crate::zz::{Zz2Table, Zz3Table};

pub use self::gen3::{Gen3Event, Gen3RouteUiConfirm};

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

    /// Called on script jumps (`JumpScript` / `JumpScriptByName`) prior to loading the target
    /// script, letting hosts clear transient per-script visual state without disturbing
    /// `CallScript` / `Return` call frames.
    fn on_script_jump(&mut self, _target_script_id: usize) {}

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
    /// Gen 3.0 (PS3 PhyreEngine) structured visual/3D/2D/audio/camera/state event.
    fn on_gen3_event(&mut self, _event: &Gen3Event) {}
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
        self.state.call_stack.clear();
        self.state.pending_branch = None;
        self.state.pending_aaa_options.clear();
        self.state.gen22_if_ends.clear();
        self.state.halted = false;
        self.current_script = Some(script);
        Ok(())
    }
}
