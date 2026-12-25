use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use ogw_vfs::EngineGeneration;
use serde::{Deserialize, Serialize};

use crate::dialogue::DialogueLine;
use crate::error::{Result, ScriptError};
use crate::ir::{IrInstruction, IrOp, IrScript};
use crate::obj::{AssignOp, ChoiceOption, CompareOp, CondClause, ObjOperands, VarScope};
use crate::text::decode_shift_jis;

pub const OBJ_V1_MAGIC: &[u8; 4] = b"OBJ\0";
pub const BTD_MAGIC: &[u8; 4] = b"BTD\0";

/// Verified Gen 1.0 (*Suzumiya Haruhi no Yakusoku*) speaker IDs used by `0x3d` (`TEXTBOX_SPEAKER`).
pub fn yakusoku_speaker_name(speaker_id: u16) -> Option<&'static str> {
    match speaker_id {
        1 => Some("キョン"),
        2 => Some("ハルヒ"),
        3 => Some("朝比奈さん"),
        4 => Some("長門"),
        5 => Some("古泉"),
        6 => Some("鶴屋さん"),
        7 => Some("シャミセン"),
        8 => Some("クラスメイト"),
        9 => Some("谷口"),
        10 => Some("国木田"),
        11 => Some("キミドリさん"),
        12 => Some("朝比奈さん(大)"),
        13 => Some("コンピ研部長"),
        14 => Some("先生"),
        15 => Some("生徒"),
        16 => Some("キョンの妹"),
        99 => None, // Narration
        _ => None,
    }
}

/// Decoded Gen 1.0 `OBJ\0` instruction.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObjV1Instruction {
    pub index: usize,
    pub offset: usize,
    pub byte_len: usize,
    pub opcode: u8,
    pub mnemonic: String,
    pub subcmd: Option<u8>,
    pub text: Option<String>,
    pub rel_target_offset: Option<usize>,
    pub target_index: Option<usize>,
    pub raw_args: Vec<u8>,
}

/// Complete parsed Gen 1.0 (`OBJ\0`) compact bytecode script (`data/script/s_*.dat`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObjV1Script {
    pub file_size: u32,
    pub instructions: Vec<ObjV1Instruction>,
}

impl ObjV1Script {
    /// Returns true if `data` starts with the Gen 1.0 `OBJ\0` magic header.
    pub fn is_obj_v1(data: &[u8]) -> bool {
        data.len() >= 8 && &data[0..4] == OBJ_V1_MAGIC
    }

    /// Parses a Gen 1.0 `OBJ\0` script buffer with 100% opcode coverage (all 71 verified opcodes).
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 8 || &data[0..4] != OBJ_V1_MAGIC {
            return Err(ScriptError::InvalidObj(
                "missing Gen 1.0 OBJ\\0 header".into(),
            ));
        }
        let file_size = u32::from_le_bytes(data[4..8].try_into().unwrap());
        let end = (file_size as usize).min(data.len());
        let mut pos = 8usize;
        let mut instructions = Vec::new();
        let mut off_to_idx: HashMap<usize, usize> = HashMap::new();

