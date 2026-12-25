use ogw_vfs::EngineGeneration;
use serde::{Deserialize, Serialize};

/// High-level semantic category of a Guyzware `.obj` opcode.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum OpcodeCategory {
    ControlFlow,
    Dialogue,
    VisualLayer,
    TextWindow,
    CameraEffect,
    Portrait,
    Audio,
    ScriptSystem,
    MotionPortrait,
    EventFlow,
    CalendarSystem,
    MapNavigation,
    OreimoOis,
    Live2D,
    NeighborsClub,
    GameUi,
}

/// Binary operand encoding schema for an opcode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperandFormat {
    /// `OP 0`: `(var_scope: u32, var_id: u32, assign_op: u32, value: i32)`
    VarAssign,
    /// `OP 1`: `(clause_count: u32, [(scope, id, cmp, rhs_type, rhs_val); clause_count])`
    CondGuard,
    /// `OP 100` / `OP 104`: Gen 1.1 `(i16 voice, i16 speaker, u32 len, utf16[len])`
    /// vs Gen 2.x `(u8 mode, i16 voice, i16 speaker, u32 len, utf16[len], [mode==2: u32 wait_ms])`
    DialogueText,
    /// `OP 103` / `OP 105`: `(count: u32, [ChoiceOption; count], [optional trailing cancel option])`
    ChoiceMenu,
    /// `OP 106`, `OP 705`, `OP 707`, `OP 805`, `OP 806`, `OP 818`, `OP 1001`, `OP 1100`: no args or 1-2 `i32`s
    FixedI32,
    /// `OP 204..220`: 6 `i32` layer image params `(image_id, alpha_from, alpha_to, duration_ms, mode, scale_pct)`
    ImageLayer,
    /// `OP 302`, `OP 700`, `OP 901`, `OP 902`, `OP 904`, `OP 1101`: `u32 len + utf16[len]` (+ optional trailing u32s)
    SingleString,
    /// `OP 706`: `u32 len + utf16[len] + u32 skippable_flag`
    MovieCall,
    /// `OP 500`: `u16 slot, u32 alpha_from, u32 alpha_to, u32 duration_ms, u32 mode`
    PortraitShow,
    /// `OP 501`: `u16 slot, i16 x, i16 y`
    PortraitPos,
    /// `OP 502`: `u16 slot, i16 x, i16 y, u32 duration_ms`
    PortraitMove,
    /// `OP 503`: `u16 slot, u16 scale_pct`
    PortraitScale,
    /// `OP 504`, `OP 505`, `OP 506`, `OP 507`, `OP 508`: `u16 slot` + params
    PortraitParam,
    /// `OP 511`: `u16 r, u16 g, u16 b`
    PortraitTint,
    /// `OP 702`, `OP 703`, `OP 704`, `OP 701`: single `u32` operand
    SingleU32,
    /// `OP 712`: 6 `i16` values (sub-window / slot mask)
    FixedI16,
    /// `OP 803`: Toradora MotionPortrait eye-contact/topic menu (complex binary + UTF-16LE strings)
    ToradoraTopicMenu,
    /// `OP 900`: two UTF-16LE strings (`node_a`, `node_b`) + `u32` param
    DualStringTag,
    /// `OP 1102`: UTF-16LE location label + `i32 x, i32 y`
    MapLocation,
    /// `OP 1301`: Oreimo O.I.S. choice (`u32 count`, `[(u32 icon, u32 target_insn, u32 style); count]`)
    OisChoice,
    /// `OP 1400`: Oreimo O.I.S. Tsukkomi timed cut-in (Gen 2.0 vs Gen 2.1 layout)
    OisTsukkomi,
    /// `OP 1500`: Live2D subcommand dispatch
    Live2dCommand,
    /// `OP 1600` / `OP 1700`: Oreimo Topic Clue / Mail-BBS viewer (`u32 subcmd`, optional UTF-16LE strings)
    OreimoDocumentUi,
    /// Gen 2.0b `OP 1700`: S.O.S. II multi-group interactive topic menu
    Sos2TopicMenu,
    /// Gen 2.0b `OP 1706`: S.O.S. II Union 3D actor command (`u32 sub`, `utf16 actor`, sub-specific args)
    Sos2ActorCmd,
    /// Gen 2.0b `OP 1400`: Phase/Time-Loop clock & Scene Union (`sub=3` loads `(funi, scene)`)
    Sos2ScenePhase,
    /// Gen 2.0b `OP 1300`: Item/Hint system (`sub=2` carries UTF-16LE hint prompt)
    Sos2ItemHint,
    /// Gen 2.0b `OP 1800`: Chapter title banner (`u32 0, utf16 asset_name, i32[6], f32`)
    Sos2ChapterBanner,
    /// Gen 2.0c `OP 1005`: Haganai interactive destination map select (`utf16 map_id, u32 cnt, u32 hide_flags[cnt]`)
    HaganaiMapSelect,
    /// Gen 2.0c `OP 1010`: Haganai Neighbor's Club AAA result branch table (`mode, default_tgt, flag, voice_id, u32 cnt, u32 targets[cnt]`)
    HaganaiAaaResult,
    /// Gen 2.0c `OP 1012`: Haganai Neighbor's Club AAA timed floating dialogue bubble
    HaganaiAaaDialogue,
    /// Gen 2.0c `OP 1013`: Haganai Neighbor's Club AAA real-time choice option
    HaganaiAaaChoice,
    /// Gen 2.0c `OP 1014`: Haganai Neighbor's Club AAA character expression preset table
    HaganaiAaaExprPreset,
    /// Gen 1.1b `OP 709`: Ookami Kakushi Actpedia unlock `(ap_id, update_level, utf16 msg)`.
    ActpediaUnlock,
    /// Gen 2.2 `OP 1`: Henneko UTF-16LE boolean expression guard `(expr, then, else, end)`.
    Gen22IfGuard,
    /// Gen 2.2 `OP 1003`: Henneko map select `(count, [(script_id, place_id, char_icon); count])`.
    HennekoMapSelect,
    /// Gen 2.2 `OP 1006`: Henneko timed choice prompt `(count, default_flag, timeout_ms, items)`.
    TimedChoice,
    /// Gen 2.2 `OP 1009`: Henneko Manpu emoticon overlay `(manpu_id, slot, ox, oy, flag, 0)`.
    ManpuOverlay,
    /// Gen 3.0 `OP 203`: PS3 BG/image layer show/clear `(mode, utf16 expr_id, a, alpha_from, alpha_to, dur, scale, ...)`.
    Gen3BgImage,
    /// Gen 3.0 `OP 206`: PS3 BG/camera plane 3D offset `(utf16 expr_id, mode, f32 x, f32 y, f32 z)`.
    Gen3BgOffset,
    /// Gen 3.0 `OP 208`: PS3 Event CG / Sky overlay `(mode, utf16 expr_id, a, cg_id, b, dur)`.
    Gen3EventCg,
    /// Gen 3.0 `OP 500..=511`: PS3 2D portrait/sprite operations.
    Gen3Portrait,
    /// Gen 3.0 `OP 600`: PS3 BGM play `(utf16 track_id_str, unaligned i32 volume)`.
    Gen3BgmPlay,
    /// Gen 3.0 `OP 718`: PS3 12-entry season×time table selector `(utf16 out_var, utf16 idx_var, u32 count, i32[count])`.
    Gen3TableSelect,
    /// Gen 3.0 `OP 721`: PS3 route summary/confirm UI `(utf16 text_a, utf16 text_b, utf16 var_expr, ...)`.
    Gen3RouteUi,
    /// Gen 3.0 `OP 1003..=1007, 1009, 1011, 1012, 1022, 1023, 1025, 1027, 1028`: PS3 3D actor / scene commands.
    Gen3ActorCmd,
    /// Gen 3.0 `OP 2201, 2202`: PS3 install-screen UI commands.
    Gen3InstallUi,
    /// Fixed float/int mixed records (`OP 407`, `OP 408`, `OP 811`, `OP 813`, `OP 815`, `OP 821`, `OP 1019`, `OP 1705`)
    MixedWords,
}

