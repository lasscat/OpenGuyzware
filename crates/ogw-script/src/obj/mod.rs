mod disasm;
mod parser;
#[cfg(test)]
mod tests;

use ogw_vfs::EngineGeneration;
use serde::{Deserialize, Serialize};

use crate::dialogue::DialogueLine;

pub(crate) use self::disasm::format_clauses;

/// Fixed 48-byte (`0x30`) header at the start of every Guyzware `.obj` bytecode file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ObjHeader {
    /// Total number of instruction records in this script (matches `zz1.tmp[script_id]`).
    pub instruction_count: u32,
    /// Byte offset of the first instruction record (always `0x30` = 48 bytes).
    pub header_size: u32,
    /// UTF-16LE compile timestamp embedded in header bytes `0x08..header_size`
    /// (e.g. `"2009/03/23 11:27:10"`, `"2010/12/20 16:17:00"`).
    pub compile_timestamp: String,
}

/// Variable storage scope used by `OP 0` (`VAR_SET`) and `OP 1` (`IF_GUARD`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum VarScope {
    /// Per-playthrough / scenario local variable (`?L*`).
    Local,
    /// Persistent global/system flag (`VG_*`).
    Global,
    /// Unrecognized scope ID (preserved faithfully).
    Other(u32),
}

impl VarScope {
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            0 => Self::Local,
            1 => Self::Global,
            other => Self::Other(other),
        }
    }
}

/// Assignment operator used by `OP 0` (`VAR_SET`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AssignOp {
    /// `0`: `=`
    Set,
    /// `1`: `+=`
    Add,
    /// `2`: `-=`
    Sub,
    /// `3`: `|=` (Gen 3.0 PS3)
    BitOr,
    /// Unknown operator code preserved for diagnostics.
    Unknown(u32),
}

impl AssignOp {
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            0 => Self::Set,
            1 => Self::Add,
            2 => Self::Sub,
            3 => Self::BitOr,
            other => Self::Unknown(other),
        }
    }
}

/// Comparison operator used by `OP 1` (`IF_GUARD`).
///
/// Adjacent pairs form exact logical negations:
/// `0 (==)` / `1 (!=)`, `2 (<=)` / `3 (>)`, `4 (>=)` / `5 (<)`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CompareOp {
    Eq,
    Ne,
    Le,
    Gt,
    Ge,
    Lt,
    Unknown(u32),
}

impl CompareOp {
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            0 => Self::Eq,
            1 => Self::Ne,
            2 => Self::Le,
            3 => Self::Gt,
            4 => Self::Ge,
            5 => Self::Lt,
            other => Self::Unknown(other),
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Lt => "<",
            Self::Unknown(_) => "?",
        }
    }

    pub fn eval(self, lhs: i32, rhs: i32) -> bool {
        match self {
            Self::Eq => lhs == rhs,
            Self::Ne => lhs != rhs,
            Self::Le => lhs <= rhs,
            Self::Gt => lhs > rhs,
            Self::Ge => lhs >= rhs,
            Self::Lt => lhs < rhs,
            Self::Unknown(_) => false,
        }
    }
}

/// Single comparison clause inside `OP 1` (`IF_GUARD`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CondClause {
    pub scope: VarScope,
    pub var_id: u32,
    pub cmp: CompareOp,
    /// `2` = immediate constant (`rhs_val`); `0`/`1` = local/global variable reference.
    pub rhs_type: u32,
    pub rhs_value: i32,
}

/// Single choice branch inside `OP 103` (`CHOICE`), `OP 101` (`CHOICE_101`), or `OP 105` (`JUMP_MENU`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChoiceOption {
    /// Target instruction index inside the current script.
    pub target_insn: u32,
    /// UTF-8 decoded choice label.
    pub text: String,
    /// Optional visibility condition expression (e.g. `"?L1"` in Toradora, or newline-joined
    /// `[tag, expr]` strings in Gen 3.0 PS3 `OP 101`).
    pub condition: Option<String>,
}

impl ChoiceOption {
    /// Returns all raw condition strings (Gen 3.0 stores multiple entries newline-separated).
    pub fn conditions(&self) -> Vec<&str> {
        match &self.condition {
            Some(c) if !c.is_empty() => c.split('\n').collect(),
            _ => Vec::new(),
        }
    }
}