        while pos < end {
            let start = pos;
            let op = data[pos];
            pos += 1;

            let mut subcmd = None;
            let mut text = None;
            let mut rel_target_offset = None;
            let raw_start = pos;

            let read_str = |p: &mut usize| -> Result<String> {
                if *p + 2 > end {
                    return Err(ScriptError::InvalidObj(format!(
                        "OBJ v1 string length OOB at 0x{:x} (op=0x{op:02x})",
                        *p
                    )));
                }
                let slen = u16::from_le_bytes([data[*p], data[*p + 1]]) as usize;
                *p += 2;
                if *p + slen > end {
                    return Err(ScriptError::InvalidObj(format!(
                        "OBJ v1 string bytes ({slen}) OOB at 0x{:x} (op=0x{op:02x})",
                        *p
                    )));
                }
                let s = decode_shift_jis(&data[*p..*p + slen]);
                *p += slen;
                Ok(s)
            };

            let read_sub = |p: &mut usize| -> Result<u8> {
                if *p >= end {
                    return Err(ScriptError::InvalidObj(format!(
                        "OBJ v1 subcmd OOB at 0x{:x} (op=0x{op:02x})",
                        *p
                    )));
                }
                let s = data[*p];
                *p += 1;
                Ok(s)
            };

            let skip = |p: &mut usize, n: usize| -> Result<()> {
                if *p + n > end {
                    return Err(ScriptError::InvalidObj(format!(
                        "OBJ v1 operand ({n} B) OOB at 0x{:x} (op=0x{op:02x})",
                        *p
                    )));
                }
                *p += n;
                Ok(())
            };

            let read_rel_i16 = |p: &mut usize| -> Result<usize> {
                if *p + 2 > end {
                    return Err(ScriptError::InvalidObj(format!(
                        "OBJ v1 rel i16 OOB at 0x{:x} (op=0x{op:02x})",
                        *p
                    )));
                }
                let rel = i16::from_le_bytes([data[*p], data[*p + 1]]) as isize;
                *p += 2;
                let tgt = (*p as isize) + rel;
                if tgt < 8 || (tgt as usize) > end {
                    return Err(ScriptError::InvalidObj(format!(
                        "OBJ v1 relative target 0x{tgt:x} out of range (op=0x{op:02x} at 0x{start:x})"
                    )));
                }
                Ok(tgt as usize)
            };

            let mnemonic = match op {
                0x00 => "END",
                0x01 => {
                    text = Some(read_str(&mut pos)?);
                    "PRINT_TEXT"
                }
                0x03 => {
                    text = Some(read_str(&mut pos)?);
                    "PLAY_VOICE"
                }
                0x11 => {
                    skip(&mut pos, 3)?;
                    text = Some(read_str(&mut pos)?);
                    rel_target_offset = Some(read_rel_i16(&mut pos)?);
                    "CHOICE_ITEM"
                }
                0x12 => {
                    skip(&mut pos, 5)?;
                    rel_target_offset = Some(read_rel_i16(&mut pos)?);
                    "IF_FLAG_CONST"
                }
                0x13 => {
                    rel_target_offset = Some(read_rel_i16(&mut pos)?);
                    "JMP"
                }
                0x14 => {
                    rel_target_offset = Some(read_rel_i16(&mut pos)?);
                    "CALL"
                }
                0x15 => "RET",
                0x16 => "END_SCENE",
                0x17 => "RETURN_SOS",
                0x18 => {
                    text = Some(read_str(&mut pos)?);
                    "JMP_SCRIPT"
                }
                0x1a => "PRELOAD_BEGIN",
                0x1b => "PRELOAD_END",
                0x1c => "CHOICE_BEGIN",
                0x1d => {
                    skip(&mut pos, 1)?;
                    "CHOICE_END"
                }
                0x1e => {
                    skip(&mut pos, 5)?;
                    rel_target_offset = Some(read_rel_i16(&mut pos)?);
                    "IF_FLAG_FLAG"
                }
                0x20 => {
                    skip(&mut pos, 2)?;
                    "SOS_TALK"
                }
                0x21 => {
                    text = Some(read_str(&mut pos)?);
                    "LOAD_MAP"
                }
                0x30 => {
                    skip(&mut pos, 4)?;
                    "MP_POSE_CMD"
                }
                0x31 => "RETURN_TITLE",
                0x32 => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    match s {
                        0 => skip(&mut pos, 8)?,
                        1 => skip(&mut pos, 10)?,
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "CHARA_SHOW"
                }
                0x33 => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    match s {
                        0 => skip(&mut pos, 2)?,
                        1 => skip(&mut pos, 6)?,
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "CHARA_HIDE"
                }
                0x34 => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    skip(&mut pos, 7)?;
                    "CHARA_MOVE"
                }
                0x35 => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    match s {
                        0 => skip(&mut pos, 3)?,
                        1 => skip(&mut pos, 2)?,
                        2 => {}
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "CHARA_RES"
                }
                0x36 => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    text = Some(read_str(&mut pos)?);
                    match s {
                        0 => skip(&mut pos, 9)?,
                        2 => skip(&mut pos, 5)?,
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "BG_SHOW"
                }
                0x37 => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    text = Some(read_str(&mut pos)?);
                    match s {
                        0 => skip(&mut pos, 4)?,
                        2 => {}
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "BG_HIDE"
                }
                0x38 => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    match s {
                        0 => {
                            text = Some(read_str(&mut pos)?);
                            skip(&mut pos, 2)?;
                        }
                        1 => {
                            text = Some(read_str(&mut pos)?);
                        }
                        2 => {}
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "BG_RES"
                }
                0x39 => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    text = Some(read_str(&mut pos)?);
                    match s {
                        0 => skip(&mut pos, 5)?,
                        1 => skip(&mut pos, 9)?,
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "OBJ_SHOW"
                }
                0x3a => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    text = Some(read_str(&mut pos)?);
                    match s {
                        0 => {}
                        1 => skip(&mut pos, 4)?,
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "OBJ_HIDE"
                }
                0x3c => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    match s {
                        0 => {
                            text = Some(read_str(&mut pos)?);
                            skip(&mut pos, 3)?;
                        }
                        1 => {
                            text = Some(read_str(&mut pos)?);
                        }
                        2 => {}
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "OBJ_RES"
                }
                0x3d => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    match s {
                        0 | 1 => skip(&mut pos, 4)?,
                        3 => skip(&mut pos, 2)?,
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "TEXTBOX_SPEAKER"
                }
                0x3e => {
                    skip(&mut pos, 3)?;
                    "TEXTBOX_MODE"
                }
                0x40 => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    match s {
                        0 => skip(&mut pos, 4)?,
                        2 => skip(&mut pos, 2)?,
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "LAYER_TIME_CMD"
                }
                0x52 => {
                    text = Some(read_str(&mut pos)?);
                    skip(&mut pos, 8)?;
                    "BG_SCROLL"
                }
                0x53 => {
                    text = Some(read_str(&mut pos)?);
                    skip(&mut pos, 8)?;
                    "OBJ_SCROLL"
                }
                0x56 | 0x57 => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    if s <= 0x07 {
                        skip(&mut pos, 2)?;
                    } else if s > 0x0c {
                        return Err(ScriptError::UnknownOpcode {
                            opcode: ((op as u16) << 8) | (s as u16),
                            insn_index: instructions.len(),
                            offset: start,
                        });
                    }
                    if op == 0x56 {
                        "FADE_IN"
                    } else {
                        "FADE_OUT"
                    }
                }
                0x59 => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    match s {
                        0..=2 => skip(&mut pos, 4)?,
                        3 => {}
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "SCREEN_SHAKE"
                }
                0x5b => {
                    text = Some(read_str(&mut pos)?);
                    skip(&mut pos, 2)?;
                    "PLAY_MOVIE"
                }
                0x5c => {
                    skip(&mut pos, 3)?;
                    "EFFECT_MODE"
                }
                0x5d => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    match s {
                        0 | 1 => skip(&mut pos, 6)?,
                        2 => skip(&mut pos, 2)?,
                        3 => {}
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "SE_CMD"
                }
                0x5e => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    match s {
                        0 => {
                            text = Some(read_str(&mut pos)?);
                            skip(&mut pos, 4)?;
                        }
                        1 => skip(&mut pos, 4)?,
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "BGM_CMD"
                }
                0x60 => {
                    skip(&mut pos, 5)?;
                    "FLAG_OP"
                }
                0x61 => {
                    skip(&mut pos, 3)?;
                    "WAIT"
                }
                0x62 => {
                    skip(&mut pos, 4)?;
                    "SYS_CMD_62"
                }
                0x63 => {
                    skip(&mut pos, 2)?;
                    "SYS_CMD_63"
                }
                0x64 => {
                    skip(&mut pos, 6)?;
                    "SYS_CMD_64"
                }
                0x65 => "VOICE_SYNC",
                0x66 => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    match s {
                        0 => skip(&mut pos, 3)?,
                        1 | 2 => {}
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "MP_EXPR"
                }
                0x67 => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    match s {
                        0 => {}
                        1 => skip(&mut pos, 9)?,
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "MP_HEAD_GAZE"
                }
                0x68 => {
                    skip(&mut pos, 1)?;
                    "MP_FLAG"
                }
                0x69 => {
                    text = Some(read_str(&mut pos)?);
                    "PLAY_MP_VOICE"
                }
                0x6a => {
                    skip(&mut pos, 2)?;
                    "MP_MOOD_DELTA"
                }
                0x6b => {
                    skip(&mut pos, 3)?;
                    "MP_TENSION_SET"
                }
                0x6c => "MP_SYNC",
                0x6f => {
                    let s = read_sub(&mut pos)?;
                    subcmd = Some(s);
                    match s {
                        0 => skip(&mut pos, 1)?,
                        1 => {}
                        _ => {
                            return Err(ScriptError::UnknownOpcode {
                                opcode: ((op as u16) << 8) | (s as u16),
                                insn_index: instructions.len(),
                                offset: start,
                            });
                        }
                    }
                    "SYS_CMD_6F"
                }
                0x71 => "SYS_CMD_71",
                0x72 => {
                    skip(&mut pos, 1)?;
                    "SYS_CMD_72"
                }
                0x73 => {
                    skip(&mut pos, 1)?;
                    "CG_MODE_73"
                }
                0x74 => {
                    skip(&mut pos, 1)?;
                    "SCENE_MODE_74"
                }
                0x75 => {
                    text = Some(read_str(&mut pos)?);
                    "CHAPTER_TITLE"
                }
                0x76 => {
                    skip(&mut pos, 1)?;
                    "EFFECT_CMD_76"
                }
                0x77 => {
                    skip(&mut pos, 4)?;
                    "MSG_READ_ID"
                }
                0x78 => {
                    skip(&mut pos, 2)?;
                    "SYS_CMD_78"
                }
                0x79 => "SYS_CMD_79",
                0x7a => "SYS_CMD_7A",
                0x7b => "SYS_CMD_7B",
                0x7c => {
                    skip(&mut pos, 2)?;
                    "ENDING_UNLOCK"
                }
                0x7d => "SYS_CMD_7D",
                0x7e => "SYS_CMD_7E",
                0x7f => "SYS_CMD_7F",
                _ => {
                    return Err(ScriptError::UnknownOpcode {
                        opcode: u16::from(op),
                        insn_index: instructions.len(),
                        offset: start,
                    });
                }
            };

            let idx = instructions.len();
            off_to_idx.insert(start, idx);
            instructions.push(ObjV1Instruction {
                index: idx,
                offset: start,
                byte_len: pos - start,
                opcode: op,
                mnemonic: mnemonic.to_string(),
                subcmd,
                text,
                rel_target_offset,
                target_index: None,
                raw_args: data[raw_start..pos].to_vec(),
            });
        }

        // Resolve all relative byte offsets into instruction indices
        for insn in &mut instructions {
            if let Some(tgt_off) = insn.rel_target_offset {
                let tgt_idx = off_to_idx.get(&tgt_off).copied().ok_or_else(|| {
                    ScriptError::InvalidObj(format!(
                        "OBJ v1 {} at 0x{:x} jumps to non-instruction offset 0x{:x}",
                        insn.mnemonic, insn.offset, tgt_off
                    ))
                })?;
                insn.target_index = Some(tgt_idx);
            }
        }

        Ok(Self {
            file_size,
            instructions,
        })
    }

    /// Returns unique opcode histogram (`opcode -> count`).
    pub fn opcode_histogram(&self) -> BTreeMap<u8, usize> {
        let mut map = BTreeMap::new();
        for insn in &self.instructions {
            *map.entry(insn.opcode).or_insert(0) += 1;
        }
        map
    }

    /// Formats a human-readable disassembly of this Gen 1.0 `OBJ\0` script.
    pub fn disassemble(&self, limit: Option<usize>) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "; Guyzware Gen 1.0 OBJ\\0 | insns={} | size={}",
            self.instructions.len(),
            self.file_size
        );
        let max = limit.unwrap_or(self.instructions.len());
        for insn in self.instructions.iter().take(max) {
            let sub = insn.subcmd.map(|s| format!(" sub={s}")).unwrap_or_default();
            let tgt = insn
                .target_index
                .map(|t| format!(" -> @{t}"))
                .unwrap_or_default();
            let txt = insn
                .text
                .as_deref()
                .map(|t| format!(" {t:?}"))
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "{:05} [0x{:06x}] {:<18} (0x{:02x}){sub}{tgt}{txt}",
                insn.index, insn.offset, insn.mnemonic, insn.opcode
            );
        }
        out
    }

    /// Lowers this Gen 1.0 `OBJ\0` script 1:1 into unified `IrScript` so `ScriptVm`
    /// executes Yakusoku scripts natively while preserving exact instruction indices.
    pub fn to_ir(&self, script_id: Option<usize>, name: Option<String>) -> IrScript {
        let mut ir_insns = Vec::with_capacity(self.instructions.len());
        let mut last_speaker_id: i16 = -1;

        for (i, insn) in self.instructions.iter().enumerate() {
            let op = match insn.opcode {
                0x00 | 0x16 | 0x31 => IrOp::Return,
                0x15 => IrOp::RetLocal,
                0x13 => IrOp::Jump {
                    target_insn: insn.target_index.unwrap_or(i + 1),
                },
                0x14 => IrOp::CallLocal {
                    target_insn: insn.target_index.unwrap_or(i + 1),
                },
                0x18 => {
                    let target_name = insn.text.clone().unwrap_or_default();
                    IrOp::JumpScriptByName {
                        script_name: target_name,
                    }
                }
                0x12 => {
                    // IF_FLAG_CONST: u16 flag, u8 cmp, u16 val, i16 rel_jmp
                    let flag = read_u16_le(&insn.raw_args, 0);
                    let cmp_raw = insn.raw_args.get(2).copied().unwrap_or(0);
                    let val = read_u16_le(&insn.raw_args, 3) as i32;
                    let target = insn.target_index.unwrap_or(i + 1);
                    IrOp::BranchIf {
                        clause: CondClause {
                            scope: VarScope::Global,
                            var_id: u32::from(flag),
                            cmp: map_v1_compare(cmp_raw),
                            rhs_type: 2,
                            rhs_value: val,
                        },
                        target_insn: target,
                        jump_when_true: false,
                    }
                }
                0x1e => {
                    // IF_FLAG_FLAG: u16 f1, u8 cmp, u16 f2, i16 rel_jmp
                    let f1 = read_u16_le(&insn.raw_args, 0);
                    let cmp_raw = insn.raw_args.get(2).copied().unwrap_or(0);
                    let f2 = read_u16_le(&insn.raw_args, 3) as i32;
                    let target = insn.target_index.unwrap_or(i + 1);
                    IrOp::BranchIf {
                        clause: CondClause {
                            scope: VarScope::Global,
                            var_id: u32::from(f1),
                            cmp: map_v1_compare(cmp_raw),
                            rhs_type: 1,
                            rhs_value: f2,
                        },
                        target_insn: target,
                        jump_when_true: false,
                    }
                }
                0x60 => {
                    // FLAG_OP: u16 flag, u8 op (0=set, 1=add, 2=sub), u16 val
                    let flag = read_u16_le(&insn.raw_args, 0);
                    let op_raw = insn.raw_args.get(2).copied().unwrap_or(0);
                    let val = read_u16_le(&insn.raw_args, 3) as i32;
                    IrOp::SetVar {
                        scope: VarScope::Global,
                        var_id: u32::from(flag),
                        op: AssignOp::from_raw(u32::from(op_raw)),
                        rhs_scope: None,
                        value: val,
                    }
                }
                0x1c => {
                    // Collect all immediately following 0x11 CHOICE_ITEM options
                    let mut options = Vec::new();
                    let mut k = i + 1;
                    while let Some(next) = self.instructions.get(k) {
                        if next.opcode == 0x11 {
                            options.push(ChoiceOption {
                                target_insn: next.target_index.unwrap_or(k + 1) as u32,
                                text: next.text.clone().unwrap_or_default(),
                                condition: None,
                            });
                            k += 1;
                        } else {
                            break;
                        }
                    }
                    if options.is_empty() {
                        IrOp::ScriptHeader { tag: 0x1c }
                    } else {
                        IrOp::Choice {
                            options,
                            cancel_option: None,
                            is_debug_menu: false,
                        }
                    }
                }
                0x11 | 0x1d => IrOp::ScriptHeader {
                    tag: u32::from(insn.opcode),
                },
                0x3d => {
                    // TEXTBOX_SPEAKER: sub=0/1 -> (u16 speaker_id, u16 style); sub=3 -> hide
                    let sub = insn.subcmd.unwrap_or(0);
                    let spk = if sub == 3 {
                        -1
                    } else {
                        read_u16_le(&insn.raw_args, 1) as i16
                    };
                    last_speaker_id = spk;
                    IrOp::GameCommand {
                        opcode: 0x3d,
                        mnemonic: insn.mnemonic.clone(),
                        operands: ObjOperands::FixedI32(vec![i32::from(sub), i32::from(spk)]),
                    }
                }
                0x3e => {
                    let open = insn.raw_args.first().copied().unwrap_or(0) == 0;
                    IrOp::WindowTransition {
                        open,
                        duration_ms: 200,
                    }
                }
                0x01 => {
                    let raw_text = insn.text.clone().unwrap_or_default();
                    let trimmed = raw_text.trim();
                    if trimmed.is_empty() {
                        IrOp::ScriptHeader { tag: 0x01 }
                    } else {
                        let mut line = DialogueLine::parse(&raw_text);
                        if line.speaker_name.is_none() && last_speaker_id >= 0 {
                            if let Some(spk_name) = yakusoku_speaker_name(last_speaker_id as u16) {
                                line.speaker_name = Some(spk_name.to_string());
                            }
                        }
                        IrOp::ShowDialogue {
                            voice_id: -1,
                            speaker_id: last_speaker_id,
                            speaker_expr: None,
                            line,
                            auto_wait_ms: None,
                            is_notice: false,
                        }
                    }
                }
                0x5b => {
                    let filename = insn.text.clone().unwrap_or_default();
                    IrOp::PlayMovie {
                        filename,
                        skippable: true,
                    }
                }
                0x61 => {
                    // WAIT: u8 mode, u16 frames (60 fps)
                    let frames = read_u16_le(&insn.raw_args, 1);
                    let ms = (u32::from(frames) * 1000) / 60;
                    IrOp::Wait { duration_ms: ms }
                }
                0x75 => IrOp::SetChapterTitle {
                    title: insn.text.clone().unwrap_or_default(),
                },
                0x56 | 0x57 => {
                    let sub = insn.subcmd.unwrap_or(0);
                    let frames = if insn.raw_args.len() >= 3 {
                        read_u16_le(&insn.raw_args, 1)
                    } else {
                        20
                    };
                    let duration_ms = (u32::from(frames) * 1000) / 60;
                    let is_in = insn.opcode == 0x56;
                    IrOp::ScreenFade {
                        color_idx: if sub == 1 { 1 } else { 0 },
                        alpha_from: if is_in { 255 } else { 0 },
                        alpha_to: if is_in { 0 } else { 255 },
                        duration_ms,
                        mode: i32::from(sub),
                        is_flash: false,
                    }
                }
                _ => {
                    let mut args = Vec::new();
                    if let Some(s) = insn.subcmd {
                        args.push(i32::from(s));
                    }
                    // Pack numeric args cleanly for runtime handlers (BG/BGM/SE/MP/SOS/MAP/Voice)
                    let arg_start = usize::from(insn.subcmd.is_some());
                    let text_skip = if insn.text.is_some() {
                        // String was right after subcmd (except 0x11)
                        let s_pos = arg_start;
                        let slen = read_u16_le(&insn.raw_args, s_pos) as usize;
                        s_pos + 2 + slen
                    } else {
                        arg_start
                    };
                    let mut q = text_skip;
                    while q + 2 <= insn.raw_args.len() {
                        args.push(i32::from(read_u16_le(&insn.raw_args, q) as i16));
                        q += 2;
                    }
                    if q < insn.raw_args.len() {
                        args.push(i32::from(insn.raw_args[q]));
                    }
                    let operands = if let Some(ref t) = insn.text {
                        ObjOperands::NamedStringArgs {
                            tag: t.clone(),
                            args,
                        }
                    } else {
                        ObjOperands::FixedI32(args)
                    };
                    IrOp::GameCommand {
                        opcode: u16::from(insn.opcode),
                        mnemonic: insn.mnemonic.clone(),
                        operands,
                    }
                }
            };

            ir_insns.push(IrInstruction {
                source_index: i,
                opcode: u16::from(insn.opcode),
                op,
            });
        }

        IrScript {
            script_id,
            name,
            generation: EngineGeneration::Gen1_0,
            compile_timestamp: "Gen1.0-OBJ0".to_string(),
            instructions: ir_insns,
        }
    }
}

