use std::fmt::Write as _;

use ogw_vfs::{maybe_gunzip, EngineGeneration};
use serde::{Deserialize, Serialize};

use crate::dialogue::DialogueLine;
use crate::error::{Result, ScriptError};
use crate::opcode::{OpcodeTable, OperandFormat};
use crate::text::decode_utf16le;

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

impl ObjScript {
    /// Parses a raw or gzipped `.obj` bytecode buffer for the given `EngineGeneration`.
    /// Fails with `ScriptError::UnknownOpcode` if any unmapped opcode is encountered.
    pub fn parse(data: &[u8], generation: EngineGeneration) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        if raw.len() < 8 {
            return Err(ScriptError::InvalidObj(
                "file shorter than 8-byte header".into(),
            ));
        }

        let instruction_count = u32::from_le_bytes(raw[0..4].try_into().unwrap());
        let header_size = u32::from_le_bytes(raw[4..8].try_into().unwrap());
        if (header_size as usize) < 8 || (header_size as usize) > raw.len() {
            return Err(ScriptError::InvalidObj(format!(
                "invalid header_size 0x{header_size:x} for {} byte file",
                raw.len()
            )));
        }
        let compile_timestamp = decode_utf16le(&raw[8..header_size as usize])?;
        let header = ObjHeader {
            instruction_count,
            header_size,
            compile_timestamp,
        };

        let table = OpcodeTable::for_generation(generation);
        let mut instructions = Vec::with_capacity(instruction_count as usize);
        let mut pos = header_size as usize;

        for idx in 0..instruction_count as usize {
            if pos + 6 > raw.len() {
                return Err(ScriptError::InvalidObj(format!(
                    "unexpected EOF at instruction {idx}/{instruction_count} (offset 0x{pos:x})"
                )));
            }
            let size = u32::from_le_bytes(raw[pos..pos + 4].try_into().unwrap());
            if size < 6 || pos.saturating_add(size as usize) > raw.len() {
                return Err(ScriptError::InvalidObj(format!(
                    "invalid record size {size} at instruction {idx} (offset 0x{pos:x}, file_len={})",
                    raw.len()
                )));
            }
            let opcode = u16::from_le_bytes(raw[pos + 4..pos + 6].try_into().unwrap());
            let spec = table.lookup(opcode).ok_or(ScriptError::UnknownOpcode {
                opcode,
                insn_index: idx,
                offset: pos,
            })?;
            let payload = &raw[pos + 6..pos + size as usize];
            let operands = decode_operands(spec.format, opcode, payload, &table, idx)?;

            instructions.push(ObjInstruction {
                index: idx,
                offset: pos,
                size,
                opcode,
                mnemonic: spec.mnemonic.to_string(),
                operands,
            });
            pos += size as usize;
        }

        let mut source_lines = Vec::new();
        let mut source_filename = None;
        if pos != raw.len() {
            if table.is_gen22() || table.is_gen30() {
                let count = instruction_count as usize;
                let lines_bytes = count.checked_mul(4).ok_or_else(|| {
                    ScriptError::InvalidObj("Gen 2.2 footer line table overflow".into())
                })?;
                if pos.saturating_add(lines_bytes + 4) > raw.len() {
                    return Err(ScriptError::InvalidObj(format!(
                        "Gen 2.2 footer truncated at 0x{pos:x} (len=0x{:x}, insns={count})",
                        raw.len()
                    )));
                }
                source_lines = Vec::with_capacity(count);
                for k in 0..count {
                    let off = pos + k * 4;
                    source_lines.push(u32::from_le_bytes(raw[off..off + 4].try_into().unwrap()));
                }
                pos += lines_bytes;
                let fn_len = u32::from_le_bytes(raw[pos..pos + 4].try_into().unwrap()) as usize;
                pos += 4;
                let fn_bytes = fn_len.checked_mul(2).ok_or_else(|| {
                    ScriptError::InvalidObj("Gen 2.2 footer filename length overflow".into())
                })?;
                if pos.saturating_add(fn_bytes) > raw.len() {
                    return Err(ScriptError::InvalidObj(format!(
                        "Gen 2.2 footer filename ({fn_len} chars) exceeds EOF"
                    )));
                }
                source_filename = Some(decode_utf16le(&raw[pos..pos + fn_bytes])?);
                pos += fn_bytes;
                if pos != raw.len() {
                    return Err(ScriptError::InvalidObj(format!(
                        "Gen 2.2 trailing bytes after footer: ended at 0x{pos:x} of 0x{:x}",
                        raw.len()
                    )));
                }
            } else {
                return Err(ScriptError::InvalidObj(format!(
                    "trailing unparsed bytes: ended at 0x{pos:x} of 0x{:x}",
                    raw.len()
                )));
            }
        }

        Ok(Self {
            generation,
            header,
            instructions,
            source_lines,
            source_filename,
        })
    }

    /// Formats a human-readable disassembly listing (showing instruction index, offset,
    /// opcode mnemonic, decoded operands, and dialogue text).
    pub fn disassemble(&self, limit: Option<usize>) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "; Guyzware .obj ({:?}) | insns={} | header=0x{:x} | compiled={:?}",
            self.generation,
            self.header.instruction_count,
            self.header.header_size,
            self.header.compile_timestamp
        );
        let max = limit.unwrap_or(self.instructions.len());
        for insn in self.instructions.iter().take(max) {
            let _ = writeln!(
                out,
                "{:05} [0x{:06x}] {:<20} (op={:4}) {}",
                insn.index,
                insn.offset,
                insn.mnemonic,
                insn.opcode,
                format_operands(&insn.operands)
            );
        }
        if max < self.instructions.len() {
            let _ = writeln!(
                out,
                "; ... ({} more instructions omitted)",
                self.instructions.len() - max
            );
        }
        out
    }
}

fn read_u32(buf: &[u8], off: usize) -> Result<u32> {
    if off + 4 > buf.len() {
        return Err(ScriptError::InvalidObj(format!(
            "u32 out of bounds at payload+{off} (len={})",
            buf.len()
        )));
    }
    Ok(u32::from_le_bytes(buf[off..off + 4].try_into().unwrap()))
}

fn read_i32(buf: &[u8], off: usize) -> Result<i32> {
    Ok(read_u32(buf, off)? as i32)
}

fn read_u16(buf: &[u8], off: usize) -> Result<u16> {
    if off + 2 > buf.len() {
        return Err(ScriptError::InvalidObj(format!(
            "u16 out of bounds at payload+{off} (len={})",
            buf.len()
        )));
    }
    Ok(u16::from_le_bytes(buf[off..off + 2].try_into().unwrap()))
}

fn read_i16(buf: &[u8], off: usize) -> Result<i16> {
    Ok(read_u16(buf, off)? as i16)
}

fn read_utf16_prefixed(buf: &[u8], pos: &mut usize) -> Result<String> {
    let char_len = read_u32(buf, *pos)? as usize;
    *pos += 4;
    let byte_len = char_len
        .checked_mul(2)
        .ok_or_else(|| ScriptError::InvalidObj("UTF-16 length overflow".into()))?;
    if *pos + byte_len > buf.len() {
        return Err(ScriptError::InvalidObj(format!(
            "UTF-16 string of {char_len} chars exceeds payload (pos={}, len={})",
            *pos,
            buf.len()
        )));
    }
    let s = decode_utf16le(&buf[*pos..*pos + byte_len])?;
    *pos += byte_len;
    Ok(s)
}