/// Single icon choice inside `OP 1301` (`OIS_CHOICE`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OisChoiceOption {
    pub icon_id: u32,
    pub target_insn: u32,
    pub style: u32,
}

/// Single intensity/style option inside Toradora `OP 803` (`MP_TOPIC_MENU`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TopicMenuOption {
    pub label: String,
    pub flag: u32,
    /// 8 target instruction indices corresponding to the 8 `mptable.dat` emotion levels (`喜①..楽②`).
    pub emotion_targets: [u32; 8],
}

/// Single option inside a Gen 2.0b `OP 1700` S.O.S. II topic group.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Sos2TopicOption {
    pub label: String,
    pub target_insn: u32,
    pub topic_id: u32,
}

/// Single topic category group inside a Gen 2.0b `OP 1700` S.O.S. II conversation menu.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Sos2TopicGroup {
    pub title: String,
    pub group_id: u32,
    pub options: Vec<Sos2TopicOption>,
}

/// Decoded structured operands for an `.obj` instruction.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ObjOperands {
    VarAssign {
        scope: VarScope,
        var_id: u32,
        op: AssignOp,
        /// Optional RHS variable scope (used by Gen 2.0c 6-word `VAR_SET` when copying
        /// from another variable, e.g. `L[703] = L[704]`); `None` means immediate constant `value`.
        #[serde(default)]
        rhs_scope: Option<VarScope>,
        value: i32,
    },
    CondGuard {
        clauses: Vec<CondClause>,
    },
    Dialogue {
        /// `0` = normal wait-for-input; `2` = timed auto-advance in Oreimo 2 Disc 2.
        mode: u8,
        /// Voice index into `voice.afs`/`voice.awb` (`-1` = unvoiced).
        voice_id: i16,
        /// Speaker character/portrait slot ID (`-1` = narration).
        speaker_id: i16,
        /// Optional raw speaker expression in Gen 3.0 PS3 (`"-1"`, `"0".."108"`, or `"?L182"`).
        #[serde(default)]
        speaker_expr: Option<String>,
        /// Raw decoded UTF-8 dialogue text.
        text: String,
        /// Parsed speaker prefix + inline control segments.
        parsed: DialogueLine,
        /// Optional auto-advance wait duration in ms (present when `mode == 2`).
        auto_wait_ms: Option<u32>,
    },
    ChoiceMenu {
        options: Vec<ChoiceOption>,
        /// Optional trailing back/cancel option (observed in Oreimo 2 debug menu).
        cancel_option: Option<ChoiceOption>,
    },
    ImageLayer {
        /// Image/asset ID (`-1` = clear/hide layer).
        image_id: i32,
        alpha_from: i32,
        alpha_to: i32,
        duration_ms: i32,
        mode: i32,
        scale_pct: i32,
    },
    SingleString {
        text: String,
        extra_u32: Vec<u32>,
    },
    MovieCall {
        filename: String,
        skippable: bool,
    },
    PortraitShow {
        slot: u16,
        alpha_from: u32,
        alpha_to: u32,
        duration_ms: u32,
        mode: u32,
    },
    PortraitPos {
        slot: u16,
        x: i16,
        y: i16,
    },
    PortraitMove {
        slot: u16,
        x: i16,
        y: i16,
        duration_ms: u32,
    },
    PortraitScale {
        slot: u16,
        scale_pct: u16,
    },
    PortraitParam {
        slot: u16,
        param_a: u32,
        param_b: u16,
    },
    PortraitTint {
        r: u16,
        g: u16,
        b: u16,
    },
    SingleU32(u32),
    FixedI32(Vec<i32>),
    FixedI16(Vec<i16>),
    DualStringTag {
        first: String,
        second: String,
        extra: u32,
    },
    MapLocation {
        name: String,
        x: i32,
        y: i32,
    },
    ToradoraTopicMenu {
        slot_id: u32,
        entry_count: u32,
        title: String,
        prompt: String,
        #[serde(default)]
        options: Vec<TopicMenuOption>,
        raw_tail_len: usize,
    },
    OisChoice {
        options: Vec<OisChoiceOption>,
    },
    OisTsukkomi {
        kind: u32,
        cutin_id: u32,
        target_hit: u32,
        target_miss: u32,
        timeout_ms: u32,
        rect: [i32; 4],
        extra: Vec<i32>,
    },
    Live2dCommand {
        subcmd: u32,
        slot: u32,
        args_u32: Vec<u32>,
        args_f32: Vec<f32>,
    },
    OreimoDocumentUi {
        subcmd: u32,
        strings: Vec<String>,
    },
    /// Gen 2.0b `OP 1700`: S.O.S. II multi-group interactive topic menu.
    Sos2TopicMenu {
        groups: Vec<Sos2TopicGroup>,
    },
    /// Gen 2.0b `OP 1706`: S.O.S. II Union 3D actor command.
    Sos2ActorCmd {
        subcmd: u32,
        actor: String,
        text_param: Option<String>,
        floats: Vec<f32>,
        args_u32: Vec<u32>,
    },
    /// Gen 2.0b `OP 1400`: Phase/Time-Loop clock & Scene Union command.
    Sos2ScenePhase {
        subcmd: u32,
        param: u32,
        funi_name: Option<String>,
        scene_name: Option<String>,
    },
    /// Gen 2.0b `OP 1300`: Item / Hint system command.
    Sos2ItemHint {
        subcmd: u32,
        args: Vec<i32>,
        label: Option<String>,
    },
    /// Gen 2.0b `OP 1800`: Chapter title banner graphic.
    Sos2ChapterBanner {
        asset_name: String,
        params: Vec<i32>,
        duration_f: f32,
    },
    /// Gen 2.0c `OP 1005`: Haganai interactive destination map selector.
    HaganaiMapSelect {
        map_id: String,
        hide_flags: Vec<u32>,
    },
    /// Gen 2.0c `OP 1010`: Haganai Neighbor's Club AAA prompt branch table & timeout target.
    HaganaiAaaResult {
        mode: u32,
        /// Instruction index jumped to on timeout / default (no choice made).
        default_target: u32,
        flag: u32,
        /// Voice/sequence ID in `voice.awb`.
        voice_id: u32,
        /// Per-option jump target instruction indices indexed by `OP 1013::option_idx`.
        targets: Vec<u32>,
    },
    /// Gen 2.0c `OP 1012`: Haganai Neighbor's Club AAA timed floating speech bubble.
    HaganaiAaaDialogue {
        voice_id: u32,
        speaker_id: i32,
        text: String,
        parsed: DialogueLine,
        bubble_count: u32,
        pos_x: u32,
        pos_y: u32,
        scale: f32,
        duration_ms: u32,
        fade_ms: u32,
        bubble_slot: u32,
        bubble_style: u32,
    },
    /// Gen 2.0c `OP 1013`: Haganai Neighbor's Club AAA conversation choice option.
    HaganaiAaaChoice {
        /// Index into the matching `OP 1010::targets` array.
        option_idx: u32,
        flag0: u32,
        flag1: u32,
        target_char: u32,
        text: String,
    },
    /// Gen 2.0c `OP 1014`: Haganai Neighbor's Club AAA character expression preset table.
    HaganaiAaaExprPreset {
        slot: u32,
        base_expr: u32,
        expr_ids: Vec<u32>,
    },
    /// Gen 1.0 loose asset / named command `(string tag, integer args)`.
    NamedStringArgs {
        tag: String,
        args: Vec<i32>,
    },
    /// Gen 1.1b `OP 709`: Ookami Kakushi Actpedia entry unlock/update.
    ActpediaUnlock {
        ap_id: u32,
        update_level: u32,
        message: String,
    },
    /// Gen 2.2 `OP 1`: Henneko UTF-16LE boolean expression guard with branch targets.
    Gen22IfGuard {
        expr: String,
        then_target: u32,
        else_target: i32,
        end_target: u32,
    },
    /// Gen 2.2 `OP 1003`: Henneko map select `(script_id, place_id, char_icon_id)` triples.
    MapSelectChoice {
        entries: Vec<(i32, i32, i32)>,
    },
    /// Gen 2.2 `OP 1006`: Henneko 6s timed choice prompt.
    TimedChoice {
        default_flag: i32,
        timeout_ms: u32,
        options: Vec<(u32, i32, String)>,
    },
    /// Gen 2.2 `OP 1009`: Henneko Manpu anime emoticon overlay (`0..18`).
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
        duration_ms: i32,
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
    /// Gen 3.0 `OP 208`: PS3 Event CG / Sky overlay.
    Gen3EventCg {
        mode: i32,
        expr_id: String,
        param_a: i32,
        cg_id: i32,
        param_b: i32,
        duration_ms: i32,
    },
    /// Gen 3.0 `OP 500, 502, 503, 506, 507, 508, 509, 510, 511`: PS3 2D portrait/sprite op.
    Gen3Portrait {
        opcode: u16,
        slot_expr: String,
        img_expr: Option<String>,
        var_expr: Option<String>,
        params: Vec<i32>,
    },
    /// Gen 3.0 `OP 600`: PS3 BGM play (`track_expr` + unaligned `volume_pct`).
    Gen3BgmPlay {
        track_expr: String,
        volume_pct: i32,
    },
    /// Gen 3.0 `OP 718`: PS3 12-entry season×time selector.
    Gen3TableSelect {
        out_var: String,
        idx_var: String,
        table: Vec<i32>,
    },
    /// Gen 3.0 `OP 721`: PS3 route summary / confirm UI.
    Gen3RouteUi {
        text_a: String,
        text_b: String,
        var_expr: String,
        extra_i32: Vec<i32>,
    },
    /// Gen 3.0 `OP 1003..=1007, 1009, 1011, 1012, 1022, 1023, 1025, 1027, 1028`.
    Gen3ActorCmd {
        opcode: u16,
        actor: String,
        secondary: Option<String>,
        mode: Option<i32>,
        floats: Vec<f32>,
        ints: Vec<i32>,
        labels: Vec<String>,
    },
    /// Gen 3.0 `OP 2201, 2202`: PS3 install-screen UI command.
    Gen3InstallUi {
        opcode: u16,
        strings: Vec<String>,
        ints: Vec<i32>,
    },
    MixedWords {
        words: Vec<u32>,
    },
}