fn read_u16_le(buf: &[u8], off: usize) -> u16 {
    if off + 2 <= buf.len() {
        u16::from_le_bytes([buf[off], buf[off + 1]])
    } else {
        0
    }
}

fn map_v1_compare(raw: u8) -> CompareOp {
    match raw {
        0 => CompareOp::Eq,
        1 => CompareOp::Ne,
        2 => CompareOp::Lt,
        3 => CompareOp::Le,
        4 => CompareOp::Gt,
        5 => CompareOp::Ge,
        other => CompareOp::Unknown(u32::from(other)),
    }
}

/// Single choice entry inside a Gen 1.0 `data/mp/*.btd` (`BTD\0`) S.O.S. topic group.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BtdTopicChoice {
    pub text: String,
    pub flags: u16,
    /// Four 8-bit mood/tension weights affecting the S.O.S. mood gauge.
    pub mood_weights: [u8; 4],
    /// Target scenario script (e.g. `"s_har0101.dat"`).
    pub target_script: String,
}

/// One of 12 topic categories inside a Gen 1.0 `data/mp/*.btd` file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BtdTopicGroup {
    pub category: String,
    pub choices: Vec<BtdTopicChoice>,
    pub group_flags: [u8; 8],
}

/// Parsed Gen 1.0 (*Suzumiya Haruhi no Yakusoku*) `data/mp/*.btd` (`BTD\0` v1) S.O.S. topic table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BtdTopicTable {
    pub version: u32,
    pub groups: Vec<BtdTopicGroup>,
}