fn decode_operands(
    fmt: OperandFormat,
    opcode: u16,
    pay: &[u8],
    table: &OpcodeTable,
    insn_index: usize,
) -> Result<ObjOperands> {
    let effective_fmt = if table.is_gen20b() {
        match opcode {
            1300 => OperandFormat::Sos2ItemHint,
            1400 => OperandFormat::Sos2ScenePhase,
            1600 => OperandFormat::FixedI32,
            1700 => OperandFormat::Sos2TopicMenu,
            1800 => OperandFormat::Sos2ChapterBanner,
            _ => fmt,
        }
    } else if table.is_gen20c() && opcode == 1005 {
        OperandFormat::HaganaiMapSelect
    } else if table.is_gen22() {
        match opcode {
            1 => OperandFormat::Gen22IfGuard,
            900 => OperandFormat::FixedI32,
            1003 => OperandFormat::HennekoMapSelect,
            1004 | 1005 | 1007 | 1008 | 1010 | 1011 => OperandFormat::FixedI32,
            1006 => OperandFormat::TimedChoice,
            1009 => OperandFormat::ManpuOverlay,
            1080 => OperandFormat::Live2dCommand,
            _ => fmt,
        }
    } else if table.is_gen30() {
        match opcode {
            1 => OperandFormat::Gen22IfGuard,
            203 => OperandFormat::Gen3BgImage,
            206 => OperandFormat::Gen3BgOffset,
            207 => OperandFormat::FixedI32,
            208 => OperandFormat::Gen3EventCg,
            303 => OperandFormat::FixedI32,
            500 | 502 | 503 | 506 | 507 | 508 | 509 | 510 | 511 => OperandFormat::Gen3Portrait,
            600 => OperandFormat::Gen3BgmPlay,
            718 => OperandFormat::Gen3TableSelect,
            721 => OperandFormat::Gen3RouteUi,
            1003..=1007 | 1009 | 1011 | 1012 | 1022 | 1023 | 1025 | 1027 | 1028 => {
                OperandFormat::Gen3ActorCmd
            }
            1008 | 1010 | 1014..=1021 | 1024 | 1026 | 1031..=1033 | 1600 => OperandFormat::FixedI32,
            2201 | 2202 => OperandFormat::Gen3InstallUi,
            _ => fmt,
        }
    } else {
        fmt
    };
    match effective_fmt {
        OperandFormat::VarAssign => {
            let scope = VarScope::from_raw(read_u32(pay, 0)?);
            let var_id = read_u32(pay, 4)?;
            let op = AssignOp::from_raw(read_u32(pay, 8)?);
            let (rhs_scope, value) = if table.is_gen20c() && pay.len() >= 20 {
                // Empirically verified across all 674 Haganai scripts:
                // word[3] == -1 => immediate constant in word[4];
                // word[3] == 0/1 => Local/Global variable ID in word[4].
                let raw_rhs_scope = read_i32(pay, 12)?;
                let rhs_val = read_i32(pay, 16)?;
                if raw_rhs_scope < 0 {
                    (None, rhs_val)
                } else {
                    (Some(VarScope::from_raw(raw_rhs_scope as u32)), rhs_val)
                }
            } else if (table.is_gen22() || table.is_gen30()) && pay.len() >= 20 {
                // Empirically verified across all 322 Henneko and 605 Gen 3.0 scripts:
                // 6-word (scope, var_id, op, rhs_type=2, rhs_value, 0).
                let rhs_type = read_u32(pay, 12)?;
                let rhs_val = read_i32(pay, 16)?;
                let rs = match rhs_type {
                    0 => Some(VarScope::Local),
                    1 => Some(VarScope::Global),
                    _ => None,
                };
                (rs, rhs_val)
            } else {
                (None, read_i32(pay, 12)?)
            };
            Ok(ObjOperands::VarAssign {
                scope,
                var_id,
                op,
                rhs_scope,
                value,
            })
        }
        OperandFormat::CondGuard => {
            let count = read_u32(pay, 0)? as usize;
            let mut clauses = Vec::with_capacity(count);
            for k in 0..count {
                let base = 4 + k * 20;
                clauses.push(CondClause {
                    scope: VarScope::from_raw(read_u32(pay, base)?),
                    var_id: read_u32(pay, base + 4)?,
                    cmp: CompareOp::from_raw(read_u32(pay, base + 8)?),
                    rhs_type: read_u32(pay, base + 12)?,
                    rhs_value: read_i32(pay, base + 16)?,
                });
            }
            Ok(ObjOperands::CondGuard { clauses })
        }
        OperandFormat::DialogueText => {
            if table.is_gen30() {
                // Gen 3.0 PS3 layout: (mode:i32, voice_id:i32, utf16 speaker_expr, utf16 text, [optional u32 flag])
                let mode = read_i32(pay, 0)? as u8;
                let voice_id = read_i32(pay, 4)? as i16;
                let mut pos = 8usize;
                let spk_expr = read_utf16_prefixed(pay, &mut pos)?;
                let speaker_id = spk_expr.trim().parse::<i16>().unwrap_or(-1);
                let text = read_utf16_prefixed(pay, &mut pos)?;
                let auto_wait_ms = if pos + 4 <= pay.len() {
                    let flag = read_u32(pay, pos)?;
                    if flag != 0 {
                        Some(flag)
                    } else {
                        None
                    }
                } else {
                    None
                };
                let parsed = DialogueLine::parse(&text);
                return Ok(ObjOperands::Dialogue {
                    mode,
                    voice_id,
                    speaker_id,
                    speaker_expr: Some(spk_expr),
                    text,
                    parsed,
                    auto_wait_ms,
                });
            }
            let (mode, voice_id, speaker_id, mut pos) = if table.is_gen22() {
                if pay.len() < 16 {
                    return Err(ScriptError::InvalidObj(format!(
                        "insn {insn_index} op {opcode}: payload too short for Gen 2.2 dialogue"
                    )));
                }
                // Gen 2.2 16-byte header: (u32 flags, i32 voice_id, i32 speaker_id, u32 char_len, utf16le)
                let flags = read_u32(pay, 0)? as u8;
                let voice_id = read_i32(pay, 4)? as i16;
                let speaker_id = read_i32(pay, 8)? as i16;
                (flags, voice_id, speaker_id, 12usize)
            } else if table.has_gen2_dialogue_header() {
                if pay.len() < 9 {
                    return Err(ScriptError::InvalidObj(format!(
                        "insn {insn_index} op {opcode}: payload too short for Gen 2 dialogue"
                    )));
                }
                let mode = pay[0];
                let voice_id = read_i16(pay, 1)?;
                let speaker_id = read_i16(pay, 3)?;
                (mode, voice_id, speaker_id, 5usize)
            } else {
                let voice_id = read_i16(pay, 0)?;
                let speaker_id = read_i16(pay, 2)?;
                (0u8, voice_id, speaker_id, 4usize)
            };
            let text = read_utf16_prefixed(pay, &mut pos)?;
            let auto_wait_ms = if mode == 2 && pos + 4 <= pay.len() {
                Some(read_u32(pay, pos)?)
            } else if table.is_gen11b() && pos + 4 <= pay.len() {
                let wait_flag = read_u32(pay, pos)?;
                if wait_flag != 0 {
                    Some(wait_flag)
                } else {
                    None
                }
            } else {
                None
            };
            let parsed = DialogueLine::parse(&text);
            Ok(ObjOperands::Dialogue {
                mode,
                voice_id,
                speaker_id,
                speaker_expr: None,
                text,
                parsed,
                auto_wait_ms,
            })
        }
        OperandFormat::ChoiceMenu => {
            let count = read_u32(pay, 0)? as usize;
            let mut pos = 4usize;
            let mut options = Vec::with_capacity(count);
            for _ in 0..count {
                let target_insn = read_u32(pay, pos)?;
                pos += 4;
                let text = read_utf16_prefixed(pay, &mut pos)?;
                let cond_count = if table.is_gen11b() && opcode == 101 {
                    0
                } else if pos + 4 <= pay.len() {
                    let f = read_u32(pay, pos)?;
                    pos += 4;
                    f as usize
                } else {
                    0
                };
                let condition = if cond_count > 0 {
                    let mut parts = Vec::with_capacity(cond_count);
                    for _ in 0..cond_count {
                        parts.push(read_utf16_prefixed(pay, &mut pos)?);
                    }
                    let sep = if table.is_gen30() { "\n" } else { " " };
                    Some(parts.join(sep))
                } else {
                    None
                };
                options.push(ChoiceOption {
                    target_insn,
                    text,
                    condition,
                });
            }
            // Rare case (Oreimo 2 D1 debug menu): an extra trailing back/cancel option follows.
            let mut cancel_option = None;
            if pos + 8 <= pay.len() && pay[pos..].iter().any(|&b| b != 0) {
                let tgt = read_u32(pay, pos)?;
                let mut probe = pos + 4;
                if let Ok(text) = read_utf16_prefixed(pay, &mut probe) {
                    cancel_option = Some(ChoiceOption {
                        target_insn: tgt,
                        text,
                        condition: None,
                    });
                }
            }
            Ok(ObjOperands::ChoiceMenu {
                options,
                cancel_option,
            })
        }
        OperandFormat::ImageLayer => Ok(ObjOperands::ImageLayer {
            image_id: read_i32(pay, 0)?,
            alpha_from: read_i32(pay, 4)?,
            alpha_to: read_i32(pay, 8)?,
            duration_ms: read_i32(pay, 12)?,
            mode: read_i32(pay, 16)?,
            scale_pct: read_i32(pay, 20)?,
        }),
        OperandFormat::SingleString => {
            let mut pos = 0usize;
            let text = read_utf16_prefixed(pay, &mut pos)?;
            let mut extra_u32 = Vec::new();
            if table.is_gen11b() && opcode == 700 && pos + 6 <= pay.len() {
                // Gen 1.1b OP 700: (str_len, utf16, is_alt: u16, flag: u32)
                let is_alt = read_u16(pay, pos)? as u32;
                let flag = read_u32(pay, pos + 2)?;
                extra_u32.push(is_alt);
                extra_u32.push(flag);
            } else {
                while pos + 4 <= pay.len() {
                    let w = read_u32(pay, pos)?;
                    if w != 0 {
                        extra_u32.push(w);
                    }
                    pos += 4;
                }
            }
            Ok(ObjOperands::SingleString { text, extra_u32 })
        }
        OperandFormat::MovieCall => {
            let mut pos = 0usize;
            let filename = read_utf16_prefixed(pay, &mut pos)?;
            let skippable = if pos + 4 <= pay.len() {
                read_u32(pay, pos)? != 0
            } else if pos + 2 <= pay.len() {
                read_u16(pay, pos)? != 0
            } else {
                false
            };
            Ok(ObjOperands::MovieCall {
                filename,
                skippable,
            })
        }
        OperandFormat::PortraitShow => Ok(ObjOperands::PortraitShow {
            slot: read_u16(pay, 0)?,
            alpha_from: read_u32(pay, 2)?,
            alpha_to: read_u32(pay, 6)?,
            duration_ms: read_u32(pay, 10)?,
            mode: read_u32(pay, 14)?,
        }),
        OperandFormat::PortraitPos => Ok(ObjOperands::PortraitPos {
            slot: read_u16(pay, 0)?,
            x: read_i16(pay, 2)?,
            y: read_i16(pay, 4)?,
        }),
        OperandFormat::PortraitMove => Ok(ObjOperands::PortraitMove {
            slot: read_u16(pay, 0)?,
            x: read_i16(pay, 2)?,
            y: read_i16(pay, 4)?,
            duration_ms: read_u32(pay, 6)?,
        }),
        OperandFormat::PortraitScale => Ok(ObjOperands::PortraitScale {
            slot: read_u16(pay, 0)?,
            scale_pct: read_u16(pay, 2)?,
        }),
        OperandFormat::PortraitParam => {
            let slot = read_u16(pay, 0)?;
            let param_a = if pay.len() >= 6 { read_u32(pay, 2)? } else { 0 };
            let param_b = if pay.len() >= 8 { read_u16(pay, 6)? } else { 0 };
            Ok(ObjOperands::PortraitParam {
                slot,
                param_a,
                param_b,
            })
        }
        OperandFormat::PortraitTint => Ok(ObjOperands::PortraitTint {
            r: read_u16(pay, 0)?,
            g: read_u16(pay, 2)?,
            b: read_u16(pay, 4)?,
        }),
        OperandFormat::SingleU32 => Ok(ObjOperands::SingleU32(read_u32(pay, 0)?)),
        OperandFormat::FixedI32 => {
            let words: Vec<i32> = pay
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&c| i32::from_le_bytes(c))
                .collect();
            Ok(ObjOperands::FixedI32(words))
        }
        OperandFormat::FixedI16 => {
            // OP 800 (MP_INIT) carries 10 i16 values (model_id, topic_count, _, x, _, y, _, w, _, h);
            // OP 712 (SLOT_MASK) carries 6 i16 values.
            let take_n = if opcode == 800 { 10 } else { 6 };
            let vals: Vec<i16> = pay
                .as_chunks::<2>()
                .0
                .iter()
                .take(take_n)
                .map(|&c| i16::from_le_bytes(c))
                .collect();
            Ok(ObjOperands::FixedI16(vals))
        }
        OperandFormat::DualStringTag => {
            let mut pos = 0usize;
            let first = read_utf16_prefixed(pay, &mut pos)?;
            let second = read_utf16_prefixed(pay, &mut pos)?;
            let extra = if pos + 4 <= pay.len() {
                read_u32(pay, pos)?
            } else {
                0
            };
            Ok(ObjOperands::DualStringTag {
                first,
                second,
                extra,
            })
        }
        OperandFormat::MapLocation => {
            let mut pos = 0usize;
            let name = read_utf16_prefixed(pay, &mut pos)?;
            let x = if pos + 4 <= pay.len() {
                read_i32(pay, pos)?
            } else {
                0
            };
            let y = if pos + 8 <= pay.len() {
                read_i32(pay, pos + 4)?
            } else {
                0
            };
            Ok(ObjOperands::MapLocation { name, x, y })
        }
        OperandFormat::ToradoraTopicMenu => {
            let slot_id = read_u32(pay, 0)?;
            let entry_count = read_u32(pay, 4)?;
            let mut pos = 8usize;
            let title = read_utf16_prefixed(pay, &mut pos)?;
            let mut options = Vec::with_capacity(entry_count as usize);
            let mut prompt = String::new();
            for i in 0..entry_count {
                if pos + 4 > pay.len() {
                    break;
                }
                let label = read_utf16_prefixed(pay, &mut pos)?;
                if i == 0 {
                    prompt = label.clone();
                }
                if pos + 36 <= pay.len() {
                    let flag = read_u32(pay, pos)?;
                    pos += 4;
                    let mut emotion_targets = [0u32; 8];
                    for tgt in &mut emotion_targets {
                        *tgt = read_u32(pay, pos)?;
                        pos += 4;
                    }
                    options.push(TopicMenuOption {
                        label,
                        flag,
                        emotion_targets,
                    });
                }
            }
            let raw_tail_len = pay.len().saturating_sub(pos);
            Ok(ObjOperands::ToradoraTopicMenu {
                slot_id,
                entry_count,
                title,
                prompt,
                options,
                raw_tail_len,
            })
        }
        OperandFormat::OisChoice => {
            let count = read_u32(pay, 0)? as usize;
            let mut options = Vec::with_capacity(count);
            for k in 0..count {
                let base = 4 + k * 12;
                options.push(OisChoiceOption {
                    icon_id: read_u32(pay, base)?,
                    target_insn: read_u32(pay, base + 4)?,
                    style: read_u32(pay, base + 8)?,
                });
            }
            Ok(ObjOperands::OisChoice { options })
        }
        OperandFormat::OisTsukkomi => {
            let kind = read_u32(pay, 0)?;
            let cutin_id = read_u32(pay, 4)?;
            let target_hit = read_u32(pay, 8)?;
            let target_miss = read_u32(pay, 12)?;
            let timeout_ms = read_u32(pay, 16)?;
            let rect_off = if table.has_gen21_tsukkomi_layout() {
                28usize
            } else {
                20usize
            };
            let rect = if rect_off + 16 <= pay.len() {
                [
                    read_i32(pay, rect_off)?,
                    read_i32(pay, rect_off + 4)?,
                    read_i32(pay, rect_off + 8)?,
                    read_i32(pay, rect_off + 12)?,
                ]
            } else {
                [0; 4]
            };
            let mut extra = Vec::new();
            let mut q = rect_off + 16;
            while q + 4 <= pay.len() {
                extra.push(read_i32(pay, q)?);
                q += 4;
            }
            Ok(ObjOperands::OisTsukkomi {
                kind,
                cutin_id,
                target_hit,
                target_miss,
                timeout_ms,
                rect,
                extra,
            })
        }
        OperandFormat::Live2dCommand => {
            let subcmd = read_u32(pay, 0)?;
            let slot = read_u32(pay, 4)?;
            let words: Vec<u32> = pay[8..]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&c| u32::from_le_bytes(c))
                .collect();
            let args_f32 = match subcmd {
                // Subcommands 12 (pos), 13 (scale), 14 (pivot) store 2 f32s directly at word 0..1.
                12..=14 => words.iter().take(2).map(|&w| f32::from_bits(w)).collect(),
                // Subcommands 6, 8, 9 store (u32 motion_id, f32 speed/weight).
                6 | 8 | 9 if words.len() >= 2 => vec![f32::from_bits(words[1])],
                _ => Vec::new(),
            };
            Ok(ObjOperands::Live2dCommand {
                subcmd,
                slot,
                args_u32: words,
                args_f32,
            })
        }
        OperandFormat::OreimoDocumentUi => {
            let subcmd = read_u32(pay, 0)?;
            let mut strings = Vec::new();
            if subcmd == 2 && pay.len() > 10 {
                let mut pos = 4usize;
                while pos + 4 <= pay.len() {
                    let sl = read_u32(pay, pos)? as usize;
                    if sl == 0 || pos + 4 + sl * 2 > pay.len() {
                        break;
                    }
                    strings.push(read_utf16_prefixed(pay, &mut pos)?);
                }
            }
            Ok(ObjOperands::OreimoDocumentUi { subcmd, strings })
        }
        OperandFormat::Sos2TopicMenu => {
            let group_cnt = read_u32(pay, 0)? as usize;
            let mut pos = 4usize;
            let mut groups = Vec::with_capacity(group_cnt);
            for _ in 0..group_cnt {
                if pos + 4 > pay.len() {
                    break;
                }
                let title = read_utf16_prefixed(pay, &mut pos)?;
                let group_id = if pos + 4 <= pay.len() {
                    let v = read_u32(pay, pos)?;
                    pos += 4;
                    v
                } else {
                    0
                };
                let opt_cnt = if pos + 4 <= pay.len() {
                    let v = read_u32(pay, pos)? as usize;
                    pos += 4;
                    v
                } else {
                    0
                };
                let mut options = Vec::with_capacity(opt_cnt);
                for _ in 0..opt_cnt {
                    if pos + 4 > pay.len() {
                        break;
                    }
                    let label = read_utf16_prefixed(pay, &mut pos)?;
                    let target_insn = if pos + 4 <= pay.len() {
                        let v = read_u32(pay, pos)?;
                        pos += 4;
                        v
                    } else {
                        0
                    };
                    let topic_id = if pos + 4 <= pay.len() {
                        let v = read_u32(pay, pos)?;
                        pos += 4;
                        v
                    } else {
                        0
                    };
                    options.push(Sos2TopicOption {
                        label,
                        target_insn,
                        topic_id,
                    });
                }
                groups.push(Sos2TopicGroup {
                    title,
                    group_id,
                    options,
                });
            }
            Ok(ObjOperands::Sos2TopicMenu { groups })
        }
        OperandFormat::Sos2ActorCmd => {
            let subcmd = read_u32(pay, 0)?;
            let mut pos = 4usize;
            let actor = read_utf16_prefixed(pay, &mut pos)?;
            let mut text_param = None;
            let mut floats = Vec::new();
            let mut args_u32 = Vec::new();
            match subcmd {
                0 => {
                    for _ in 0..3 {
                        if pos + 4 <= pay.len() {
                            floats.push(f32::from_bits(read_u32(pay, pos)?));
                            pos += 4;
                        }
                    }
                    while pos + 4 <= pay.len() {
                        args_u32.push(read_u32(pay, pos)?);
                        pos += 4;
                    }
                }
                3..=5 => {
                    if pos + 4 <= pay.len() {
                        let sl = read_u32(pay, pos)? as usize;
                        if sl > 0 && pos + 4 + sl * 2 <= pay.len() {
                            text_param = Some(read_utf16_prefixed(pay, &mut pos)?);
                        }
                    }
                    while pos + 4 <= pay.len() {
                        args_u32.push(read_u32(pay, pos)?);
                        pos += 4;
                    }
                }
                _ => {
                    while pos + 4 <= pay.len() {
                        args_u32.push(read_u32(pay, pos)?);
                        pos += 4;
                    }
                }
            }
            Ok(ObjOperands::Sos2ActorCmd {
                subcmd,
                actor,
                text_param,
                floats,
                args_u32,
            })
        }
        OperandFormat::Sos2ScenePhase => {
            let subcmd = read_u32(pay, 0)?;
            if subcmd == 3 && pay.len() > 8 {
                let mut pos = 4usize;
                let funi_name = read_utf16_prefixed(pay, &mut pos).ok();
                let scene_name = if pos + 4 <= pay.len() {
                    read_utf16_prefixed(pay, &mut pos).ok()
                } else {
                    None
                };
                Ok(ObjOperands::Sos2ScenePhase {
                    subcmd,
                    param: 0,
                    funi_name,
                    scene_name,
                })
            } else {
                let param = if pay.len() >= 8 { read_u32(pay, 4)? } else { 0 };
                Ok(ObjOperands::Sos2ScenePhase {
                    subcmd,
                    param,
                    funi_name: None,
                    scene_name: None,
                })
            }
        }
        OperandFormat::Sos2ItemHint => {
            let subcmd = read_u32(pay, 0)?;
            if subcmd == 2 && pay.len() >= 16 {
                let a1 = read_i32(pay, 4)?;
                let a2 = read_i32(pay, 8)?;
                let mut pos = 12usize;
                let label = read_utf16_prefixed(pay, &mut pos).ok();
                Ok(ObjOperands::Sos2ItemHint {
                    subcmd,
                    args: vec![a1, a2],
                    label,
                })
            } else {
                let mut args = Vec::new();
                let mut pos = 4usize;
                while pos + 4 <= pay.len() {
                    args.push(read_i32(pay, pos)?);
                    pos += 4;
                }
                Ok(ObjOperands::Sos2ItemHint {
                    subcmd,
                    args,
                    label: None,
                })
            }
        }
        OperandFormat::Sos2ChapterBanner => {
            let mut pos = 4usize;
            let asset_name = read_utf16_prefixed(pay, &mut pos)?;
            let mut params = Vec::new();
            for _ in 0..6 {
                if pos + 4 <= pay.len() {
                    params.push(read_i32(pay, pos)?);
                    pos += 4;
                }
            }
            let duration_f = if pos + 4 <= pay.len() {
                f32::from_bits(read_u32(pay, pos)?)
            } else {
                0.0
            };
            Ok(ObjOperands::Sos2ChapterBanner {
                asset_name,
                params,
                duration_f,
            })
        }
        OperandFormat::HaganaiMapSelect => {
            let mut pos = 0usize;
            let map_id = read_utf16_prefixed(pay, &mut pos)?;
            let count = read_u32(pay, pos)? as usize;
            pos += 4;
            let mut hide_flags = Vec::with_capacity(count);
            for _ in 0..count {
                hide_flags.push(read_u32(pay, pos)?);
                pos += 4;
            }
            Ok(ObjOperands::HaganaiMapSelect { map_id, hide_flags })
        }
        OperandFormat::HaganaiAaaResult => {
            let mode = read_u32(pay, 0)?;
            let default_target = read_u32(pay, 4)?;
            let flag = read_u32(pay, 8)?;
            let voice_id = read_u32(pay, 12)?;
            let count = read_u32(pay, 16)? as usize;
            let mut targets = Vec::with_capacity(count);
            for k in 0..count {
                targets.push(read_u32(pay, 20 + k * 4)?);
            }
            Ok(ObjOperands::HaganaiAaaResult {
                mode,
                default_target,
                flag,
                voice_id,
                targets,
            })
        }
        OperandFormat::HaganaiAaaDialogue => {
            let voice_id = read_u32(pay, 0)?;
            let speaker_id = read_i32(pay, 4)?;
            let mut pos = 8usize;
            let text = read_utf16_prefixed(pay, &mut pos)?;
            let bubble_count = read_u32(pay, pos)?;
            let pos_x = read_u32(pay, pos + 4)?;
            let pos_y = read_u32(pay, pos + 8)?;
            let scale = f32::from_bits(read_u32(pay, pos + 12)?);
            let duration_ms = read_u32(pay, pos + 16)?;
            let fade_ms = read_u32(pay, pos + 20)?;
            let bubble_slot = read_u32(pay, pos + 24)?;
            let bubble_style = read_u32(pay, pos + 28)?;
            let parsed = DialogueLine::parse(&text);
            Ok(ObjOperands::HaganaiAaaDialogue {
                voice_id,
                speaker_id,
                text,
                parsed,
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
        OperandFormat::HaganaiAaaChoice => {
            let option_idx = read_u32(pay, 0)?;
            let flag0 = read_u32(pay, 4)?;
            let flag1 = read_u32(pay, 8)?;
            let target_char = read_u32(pay, 12)?;
            let mut pos = 16usize;
            let text = read_utf16_prefixed(pay, &mut pos)?;
            Ok(ObjOperands::HaganaiAaaChoice {
                option_idx,
                flag0,
                flag1,
                target_char,
                text,
            })
        }
        OperandFormat::HaganaiAaaExprPreset => {
            let slot = read_u32(pay, 0)?;
            let base_expr = read_u32(pay, 4)?;
            let count = read_u32(pay, 8)? as usize;
            let mut expr_ids = Vec::with_capacity(count);
            for k in 0..count {
                expr_ids.push(read_u32(pay, 12 + k * 4)?);
            }
            Ok(ObjOperands::HaganaiAaaExprPreset {
                slot,
                base_expr,
                expr_ids,
            })
        }
        OperandFormat::ActpediaUnlock => {
            let ap_id = read_u32(pay, 0)?;
            let update_level = read_u32(pay, 4)?;
            let mut pos = 8usize;
            let message = read_utf16_prefixed(pay, &mut pos)?;
            Ok(ObjOperands::ActpediaUnlock {
                ap_id,
                update_level,
                message,
            })
        }
        OperandFormat::Gen22IfGuard => {
            let mut pos = 0usize;
            let expr = read_utf16_prefixed(pay, &mut pos)?;
            let then_target = read_u32(pay, pos)?;
            let else_target = read_i32(pay, pos + 4)?;
            let end_target = read_u32(pay, pos + 8)?;
            Ok(ObjOperands::Gen22IfGuard {
                expr,
                then_target,
                else_target,
                end_target,
            })
        }
        OperandFormat::HennekoMapSelect => {
            let count = read_u32(pay, 0)? as usize;
            let mut entries = Vec::with_capacity(count);
            for k in 0..count {
                let base = 4 + k * 12;
                entries.push((
                    read_i32(pay, base)?,
                    read_i32(pay, base + 4)?,
                    read_i32(pay, base + 8)?,
                ));
            }
            Ok(ObjOperands::MapSelectChoice { entries })
        }
        OperandFormat::TimedChoice => {
            let count = read_u32(pay, 0)? as usize;
            let default_flag = read_i32(pay, 4)?;
            let timeout_ms = read_u32(pay, 8)?;
            let mut pos = 12usize;
            let mut options = Vec::with_capacity(count);
            for _ in 0..count {
                let target = read_u32(pay, pos)?;
                let flag = read_i32(pay, pos + 4)?;
                pos += 8;
                let label = read_utf16_prefixed(pay, &mut pos)?;
                options.push((target, flag, label));
            }
            Ok(ObjOperands::TimedChoice {
                default_flag,
                timeout_ms,
                options,
            })
        }
        OperandFormat::ManpuOverlay => Ok(ObjOperands::Manpu {
            manpu_id: read_i32(pay, 0)?,
            slot: read_i32(pay, 4)?,
            ox: read_i32(pay, 8)?,
            oy: read_i32(pay, 12)?,
            flag: if pay.len() >= 20 {
                read_i32(pay, 16)?
            } else {
                0
            },
        }),
        OperandFormat::Gen3BgImage => {
            let mode = read_i32(pay, 0)?;
            let mut pos = 4usize;
            let expr_id = read_utf16_prefixed(pay, &mut pos)?;
            let mut words = Vec::new();
            while pos + 4 <= pay.len() {
                words.push(read_i32(pay, pos)?);
                pos += 4;
            }
            let param_a = words.first().copied().unwrap_or(0);
            let alpha_from = words.get(1).copied().unwrap_or(0);
            let alpha_to = words.get(2).copied().unwrap_or(0);
            let duration_ms = words.get(3).copied().unwrap_or(0);
            let scale_pct = words.get(4).copied().unwrap_or(100);
            let extra = if words.len() > 5 {
                words[5..].to_vec()
            } else {
                Vec::new()
            };
            Ok(ObjOperands::Gen3BgImage {
                mode,
                expr_id,
                param_a,
                alpha_from,
                alpha_to,
                duration_ms,
                scale_pct,
                extra,
            })
        }
        OperandFormat::Gen3BgOffset => {
            let mut pos = 0usize;
            let expr_id = read_utf16_prefixed(pay, &mut pos)?;
            let mode = if pos + 4 <= pay.len() {
                let v = read_i32(pay, pos)?;
                pos += 4;
                v
            } else {
                0
            };
            let read_opt_f32 = |buf: &[u8], off: &mut usize| -> Result<f32> {
                if *off + 4 <= buf.len() {
                    let v = f32::from_bits(read_u32(buf, *off)?);
                    *off += 4;
                    Ok(v)
                } else {
                    Ok(0.0)
                }
            };
            let x = read_opt_f32(pay, &mut pos)?;
            let y = read_opt_f32(pay, &mut pos)?;
            let z = read_opt_f32(pay, &mut pos)?;
            Ok(ObjOperands::Gen3BgOffset {
                expr_id,
                mode,
                x,
                y,
                z,
            })
        }
        OperandFormat::Gen3EventCg => {
            let mode = read_i32(pay, 0)?;
            let mut pos = 4usize;
            let expr_id = read_utf16_prefixed(pay, &mut pos)?;
            let read_opt_i32 = |buf: &[u8], off: &mut usize| -> Result<i32> {
                if *off + 4 <= buf.len() {
                    let v = read_i32(buf, *off)?;
                    *off += 4;
                    Ok(v)
                } else {
                    Ok(0)
                }
            };
            let param_a = read_opt_i32(pay, &mut pos)?;
            let cg_id = read_opt_i32(pay, &mut pos)?;
            let param_b = read_opt_i32(pay, &mut pos)?;
            let duration_ms = read_opt_i32(pay, &mut pos)?;
            Ok(ObjOperands::Gen3EventCg {
                mode,
                expr_id,
                param_a,
                cg_id,
                param_b,
                duration_ms,
            })
        }
        OperandFormat::Gen3Portrait => {
            let mut pos = 0usize;
            let mut img_expr = None;
            let mut var_expr = None;
            let mut params = Vec::new();
            let slot_expr = match opcode {
                502 => {
                    let a = read_i32(pay, 0)?;
                    pos = 4;
                    let expr = read_utf16_prefixed(pay, &mut pos)?;
                    params.push(a);
                    expr
                }
                507 | 511 => {
                    let s = read_utf16_prefixed(pay, &mut pos)?;
                    img_expr = Some(read_utf16_prefixed(pay, &mut pos)?);
                    s
                }
                508 => {
                    let v = read_utf16_prefixed(pay, &mut pos)?;
                    let s = read_utf16_prefixed(pay, &mut pos)?;
                    var_expr = Some(v);
                    s
                }
                _ => read_utf16_prefixed(pay, &mut pos)?,
            };
            while pos + 4 <= pay.len() {
                params.push(read_i32(pay, pos)?);
                pos += 4;
            }
            Ok(ObjOperands::Gen3Portrait {
                opcode,
                slot_expr,
                img_expr,
                var_expr,
                params,
            })
        }
        OperandFormat::Gen3BgmPlay => {
            let mut pos = 0usize;
            let track_expr = read_utf16_prefixed(pay, &mut pos)?;
            let volume_pct = if pos + 4 <= pay.len() {
                read_i32(pay, pos)?
            } else {
                100
            };
            Ok(ObjOperands::Gen3BgmPlay {
                track_expr,
                volume_pct,
            })
        }
        OperandFormat::Gen3TableSelect => {
            let mut pos = 0usize;
            let out_var = read_utf16_prefixed(pay, &mut pos)?;
            let idx_var = read_utf16_prefixed(pay, &mut pos)?;
            let count = read_u32(pay, pos)? as usize;
            pos += 4;
            let mut table = Vec::with_capacity(count);
            for _ in 0..count {
                if pos + 4 > pay.len() {
                    break;
                }
                table.push(read_i32(pay, pos)?);
                pos += 4;
            }
            Ok(ObjOperands::Gen3TableSelect {
                out_var,
                idx_var,
                table,
            })
        }
        OperandFormat::Gen3RouteUi => {
            let mut pos = 0usize;
            let text_a = read_utf16_prefixed(pay, &mut pos)?;
            let text_b = if pos + 4 <= pay.len() {
                read_utf16_prefixed(pay, &mut pos)?
            } else {
                String::new()
            };
            let var_expr = if pos + 4 <= pay.len() {
                let saved = pos;
                read_utf16_prefixed(pay, &mut pos).unwrap_or_else(|_| {
                    pos = saved;
                    String::new()
                })
            } else {
                String::new()
            };
            let mut extra_i32 = Vec::new();
            while pos + 4 <= pay.len() {
                extra_i32.push(read_i32(pay, pos)?);
                pos += 4;
            }
            Ok(ObjOperands::Gen3RouteUi {
                text_a,
                text_b,
                var_expr,
                extra_i32,
            })
        }
        OperandFormat::Gen3ActorCmd => {
            let mut pos = 0usize;
            let mut mode = None;
            let mut secondary = None;
            let mut floats = Vec::new();
            let mut ints = Vec::new();
            let mut labels = Vec::new();
            let actor = match opcode {
                1003 => {
                    let a = read_utf16_prefixed(pay, &mut pos)?;
                    if pos + 4 <= pay.len() {
                        floats.push(f32::from_bits(read_u32(pay, pos)?));
                        pos += 4;
                    }
                    a
                }
                1005 => {
                    mode = Some(read_i32(pay, 0)?);
                    pos = 4;
                    let a = read_utf16_prefixed(pay, &mut pos)?;
                    for _ in 0..2 {
                        if pos + 4 <= pay.len() {
                            floats.push(f32::from_bits(read_u32(pay, pos)?));
                            pos += 4;
                        }
                    }
                    a
                }
                1006 => {
                    mode = Some(read_i32(pay, 0)?);
                    pos = 4;
                    read_utf16_prefixed(pay, &mut pos)?
                }
                1007 | 1023 => {
                    let a = read_utf16_prefixed(pay, &mut pos)?;
                    if pos + 4 <= pay.len() {
                        secondary = Some(read_utf16_prefixed(pay, &mut pos)?);
                    }
                    a
                }
                1022 => {
                    let a = read_utf16_prefixed(pay, &mut pos)?;
                    let var_expr = read_utf16_prefixed(pay, &mut pos)?;
                    secondary = Some(var_expr);
                    if pos + 4 <= pay.len() {
                        let count = read_u32(pay, pos)? as usize;
                        pos += 4;
                        labels.reserve(count);
                        for _ in 0..count {
                            if pos + 4 > pay.len() {
                                break;
                            }
                            labels.push(read_utf16_prefixed(pay, &mut pos)?);
                        }
                    }
                    a
                }
                1012 | 1028 => {
                    let a = read_utf16_prefixed(pay, &mut pos)?;
                    while pos + 4 <= pay.len() {
                        ints.push(read_i32(pay, pos)?);
                        pos += 4;
                    }
                    a
                }
                _ => read_utf16_prefixed(pay, &mut pos)?,
            };
            while pos + 4 <= pay.len() {
                ints.push(read_i32(pay, pos)?);
                pos += 4;
            }
            Ok(ObjOperands::Gen3ActorCmd {
                opcode,
                actor,
                secondary,
                mode,
                floats,
                ints,
                labels,
            })
        }
        OperandFormat::Gen3InstallUi => {
            let mut pos = 0usize;
            let mut strings = Vec::new();
            let mut ints = Vec::new();
            while pos + 4 <= pay.len() {
                let len = read_u32(pay, pos)? as usize;
                let byte_len = len.saturating_mul(2);
                if (1..=512).contains(&len) && pos + 4 + byte_len <= pay.len() {
                    let slice = &pay[pos + 4..pos + 4 + byte_len];
                    let looks_text = slice.as_chunks::<2>().0.iter().all(|&c| {
                        let u = u16::from_le_bytes(c);
                        u != 0 && u < 0xFFFD
                    });
                    if looks_text {
                        if let Ok(s) = decode_utf16le(slice) {
                            strings.push(s);
                            pos += 4 + byte_len;
                            continue;
                        }
                    }
                }
                ints.push(read_i32(pay, pos)?);
                pos += 4;
            }
            Ok(ObjOperands::Gen3InstallUi {
                opcode,
                strings,
                ints,
            })
        }
        OperandFormat::MixedWords => {
            let words: Vec<u32> = pay
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&c| u32::from_le_bytes(c))
                .collect();
            Ok(ObjOperands::MixedWords { words })
        }
    }
}