/// Evaluates a Gen 2.2 (*Henneko*) / Gen 3.0 UTF-16LE `OP 1` boolean expression against `VmState`.
///
/// Supports `?L<n>`, `?G<n>`, signed integer literals, `==`, `!=`, `>=`, `<=`, `>`, `<`,
/// `&&`, `||`, unary `!`, and parentheses. Returns `false` for malformed expressions.
pub fn eval_gen22_expr(expr: &str, state: &crate::vm::VmState) -> bool {
    try_eval_gen22_expr(expr, state).unwrap_or(false)
}

/// Strict variant of [`eval_gen22_expr`] returning `None` for unparseable/symbolic expressions.
pub fn try_eval_gen22_expr(expr: &str, state: &crate::vm::VmState) -> Option<bool> {
    struct Parser<'a> {
        bytes: &'a [u8],
        pos: usize,
        state: &'a crate::vm::VmState,
    }
    impl<'a> Parser<'a> {
        fn skip_ws(&mut self) {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
        }
        fn starts_with(&self, tok: &str) -> bool {
            self.bytes[self.pos..].starts_with(tok.as_bytes())
        }
        fn consume(&mut self, tok: &str) -> bool {
            self.skip_ws();
            if self.starts_with(tok) {
                self.pos += tok.len();
                true
            } else {
                false
            }
        }
        fn parse_or(&mut self) -> Option<bool> {
            let mut val = self.parse_and()?;
            while self.consume("||") {
                let rhs = self.parse_and()?;
                val = val || rhs;
            }
            Some(val)
        }
        fn parse_and(&mut self) -> Option<bool> {
            let mut val = self.parse_not()?;
            while self.consume("&&") {
                let rhs = self.parse_not()?;
                val = val && rhs;
            }
            Some(val)
        }
        fn parse_not(&mut self) -> Option<bool> {
            self.skip_ws();
            if self.starts_with("!") && !self.starts_with("!=") {
                self.pos += 1;
                return Some(!self.parse_not()?);
            }
            self.parse_cmp()
        }
        fn parse_cmp(&mut self) -> Option<bool> {
            self.skip_ws();
            if self.consume("(") {
                let inner = self.parse_or()?;
                if !self.consume(")") {
                    return None;
                }
                return Some(inner);
            }
            let lhs = self.parse_val()?;
            self.skip_ws();
            let op = if self.consume("==") {
                0
            } else if self.consume("!=") {
                1
            } else if self.consume(">=") {
                2
            } else if self.consume("<=") {
                3
            } else if self.consume(">") {
                4
            } else if self.consume("<") {
                5
            } else {
                return Some(lhs != 0);
            };
            let rhs = self.parse_val()?;
            Some(match op {
                0 => lhs == rhs,
                1 => lhs != rhs,
                2 => lhs >= rhs,
                3 => lhs <= rhs,
                4 => lhs > rhs,
                5 => lhs < rhs,
                _ => false,
            })
        }
        fn parse_val(&mut self) -> Option<i32> {
            self.skip_ws();
            if self.consume("?") {
                let scope_byte = *self.bytes.get(self.pos)?;
                self.pos += 1;
                let id = self.parse_u32()?;
                return match scope_byte {
                    b'L' | b'l' => Some(self.state.local_vars.get(&id).copied().unwrap_or(0)),
                    b'G' | b'g' => Some(self.state.global_vars.get(&id).copied().unwrap_or(0)),
                    _ => None,
                };
            }
            let neg = self.consume("-");
            let n = self.parse_u32()? as i32;
            Some(if neg { n.wrapping_neg() } else { n })
        }
        fn parse_u32(&mut self) -> Option<u32> {
            let start = self.pos;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            if self.pos == start {
                return None;
            }
            std::str::from_utf8(&self.bytes[start..self.pos])
                .ok()?
                .parse()
                .ok()
        }
    }
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Some(true);
    }
    let mut p = Parser {
        bytes: trimmed.as_bytes(),
        pos: 0,
        state,
    };
    let result = p.parse_or();
    p.skip_ws();
    if p.pos == p.bytes.len() {
        result
    } else {
        None
    }
}