impl BtdTopicTable {
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 12 || &data[0..4] != BTD_MAGIC {
            return Err(ScriptError::InvalidObj("missing BTD\\0 magic".into()));
        }
        let version = u32::from_le_bytes(data[4..8].try_into().unwrap());
        let mut groups = Vec::new();
        let mut goff = 12usize;
        while goff + 244 <= data.len() {
            let cat_bytes = &data[goff + 212..goff + 236];
            let cat_end = cat_bytes
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(cat_bytes.len());
            let category = decode_shift_jis(&cat_bytes[..cat_end]);
            let mut group_flags = [0u8; 8];
            group_flags.copy_from_slice(&data[goff + 236..goff + 244]);

            let mut choices = Vec::with_capacity(3);
            for c in 0..3 {
                let coff = goff + c * 72;
                let txt_slice = &data[coff..coff + 48];
                let txt_end = txt_slice
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(txt_slice.len());
                let text = decode_shift_jis(&txt_slice[..txt_end]);
                let flags = u16::from_le_bytes([data[coff + 48], data[coff + 49]]);
                let mood_weights = [
                    data[coff + 50],
                    data[coff + 51],
                    data[coff + 52],
                    data[coff + 53],
                ];
                let tgt_len = if c < 2 { 18 } else { 14 };
                let tgt_slice = &data[coff + 54..coff + 54 + tgt_len];
                let tgt_end = tgt_slice
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(tgt_slice.len());
                let target_script = String::from_utf8_lossy(&tgt_slice[..tgt_end]).into_owned();
                if !text.is_empty() || !target_script.is_empty() {
                    choices.push(BtdTopicChoice {
                        text,
                        flags,
                        mood_weights,
                        target_script,
                    });
                }
            }
            if !category.is_empty() || !choices.is_empty() {
                groups.push(BtdTopicGroup {
                    category,
                    choices,
                    group_flags,
                });
            }
            goff += 244;
        }
        Ok(Self { version, groups })
    }
}