/// Complete metadata for a single `.obj` opcode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpcodeSpec {
    pub code: u16,
    pub mnemonic: &'static str,
    pub category: OpcodeCategory,
    pub format: OperandFormat,
    pub description: &'static str,
}

/// Version-aware opcode lookup table covering 100% of verified Guyzware PSP opcodes
/// across Gen 1.1 (*Toradora!*), Gen 2.0 (*Oreimo 1*), and Gen 2.1 (*Oreimo 2* Disc 1 & 2).
#[derive(Debug, Clone, Copy)]
pub struct OpcodeTable {
    pub generation: EngineGeneration,
}

impl OpcodeTable {
    pub const fn for_generation(generation: EngineGeneration) -> Self {
        Self { generation }
    }

    /// Returns true if this engine generation uses the Gen 2.x dialogue header
    /// (`u8 mode` prefix before `i16 voice_id, i16 speaker_id, u32 char_len`).
    pub const fn has_gen2_dialogue_header(&self) -> bool {
        matches!(
            self.generation,
            EngineGeneration::Gen2_0 | EngineGeneration::Gen2_0c | EngineGeneration::Gen2_1
        )
    }

    /// Returns true if this engine generation uses the Gen 2.1 `OP 1400` Tsukkomi layout
    /// (with 2 extra `u32` words inserted after `timeout_ms`).
    pub const fn has_gen21_tsukkomi_layout(&self) -> bool {
        matches!(self.generation, EngineGeneration::Gen2_1)
    }

    /// Returns true if this engine generation uses the Gen 2.0b (*Haruhi no Tsuisou*)
    /// dialect for `S.O.S. II` / Phase-Jump opcodes (`1300, 1400, 1600, 1700, 1800`).
    pub const fn is_gen20b(&self) -> bool {
        matches!(self.generation, EngineGeneration::Gen2_0b)
    }

    /// Returns true if this engine generation uses the Gen 2.0c (*Haganai Portable*)
    /// dialect (`OP 0` 6-word VAR_SET, `OP 1004` keyword unlock, `OP 1005` map select,
    /// Neighbor's Club `AAA` `1007..1027`, `OP 1800` flowmap node, `OP 1900`/`1901`).
    pub const fn is_gen20c(&self) -> bool {
        matches!(self.generation, EngineGeneration::Gen2_0c)
    }

    /// Returns true if this engine generation uses the Gen 1.1b (*Ookami Kakushi*)
    /// dialect (`OP 100/104` trailing `u32 wait_flag`, `OP 101` choice, `OP 102` page wait,
    /// `OP 700` trailing `(u16, u32)`, `OP 709` Actpedia unlock, `OP 602` -> `se.afs`).
    pub const fn is_gen11b(&self) -> bool {
        matches!(self.generation, EngineGeneration::Gen1_1b)
    }

    /// Returns true if this engine generation uses the Gen 2.2 (*Henneko*)
    /// dialect (trailing source-line footer, `OP 1` UTF-16LE expr, 16-byte `OP 100`,
    /// renumbered `OP 101`/`OP 1080`, `OP 1003..1011`).
    pub const fn is_gen22(&self) -> bool {
        matches!(self.generation, EngineGeneration::Gen2_2)
    }

    /// Returns true if this engine generation uses the Gen 3.0 (PS3 PhyreEngine)
    /// dialect (trailing Gen 2.2-compatible source-line footer, `OP 0` BitOr,
    /// `OP 100` dynamic speaker expr, unaligned `OP 508`/`OP 600`, `OP 718`/`OP 721`,
    /// `OP 1003..=1033`, `OP 1705`, `OP 2201`/`2202`).
    pub const fn is_gen30(&self) -> bool {
        matches!(self.generation, EngineGeneration::Gen3_0)
    }

    /// Looks up the specification for `code`. Returns `None` only for genuinely unmapped opcodes.
    pub fn lookup(&self, code: u16) -> Option<&'static OpcodeSpec> {
        ALL_OPCODES.iter().find(|spec| spec.code == code)
    }

    /// Returns all 161 registered opcode specifications.
    pub fn all_specs() -> &'static [OpcodeSpec] {
        ALL_OPCODES
    }
}