/// Single parsed instruction record in a Guyzware `.obj` bytecode file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObjInstruction {
    /// 0-based instruction index (used as jump target by `OP 702`, `OP 103`, `zz2.tmp`, `zz3.tmp`).
    pub index: usize,
    /// Byte offset of this record from the start of the uncompressed `.obj` buffer.
    pub offset: usize,
    /// Total 16-byte-aligned record size in bytes.
    pub size: u32,
    /// Raw 16-bit little-endian opcode number.
    pub opcode: u16,
    /// Canonical mnemonic from `OpcodeTable`.
    pub mnemonic: String,
    /// Structured decoded operands.
    pub operands: ObjOperands,
}

/// Complete parsed `.obj` bytecode script.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObjScript {
    pub generation: EngineGeneration,
    pub header: ObjHeader,
    pub instructions: Vec<ObjInstruction>,
    /// Gen 2.2 (*Henneko*) trailing source-line mapping (`source_lines.len() == instruction_count`).
    #[serde(default)]
    pub source_lines: Vec<u32>,
    /// Gen 2.2 (*Henneko*) trailing UTF-16LE original source filename (e.g. `"A_K00_prologue.txt"`).
    #[serde(default)]
    pub source_filename: Option<String>,
}

/// Helper to build a synthetic `.obj` bytecode buffer for unit tests.
pub fn build_synthetic_obj(timestamp: &str, records: &[(u16, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(records.len() as u32).to_le_bytes());
    out.extend_from_slice(&48u32.to_le_bytes());
    for u in timestamp.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out.resize(48, 0);

    for &(op, payload) in records {
        let raw_len = 6 + payload.len();
        let aligned = raw_len.div_ceil(16) * 16;
        out.extend_from_slice(&(aligned as u32).to_le_bytes());
        out.extend_from_slice(&op.to_le_bytes());
        out.extend_from_slice(payload);
        out.resize(out.len() + (aligned - raw_len), 0);
    }
    out
}