/// Single selectable event hotspot extracted from a Gen 1.0 `data/map/map*.bin` file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct YakusokuMapEvent {
    pub slot_index: usize,
    pub location_id: u16,
    pub script_name: String,
}

/// Parsed Gen 1.0 School Festival map event placement table (`data/map/map*.bin`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct YakusokuMapTable {
    pub events: Vec<YakusokuMapEvent>,
}

impl YakusokuMapTable {
    /// Extracts all length-prefixed `s_*.dat` event references from a `data/map/map*.bin` buffer.
    pub fn parse(data: &[u8]) -> Self {
        let mut events = Vec::new();
        let mut i = 0usize;
        while i + 6 < data.len() {
            if &data[i..i + 2] == b"s_" {
                let mut end = i;
                while end < data.len()
                    && (data[end].is_ascii_alphanumeric() || matches!(data[end], b'_' | b'.'))
                {
                    end += 1;
                }
                let s = String::from_utf8_lossy(&data[i..end]).into_owned();
                if s.ends_with(".dat") {
                    let loc_id = if i >= 4 {
                        u16::from_le_bytes([data[i - 4], data[i - 3]])
                    } else {
                        events.len() as u16
                    };
                    events.push(YakusokuMapEvent {
                        slot_index: events.len(),
                        location_id: loc_id,
                        script_name: s,
                    });
                    i = end;
                    continue;
                }
            }
            i += 1;
        }
        Self { events }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_lowers_synthetic_gen1_obj_v1() {
        let mut body = Vec::new();
        // 0x3d sub=0 speaker=2 (Haruhi), style=0
        body.extend_from_slice(&[0x3d, 0x00, 0x02, 0x00, 0x00, 0x00]);
        // 0x01 PRINT_TEXT "テスト" in Shift-JIS (83 65 83 58 83 67)
        body.extend_from_slice(&[0x01, 0x06, 0x00, 0x83, 0x65, 0x83, 0x58, 0x83, 0x67]);
        // 0x60 FLAG_OP flag=10, op=0 (set), val=1
        body.extend_from_slice(&[0x60, 0x0a, 0x00, 0x00, 0x01, 0x00]);
        // 0x00 END
        body.push(0x00);

        let mut blob = Vec::new();
        blob.extend_from_slice(OBJ_V1_MAGIC);
        blob.extend_from_slice(&((8 + body.len()) as u32).to_le_bytes());
        blob.extend_from_slice(&body);

        let parsed = ObjV1Script::parse(&blob).unwrap();
        assert_eq!(parsed.instructions.len(), 4);
        assert_eq!(parsed.instructions[1].mnemonic, "PRINT_TEXT");
        assert_eq!(parsed.instructions[1].text.as_deref(), Some("テスト"));

        let ir = parsed.to_ir(Some(0), Some("s_test.dat".into()));
        assert_eq!(ir.generation, EngineGeneration::Gen1_0);
        assert_eq!(ir.instructions.len(), 4);
        match &ir.instructions[1].op {
            IrOp::ShowDialogue {
                speaker_id, line, ..
            } => {
                assert_eq!(*speaker_id, 2);
                assert_eq!(line.speaker_name.as_deref(), Some("ハルヒ"));
                assert_eq!(line.plain_text(), "ハルヒテスト");
            }
            other => panic!("unexpected IR op: {other:?}"),
        }
    }

    #[test]
    fn parses_synthetic_btd_and_map_bin() {
        let mut btd = vec![0u8; 12 + 244 + 12];
        btd[0..4].copy_from_slice(BTD_MAGIC);
        btd[4..8].copy_from_slice(&1u32.to_le_bytes());
        let goff = 12;
        btd[goff..goff + 5].copy_from_slice(b"Topic");
        btd[goff + 50..goff + 54].copy_from_slice(&[1, 2, 3, 4]);
        btd[goff + 54..goff + 67].copy_from_slice(b"s_har0101.dat");
        btd[goff + 212..goff + 215].copy_from_slice(b"Cat");
        let parsed = BtdTopicTable::parse(&btd).unwrap();
        assert_eq!(parsed.version, 1);
        assert_eq!(parsed.groups.len(), 1);
        assert_eq!(parsed.groups[0].category, "Cat");
        assert_eq!(parsed.groups[0].choices[0].target_script, "s_har0101.dat");

        let map = YakusokuMapTable::parse(
            b"\x04\x00\x0e\x00s_0012nag0.dat\x06\x00\x0e\x00s_0012tur0.dat",
        );
        assert_eq!(map.events.len(), 2);
        assert_eq!(map.events[0].script_name, "s_0012nag0.dat");
        assert_eq!(map.events[1].script_name, "s_0012tur0.dat");
    }
}