fn format_scope(scope: VarScope) -> &'static str {
    match scope {
        VarScope::Local => "L",
        VarScope::Global => "G",
        VarScope::Other(_) => "V",
    }
}

pub(crate) fn format_clauses(clauses: &[CondClause]) -> String {
    use std::fmt::Write;

    let mut expr = String::new();
    for c in clauses {
        if !expr.is_empty() {
            expr.push_str(" && ");
        }
        write!(
            expr,
            "{}[{}] {} ",
            format_scope(c.scope),
            c.var_id,
            c.cmp.symbol()
        )
        .unwrap();
        match c.rhs_type {
            0 | 1 => write!(
                expr,
                "{}[{}]",
                format_scope(VarScope::from_raw(c.rhs_type)),
                c.rhs_value as u32
            ),
            _ => write!(expr, "{}", c.rhs_value),
        }
        .unwrap();
    }
    expr
}

fn format_operands(ops: &ObjOperands) -> String {
    match ops {
        ObjOperands::VarAssign {
            scope,
            var_id,
            op,
            rhs_scope,
            value,
        } => {
            let sym = match op {
                AssignOp::Set => "=",
                AssignOp::Add => "+=",
                AssignOp::Sub => "-=",
                AssignOp::BitOr => "|=",
                AssignOp::Unknown(_) => "?=",
            };
            match rhs_scope {
                Some(rs) => format!(
                    "{}[{var_id}] {sym} {}[{value}]",
                    format_scope(*scope),
                    format_scope(*rs)
                ),
                None => format!("{}[{var_id}] {sym} {value}", format_scope(*scope)),
            }
        }
        ObjOperands::CondGuard { clauses } => format!("if ({})", format_clauses(clauses)),
        ObjOperands::Dialogue {
            mode,
            voice_id,
            speaker_id,
            speaker_expr,
            text,
            auto_wait_ms,
            ..
        } => {
            let wait_s = auto_wait_ms
                .map(|ms| format!(" auto_wait={ms}ms"))
                .unwrap_or_default();
            let spk = speaker_expr
                .as_deref()
                .map(|e| format!("{speaker_id}({e})"))
                .unwrap_or_else(|| speaker_id.to_string());
            format!("voice={voice_id} spk={spk} mode={mode}{wait_s} {text:?}")
        }
        ObjOperands::ChoiceMenu {
            options,
            cancel_option,
        } => {
            let mut parts: Vec<String> = options
                .iter()
                .map(|o| match &o.condition {
                    Some(c) => format!("{:?} [if {c}] -> @{}", o.text, o.target_insn),
                    None => format!("{:?} -> @{}", o.text, o.target_insn),
                })
                .collect();
            if let Some(cancel) = cancel_option {
                parts.push(format!("cancel:{:?} -> @{}", cancel.text, cancel.target_insn));
            }
            parts.join(" | ")
        }
        ObjOperands::ImageLayer {
            image_id,
            alpha_from,
            alpha_to,
            duration_ms,
            mode,
            scale_pct,
        } => format!(
            "img={image_id} alpha={alpha_from}->{alpha_to} dur={duration_ms}ms mode={mode} scale={scale_pct}%"
        ),
        ObjOperands::SingleString { text, extra_u32 } => {
            if extra_u32.is_empty() {
                format!("{text:?}")
            } else {
                format!("{text:?} extra={extra_u32:?}")
            }
        }
        ObjOperands::MovieCall {
            filename,
            skippable,
        } => format!("{filename:?} skippable={skippable}"),
        ObjOperands::PortraitShow {
            slot,
            alpha_from,
            alpha_to,
            duration_ms,
            mode,
        } => format!("slot={slot} alpha={alpha_from}->{alpha_to} dur={duration_ms}ms mode={mode}"),
        ObjOperands::PortraitPos { slot, x, y } => format!("slot={slot} pos=({x}, {y})"),
        ObjOperands::PortraitMove {
            slot,
            x,
            y,
            duration_ms,
        } => format!("slot={slot} move=({x}, {y}) dur={duration_ms}ms"),
        ObjOperands::PortraitScale { slot, scale_pct } => {
            format!("slot={slot} scale={scale_pct}%")
        }
        ObjOperands::PortraitParam {
            slot,
            param_a,
            param_b,
        } => format!("slot={slot} a={param_a} b={param_b}"),
        ObjOperands::PortraitTint { r, g, b } => format!("rgb=({r}, {g}, {b})"),
        ObjOperands::SingleU32(v) => format!("{v}"),
        ObjOperands::FixedI32(v) => format!("{v:?}"),
        ObjOperands::FixedI16(v) => format!("{v:?}"),
        ObjOperands::DualStringTag {
            first,
            second,
            extra,
        } => format!("{first:?} -> {second:?} (extra={extra})"),
        ObjOperands::MapLocation { name, x, y } => format!("{name:?} pos=({x}, {y})"),
        ObjOperands::ToradoraTopicMenu {
            slot_id,
            entry_count,
            title,
            prompt,
            ..
        } => format!("slot={slot_id} entries={entry_count} title={title:?} prompt={prompt:?}"),
        ObjOperands::OisChoice { options } => {
            let parts: Vec<String> = options
                .iter()
                .map(|o| format!("icon={} style={} -> @{}", o.icon_id, o.style, o.target_insn))
                .collect();
            parts.join(" | ")
        }
        ObjOperands::OisTsukkomi {
            kind,
            cutin_id,
            target_hit,
            target_miss,
            timeout_ms,
            rect,
            ..
        } => format!(
            "kind={kind} cutin={cutin_id} hit=@{target_hit} miss=@{target_miss} timeout={timeout_ms}ms rect={rect:?}"
        ),
        ObjOperands::Live2dCommand {
            subcmd,
            slot,
            args_u32,
            args_f32,
        } => {
            if *subcmd == 24 {
                let r = args_u32.first().copied().unwrap_or(255);
                let g = args_u32.get(1).copied().unwrap_or(255);
                let b = args_u32.get(2).copied().unwrap_or(255);
                let dur = args_u32.get(3).copied().unwrap_or(0);
                format!("sub=24 slot={} rgb=({r},{g},{b}) dur={dur}ms", *slot as i32)
            } else if args_f32.is_empty() {
                let trim_end = args_u32
                    .iter()
                    .rposition(|&w| w != 0)
                    .map(|i| i + 1)
                    .unwrap_or(0);
                format!("sub={subcmd} slot={slot} args={:?}", &args_u32[..trim_end])
            } else {
                format!("sub={subcmd} slot={slot} f32={args_f32:?}")
            }
        }
        ObjOperands::OreimoDocumentUi { subcmd, strings } => {
            format!("sub={subcmd} texts={strings:?}")
        }
        ObjOperands::Sos2TopicMenu { groups } => {
            let parts: Vec<String> = groups
                .iter()
                .map(|g| format!("{}({})[{} opts]", g.title, g.group_id, g.options.len()))
                .collect();
            parts.join(" | ")
        }
        ObjOperands::Sos2ActorCmd {
            subcmd,
            actor,
            text_param,
            floats,
            args_u32,
        } => {
            if let Some(tp) = text_param {
                format!("sub={subcmd} actor={actor:?} param={tp:?}")
            } else if !floats.is_empty() {
                format!("sub={subcmd} actor={actor:?} f32={floats:?}")
            } else {
                let trim_end = args_u32
                    .iter()
                    .rposition(|&w| w != 0)
                    .map(|i| i + 1)
                    .unwrap_or(0);
                format!("sub={subcmd} actor={actor:?} args={:?}", &args_u32[..trim_end])
            }
        }
        ObjOperands::Sos2ScenePhase {
            subcmd,
            param,
            funi_name,
            scene_name,
        } => match (funi_name, scene_name) {
            (Some(f), Some(s)) => format!("sub={subcmd} union={f:?} scene={s:?}"),
            _ => format!("sub={subcmd} param=0x{param:x}"),
        },
        ObjOperands::Sos2ItemHint {
            subcmd,
            args,
            label,
        } => format!("sub={subcmd} args={args:?} label={label:?}"),
        ObjOperands::Sos2ChapterBanner {
            asset_name,
            duration_f,
            ..
        } => format!("banner={asset_name:?} dur={duration_f}"),
        ObjOperands::HaganaiMapSelect { map_id, hide_flags } => {
            format!("map={map_id:?} hide={hide_flags:?}")
        }
        ObjOperands::HaganaiAaaResult {
            mode,
            default_target,
            flag,
            voice_id,
            targets,
        } => format!(
            "mode={mode} default=@{default_target} flag={flag} voice={voice_id} targets={targets:?}"
        ),
        ObjOperands::HaganaiAaaDialogue {
            voice_id,
            speaker_id,
            text,
            pos_x,
            pos_y,
            scale,
            duration_ms,
            fade_ms,
            bubble_slot,
            bubble_style,
            ..
        } => format!(
            "voice={voice_id} spk={speaker_id} pos=({pos_x},{pos_y}) scale={scale:.2} dur={duration_ms}ms fade={fade_ms}ms bubble=({bubble_slot},{bubble_style}) {text:?}"
        ),
        ObjOperands::HaganaiAaaChoice {
            option_idx,
            flag0,
            flag1,
            target_char,
            text,
        } => format!("opt={option_idx} f=({flag0},{flag1}) char={target_char} {text:?}"),
        ObjOperands::HaganaiAaaExprPreset {
            slot,
            base_expr,
            expr_ids,
        } => format!("slot={slot} base={base_expr} exprs={expr_ids:?}"),
        ObjOperands::NamedStringArgs { tag, args } => format!("{tag:?} args={args:?}"),
        ObjOperands::ActpediaUnlock {
            ap_id,
            update_level,
            message,
        } => format!("ap={ap_id} lv={update_level} {message:?}"),
        ObjOperands::Gen22IfGuard {
            expr,
            then_target,
            else_target,
            end_target,
        } => format!("if ({expr}) then=@{then_target} else={else_target} end=@{end_target}"),
        ObjOperands::MapSelectChoice { entries } => format!("map_select={entries:?}"),
        ObjOperands::TimedChoice {
            default_flag,
            timeout_ms,
            options,
        } => format!("timed({timeout_ms}ms default={default_flag}) {options:?}"),
        ObjOperands::Manpu {
            manpu_id,
            slot,
            ox,
            oy,
            flag,
        } => format!("manpu={manpu_id} slot={slot} off=({ox},{oy}) flag={flag}"),
        ObjOperands::Gen3BgImage {
            mode,
            expr_id,
            alpha_from,
            alpha_to,
            duration_ms,
            scale_pct,
            ..
        } => format!(
            "mode={mode} id={expr_id:?} alpha={alpha_from}->{alpha_to} dur={duration_ms}ms scale={scale_pct}%"
        ),
        ObjOperands::Gen3BgOffset {
            expr_id,
            mode,
            x,
            y,
            z,
        } => format!("id={expr_id:?} mode={mode} offset=({x:.2},{y:.2},{z:.2})"),
        ObjOperands::Gen3EventCg {
            mode,
            expr_id,
            cg_id,
            duration_ms,
            ..
        } => format!("mode={mode} id={expr_id:?} cg={cg_id} dur={duration_ms}ms"),
        ObjOperands::Gen3Portrait {
            opcode,
            slot_expr,
            img_expr,
            var_expr,
            params,
        } => format!(
            "op={opcode} slot={slot_expr:?} img={img_expr:?} var={var_expr:?} params={params:?}"
        ),
        ObjOperands::Gen3BgmPlay {
            track_expr,
            volume_pct,
        } => format!("track={track_expr:?} vol={volume_pct}"),
        ObjOperands::Gen3TableSelect {
            out_var,
            idx_var,
            table,
        } => format!("{out_var} = table[{idx_var}] ({} entries)", table.len()),
        ObjOperands::Gen3RouteUi {
            text_a,
            text_b,
            var_expr,
            ..
        } => format!("a={text_a:?} b={text_b:?} var={var_expr:?}"),
        ObjOperands::Gen3ActorCmd {
            opcode,
            actor,
            secondary,
            mode,
            floats,
            ints,
            labels,
        } => format!(
            "op={opcode} actor={actor:?} sec={secondary:?} mode={mode:?} f={floats:?} i={ints:?} labels={}",
            labels.len()
        ),
        ObjOperands::Gen3InstallUi {
            opcode,
            strings,
            ints,
        } => format!("op={opcode} strings={strings:?} ints={ints:?}"),
        ObjOperands::MixedWords { words } => {
            let trim_end = words
                .iter()
                .rposition(|&w| w != 0)
                .map(|i| i + 1)
                .unwrap_or(0);
            format!("{:?}", &words[..trim_end])
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_utf16_str(s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut out = Vec::with_capacity(4 + units.len() * 2);
        out.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out
    }

    #[test]
    fn parses_and_disassembles_synthetic_gen2_obj() {
        let mut set_var = Vec::new();
        for w in [0i32, 1, 0, 42] {
            set_var.extend_from_slice(&w.to_le_bytes());
        }

        let mut msg = Vec::new();
        msg.push(0u8); // mode=0
        msg.extend_from_slice(&12i16.to_le_bytes()); // voice_id
        msg.extend_from_slice(&3i16.to_le_bytes()); // speaker_id
        msg.extend_from_slice(&encode_utf16_str("桐乃「テスト《漢字：かんじ》」"));

        let mut movie = encode_utf16_str("OIP_OP.pmf");
        movie.extend_from_slice(&1u32.to_le_bytes());

        let jmp = 0u32.to_le_bytes();

        let blob = build_synthetic_obj(
            "2012/01/01 00:00:00",
            &[(0, &set_var), (100, &msg), (706, &movie), (702, &jmp)],
        );

        let script = ObjScript::parse(&blob, EngineGeneration::Gen2_1).unwrap();
        assert_eq!(script.header.instruction_count, 4);
        assert_eq!(script.header.compile_timestamp, "2012/01/01 00:00:00");
        assert_eq!(script.instructions[0].mnemonic, "VAR_SET");
        assert_eq!(script.instructions[1].mnemonic, "MSG");
        assert_eq!(script.instructions[2].mnemonic, "MOVIE_PLAY");
        assert_eq!(script.instructions[3].mnemonic, "JMP");

        let dis = script.disassemble(None);
        assert!(dis.contains("L[1] = 42"));
        assert!(dis.contains("OIP_OP.pmf"));
        assert!(dis.contains("桐乃「テスト《漢字：かんじ》」"));
    }

    #[test]
    fn rejects_unknown_opcode() {
        let blob = build_synthetic_obj("2012/01/01", &[(9999, &[0, 0, 0, 0])]);
        let err = ObjScript::parse(&blob, EngineGeneration::Gen2_1).unwrap_err();
        assert!(matches!(
            err,
            ScriptError::UnknownOpcode { opcode: 9999, .. }
        ));
    }

    #[test]
    fn dispatches_op_1005_and_op_0_by_generation() {
        // Gen 1.1 OP 1005 stays FixedI32
        let mut p1005_g11 = Vec::new();
        p1005_g11.extend_from_slice(&1i32.to_le_bytes());
        p1005_g11.extend_from_slice(&2i32.to_le_bytes());
        let b11 = build_synthetic_obj("2009/03/23", &[(1005, &p1005_g11)]);
        let s11 = ObjScript::parse(&b11, EngineGeneration::Gen1_1).unwrap();
        assert!(
            matches!(s11.instructions[0].operands, ObjOperands::FixedI32(ref v) if v[0] == 1 && v[1] == 2)
        );

        // Gen 2.0c OP 1005 decodes HaganaiMapSelect
        let mut p1005_g20c = encode_utf16_str("12");
        p1005_g20c.extend_from_slice(&2u32.to_le_bytes());
        p1005_g20c.extend_from_slice(&0u32.to_le_bytes());
        p1005_g20c.extend_from_slice(&3u32.to_le_bytes());

        // Gen 2.0c OP 0 6-word VAR_SET (immediate rhs_scope=-1 and var rhs_scope=0)
        let mut op0_imm = Vec::new();
        for w in [0i32, 803, 0, -1, 1, 0] {
            op0_imm.extend_from_slice(&w.to_le_bytes());
        }
        let mut op0_copy = Vec::new();
        for w in [0i32, 703, 0, 0, 704, 0] {
            op0_copy.extend_from_slice(&w.to_le_bytes());
        }

        // Gen 2.0c OP 1500 sub=24 (signed slot_or_all = -1)
        let mut l2d_24 = Vec::new();
        for w in [24i32, -1, 200, 220, 255, 0] {
            l2d_24.extend_from_slice(&w.to_le_bytes());
        }

        let b20c = build_synthetic_obj(
            "2012/01/12",
            &[
                (1005, &p1005_g20c),
                (0, &op0_imm),
                (0, &op0_copy),
                (1500, &l2d_24),
            ],
        );
        let s20c = ObjScript::parse(&b20c, EngineGeneration::Gen2_0c).unwrap();
        assert_eq!(
            s20c.instructions[0].operands,
            ObjOperands::HaganaiMapSelect {
                map_id: "12".into(),
                hide_flags: vec![0, 3],
            }
        );
        assert_eq!(
            s20c.instructions[1].operands,
            ObjOperands::VarAssign {
                scope: VarScope::Local,
                var_id: 803,
                op: AssignOp::Set,
                rhs_scope: None,
                value: 1,
            }
        );
        assert_eq!(
            s20c.instructions[2].operands,
            ObjOperands::VarAssign {
                scope: VarScope::Local,
                var_id: 703,
                op: AssignOp::Set,
                rhs_scope: Some(VarScope::Local),
                value: 704,
            }
        );
        assert!(s20c
            .disassemble(None)
            .contains("sub=24 slot=-1 rgb=(200,220,255)"));
    }

    #[test]
    fn parses_all_17_haganai_opcodes() {
        let p_226: Vec<u8> = [0i32, 3, 2, 14, 15, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let p_227: Vec<u8> = [14i32, 15].into_iter().flat_map(i32::to_le_bytes).collect();
        let p_229: Vec<u8> = [245i32, 400, 0, 0, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let p_1007: Vec<u8> = [0i32, 4].into_iter().flat_map(i32::to_le_bytes).collect();
        let p_1008: Vec<u8> = [1i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
        let p_1010: Vec<u8> = [0u32, 145, 0, 16959, 3, 95, 105, 115]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let p_1011: Vec<u8> = [0i32, 255, 12, 1, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();

        let mut p_1012 = Vec::new();
        p_1012.extend_from_slice(&13996u32.to_le_bytes());
        p_1012.extend_from_slice(&3i32.to_le_bytes());
        p_1012.extend_from_slice(&encode_utf16_str(
            "≪RUBY≫隣人部≪RT COLOR=#FFFFFF≫りんじんぶ≪/RUBY≫",
        ));
        p_1012.extend_from_slice(&2u32.to_le_bytes()); // bubble_count
        p_1012.extend_from_slice(&340u32.to_le_bytes()); // pos_x
        p_1012.extend_from_slice(&200u32.to_le_bytes()); // pos_y
        p_1012.extend_from_slice(&0.6f32.to_bits().to_le_bytes()); // scale
        p_1012.extend_from_slice(&3320u32.to_le_bytes()); // duration_ms
        p_1012.extend_from_slice(&200u32.to_le_bytes()); // fade_ms
        p_1012.extend_from_slice(&0u32.to_le_bytes()); // bubble_slot
        p_1012.extend_from_slice(&1u32.to_le_bytes()); // bubble_style

        let mut p_1013 = Vec::new();
        for w in [2u32, 1, 0, 4] {
            p_1013.extend_from_slice(&w.to_le_bytes());
        }
        p_1013.extend_from_slice(&encode_utf16_str("それな"));

        let p_1014: Vec<u8> = [1u32, 22, 3, 45, 47, 49]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let p_1015: Vec<u8> = [4i32, 2, 0, 0, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let p_1016: Vec<u8> = [0i32, -94, -31, 0, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let p_1017: Vec<u8> = [2i32, 103].into_iter().flat_map(i32::to_le_bytes).collect();
        let p_1019: Vec<u8> = [0u32, 0.22f32.to_bits(), 0.22f32.to_bits(), 0, 0, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let p_1026: Vec<u8> = [3i32, 140, 3320, 0, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let p_1027: Vec<u8> = [3i32, 2, 3320, 0, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let p_1901: Vec<u8> = [0i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();

        let blob = build_synthetic_obj(
            "2012/01/12",
            &[
                (226, &p_226),
                (227, &p_227),
                (229, &p_229),
                (1007, &p_1007),
                (1008, &p_1008),
                (1010, &p_1010),
                (1011, &p_1011),
                (1012, &p_1012),
                (1013, &p_1013),
                (1014, &p_1014),
                (1015, &p_1015),
                (1016, &p_1016),
                (1017, &p_1017),
                (1019, &p_1019),
                (1026, &p_1026),
                (1027, &p_1027),
                (1901, &p_1901),
            ],
        );

        let script = ObjScript::parse(&blob, EngineGeneration::Gen2_0c).unwrap();
        assert_eq!(script.instructions.len(), 17);
        assert!(matches!(
            script.instructions[5].operands,
            ObjOperands::HaganaiAaaResult {
                mode: 0,
                default_target: 145,
                voice_id: 16959,
                ref targets,
                ..
            } if targets == &[95, 105, 115]
        ));
        assert!(matches!(
            script.instructions[7].operands,
            ObjOperands::HaganaiAaaDialogue {
                voice_id: 13996,
                speaker_id: 3,
                ref parsed,
                scale,
                ..
            } if parsed.has_ruby() && (scale - 0.6).abs() < 1e-5
        ));
        assert!(matches!(
            script.instructions[8].operands,
            ObjOperands::HaganaiAaaChoice {
                option_idx: 2,
                flag0: 1,
                flag1: 0,
                target_char: 4,
                ref text,
            } if text == "それな"
        ));
        assert!(matches!(
            script.instructions[9].operands,
            ObjOperands::HaganaiAaaExprPreset {
                slot: 1,
                base_expr: 22,
                ref expr_ids,
            } if expr_ids == &[45, 47, 49]
        ));
        assert!(matches!(
            script.instructions[13].operands,
            ObjOperands::MixedWords { ref words }
                if (f32::from_bits(words[1]) - 0.22).abs() < 1e-5
        ));
    }

    #[test]
    fn parses_gen11b_ookami_opcodes_and_lowers_actpedia() {
        let mut op100 = Vec::new();
        op100.extend_from_slice(&5i16.to_le_bytes()); // voice_id
        op100.extend_from_slice(&12i16.to_le_bytes()); // speaker_id
        op100.extend_from_slice(&encode_utf16_str("テスト《神人：かみびと》"));
        op100.extend_from_slice(&2u32.to_le_bytes()); // wait_flag = 2

        let mut op101 = Vec::new();
        op101.extend_from_slice(&2u32.to_le_bytes());
        op101.extend_from_slice(&3u32.to_le_bytes());
        op101.extend_from_slice(&encode_utf16_str("上へ"));
        op101.extend_from_slice(&4u32.to_le_bytes());
        op101.extend_from_slice(&encode_utf16_str("下へ"));

        let op102 = [0u8; 8];
        let layer: Vec<u8> = [1i32, 0, 255, 500, 0, 100]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let grp: Vec<u8> = [42i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
        let fx403: Vec<u8> = [1i32, 45, 0, 0, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let mut op700 = encode_utf16_str("黄泉比良坂編");
        op700.extend_from_slice(&1u16.to_le_bytes()); // is_alt
        op700.extend_from_slice(&1u32.to_le_bytes()); // flag
        let op708 = [0u8; 8];
        let mut op709 = Vec::new();
        op709.extend_from_slice(&7u32.to_le_bytes());
        op709.extend_from_slice(&2u32.to_le_bytes());
        op709.extend_from_slice(&encode_utf16_str("登録完了"));

        let blob = build_synthetic_obj(
            "2009/06/01",
            &[
                (700, &op700),
                (708, &op708),
                (222, &grp),
                (207, &layer),
                (210, &layer),
                (217, &layer),
                (224, &grp),
                (403, &fx403),
                (100, &op100),
                (102, &op102),
                (101, &op101),
                (709, &op709),
            ],
        );

        let script = ObjScript::parse(&blob, EngineGeneration::Gen1_1b).unwrap();
        assert_eq!(script.instructions.len(), 12);
        assert!(matches!(
            script.instructions[0].operands,
            ObjOperands::SingleString { ref extra_u32, .. } if extra_u32 == &[1, 1]
        ));
        assert!(matches!(
            script.instructions[8].operands,
            ObjOperands::Dialogue {
                voice_id: 5,
                speaker_id: 12,
                auto_wait_ms: Some(2),
                ..
            }
        ));
        assert!(matches!(
            script.instructions[10].operands,
            ObjOperands::ChoiceMenu { ref options, .. } if options.len() == 2 && options[0].text == "上へ"
        ));
        assert!(matches!(
            script.instructions[11].operands,
            ObjOperands::ActpediaUnlock {
                ap_id: 7,
                update_level: 2,
                ref message
            } if message == "登録完了"
        ));
    }

    #[test]
    fn parses_gen22_henneko_opcodes_footer_and_eval_expr() {
        let op0: Vec<u8> = [0i32, 310, 0, 2, 1, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let mut op1 = encode_utf16_str("(?L310==1&&?G9==0)||?L1>=10");
        op1.extend_from_slice(&2u32.to_le_bytes());
        op1.extend_from_slice(&(-1i32).to_le_bytes());
        op1.extend_from_slice(&5u32.to_le_bytes());

        let mut op100 = Vec::new();
        op100.extend_from_slice(&0u32.to_le_bytes());
        op100.extend_from_slice(&8714i32.to_le_bytes());
        op100.extend_from_slice(&0i32.to_le_bytes());
        op100.extend_from_slice(&encode_utf16_str("横寺「テスト」"));

        let mut op101 = Vec::new();
        op101.extend_from_slice(&2u32.to_le_bytes());
        op101.extend_from_slice(&10u32.to_le_bytes());
        op101.extend_from_slice(&encode_utf16_str("A"));
        op101.extend_from_slice(&0u32.to_le_bytes());
        op101.extend_from_slice(&11u32.to_le_bytes());
        op101.extend_from_slice(&encode_utf16_str("B"));
        op101.extend_from_slice(&0u32.to_le_bytes());

        let mut op1006 = Vec::new();
        op1006.extend_from_slice(&2u32.to_le_bytes());
        op1006.extend_from_slice(&(-1i32).to_le_bytes());
        op1006.extend_from_slice(&6000u32.to_le_bytes());
        op1006.extend_from_slice(&20u32.to_le_bytes());
        op1006.extend_from_slice(&(-1i32).to_le_bytes());
        op1006.extend_from_slice(&encode_utf16_str("選択なし"));
        op1006.extend_from_slice(&21u32.to_le_bytes());
        op1006.extend_from_slice(&0i32.to_le_bytes());
        op1006.extend_from_slice(&encode_utf16_str("見に行く"));

        let op1003: Vec<u8> = [2i32, 3, 0, 2, 6, 1, -1]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let op1004: Vec<u8> = [8i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
        let op1005: Vec<u8> = [276i32, 0, -1, 1, 8, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let op1009: Vec<u8> = [4i32, 5, 35, -10, 1, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let op1080: Vec<u8> = [7i32, 1, 2, 0, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let op512: Vec<u8> = [255u16, 229, 178, 0]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();

        let records: &[(u16, &[u8])] = &[
            (0, &op0),
            (1, &op1),
            (100, &op100),
            (101, &op101),
            (1006, &op1006),
            (1003, &op1003),
            (1004, &op1004),
            (1005, &op1005),
            (1009, &op1009),
            (1080, &op1080),
            (512, &op512),
        ];
        let mut blob = build_synthetic_obj("2013/07/01", records);
        for line in 1u32..=(records.len() as u32) {
            blob.extend_from_slice(&line.to_le_bytes());
        }
        blob.extend_from_slice(&encode_utf16_str("A_K00_prologue.txt"));

        let script = ObjScript::parse(&blob, EngineGeneration::Gen2_2).unwrap();
        assert_eq!(script.source_lines.len(), records.len());
        assert_eq!(
            script.source_filename.as_deref(),
            Some("A_K00_prologue.txt")
        );
        assert!(matches!(
            script.instructions[2].operands,
            ObjOperands::Dialogue {
                voice_id: 8714,
                speaker_id: 0,
                ..
            }
        ));
        assert!(matches!(
            script.instructions[4].operands,
            ObjOperands::TimedChoice {
                timeout_ms: 6000,
                ref options,
                ..
            } if options.len() == 2 && options[1].2 == "見に行く"
        ));
        assert!(matches!(
            script.instructions[8].operands,
            ObjOperands::Manpu {
                manpu_id: 4,
                slot: 5,
                ox: 35,
                oy: -10,
                flag: 1
            }
        ));

        let mut state = crate::vm::VmState::default();
        state.local_vars.insert(310, 1);
        state.global_vars.insert(9, 0);
        assert!(eval_gen22_expr("(?L310==1&&?G9==0)||?L1>=10", &state));
        state.global_vars.insert(9, 1);
        assert!(!eval_gen22_expr("(?L310==1&&?G9==0)||?L1>=10", &state));
        state.local_vars.insert(1, 10);
        assert!(eval_gen22_expr("(?L310==1&&?G9==0)||?L1>=10", &state));
        assert!(eval_gen22_expr("?L1!=5 && !(?G9==0)", &state));
        assert!(!eval_gen22_expr("?L1<<bad", &state));
    }

    #[test]
    fn parses_gen30_ps3_opcodes_footer_and_unaligned_fields() {
        let build_exact = |timestamp: &str, records: &[(u16, &[u8])], stem: &str| {
            let mut out = Vec::new();
            out.extend_from_slice(&(records.len() as u32).to_le_bytes());
            out.extend_from_slice(&48u32.to_le_bytes());
            for u in timestamp.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
            out.resize(48, 0);
            for &(op, payload) in records {
                let rec_len = 6 + payload.len();
                out.extend_from_slice(&(rec_len as u32).to_le_bytes());
                out.extend_from_slice(&op.to_le_bytes());
                out.extend_from_slice(payload);
            }
            for line in 1u32..=(records.len() as u32) {
                out.extend_from_slice(&line.to_le_bytes());
            }
            out.extend_from_slice(&encode_utf16_str(stem));
            out
        };

        // OP 0 BitOr: L[10] |= 0x04
        let op0_bitor: Vec<u8> = [0i32, 10, 3, 2, 4, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        // OP 1 Gen22IfGuard
        let mut op1 = encode_utf16_str("?L10==4");
        op1.extend_from_slice(&2u32.to_le_bytes());
        op1.extend_from_slice(&(-1i32).to_le_bytes());
        op1.extend_from_slice(&3u32.to_le_bytes());
        // OP 100 dynamic speaker_expr
        let mut op100 = Vec::new();
        op100.extend_from_slice(&0i32.to_le_bytes());
        op100.extend_from_slice(&123i32.to_le_bytes());
        op100.extend_from_slice(&encode_utf16_str("?L182"));
        op100.extend_from_slice(&encode_utf16_str("《RUBY》兄《RT》あに《/RUBY》"));
        op100.extend_from_slice(&1u32.to_le_bytes());
        // OP 101 choice with 2 cond strings
        let mut op101 = Vec::new();
        op101.extend_from_slice(&1u32.to_le_bytes());
        op101.extend_from_slice(&10u32.to_le_bytes());
        op101.extend_from_slice(&encode_utf16_str("選ぶ"));
        op101.extend_from_slice(&2u32.to_le_bytes());
        op101.extend_from_slice(&encode_utf16_str("264)"));
        op101.extend_from_slice(&encode_utf16_str("?L10 >= 4"));
        // OP 203 BG image
        let mut op203 = 1i32.to_le_bytes().to_vec();
        op203.extend_from_slice(&encode_utf16_str("BG001"));
        for w in [0i32, 0, 255, 500, 100, 0] {
            op203.extend_from_slice(&w.to_le_bytes());
        }
        // OP 206 BG 3D offset
        let mut op206 = encode_utf16_str("BG001");
        op206.extend_from_slice(&2i32.to_le_bytes());
        for f in [1.0f32, -2.5, 3.0] {
            op206.extend_from_slice(&f.to_bits().to_le_bytes());
        }
        // OP 207 Fade rule
        let op207: Vec<u8> = [1i32, 12, 400, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        // OP 208 Event CG
        let mut op208 = 1i32.to_le_bytes().to_vec();
        op208.extend_from_slice(&encode_utf16_str("EV"));
        for w in [0i32, 55, 0, 300] {
            op208.extend_from_slice(&w.to_le_bytes());
        }
        // OP 508 unaligned i32 right after second utf16 (len 3 chars = 6 bytes => offset 4+6=10)
        let mut op508 = encode_utf16_str("?L1");
        op508.extend_from_slice(&encode_utf16_str("A"));
        op508.extend_from_slice(&77i32.to_le_bytes());
        // OP 600 unaligned i32 right after utf16 ("1" => 4 + 2 = 6 bytes)
        let mut op600 = encode_utf16_str("5");
        op600.extend_from_slice(&80i32.to_le_bytes());
        // OP 604 SE play
        let op604: Vec<u8> = [12i32, 2, 90, 1]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        // OP 706 movie .usm
        let mut op706 = encode_utf16_str("op.usm");
        op706.extend_from_slice(&1u32.to_le_bytes());
        // OP 718 table select
        let mut op718 = encode_utf16_str("?L20");
        op718.extend_from_slice(&encode_utf16_str("?L21"));
        op718.extend_from_slice(&3u32.to_le_bytes());
        for v in [10i32, 20, 30] {
            op718.extend_from_slice(&v.to_le_bytes());
        }
        // OP 1003 actor offset
        let mut op1003 = encode_utf16_str("kirino");
        op1003.extend_from_slice(&0.5f32.to_bits().to_le_bytes());
        // OP 1007 actor motion
        let mut op1007 = encode_utf16_str("kirino");
        op1007.extend_from_slice(&encode_utf16_str("m_idle"));
        // OP 1011 scene unlock
        let op1011 = encode_utf16_str("SC_001");
        // OP 1016 route select
        let op1016: Vec<u8> = [2i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
        // OP 1022 costume table
        let mut op1022 = encode_utf16_str("kirino");
        op1022.extend_from_slice(&encode_utf16_str("?L5"));
        op1022.extend_from_slice(&2u32.to_le_bytes());
        op1022.extend_from_slice(&encode_utf16_str("uniform"));
        op1022.extend_from_slice(&encode_utf16_str("casual"));
        // OP 1023 face expr
        let mut op1023 = encode_utf16_str("kirino");
        op1023.extend_from_slice(&encode_utf16_str("smile"));
        // OP 1705 camera
        let mut op1705 = 0i32.to_le_bytes().to_vec();
        for f in [1.0f32, 2.0, 3.0, 4.0, 5.0] {
            op1705.extend_from_slice(&f.to_bits().to_le_bytes());
        }
        // OP 2201 install UI
        let mut op2201 = encode_utf16_str("KINSTALL1");
        op2201.extend_from_slice(&1i32.to_le_bytes());
        let zero2 = [0u8; 8];

        let records: &[(u16, &[u8])] = &[
            (0, &op0_bitor),
            (1, &op1),
            (100, &op100),
            (101, &op101),
            (203, &op203),
            (206, &op206),
            (207, &op207),
            (208, &op208),
            (303, &zero2),
            (508, &op508),
            (600, &op600),
            (604, &op604),
            (706, &op706),
            (718, &op718),
            (1003, &op1003),
            (1007, &op1007),
            (1010, &zero2),
            (1011, &op1011),
            (1014, &zero2),
            (1016, &op1016),
            (1017, &zero2),
            (1022, &op1022),
            (1023, &op1023),
            (1031, &zero2),
            (1705, &op1705),
            (2201, &op2201),
        ];

        let blob = build_exact("2013/09/26 12:00:00", records, "PROLOGUE.txt");
        let script = ObjScript::parse(&blob, EngineGeneration::Gen3_0).unwrap();
        assert_eq!(script.instructions.len(), records.len());
        assert_eq!(script.source_lines.len(), records.len());
        assert_eq!(script.source_filename.as_deref(), Some("PROLOGUE.txt"));

        assert!(matches!(
            script.instructions[0].operands,
            ObjOperands::VarAssign {
                op: AssignOp::BitOr,
                value: 4,
                ..
            }
        ));
        assert!(matches!(
            script.instructions[2].operands,
            ObjOperands::Dialogue {
                voice_id: 123,
                speaker_id: -1,
                speaker_expr: Some(ref e),
                ref parsed,
                ..
            } if e == "?L182" && parsed.has_ruby()
        ));
        assert!(matches!(
            script.instructions[3].operands,
            ObjOperands::ChoiceMenu { ref options, .. }
                if options[0].conditions() == vec!["264)", "?L10 >= 4"]
        ));
        assert!(matches!(
            script.instructions[9].operands,
            ObjOperands::Gen3Portrait {
                opcode: 508,
                ref slot_expr,
                var_expr: Some(ref v),
                ref params,
                ..
            } if slot_expr == "A" && v == "?L1" && params == &[77]
        ));
        assert!(matches!(
            script.instructions[10].operands,
            ObjOperands::Gen3BgmPlay {
                ref track_expr,
                volume_pct: 80
            } if track_expr == "5"
        ));
        assert!(matches!(
            script.instructions[12].operands,
            ObjOperands::MovieCall {
                ref filename,
                skippable: true
            } if filename == "op.usm"
        ));
        assert!(matches!(
            script.instructions[13].operands,
            ObjOperands::Gen3TableSelect {
                ref out_var,
                ref idx_var,
                ref table
            } if out_var == "?L20" && idx_var == "?L21" && table == &[10, 20, 30]
        ));
        assert!(matches!(
            script.instructions[21].operands,
            ObjOperands::Gen3ActorCmd {
                opcode: 1022,
                ref labels,
                ..
            } if labels == &["uniform", "casual"]
        ));
        assert!(matches!(
            script.instructions[25].operands,
            ObjOperands::Gen3InstallUi {
                opcode: 2201,
                ref strings,
                ref ints
            } if strings == &["KINSTALL1"] && ints == &[1]
        ));
    }
}