/// Complete table of all 95 unique opcodes empirically verified across all 1,232 `.obj.gz`
/// scripts (286,832 instructions) from *Toradora! Portable!* (Gen 1.1),
/// *Oreimo Portable* (Gen 2.0), and *Oreimo Tsuzuku* Disc 1 & 2 (Gen 2.1).
pub const ALL_OPCODES: &[OpcodeSpec] = &[
    // --- 0xx: Variables & Conditional Control Flow ---
    OpcodeSpec {
        code: 0,
        mnemonic: "VAR_SET",
        category: OpcodeCategory::ControlFlow,
        format: OperandFormat::VarAssign,
        description: "Assign or arithmetic-update a local/global script variable",
    },
    OpcodeSpec {
        code: 1,
        mnemonic: "IF_GUARD",
        category: OpcodeCategory::ControlFlow,
        format: OperandFormat::CondGuard,
        description: "Evaluate AND-ed comparison clauses; skip next instruction if false",
    },
    // --- 1xx: Dialogue, Choices & Notices ---
    OpcodeSpec {
        code: 100,
        mnemonic: "MSG",
        category: OpcodeCategory::Dialogue,
        format: OperandFormat::DialogueText,
        description: "Display dialogue line (indexed in zz3.tmp) with optional voice & speaker",
    },
    OpcodeSpec {
        code: 103,
        mnemonic: "CHOICE",
        category: OpcodeCategory::Dialogue,
        format: OperandFormat::ChoiceMenu,
        description: "Present player branching choice menu (indexed in zz2.tmp)",
    },
    OpcodeSpec {
        code: 104,
        mnemonic: "NOTICE_MSG",
        category: OpcodeCategory::Dialogue,
        format: OperandFormat::DialogueText,
        description: "Display debug/system/status message text",
    },
    OpcodeSpec {
        code: 105,
        mnemonic: "JUMP_MENU",
        category: OpcodeCategory::Dialogue,
        format: OperandFormat::ChoiceMenu,
        description: "Present debug/scenario page-jump selector menu",
    },
    OpcodeSpec {
        code: 106,
        mnemonic: "MSG_CLEAR",
        category: OpcodeCategory::Dialogue,
        format: OperandFormat::FixedI32,
        description: "Clear dialogue box / reset page state",
    },
    // --- 2xx: Screen Fades, Backgrounds, Event CGs & Image Layers ---
    OpcodeSpec {
        code: 200,
        mnemonic: "SCREEN_WAIT",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::FixedI32,
        description: "Wait/sync screen transition timer (ms)",
    },
    OpcodeSpec {
        code: 201,
        mnemonic: "SCREEN_FADE_WAIT",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::FixedI32,
        description: "Wait for fade/crossfade transition (ms)",
    },
    OpcodeSpec {
        code: 202,
        mnemonic: "SCREEN_FADE",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::FixedI32,
        description: "Fade screen overlay (color_idx, alpha_from, alpha_to, duration_ms, mode)",
    },
    OpcodeSpec {
        code: 203,
        mnemonic: "SCREEN_FLASH",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::FixedI32,
        description: "Flash / secondary screen fade transition",
    },
    OpcodeSpec {
        code: 204,
        mnemonic: "BG_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Set or clear primary background layer image",
    },
    OpcodeSpec {
        code: 205,
        mnemonic: "BG_OVERLAY_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Set or clear secondary background / transition layer",
    },
    OpcodeSpec {
        code: 206,
        mnemonic: "BG_SUB_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Set or clear auxiliary background layer",
    },
    OpcodeSpec {
        code: 208,
        mnemonic: "EVENT_CG_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Set or clear event CG illustration layer",
    },
    OpcodeSpec {
        code: 209,
        mnemonic: "EVENT_CG_DIFF",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Set or clear event CG differential overlay",
    },
    OpcodeSpec {
        code: 212,
        mnemonic: "CUTIN_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Set or clear cut-in / inset image layer",
    },
    OpcodeSpec {
        code: 213,
        mnemonic: "CUTIN_ALT_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Set or clear secondary cut-in / overlay layer",
    },
    OpcodeSpec {
        code: 214,
        mnemonic: "EFFECT_IMG_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Set or clear foreground effect image layer",
    },
    OpcodeSpec {
        code: 215,
        mnemonic: "BG_EXTRA_TD",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Toradora auxiliary scene image layer",
    },
    OpcodeSpec {
        code: 216,
        mnemonic: "LAYER_216_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Oreimo auxiliary image layer (slot 216)",
    },
    OpcodeSpec {
        code: 218,
        mnemonic: "LAYER_218_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Oreimo auxiliary cut-in/CG image layer (slot 218)",
    },
    OpcodeSpec {
        code: 219,
        mnemonic: "LAYER_219_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Oreimo Tsuzuku Disc 2 auxiliary image layer (slot 219)",
    },
    OpcodeSpec {
        code: 220,
        mnemonic: "LAYER_220_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Oreimo auxiliary image layer (slot 220)",
    },
    // --- 3xx: Text Window & Unlock Banners ---
    OpcodeSpec {
        code: 300,
        mnemonic: "WIN_OPEN",
        category: OpcodeCategory::TextWindow,
        format: OperandFormat::FixedI32,
        description: "Show / fade-in dialogue window (duration_ms)",
    },
    OpcodeSpec {
        code: 301,
        mnemonic: "WIN_CLOSE",
        category: OpcodeCategory::TextWindow,
        format: OperandFormat::FixedI32,
        description: "Hide / fade-out dialogue window (duration_ms)",
    },
    OpcodeSpec {
        code: 302,
        mnemonic: "UNLOCK_BANNER",
        category: OpcodeCategory::TextWindow,
        format: OperandFormat::SingleString,
        description: "Display system unlock/gallery notification banner",
    },
    // --- 4xx: Camera Pan / Zoom & Screen Effects ---
    OpcodeSpec {
        code: 400,
        mnemonic: "CAMERA_PAN",
        category: OpcodeCategory::CameraEffect,
        format: OperandFormat::FixedI32,
        description: "Pan/zoom scene viewport rectangle over duration",
    },
    OpcodeSpec {
        code: 401,
        mnemonic: "SCREEN_EFFECT_START",
        category: OpcodeCategory::CameraEffect,
        format: OperandFormat::FixedI32,
        description: "Start screen shake / visual effect",
    },
    OpcodeSpec {
        code: 402,
        mnemonic: "SCREEN_EFFECT_STOP",
        category: OpcodeCategory::CameraEffect,
        format: OperandFormat::FixedI32,
        description: "Stop / blend-out screen visual effect",
    },
    OpcodeSpec {
        code: 406,
        mnemonic: "SCREEN_BLUR",
        category: OpcodeCategory::CameraEffect,
        format: OperandFormat::FixedI32,
        description: "Oreimo 2 screen blur / post-process effect",
    },
    OpcodeSpec {
        code: 407,
        mnemonic: "CAMERA_SHAKE_F",
        category: OpcodeCategory::CameraEffect,
        format: OperandFormat::MixedWords,
        description: "Oreimo parametric camera shake (int params + float amplitude/speed)",
    },
    // --- 5xx: Character Portraits / Sprites ---
    OpcodeSpec {
        code: 500,
        mnemonic: "CHARA_SHOW",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::PortraitShow,
        description: "Show or fade character portrait slot",
    },
    OpcodeSpec {
        code: 501,
        mnemonic: "CHARA_POS",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::PortraitPos,
        description: "Set character portrait (x, y) position in 480x272 space",
    },
    OpcodeSpec {
        code: 502,
        mnemonic: "CHARA_MOVE",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::PortraitMove,
        description: "Animate character portrait to (x, y) over duration_ms",
    },
    OpcodeSpec {
        code: 503,
        mnemonic: "CHARA_SCALE",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::PortraitScale,
        description: "Set character portrait scale percentage",
    },
    OpcodeSpec {
        code: 504,
        mnemonic: "CHARA_EXPR",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::PortraitParam,
        description: "Set character portrait facial expression ID",
    },
    OpcodeSpec {
        code: 505,
        mnemonic: "CHARA_POSE",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::PortraitParam,
        description: "Set character portrait pose/layer mode",
    },
    OpcodeSpec {
        code: 506,
        mnemonic: "CHARA_HIDE",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::PortraitParam,
        description: "Hide character portrait slot immediately",
    },
    OpcodeSpec {
        code: 507,
        mnemonic: "CHARA_FADEOUT",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::PortraitParam,
        description: "Fade out character portrait slot over duration_ms",
    },
    OpcodeSpec {
        code: 508,
        mnemonic: "CHARA_SYNC",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::PortraitParam,
        description: "Synchronize / wait on character portrait animation",
    },
    OpcodeSpec {
        code: 511,
        mnemonic: "CHARA_TINT",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::PortraitTint,
        description: "Set global character lighting tint (R, G, B)",
    },
    // --- 6xx: Audio (BGM, BGM2, SE) ---
    OpcodeSpec {
        code: 600,
        mnemonic: "BGM_PLAY",
        category: OpcodeCategory::Audio,
        format: OperandFormat::FixedI32,
        description: "Play BGM track (track_id, volume_pct)",
    },
    OpcodeSpec {
        code: 601,
        mnemonic: "BGM_STOP",
        category: OpcodeCategory::Audio,
        format: OperandFormat::FixedI32,
        description: "Stop / fade-out BGM track (fade_ms)",
    },
    OpcodeSpec {
        code: 602,
        mnemonic: "BGM2_PLAY",
        category: OpcodeCategory::Audio,
        format: OperandFormat::FixedI32,
        description: "Play secondary BGM2 track in Toradora (track_id, volume_pct)",
    },
    OpcodeSpec {
        code: 603,
        mnemonic: "BGM2_STOP",
        category: OpcodeCategory::Audio,
        format: OperandFormat::FixedI32,
        description: "Stop / fade-out secondary BGM2 track in Toradora (fade_ms)",
    },
    OpcodeSpec {
        code: 604,
        mnemonic: "SE_PLAY",
        category: OpcodeCategory::Audio,
        format: OperandFormat::FixedI32,
        description: "Play sound effect (se_id, volume_pct)",
    },
    OpcodeSpec {
        code: 605,
        mnemonic: "SE_STOP",
        category: OpcodeCategory::Audio,
        format: OperandFormat::FixedI32,
        description: "Stop / fade-out sound effect (fade_ms)",
    },
    // --- 7xx: Script Flow, Jumps, Calls, Waits & Movies ---
    OpcodeSpec {
        code: 700,
        mnemonic: "CHAPTER_TITLE",
        category: OpcodeCategory::ScriptSystem,
        format: OperandFormat::SingleString,
        description: "Set scenario/chapter title string",
    },
    OpcodeSpec {
        code: 701,
        mnemonic: "SCRIPT_HEADER",
        category: OpcodeCategory::ScriptSystem,
        format: OperandFormat::SingleU32,
        description: "Script prologue/header marker (chapter/script tag)",
    },
    OpcodeSpec {
        code: 702,
        mnemonic: "JMP",
        category: OpcodeCategory::ControlFlow,
        format: OperandFormat::SingleU32,
        description: "Unconditional intra-script jump to instruction index",
    },
    OpcodeSpec {
        code: 703,
        mnemonic: "JMP_SCRIPT",
        category: OpcodeCategory::ControlFlow,
        format: OperandFormat::SingleU32,
        description: "Transition to another scenario script by 0-based script_id",
    },
    OpcodeSpec {
        code: 704,
        mnemonic: "WAIT",
        category: OpcodeCategory::ControlFlow,
        format: OperandFormat::SingleU32,
        description: "Pause script execution for duration_ms",
    },
    OpcodeSpec {
        code: 705,
        mnemonic: "RETURN",
        category: OpcodeCategory::ControlFlow,
        format: OperandFormat::FixedI32,
        description: "End/return from current script or subroutine",
    },
    OpcodeSpec {
        code: 706,
        mnemonic: "MOVIE_PLAY",
        category: OpcodeCategory::ScriptSystem,
        format: OperandFormat::MovieCall,
        description: "Play Sony PSP .pmf cutscene movie (filename, skippable_flag)",
    },
    OpcodeSpec {
        code: 707,
        mnemonic: "SCRIPT_END_MARK",
        category: OpcodeCategory::ScriptSystem,
        format: OperandFormat::FixedI32,
        description: "Oreimo 2 Disc 2 script section terminator / checkpoint",
    },
    OpcodeSpec {
        code: 712,
        mnemonic: "SLOT_MASK",
        category: OpcodeCategory::ScriptSystem,
        format: OperandFormat::FixedI16,
        description: "Configure active slot / multi-speaker / UI mask (6 i16 parameters)",
    },
    OpcodeSpec {
        code: 713,
        mnemonic: "PLACE_DISPLAY",
        category: OpcodeCategory::MapNavigation,
        format: OperandFormat::FixedI32,
        description: "Display or clear Toradora town map location banner (placename.txt.gz index)",
    },
    // --- 8xx: Toradora MotionPortrait 3D Rig & Eye-Contact ---
    OpcodeSpec {
        code: 800,
        mnemonic: "MP_INIT",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI16,
        description: "Initialize MotionPortrait 3D scene/viewport",
    },
    OpcodeSpec {
        code: 803,
        mnemonic: "MP_TOPIC_MENU",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::ToradoraTopicMenu,
        description: "Configure MotionPortrait eye-contact / conversation topic menu",
    },
    OpcodeSpec {
        code: 804,
        mnemonic: "MP_SLOT_LIST",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Set active MotionPortrait actor/topic slot list",
    },
    OpcodeSpec {
        code: 805,
        mnemonic: "MP_BEGIN",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Begin MotionPortrait interactive block",
    },
    OpcodeSpec {
        code: 806,
        mnemonic: "MP_END",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "End MotionPortrait interactive block",
    },
    OpcodeSpec {
        code: 807,
        mnemonic: "MP_MODEL_SET",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Select MotionPortrait character model/rig ID",
    },
    OpcodeSpec {
        code: 811,
        mnemonic: "MP_GAZE_TARGET",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::MixedWords,
        description: "Set MotionPortrait eye gaze vector (f32s + duration_ms + wait)",
    },
    OpcodeSpec {
        code: 812,
        mnemonic: "MP_EXPR_WAIT",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Wait/blend MotionPortrait expression (duration_ms, wait_flag)",
    },
    OpcodeSpec {
        code: 813,
        mnemonic: "MP_HEAD_POSE",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::MixedWords,
        description: "Set MotionPortrait 3D head orientation (f32 x/y/z + duration_ms + wait)",
    },
    OpcodeSpec {
        code: 814,
        mnemonic: "MP_MOTION_WAIT",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Wait on MotionPortrait rig motion (duration_ms, wait_flag)",
    },
    OpcodeSpec {
        code: 815,
        mnemonic: "MP_CAMERA_SET",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::MixedWords,
        description: "Set MotionPortrait 3D camera transform floats",
    },
    OpcodeSpec {
        code: 816,
        mnemonic: "MP_BLINK_PARAM",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Configure MotionPortrait blink timing (min_ms, max_ms, rate)",
    },
    OpcodeSpec {
        code: 818,
        mnemonic: "MP_RESET",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Reset MotionPortrait rig state",
    },
    OpcodeSpec {
        code: 820,
        mnemonic: "MP_VISIBILITY",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Toggle MotionPortrait rendering visibility",
    },
    OpcodeSpec {
        code: 821,
        mnemonic: "MP_SCALE_F",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::MixedWords,
        description: "Set MotionPortrait 2D/3D scale factors (f32 sx, f32 sy)",
    },
    OpcodeSpec {
        code: 822,
        mnemonic: "MP_ALPHA",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Set MotionPortrait opacity alpha (0..255)",
    },
    OpcodeSpec {
        code: 823,
        mnemonic: "MP_FADE",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Fade MotionPortrait in/out (mode, duration_ms)",
    },
    // --- 9xx: Toradora Flowchart / Item Event Tags ---
    OpcodeSpec {
        code: 900,
        mnemonic: "FLOW_LINK",
        category: OpcodeCategory::EventFlow,
        format: OperandFormat::DualStringTag,
        description: "Register Toradora flowchart branch link (src_node, dst_node, weight)",
    },
    OpcodeSpec {
        code: 901,
        mnemonic: "FLOW_NODE",
        category: OpcodeCategory::EventFlow,
        format: OperandFormat::SingleString,
        description: "Mark Toradora flowchart node ID (BRN/NOD)",
    },
    OpcodeSpec {
        code: 902,
        mnemonic: "FLOW_REQ",
        category: OpcodeCategory::EventFlow,
        format: OperandFormat::SingleString,
        description: "Mark Toradora flowchart requirement / checkpoint tag (RQ_*)",
    },
    OpcodeSpec {
        code: 904,
        mnemonic: "ITEM_EVENT",
        category: OpcodeCategory::EventFlow,
        format: OperandFormat::SingleString,
        description: "Trigger Toradora item discovery/acquisition event (D_ITM_*)",
    },
    // --- 10xx: Calendar, Clock, Save & System Modes ---
    OpcodeSpec {
        code: 1000,
        mnemonic: "SYS_TRANSITION",
        category: OpcodeCategory::CalendarSystem,
        format: OperandFormat::MixedWords,
        description: "Gen 1.1 time/period marker; Gen 2.x screen/UI transition parameters",
    },
    OpcodeSpec {
        code: 1001,
        mnemonic: "SYS_CLOCK_END",
        category: OpcodeCategory::CalendarSystem,
        format: OperandFormat::FixedI32,
        description: "Toradora clock/schedule step completion",
    },
    OpcodeSpec {
        code: 1002,
        mnemonic: "SYS_SAVE_ALLOW",
        category: OpcodeCategory::CalendarSystem,
        format: OperandFormat::FixedI32,
        description: "Configure save/backlog/skip permission flags",
    },
    OpcodeSpec {
        code: 1003,
        mnemonic: "SYS_MODE",
        category: OpcodeCategory::CalendarSystem,
        format: OperandFormat::MixedWords,
        description: "Gen 1.1 scenario mode flag; Gen 2.x float speed/timing parameter",
    },
    OpcodeSpec {
        code: 1004,
        mnemonic: "SYS_CALENDAR",
        category: OpcodeCategory::CalendarSystem,
        format: OperandFormat::FixedI32,
        description: "Toradora calendar date set (slot, month, day)",
    },
    OpcodeSpec {
        code: 1005,
        mnemonic: "SYS_ROUTE_FLAG",
        category: OpcodeCategory::CalendarSystem,
        format: OperandFormat::FixedI32,
        description: "Toradora route/ending system trigger",
    },
    // --- 11xx: Toradora Map & Room Navigation ---
    OpcodeSpec {
        code: 1100,
        mnemonic: "MAP_COMMIT",
        category: OpcodeCategory::MapNavigation,
        format: OperandFormat::FixedI32,
        description: "Commit/launch Toradora map screen selection",
    },
    OpcodeSpec {
        code: 1101,
        mnemonic: "MAP_EVENT_LABEL",
        category: OpcodeCategory::MapNavigation,
        format: OperandFormat::SingleString,
        description: "Register Toradora map character/transition event label",
    },
    OpcodeSpec {
        code: 1102,
        mnemonic: "MAP_PIN",
        category: OpcodeCategory::MapNavigation,
        format: OperandFormat::MapLocation,
        description: "Place Toradora map location pin (name, x, y)",
    },
    // --- 13xx–19xx: Oreimo Gen 2.x O.I.S., Tsukkomi, Live2D & UI ---
    OpcodeSpec {
        code: 1300,
        mnemonic: "OIS_MODE",
        category: OpcodeCategory::OreimoOis,
        format: OperandFormat::FixedI32,
        description: "Configure Oreimo Interactive System (O.I.S.) state/topic bar",
    },
    OpcodeSpec {
        code: 1301,
        mnemonic: "OIS_CHOICE",
        category: OpcodeCategory::OreimoOis,
        format: OperandFormat::OisChoice,
        description: "Present Oreimo O.I.S. icon choice prompt (indexed in zz2.tmp)",
    },
    OpcodeSpec {
        code: 1400,
        mnemonic: "OIS_TSUKKOMI",
        category: OpcodeCategory::OreimoOis,
        format: OperandFormat::OisTsukkomi,
        description: "Launch Oreimo timed Tsukkomi cut-in interactive prompt",
    },
    OpcodeSpec {
        code: 1500,
        mnemonic: "LIVE2D_CMD",
        category: OpcodeCategory::Live2D,
        format: OperandFormat::Live2dCommand,
        description: "Live2D 1.x portrait command dispatch (load/motion/pos/scale/tint)",
    },
    OpcodeSpec {
        code: 1600,
        mnemonic: "OREIMO_CLUE_UI",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::OreimoDocumentUi,
        description: "Oreimo 1 deduction/clue topic overlay text",
    },
    OpcodeSpec {
        code: 1700,
        mnemonic: "OREIMO_MAIL_UI",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::OreimoDocumentUi,
        description: "Oreimo 1 mail/blog/BBS article viewer",
    },
    OpcodeSpec {
        code: 1800,
        mnemonic: "OREIMO_SYS_MODE",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::FixedI32,
        description: "Oreimo system/gallery/eyecatch/O.I.S. mode switch",
    },
    OpcodeSpec {
        code: 1900,
        mnemonic: "OREIMO2_EXT",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::FixedI32,
        description: "Oreimo Tsuzuku Disc 2 / Gen 2.0b UI mode command",
    },
    // --- Gen 2.0b (Suzumiya Haruhi no Tsuisou) S.O.S. II & Phase-Jump Opcodes ---
    OpcodeSpec {
        code: 107,
        mnemonic: "COND_CHOICE",
        category: OpcodeCategory::Dialogue,
        format: OperandFormat::ChoiceMenu,
        description: "Gen 2.0b conditional player choice menu (flag-gated choices)",
    },
    OpcodeSpec {
        code: 405,
        mnemonic: "SCREEN_FX_20B",
        category: OpcodeCategory::CameraEffect,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0b screen/camera transition effect (sub, mode, frames, param)",
    },
    OpcodeSpec {
        code: 408,
        mnemonic: "CAMERA_ZOOM_F",
        category: OpcodeCategory::CameraEffect,
        format: OperandFormat::MixedWords,
        description: "Gen 2.0b float camera pan/zoom (sub=0..2)",
    },
    OpcodeSpec {
        code: 1200,
        mnemonic: "TIMELINE_MODE",
        category: OpcodeCategory::EventFlow,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0b timeline / bookmark flowchart mode switch",
    },
    OpcodeSpec {
        code: 1701,
        mnemonic: "SOS2_TOPIC_FLAG",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0b S.O.S. II topic unlock (sub=1) or complete (sub=2)",
    },
    OpcodeSpec {
        code: 1702,
        mnemonic: "SOS2_BEGIN",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0b begin S.O.S. II interactive conversation",
    },
    OpcodeSpec {
        code: 1703,
        mnemonic: "SOS2_END",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0b end S.O.S. II interactive conversation",
    },
    OpcodeSpec {
        code: 1704,
        mnemonic: "SOS2_ACTOR_SLOTS",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0b S.O.S. II Union scene actor slot binding list",
    },
    OpcodeSpec {
        code: 1705,
        mnemonic: "SOS2_CAMERA",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::MixedWords,
        description: "Gen 2.0b S.O.S. II 3D Union camera (eye/rot/fov)",
    },
    OpcodeSpec {
        code: 1706,
        mnemonic: "SOS2_ACTOR_CMD",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::Sos2ActorCmd,
        description: "Gen 2.0b S.O.S. II Union 3D actor TRS/posture/expression/lip-sync command",
    },
    OpcodeSpec {
        code: 2200,
        mnemonic: "ENDING_COMPLETE",
        category: OpcodeCategory::EventFlow,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0b ending / timeline completion marker",
    },
    // --- Gen 2.0c (Haganai Portable) BG FX, Neighbor's Club AAA & Mode Opcodes ---
    OpcodeSpec {
        code: 226,
        mnemonic: "DUAL_BG_EFFECT",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0c dual background transition/effect (0, 3, 2, id_a, id_b, 0)",
    },
    OpcodeSpec {
        code: 227,
        mnemonic: "BG_PRELOAD",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0c preload/clear dual background slot IDs (bg_id_a, bg_id_b)",
    },
    OpcodeSpec {
        code: 229,
        mnemonic: "LAYER_FX_229",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0c layer overlay FX transition (mode, duration_ms, ...)",
    },
    OpcodeSpec {
        code: 1007,
        mnemonic: "AAA_SLOT_BIND",
        category: OpcodeCategory::NeighborsClub,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0c bind Neighbor's Club AAA slot to character ID (slot, char_id)",
    },
    OpcodeSpec {
        code: 1008,
        mnemonic: "AAA_SLOT_CLEAR",
        category: OpcodeCategory::NeighborsClub,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0c clear Neighbor's Club AAA character slot (slot, 0)",
    },
    OpcodeSpec {
        code: 1010,
        mnemonic: "AAA_RESULT_SCORE",
        category: OpcodeCategory::NeighborsClub,
        format: OperandFormat::HaganaiAaaResult,
        description: "Gen 2.0c finalize AAA prompt with per-option jump targets & default target",
    },
    OpcodeSpec {
        code: 1011,
        mnemonic: "AAA_SLOT_VIS",
        category: OpcodeCategory::NeighborsClub,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0c set AAA slot visibility/alpha (slot, alpha, param, flag)",
    },
    OpcodeSpec {
        code: 1012,
        mnemonic: "AAA_DIALOGUE",
        category: OpcodeCategory::NeighborsClub,
        format: OperandFormat::HaganaiAaaDialogue,
        description: "Gen 2.0c timed floating AAA speech bubble synced to voice/motion",
    },
    OpcodeSpec {
        code: 1013,
        mnemonic: "AAA_CHOICE",
        category: OpcodeCategory::NeighborsClub,
        format: OperandFormat::HaganaiAaaChoice,
        description: "Gen 2.0c register AAA real-time conversation choice option",
    },
    OpcodeSpec {
        code: 1014,
        mnemonic: "AAA_EXPR_PRESET",
        category: OpcodeCategory::NeighborsClub,
        format: OperandFormat::HaganaiAaaExprPreset,
        description: "Gen 2.0c configure AAA character expression preset table",
    },
    OpcodeSpec {
        code: 1015,
        mnemonic: "AAA_L2D_BIND",
        category: OpcodeCategory::NeighborsClub,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0c bind AAA character slot to Live2D model slot",
    },
    OpcodeSpec {
        code: 1016,
        mnemonic: "AAA_SLOT_OFFSET",
        category: OpcodeCategory::NeighborsClub,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0c set AAA character slot screen offset (slot, ox, oy)",
    },
    OpcodeSpec {
        code: 1017,
        mnemonic: "AAA_SLOT_ORDER",
        category: OpcodeCategory::NeighborsClub,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0c set AAA character slot draw/voice order parameter",
    },
    OpcodeSpec {
        code: 1019,
        mnemonic: "AAA_SLOT_SCALE",
        category: OpcodeCategory::NeighborsClub,
        format: OperandFormat::MixedWords,
        description: "Gen 2.0c set AAA character slot scale factors (slot, f32 sx, f32 sy)",
    },
    OpcodeSpec {
        code: 1026,
        mnemonic: "AAA_MOTION_CUE",
        category: OpcodeCategory::NeighborsClub,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0c trigger AAA Live2D motion cue (slot, motion_id, duration_ms)",
    },
    OpcodeSpec {
        code: 1027,
        mnemonic: "AAA_EXPR_CUE",
        category: OpcodeCategory::NeighborsClub,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0c trigger AAA Live2D expression cue (slot, expr_id, duration_ms)",
    },
    OpcodeSpec {
        code: 1901,
        mnemonic: "TOMO_RANK_CHECK",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::FixedI32,
        description: "Gen 2.0c populate Tomo-chan Zannen-do rank score into L[997]",
    },
    // --- Gen 1.1b (Ookami Kakushi) Opcodes ---
    OpcodeSpec {
        code: 101,
        mnemonic: "CHOICE_101",
        category: OpcodeCategory::Dialogue,
        format: OperandFormat::ChoiceMenu,
        description: "Gen 1.1b / Gen 2.2 player choice menu (indexed in zz2.tmp)",
    },
    OpcodeSpec {
        code: 102,
        mnemonic: "PAGE_WAIT",
        category: OpcodeCategory::Dialogue,
        format: OperandFormat::FixedI32,
        description: "Gen 1.1b page break wait / Gen 2.2 message sync (0, 0)",
    },
    OpcodeSpec {
        code: 207,
        mnemonic: "LAYER_207_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Gen 1.1b auxiliary image layer (slot 207)",
    },
    OpcodeSpec {
        code: 210,
        mnemonic: "LAYER_210_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Gen 1.1b auxiliary image layer (slot 210)",
    },
    OpcodeSpec {
        code: 217,
        mnemonic: "LAYER_217_SET",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::ImageLayer,
        description: "Gen 1.1b auxiliary image layer (slot 217)",
    },
    OpcodeSpec {
        code: 222,
        mnemonic: "LAYER_GROUP_BEGIN",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::FixedI32,
        description: "Gen 1.1b begin paired layer setup group (group_id, 0)",
    },
    OpcodeSpec {
        code: 224,
        mnemonic: "LAYER_GROUP_END",
        category: OpcodeCategory::VisualLayer,
        format: OperandFormat::FixedI32,
        description: "Gen 1.1b end paired layer setup group (group_id, 0)",
    },
    OpcodeSpec {
        code: 403,
        mnemonic: "SCREEN_FX_403",
        category: OpcodeCategory::CameraEffect,
        format: OperandFormat::FixedI32,
        description: "Gen 1.1b paired screen filter/vignette toggle (6 i32 params)",
    },
    OpcodeSpec {
        code: 708,
        mnemonic: "ALT_SCENE_MARK",
        category: OpcodeCategory::ScriptSystem,
        format: OperandFormat::FixedI32,
        description: "Gen 1.1b alternate-branch script marker (matches loadscriptimage col[5])",
    },
    OpcodeSpec {
        code: 709,
        mnemonic: "ACTPEDIA_UNLOCK",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::ActpediaUnlock,
        description: "Gen 1.1b unlock/update Actpedia entry (ap_id, update_level, utf16 message)",
    },
    // --- Gen 2.2 (Henneko) Opcodes ---
    OpcodeSpec {
        code: 450,
        mnemonic: "SCREEN_FX_450",
        category: OpcodeCategory::CameraEffect,
        format: OperandFormat::FixedI32,
        description: "Gen 2.2 screen blur/distortion effect (enable, mode, param, a, b, 0)",
    },
    OpcodeSpec {
        code: 512,
        mnemonic: "CHARA_RGB_TINT",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::PortraitTint,
        description: "Gen 2.2 2D portrait lighting RGB tint (u16 r, g, b)",
    },
    OpcodeSpec {
        code: 513,
        mnemonic: "CHARA_SLOT_CLEAR",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::PortraitParam,
        description: "Gen 2.2 portrait slot hide/clear trigger (slot, 0)",
    },
    OpcodeSpec {
        code: 515,
        mnemonic: "CHARA_STATE_515",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::FixedI32,
        description: "Gen 2.2 portrait state/accessory parameter (0, slot, val, -1, -1, -1)",
    },
    OpcodeSpec {
        code: 516,
        mnemonic: "CHARA_MODE_516",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::FixedI16,
        description: "Gen 2.2 special portrait mode toggle (slot, enable, param, ...)",
    },
    OpcodeSpec {
        code: 714,
        mnemonic: "SCREEN_ZOOM_714",
        category: OpcodeCategory::CameraEffect,
        format: OperandFormat::FixedI32,
        description: "Gen 2.2 screen offset/zoom/fade (a, b, duration_ms, ...)",
    },
    OpcodeSpec {
        code: 1006,
        mnemonic: "TIMED_CHOICE",
        category: OpcodeCategory::Dialogue,
        format: OperandFormat::TimedChoice,
        description: "Gen 2.2 6s timed choice prompt (indexed in zz2.tmp)",
    },
    OpcodeSpec {
        code: 1009,
        mnemonic: "MANPU_OVERLAY",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::ManpuOverlay,
        description: "Gen 2.2 Manpu anime emoticon overlay (manpu_id 0..18, slot, ox, oy, flag); Gen 3.0 3D stage load (stage_name via Gen3ActorCmd)",
    },
    OpcodeSpec {
        code: 1080,
        mnemonic: "LIVE2D_CMD_1080",
        category: OpcodeCategory::Live2D,
        format: OperandFormat::Live2dCommand,
        description: "Gen 2.2 renumbered Live2D 1.x command dispatch (same schema as OP 1500)",
    },
    // --- Gen 3.0 (PS3 PhyreEngine) Opcodes ---
    OpcodeSpec {
        code: 303,
        mnemonic: "WIN_SYNC_303",
        category: OpcodeCategory::TextWindow,
        format: OperandFormat::FixedI32,
        description: "Gen 3.0 text window sync marker (0, 0)",
    },
    OpcodeSpec {
        code: 509,
        mnemonic: "CHARA_PARAM_509",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::Gen3Portrait,
        description: "Gen 3.0 2D portrait parameter op (slot, mode, flag, param)",
    },
    OpcodeSpec {
        code: 510,
        mnemonic: "CHARA_PARAM_510",
        category: OpcodeCategory::Portrait,
        format: OperandFormat::Gen3Portrait,
        description: "Gen 3.0 2D portrait parameter op (slot, mode, flag, param)",
    },
    OpcodeSpec {
        code: 718,
        mnemonic: "TABLE_SELECT_718",
        category: OpcodeCategory::ControlFlow,
        format: OperandFormat::Gen3TableSelect,
        description: "Gen 3.0 12-entry season/time table selector (out_var, idx_var, table[])",
    },
    OpcodeSpec {
        code: 721,
        mnemonic: "ROUTE_UI_721",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::Gen3RouteUi,
        description: "Gen 3.0 route summary / confirmation UI prompt",
    },
    OpcodeSpec {
        code: 1018,
        mnemonic: "GEN3_STATE_1018",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::FixedI32,
        description: "Gen 3.0 ADV fixed-word state command",
    },
    OpcodeSpec {
        code: 1020,
        mnemonic: "GEN3_STATE_1020",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::FixedI32,
        description: "Gen 3.0 ADV fixed-word state command",
    },
    OpcodeSpec {
        code: 1021,
        mnemonic: "GEN3_STATE_1021",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::FixedI32,
        description: "Gen 3.0 ADV fixed-word state command",
    },
    OpcodeSpec {
        code: 1022,
        mnemonic: "PHYRE_COSTUME_TABLE",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::Gen3ActorCmd,
        description: "Gen 3.0 3D character costume table (chara, var_expr, labels[])",
    },
    OpcodeSpec {
        code: 1023,
        mnemonic: "PHYRE_FACE_EXPR",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::Gen3ActorCmd,
        description: "Gen 3.0 3D facial expression (chara, expr_name)",
    },
    OpcodeSpec {
        code: 1024,
        mnemonic: "GEN3_STATE_1024",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::FixedI32,
        description: "Gen 3.0 ADV fixed-word state command",
    },
    OpcodeSpec {
        code: 1025,
        mnemonic: "PHYRE_ACTOR_SHOW",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::Gen3ActorCmd,
        description: "Gen 3.0 3D character commit / show (chara)",
    },
    OpcodeSpec {
        code: 1028,
        mnemonic: "PHYRE_ACTOR_ACCESSORY",
        category: OpcodeCategory::MotionPortrait,
        format: OperandFormat::Gen3ActorCmd,
        description: "Gen 3.0 3D character accessory / state (chara, a, b)",
    },
    OpcodeSpec {
        code: 1031,
        mnemonic: "GEN3_STATE_1031",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::FixedI32,
        description: "Gen 3.0 ADV fixed-word state command",
    },
    OpcodeSpec {
        code: 1032,
        mnemonic: "GEN3_STATE_1032",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::FixedI32,
        description: "Gen 3.0 ADV fixed-word state command",
    },
    OpcodeSpec {
        code: 1033,
        mnemonic: "GEN3_STATE_1033",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::FixedI32,
        description: "Gen 3.0 ADV fixed-word state command",
    },
    OpcodeSpec {
        code: 2201,
        mnemonic: "INSTALL_UI_2201",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::Gen3InstallUi,
        description: "Gen 3.0 PS3 install screen UI command",
    },
    OpcodeSpec {
        code: 2202,
        mnemonic: "INSTALL_UI_2202",
        category: OpcodeCategory::GameUi,
        format: OperandFormat::Gen3InstallUi,
        description: "Gen 3.0 PS3 install screen UI command",
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn opcode_table_has_161_unique_entries() {
        let mut codes = BTreeSet::new();
        for spec in ALL_OPCODES {
            assert!(codes.insert(spec.code), "duplicate opcode {}", spec.code);
        }
        assert_eq!(codes.len(), 161);
        let tbl = OpcodeTable::for_generation(EngineGeneration::Gen2_1);
        assert_eq!(tbl.lookup(100).unwrap().mnemonic, "MSG");
        assert_eq!(tbl.lookup(713).unwrap().mnemonic, "PLACE_DISPLAY");
        assert_eq!(tbl.lookup(1500).unwrap().mnemonic, "LIVE2D_CMD");
        let tbl20b = OpcodeTable::for_generation(EngineGeneration::Gen2_0b);
        assert!(!tbl20b.has_gen2_dialogue_header());
        assert!(tbl20b.is_gen20b());
        assert!(!tbl20b.is_gen20c());
        assert_eq!(tbl20b.lookup(1706).unwrap().mnemonic, "SOS2_ACTOR_CMD");
        assert_eq!(tbl20b.lookup(2200).unwrap().mnemonic, "ENDING_COMPLETE");
        let tbl20c = OpcodeTable::for_generation(EngineGeneration::Gen2_0c);
        assert!(tbl20c.has_gen2_dialogue_header());
        assert!(tbl20c.is_gen20c());
        assert!(!tbl20c.is_gen20b());
        assert_eq!(tbl20c.lookup(226).unwrap().mnemonic, "DUAL_BG_EFFECT");
        assert_eq!(tbl20c.lookup(1010).unwrap().mnemonic, "AAA_RESULT_SCORE");
        assert_eq!(tbl20c.lookup(1012).unwrap().mnemonic, "AAA_DIALOGUE");
        assert_eq!(tbl20c.lookup(1019).unwrap().mnemonic, "AAA_SLOT_SCALE");
        assert_eq!(tbl20c.lookup(1901).unwrap().mnemonic, "TOMO_RANK_CHECK");
        let tbl30 = OpcodeTable::for_generation(EngineGeneration::Gen3_0);
        assert!(tbl30.is_gen30());
        assert!(!tbl30.has_gen2_dialogue_header());
        for code in [
            0u16, 1, 100, 101, 102, 200, 201, 202, 203, 206, 207, 208, 300, 301, 303, 500, 502,
            503, 506, 507, 508, 509, 510, 511, 600, 601, 604, 605, 702, 703, 704, 705, 706, 707,
            718, 721, 1003, 1004, 1005, 1006, 1007, 1008, 1009, 1010, 1011, 1012, 1014, 1015, 1016,
            1017, 1018, 1019, 1020, 1021, 1022, 1023, 1024, 1025, 1026, 1027, 1028, 1031, 1032,
            1033, 1600, 1705, 2201, 2202,
        ] {
            assert!(
                tbl30.lookup(code).is_some(),
                "missing Gen 3.0 opcode {code}"
            );
        }
        assert!(tbl.lookup(9999).is_none());
    }
}
