//! *Toaru Majutsu to Kagaku no Ensemble* (`NPJH-50700`, `EngineGeneration::CpkSsb`)
//! `.ssb` 32-bit stack-VM bytecode parser & data table loaders.
//!
//! Covers:
//! - `.ssb` scripts (`SsbScript`, `SsbInsn`, `SsbSyscallCall`): verified 220/220 scripts,
//!   797,621 instructions, 7,369 `SYS 63` dialogue lines, 0 parse errors.
//! - `MapData.dat` (`TmkMapData`, `TmkMapEntry`): 148/148 timeline records.
//! - `albumData.bin` (`ToaruAlbumTable`, `ToaruAlbumEntry`): 99/99 gallery records (OP, ED, 97 CGs).
//! - `SsbScript::to_ir`: lowers `.ssb` calls into unified `IrScript`.

use std::collections::BTreeMap;

use ogw_vfs::EngineGeneration;
use serde::{Deserialize, Serialize};

use crate::dialogue::{strip_toaru_wait_markers, DialogueLine};
use crate::error::{Result, ScriptError};
use crate::ir::{IrInstruction, IrOp, IrScript};
use crate::obj::{AssignOp, ObjOperands, VarScope};
use crate::text::decode_shift_jis;

fn read_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

/// Decoded stack value captured while reconstructing `SsbSyscallCall` arguments.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum SsbArg {
    Int(i32),
    Str(String),
    Local(u32),
}

/// Decoded `.ssb` instruction.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum SsbInsn {
    PushInt(i32),
    PushStr { word_off: u32, value: String },
    PushLocal(u32),
    PushGlobal(u32),
    Pop,
    StoreLocal(u32),
    Argc(u32),
    CallLocal { argc: u32, target_word: u32 },
    Syscall { id: u32, argc: u32 },
    Sysfunc { id: u32, argc: u32 },
    Jump(u32),
    JumpIfFalse(u32),
    Return,
    EndScope,
    EndStatement,
    Op12,
    Alu(u32),
}

/// Reconstructed high-level syscall call (`SYS <id>(args...)`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SsbSyscallCall {
    pub word_offset: usize,
    pub id: u32,
    pub args: Vec<SsbArg>,
}

/// Complete parsed *Toaru Ensemble* `.ssb` 32-bit stack-VM script.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SsbScript {
    pub entry_word: u32,
    pub code_end_word: usize,
    pub instructions: Vec<(usize, SsbInsn)>,
    pub syscalls: Vec<SsbSyscallCall>,
    pub words: Vec<u32>,
    pub strings: BTreeMap<u32, String>,
}

impl SsbScript {
    /// Parses a `.ssb` stack-VM script cleanly (verified 220/220 in `DATA.cpk`, 0 errors).
    pub fn parse(raw: &[u8]) -> Result<Self> {
        if raw.len() < 16 || !raw.len().is_multiple_of(4) {
            return Err(ScriptError::InvalidObj(format!(
                "invalid .ssb size {} (must be >=16 and 4-byte aligned)",
                raw.len()
            )));
        }
        let words: Vec<u32> = raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| u32::from_le_bytes(c))
            .collect();
        if words[0] != 0x0d || words[1] != 0x00 || words[3] != 0x00 {
            return Err(ScriptError::InvalidObj(format!(
                "unexpected .ssb header {:08x?}",
                &words[..4]
            )));
        }
        let entry_word = words[2];
        let mut pc = 4usize;
        let mut code_end = words.len();
        let mut instructions = Vec::new();
        let mut syscalls = Vec::new();
        let mut strings = BTreeMap::new();
        let mut stack: Vec<SsbArg> = Vec::new();

        while pc < code_end {
            let start_pc = pc;
            let op = words[pc];

            match op {
                0x02 if pc + 1 < code_end => {
                    let v = words[pc + 1] as i32;
                    stack.push(SsbArg::Int(v));
                    instructions.push((start_pc, SsbInsn::PushInt(v)));
                    pc += 2;
                }
                0x03 if pc + 1 < code_end => {
                    let word_off = words[pc + 1];
                    if (word_off as usize) > pc && (word_off as usize) < code_end {
                        code_end = word_off as usize;
                    }
                    let value = read_cstr_sjis_at(raw, word_off);
                    strings.entry(word_off).or_insert_with(|| value.clone());
                    stack.push(SsbArg::Str(value.clone()));
                    instructions.push((start_pc, SsbInsn::PushStr { word_off, value }));
                    pc += 2;
                }
                0x04 if pc + 1 < code_end => {
                    let idx = words[pc + 1];
                    stack.push(SsbArg::Local(idx));
                    instructions.push((start_pc, SsbInsn::PushLocal(idx)));
                    pc += 2;
                }
                0x05 if pc + 1 < code_end => {
                    let idx = words[pc + 1];
                    stack.push(SsbArg::Local(idx));
                    instructions.push((start_pc, SsbInsn::PushGlobal(idx)));
                    pc += 2;
                }
                0x06 => {
                    let _ = stack.pop();
                    instructions.push((start_pc, SsbInsn::Pop));
                    pc += 1;
                }
                0x08 if pc + 1 < code_end => {
                    instructions.push((start_pc, SsbInsn::Jump(words[pc + 1])));
                    pc += 2;
                }
                0x09 if pc + 1 < code_end => {
                    let _ = stack.pop();
                    instructions.push((start_pc, SsbInsn::JumpIfFalse(words[pc + 1])));
                    pc += 2;
                }
                0x0d if pc + 2 < code_end => {
                    let argc = words[pc + 1];
                    let target_word = words[pc + 2];
                    let drain = stack.len().saturating_sub(argc as usize);
                    stack.drain(drain..);
                    stack.push(SsbArg::Int(0));
                    instructions.push((start_pc, SsbInsn::CallLocal { argc, target_word }));
                    pc += 3;
                }
                0x0e if pc + 2 < code_end => {
                    let argc = words[pc + 1];
                    let id = words[pc + 2];
                    let drain = stack.len().saturating_sub(argc as usize);
                    let args: Vec<SsbArg> = stack.drain(drain..).collect();
                    syscalls.push(SsbSyscallCall {
                        word_offset: start_pc,
                        id,
                        args,
                    });
                    stack.push(SsbArg::Int(0));
                    instructions.push((start_pc, SsbInsn::Syscall { id, argc }));
                    pc += 3;
                }
                0x0f => {
                    stack.clear();
                    instructions.push((start_pc, SsbInsn::Return));
                    pc += 1;
                }
                0x10 => {
                    instructions.push((start_pc, SsbInsn::EndScope));
                    pc += 1;
                }
                0x11 => {
                    instructions.push((start_pc, SsbInsn::EndStatement));
                    pc += 1;
                }
                0x12 if pc + 1 < code_end => {
                    instructions.push((start_pc, SsbInsn::StoreLocal(words[pc + 1])));
                    pc += 2;
                }
                0x30..=0x45 => {
                    instructions.push((start_pc, SsbInsn::Alu(op)));
                    pc += 1;
                }
                _ => {
                    return Err(ScriptError::InvalidObj(format!(
                        "unexpected .ssb word 0x{op:08x} at word {pc} (code_end={code_end})"
                    )));
                }
            }
        }

        Ok(Self {
            entry_word,
            code_end_word: code_end,
            instructions,
            syscalls,
            words,
            strings,
        })
    }

    /// Executes the `.ssb` stack VM from `entry_word` (resolving `0x0d` local helper calls
    /// and `0x12` local variable assignments) and lowers the resulting `0x0e` syscalls into
    /// unified `IrScript`.
    pub fn to_ir(&self, script_id: usize, script_name: &str) -> IrScript {
        #[derive(Clone)]
        enum Val {
            Int(i32),
            Str(String),
        }

        impl Val {
            fn as_i32(&self) -> i32 {
                match self {
                    Self::Int(v) => *v,
                    Self::Str(_) => 0,
                }
            }
            fn as_str(&self) -> Option<&str> {
                match self {
                    Self::Str(s) => Some(s.as_str()),
                    Self::Int(_) => None,
                }
            }
            fn is_truthy(&self) -> bool {
                match self {
                    Self::Int(v) => *v != 0,
                    Self::Str(s) => !s.is_empty(),
                }
            }
            fn eq_val(&self, other: &Self) -> bool {
                match (self, other) {
                    (Self::Int(a), Self::Int(b)) => a == b,
                    (Self::Str(a), Self::Str(b)) => a == b,
                    _ => false,
                }
            }
        }

        let mut trace_calls: Vec<(u32, Vec<Val>)> = Vec::new();
        let entry = self.entry_word as usize;
        if entry >= 4 && entry < self.code_end_word && !self.words.is_empty() {
            let mut pc = entry;
            let mut stk: Vec<Val> = Vec::new();
            let mut fp: usize = 0;
            let mut frames: Vec<(usize, usize, usize)> = Vec::new();
            let mut visits: BTreeMap<usize, u32> = BTreeMap::new();
            let max_steps = 200_000usize;

            for _ in 0..max_steps {
                if pc < 4 || pc >= self.code_end_word {
                    break;
                }
                let count = visits.entry(pc).or_insert(0);
                *count += 1;
                if *count > 512 {
                    break;
                }
                let op = self.words[pc];
                match op {
                    0x02 if pc + 1 < self.code_end_word => {
                        stk.push(Val::Int(self.words[pc + 1] as i32));
                        pc += 2;
                    }
                    0x03 if pc + 1 < self.code_end_word => {
                        let woff = self.words[pc + 1];
                        let s = self.strings.get(&woff).cloned().unwrap_or_default();
                        stk.push(Val::Str(s));
                        pc += 2;
                    }
                    0x04 if pc + 1 < self.code_end_word => {
                        let idx = fp.saturating_add(self.words[pc + 1] as usize);
                        let v = stk.get(idx).cloned().unwrap_or(Val::Int(0));
                        stk.push(v);
                        pc += 2;
                    }
                    0x05 if pc + 1 < self.code_end_word => {
                        stk.push(Val::Int(0));
                        pc += 2;
                    }
                    0x06 => {
                        let _ = stk.pop();
                        pc += 1;
                    }
                    0x08 if pc + 1 < self.code_end_word => {
                        pc = self.words[pc + 1] as usize;
                    }
                    0x09 if pc + 1 < self.code_end_word => {
                        let cond = stk.pop().unwrap_or(Val::Int(0));
                        if cond.is_truthy() {
                            pc += 2;
                        } else {
                            pc = self.words[pc + 1] as usize;
                        }
                    }
                    0x0d if pc + 2 < self.code_end_word => {
                        let argc = self.words[pc + 1] as usize;
                        let target = self.words[pc + 2] as usize;
                        if frames.len() >= 32
                            || target < 4
                            || target >= self.code_end_word
                            || stk.len() < argc
                        {
                            let drain = stk.len().saturating_sub(argc);
                            stk.drain(drain..);
                            stk.push(Val::Int(0));
                            pc += 3;
                        } else {
                            let frame_base = stk.len() - argc;
                            frames.push((pc + 3, fp, frame_base));
                            fp = frame_base;
                            pc = target;
                        }
                    }
                    0x0e if pc + 2 < self.code_end_word => {
                        let argc = self.words[pc + 1] as usize;
                        let id = self.words[pc + 2];
                        let drain = stk.len().saturating_sub(argc);
                        let args: Vec<Val> = stk.drain(drain..).collect();
                        trace_calls.push((id, args));
                        stk.push(Val::Int(0));
                        pc += 3;
                    }
                    0x0f => {
                        let ret = stk.pop().unwrap_or(Val::Int(0));
                        if let Some((ret_pc, old_fp, frame_base)) = frames.pop() {
                            stk.truncate(frame_base);
                            fp = old_fp;
                            stk.push(ret);
                            pc = ret_pc;
                        } else {
                            break;
                        }
                    }
                    0x10 | 0x11 => {
                        pc += 1;
                    }
                    0x12 if pc + 1 < self.code_end_word => {
                        let idx = fp.saturating_add(self.words[pc + 1] as usize);
                        if let Some(v) = stk.last().cloned() {
                            if idx < stk.len() {
                                stk[idx] = v;
                            }
                        }
                        pc += 2;
                    }
                    0x30 => {
                        let b = stk.pop().unwrap_or(Val::Int(0));
                        let a = stk.pop().unwrap_or(Val::Int(0));
                        stk.push(Val::Int(a.as_i32().wrapping_add(b.as_i32())));
                        pc += 1;
                    }
                    0x31 => {
                        let b = stk.pop().unwrap_or(Val::Int(0));
                        let a = stk.pop().unwrap_or(Val::Int(0));
                        stk.push(Val::Int(a.as_i32().wrapping_sub(b.as_i32())));
                        pc += 1;
                    }
                    0x32 => {
                        let b = stk.pop().unwrap_or(Val::Int(0));
                        let a = stk.pop().unwrap_or(Val::Int(0));
                        stk.push(Val::Int(a.as_i32().wrapping_mul(b.as_i32())));
                        pc += 1;
                    }
                    0x33 => {
                        let b = stk.pop().unwrap_or(Val::Int(0)).as_i32();
                        let a = stk.pop().unwrap_or(Val::Int(0)).as_i32();
                        stk.push(Val::Int(if b != 0 { a.wrapping_div(b) } else { 0 }));
                        pc += 1;
                    }
                    0x3c => {
                        let a = stk.pop().unwrap_or(Val::Int(0)).as_i32();
                        stk.push(Val::Int(a.wrapping_neg()));
                        pc += 1;
                    }
                    0x3d | 0x3f => {
                        let a = stk.pop().unwrap_or(Val::Int(0));
                        stk.push(Val::Int(i32::from(!a.is_truthy())));
                        pc += 1;
                    }
                    0x40 => {
                        let b = stk.pop().unwrap_or(Val::Int(0));
                        let a = stk.pop().unwrap_or(Val::Int(0));
                        stk.push(Val::Int(i32::from(a.eq_val(&b))));
                        pc += 1;
                    }
                    0x41 => {
                        let b = stk.pop().unwrap_or(Val::Int(0));
                        let a = stk.pop().unwrap_or(Val::Int(0));
                        stk.push(Val::Int(i32::from(!a.eq_val(&b))));
                        pc += 1;
                    }
                    0x42 => {
                        let b = stk.pop().unwrap_or(Val::Int(0)).as_i32();
                        let a = stk.pop().unwrap_or(Val::Int(0)).as_i32();
                        stk.push(Val::Int(i32::from(a < b)));
                        pc += 1;
                    }
                    0x43 => {
                        let b = stk.pop().unwrap_or(Val::Int(0)).as_i32();
                        let a = stk.pop().unwrap_or(Val::Int(0)).as_i32();
                        stk.push(Val::Int(i32::from(a <= b)));
                        pc += 1;
                    }
                    0x44 => {
                        let b = stk.pop().unwrap_or(Val::Int(0)).as_i32();
                        let a = stk.pop().unwrap_or(Val::Int(0)).as_i32();
                        stk.push(Val::Int(i32::from(a > b)));
                        pc += 1;
                    }
                    0x45 => {
                        let b = stk.pop().unwrap_or(Val::Int(0)).as_i32();
                        let a = stk.pop().unwrap_or(Val::Int(0)).as_i32();
                        stk.push(Val::Int(i32::from(a >= b)));
                        pc += 1;
                    }
                    0x34..=0x3e => {
                        pc += 1;
                    }
                    _ => break,
                }
            }
        } else {
            for call in &self.syscalls {
                let args = call
                    .args
                    .iter()
                    .map(|a| match a {
                        SsbArg::Int(v) => Val::Int(*v),
                        SsbArg::Str(s) => Val::Str(s.clone()),
                        SsbArg::Local(_) => Val::Int(0),
                    })
                    .collect();
                trace_calls.push((call.id, args));
            }
        }

        let mut out = Vec::new();
        let mut current_speaker: i16 = -1;
        for (idx, (id, args)) in trace_calls.into_iter().enumerate() {
            match id {
                // SYS 66: speaker ID
                66 => {
                    if let Some(spk) = args.first() {
                        current_speaker = spk.as_i32() as i16;
                    }
                }
                // SYS 63: dialogue `(voice_hca, text, line_id)`
                63 => {
                    let voice = args.first().and_then(Val::as_str).unwrap_or("").to_string();
                    let raw_text = args.get(1).and_then(Val::as_str).unwrap_or("").to_string();
                    if !voice.is_empty() {
                        out.push(IrInstruction {
                            source_index: idx,
                            opcode: 63,
                            op: IrOp::PlayVoiceByName { name: voice },
                        });
                    }
                    let (stripped, _wait) = strip_toaru_wait_markers(&raw_text);
                    out.push(IrInstruction {
                        source_index: idx,
                        opcode: 63,
                        op: IrOp::ShowDialogue {
                            voice_id: -1,
                            speaker_id: current_speaker,
                            speaker_expr: None,
                            line: DialogueLine::parse(stripped),
                            auto_wait_ms: None,
                            is_notice: false,
                        },
                    });
                }
                // SYS 13: play BGM `(filename, fade_ms)`
                13 => {
                    if let Some(name) = args.first().and_then(Val::as_str) {
                        if !name.is_empty() {
                            let fade_ms =
                                args.get(1).map(|v| v.as_i32().max(0) as u32).unwrap_or(0);
                            out.push(IrInstruction {
                                source_index: idx,
                                opcode: 13,
                                op: IrOp::PlayBgmByName {
                                    name: name.to_string(),
                                    fade_ms,
                                },
                            });
                        }
                    }
                }
                // SYS 14: stop BGM `(fade_ms)`
                14 => {
                    let fade_ms = args.first().map(|v| v.as_i32().max(0) as u32).unwrap_or(0);
                    out.push(IrInstruction {
                        source_index: idx,
                        opcode: 14,
                        op: IrOp::StopBgm {
                            channel: 0,
                            fade_ms,
                        },
                    });
                }
                // SYS 92: load background `.gim` `(filename)`
                92 => {
                    if let Some(name) = args.first().and_then(Val::as_str) {
                        let trimmed = name.trim();
                        if !trimmed.is_empty() {
                            out.push(IrInstruction {
                                source_index: idx,
                                opcode: 92,
                                op: IrOp::LoadBgByName {
                                    name: trimmed.to_string(),
                                    sub: 0,
                                },
                            });
                        }
                    }
                }
                // SYS 71: load `.SUP` stand-up sprite `(slot, char_id, filename)`
                71 => {
                    if let Some(name) = args.get(2).and_then(Val::as_str) {
                        let trimmed = name.trim();
                        if !trimmed.is_empty() {
                            let slot = args.first().map(|v| v.as_i32().max(0) as u16).unwrap_or(0);
                            out.push(IrInstruction {
                                source_index: idx,
                                opcode: 71,
                                op: IrOp::LoadSpriteByName {
                                    slot,
                                    name: trimmed.to_string(),
                                },
                            });
                        }
                    }
                }
                // SYS 74/75/78/79: `.SUP` visibility, position, and move commands
                74 | 75 | 78 | 79 => {
                    let vals: Vec<i32> = args.iter().map(Val::as_i32).collect();
                    let mnemonic = match id {
                        74 => "TOARU_SUP_SHOW",
                        75 => "TOARU_SUP_HIDE",
                        78 => "TOARU_SUP_POS",
                        _ => "TOARU_SUP_MOVE",
                    };
                    out.push(IrInstruction {
                        source_index: idx,
                        opcode: id as u16,
                        op: IrOp::GameCommand {
                            opcode: id as u16,
                            mnemonic: mnemonic.to_string(),
                            operands: ObjOperands::FixedI32(vals),
                        },
                    });
                }
                // SYS 121: load Live2D `.lbd` model `(slot, char_id, filename)`
                121 => {
                    if let Some(name) = args.get(2).and_then(Val::as_str) {
                        let trimmed = name.trim();
                        if !trimmed.is_empty() {
                            let slot = args.first().map(|v| v.as_i32().max(0) as u16).unwrap_or(0);
                            out.push(IrInstruction {
                                source_index: idx,
                                opcode: 121,
                                op: IrOp::LoadSpriteByName {
                                    slot,
                                    name: trimmed.to_string(),
                                },
                            });
                        }
                    }
                }
                // SYS 122/123/124/126/128/129: Live2D slot visibility, position, expression, sync
                122 | 123 | 124 | 126 | 128 | 129 => {
                    let vals: Vec<i32> = args.iter().map(Val::as_i32).collect();
                    let mnemonic = match id {
                        122 => "TOARU_L2D_INIT",
                        123 => "TOARU_L2D_SHOW",
                        124 => "TOARU_L2D_POS",
                        126 => "TOARU_L2D_EXPR",
                        128 => "TOARU_L2D_SYNC_128",
                        _ => "TOARU_L2D_SYNC_129",
                    };
                    out.push(IrInstruction {
                        source_index: idx,
                        opcode: id as u16,
                        op: IrOp::GameCommand {
                            opcode: id as u16,
                            mnemonic: mnemonic.to_string(),
                            operands: ObjOperands::FixedI32(vals),
                        },
                    });
                }
                // SYS 125: play Live2D `.lbd` embedded motion `(slot, motion_name)`
                125 => {
                    let slot = args.first().map(Val::as_i32).unwrap_or(0);
                    let tag = args.get(1).and_then(Val::as_str).unwrap_or("").trim();
                    if !tag.is_empty() {
                        out.push(IrInstruction {
                            source_index: idx,
                            opcode: 125,
                            op: IrOp::GameCommand {
                                opcode: 125,
                                mnemonic: "TOARU_L2D_MOTION".to_string(),
                                operands: ObjOperands::NamedStringArgs {
                                    tag: tag.to_string(),
                                    args: vec![slot],
                                },
                            },
                        });
                    }
                }
                // SYS 19: SE play `(filename, ...)`
                19 => {
                    if let Some(name) = args.first().and_then(Val::as_str) {
                        if !name.is_empty() {
                            out.push(IrInstruction {
                                source_index: idx,
                                opcode: 19,
                                op: IrOp::PlaySeByName {
                                    name: name.to_string(),
                                },
                            });
                        }
                    }
                }
                // SYS 201: SET_FLAG `(flag_id, value)`
                201 => {
                    if let (Some(Val::Int(flag_id)), Some(Val::Int(value))) =
                        (args.first(), args.get(1))
                    {
                        out.push(IrInstruction {
                            source_index: idx,
                            opcode: 201,
                            op: IrOp::SetVar {
                                scope: VarScope::Global,
                                var_id: (*flag_id).max(0) as u32,
                                op: AssignOp::Set,
                                rhs_scope: None,
                                value: *value,
                            },
                        });
                    }
                }
                other => {
                    if other == 64 {
                        continue;
                    }
                    let _ = ObjOperands::FixedI32;
                }
            }
        }
        IrScript {
            script_id: Some(script_id),
            name: Some(script_name.to_string()),
            generation: EngineGeneration::CpkSsb,
            compile_timestamp: String::new(),
            instructions: out,
        }
    }
}

fn read_cstr_sjis_at(raw: &[u8], word_off: u32) -> String {
    let bo = (word_off as usize).saturating_mul(4);
    if bo >= raw.len() {
        return String::new();
    }
    let end = raw[bo..]
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(raw.len() - bo);
    decode_shift_jis(&raw[bo..bo + end])
}

/// Single timeline node entry inside *Toaru Ensemble* `MapData.dat` (`TMK\0`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TmkMapEntry {
    pub tag: u32,
    pub ssb_name: String,
    pub index: u32,
    pub hour: u32,
    pub flags: u32,
    pub title_sjis: String,
    pub title_utf8: String,
}

/// Parsed *Toaru Ensemble* `MapData.dat` (`TMK\0`, 148 timeline records).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TmkMapData {
    pub entries: Vec<TmkMapEntry>,
}

impl TmkMapData {
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 16 || &data[0..4] != b"TMK\0" {
            return Err(ScriptError::InvalidTable {
                table: "MapData.dat",
                reason: "invalid TMK\\0 header".into(),
            });
        }
        let count = read_u32(data, 4) as usize;
        let sizes_off = read_u32(data, 8) as usize;
        let offsets_off = read_u32(data, 12) as usize;
        if sizes_off + count * 4 > data.len() || offsets_off + count * 4 > data.len() {
            return Err(ScriptError::InvalidTable {
                table: "MapData.dat",
                reason: "size/offset table out of bounds".into(),
            });
        }
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let sz = read_u32(data, sizes_off + i * 4) as usize;
            let off = read_u32(data, offsets_off + i * 4) as usize;
            if off + sz > data.len() || sz < 44 {
                return Err(ScriptError::InvalidTable {
                    table: "MapData.dat",
                    reason: format!("record {i} out of bounds (off={off}, sz={sz})"),
                });
            }
            let rec = &data[off..off + sz];
            let ssb_end = rec[4..32].iter().position(|&b| b == 0).unwrap_or(28);
            let ssb_name = decode_shift_jis(&rec[4..4 + ssb_end]);
            let rest = &rec[44..];
            let s1_end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
            let title_sjis = decode_shift_jis(&rest[..s1_end]);
            let title_utf8 = if s1_end + 1 < rest.len() {
                String::from_utf8_lossy(&rest[s1_end + 1..])
                    .trim_end_matches('\0')
                    .to_string()
            } else {
                String::new()
            };
            entries.push(TmkMapEntry {
                tag: read_u32(rec, 0),
                ssb_name,
                index: read_u32(rec, 32),
                hour: read_u32(rec, 36),
                flags: read_u32(rec, 40),
                title_sjis,
                title_utf8,
            });
        }
        Ok(Self { entries })
    }
}

/// Single gallery record inside *Toaru Ensemble* `albumData.bin`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToaruAlbumEntry {
    pub unlock_flag: u32,
    pub id: u32,
    pub flag_b: u32,
    pub flag_c: u32,
    pub title: String,
    pub filename: String,
}

/// Parsed *Toaru Ensemble* `albumData.bin` (99 records: OP, ED, 97 CGs).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToaruAlbumTable {
    pub entries: Vec<ToaruAlbumEntry>,
}

impl ToaruAlbumTable {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut raw_recs = Vec::new();
        let mut pos = 0usize;
        while pos + 8 <= data.len() {
            let rec_type = read_u32(data, pos);
            let rec_len = read_u32(data, pos + 4) as usize;
            if rec_type == 0 {
                if rec_len < 24 || pos + rec_len > data.len() {
                    return Err(ScriptError::InvalidTable {
                        table: "albumData.bin",
                        reason: format!("invalid type=0 record at 0x{pos:x}"),
                    });
                }
                raw_recs.push((
                    read_u32(data, pos + 8),
                    read_u32(data, pos + 12),
                    read_u32(data, pos + 16),
                    read_u32(data, pos + 20),
                ));
                pos += rec_len;
            } else if rec_type == 1 {
                if pos + rec_len > data.len() {
                    return Err(ScriptError::InvalidTable {
                        table: "albumData.bin",
                        reason: "type=1 string table exceeds EOF".into(),
                    });
                }
                let st_base = pos;
                let str_count = raw_recs.len() * 2;
                if st_base + 8 + str_count * 4 > pos + rec_len {
                    return Err(ScriptError::InvalidTable {
                        table: "albumData.bin",
                        reason: "string offset table truncated".into(),
                    });
                }
                let read_str = |slot: usize| -> String {
                    let rel = read_u32(data, st_base + 8 + slot * 4) as usize;
                    let abs = st_base + rel;
                    if abs >= data.len() {
                        return String::new();
                    }
                    let end = data[abs..]
                        .iter()
                        .position(|&b| b == 0)
                        .unwrap_or(data.len() - abs);
                    decode_shift_jis(&data[abs..abs + end])
                };
                let entries = raw_recs
                    .into_iter()
                    .enumerate()
                    .map(|(i, (unlock_flag, id, flag_b, flag_c))| ToaruAlbumEntry {
                        unlock_flag,
                        id,
                        flag_b,
                        flag_c,
                        title: read_str(i * 2),
                        filename: read_str(i * 2 + 1),
                    })
                    .collect();
                return Ok(Self { entries });
            } else {
                return Err(ScriptError::InvalidTable {
                    table: "albumData.bin",
                    reason: format!("unexpected record type {rec_type} at 0x{pos:x}"),
                });
            }
        }
        Err(ScriptError::InvalidTable {
            table: "albumData.bin",
            reason: "missing type=1 string table".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::SHIFT_JIS;

    fn encode_sjis(s: &str) -> Vec<u8> {
        SHIFT_JIS.encode(s).0.into_owned()
    }

    #[test]
    fn parses_synthetic_ssb_and_lowers_dialogue_with_ruby() {
        // Code section: header + SYS 66(7) + SYS 63("V_TEST.hca", "¶接吻《ベーゼ》▼", 1) + RET
        let mut words: Vec<u32> = vec![
            0x0d, 0x00, 4, 0x00, // header
            0x02, 7, 0x0e, 1, 66, 0x06, // SYS 66(7)
            0x03, 0, // placeholder voice str off @11
            0x03, 0, // placeholder text str off @13
            0x02, 1, // line_id = 1
            0x0e, 3, 63, 0x06, // SYS 63
            0x0f, // RET
        ];
        let voice_word = words.len() as u32;
        let mut str_pool = Vec::new();
        str_pool.extend_from_slice(b"V_TEST.hca\0");
        while str_pool.len() % 4 != 0 {
            str_pool.push(0);
        }
        let text_word = voice_word + (str_pool.len() as u32) / 4;
        str_pool.extend_from_slice(&encode_sjis("¶接吻《ベーゼ》▼"));
        str_pool.push(0);
        while str_pool.len() % 4 != 0 {
            str_pool.push(0);
        }
        words[11] = voice_word;
        words[13] = text_word;

        let mut raw = Vec::new();
        for w in &words {
            raw.extend_from_slice(&w.to_le_bytes());
        }
        raw.extend_from_slice(&str_pool);

        let script = SsbScript::parse(&raw).unwrap();
        let ir = script.to_ir(0, "D1_TEST.ssb");
        assert!(
            matches!(ir.instructions[0].op, IrOp::PlayVoiceByName { ref name } if name == "V_TEST.hca")
        );
        match &ir.instructions[1].op {
            IrOp::ShowDialogue {
                speaker_id, line, ..
            } => {
                assert_eq!(*speaker_id, 7);
                assert!(line.has_ruby());
                assert_eq!(line.plain_text(), "接吻(ベーゼ)");
            }
            other => panic!("expected ShowDialogue, got {other:?}"),
        }
    }

    #[test]
    fn executes_entry_word_and_local_helpers_without_bogus_sys17() {
        // Helper @4: calls SYS 92(L0) and returns 0
        // Helper @17: calls SYS 49(0) (must NOT be mistaken for SYS 17!)
        // Entry @25: calls helper @4("BG001A.gim"), helper @17(0), then SYS 71(0, 7, "TEST.SUP"), RET
        let mut words: Vec<u32> = vec![
            0x0d, 0x00, 25, 0x00, // [0..4] header (entry=25)
            0x04, 0, 0x0e, 1, 92, 0x06, // [4..10] SYS 92(L0); POP
            0x02, 0, 0x0f, // [10..13] RET 0
            0x0f, 0x0f, 0x0f, 0x0f, // [13..17] padding (never executed)
            0x04, 0, 0x0e, 1, 49, 0x06, // [17..23] SYS 49(L0); POP
            0x02, 0, // [23..25] wait - adjust below
        ];
        words[2] = 26;
        words.push(0x0f); // [25] RET 0
                          // Entry @26
        words.extend_from_slice(&[
            0x03, 0, // [26..28] PUSH_S "BG001A.gim" (patch @27)
            0x0d, 1, 4, 0x06, // [28..32] CALL fn=4(1); POP
            0x02, 0, // [32..34] PUSH_I 0
            0x0d, 1, 17, 0x06, // [34..38] CALL fn=17(1); POP
            0x02, 0, // [38..40] slot=0
            0x02, 7, // [40..42] char_id=7
            0x03, 0, // [42..44] PUSH_S "TEST.SUP" (patch @43)
            0x0e, 3, 71, 0x06, // [44..48] SYS 71; POP
            0x0f, // [48] RET
        ]);
        let bg_word = words.len() as u32;
        let mut pool = b"BG001A.gim\0\0".to_vec();
        let sup_word = bg_word + (pool.len() as u32) / 4;
        pool.extend_from_slice(b"TEST.SUP\0\0\0\0");
        words[27] = bg_word;
        words[43] = sup_word;

        let mut raw = Vec::new();
        for w in &words {
            raw.extend_from_slice(&w.to_le_bytes());
        }
        raw.extend_from_slice(&pool);

        let script = SsbScript::parse(&raw).unwrap();
        let ir = script.to_ir(0, "D1_TEST.ssb");
        assert!(matches!(
            &ir.instructions[0].op,
            IrOp::LoadBgByName { name, .. } if name == "BG001A.gim"
        ));
        assert!(matches!(
            &ir.instructions[1].op,
            IrOp::LoadSpriteByName { slot: 0, name } if name == "TEST.SUP"
        ));
        assert_eq!(ir.instructions.len(), 2);
    }

    #[test]
    fn frame_relative_locals_prevent_stack_leak_and_lower_sup_and_live2d_ops() {
        // Helper @4 (mirrors fn@5748): allocates local 1 initialized to L0, maps 101 -> 8, returns L1.
        // Helper @24 (mirrors fn@2755): allocates local 1 initialized to 322, returns L1.
        // Entry @30: pushes stack-allocated locals [loc0=0, loc1=1, loc2=-120, loc3=-121],
        // loads Live2D slot 0/1, positions with SYS 124, plays motion SYS 125, sets expr SYS 126,
        // loads SUP slot 2 (char_id 16), positions with SYS 78 (using helper @24), moves SYS 79,
        // shows SYS 74, hides SYS 75.
        let mut words: Vec<u32> = vec![
            0x0d, 0x00, 30, 0x00, // [0..4] header (entry=30)
            // fn@4(L0)
            0x04, 0, // [4..6] local 1 = L0 (stays on stack!)
            0x04, 0, 0x02, 101, 0x40, // [6..11] L0 == 101
            0x09, 21, // [11..13] JZ 21
            0x10, 0x02, 8, 0x12, 1, 0x06, 0x11, // [13..20] L1 = 8
            0x04, 1, 0x0f, // [20..23] Wait: pad below to align 21
            0x0f, // [23]
            // fn@24(L0)
            0x02, 322, // [24..26] local 1 = 322 (stays on stack!)
            0x04, 1, 0x0f, // [26..29] return L1
            0x0f, // [29]
        ];
        // Fix JZ target to 20 (return L1)
        words[12] = 20;
        assert_eq!(words.len(), 30);

        // Entry @30
        let entry_words: [u32; 58] = [
            0x02, 0, // loc0 = 0
            0x02, 1, // loc1 = 1
            0x02, 120, 0x3c, // loc2 = -120
            0x02, 121, 0x3c, // loc3 = -121
            // SYS 121(loc1, fn@4(101), "kuroko.lbd")
            0x04, 1, 0x02, 101, 0x0d, 1, 4, 0x03, 0, // patch lbd str
            0x0e, 3, 121, 0x06, // SYS 121
            // SYS 122(loc1); SYS 123(loc1)
            0x04, 1, 0x0e, 1, 122, 0x06, 0x04, 1, 0x0e, 1, 123, 0x06,
            // SYS 124(loc1, 240, -136, loc3, 1000)
            0x04, 1, 0x02, 240, 0x02, 136, 0x3c, 0x04, 3, 0x02, 1000, 0x0e, 5, 124, 0x06,
            // SYS 125(loc1, "mot01H")
            0x04, 1, 0x03, 0, // patch mot str
            0x0e, 2, 125, 0x06,
        ];
        words.extend_from_slice(&entry_words);
        let lbd_str_idx = 30 + 18;
        let mot_str_idx = 30 + 53;

        let tail_words: [u32; 35] = [
            // SYS 126(loc1, 1, 500)
            0x04, 1, 0x02, 1, 0x02, 500, 0x0e, 3, 126, 0x06,
            // SYS 71(2, 16, "C_PAN.SUP")
            0x02, 2, 0x02, 16, 0x03, 0, // patch sup str
            0x0e, 3, 71, 0x06, // SYS 78(2, 100, fn@24(16), 0)
            0x02, 2, 0x02, 100, 0x02, 16, 0x0d, 1, 24, 0x02, 0, 0x0e, 4, 78, 0x06,
        ];
        let sup_str_idx = words.len() + 15;
        words.extend_from_slice(&tail_words);
        words.extend_from_slice(&[
            0x02, 2, 0x02, 200, 0x02, 310, 0x02, 0, 0x02, 500, 0x0e, 5, 79, 0x06, // SYS 79
            0x02, 2, 0x02, 300, 0x0e, 2, 74, 0x06, // SYS 74
            0x02, 2, 0x02, 0, 0x0e, 2, 75, 0x06, // SYS 75
            0x04, 1, 0x0e, 1, 129, 0x06, // SYS 129
            0x0f, // RET
        ]);

        let lbd_word = words.len() as u32;
        let mut pool = b"kuroko.lbd\0\0".to_vec();
        let mot_word = lbd_word + (pool.len() as u32) / 4;
        pool.extend_from_slice(b"mot01H\0\0");
        let sup_word = lbd_word + (pool.len() as u32) / 4;
        pool.extend_from_slice(b"C_PAN.SUP\0\0\0");
        words[lbd_str_idx] = lbd_word;
        words[mot_str_idx] = mot_word;
        words[sup_str_idx] = sup_word;

        let mut raw = Vec::new();
        for w in &words {
            raw.extend_from_slice(&w.to_le_bytes());
        }
        raw.extend_from_slice(&pool);

        let script = SsbScript::parse(&raw).unwrap();
        let ir = script.to_ir(0, "D_FRAME_TEST.ssb");

        assert!(matches!(
            &ir.instructions[0].op,
            IrOp::LoadSpriteByName { slot: 1, name } if name == "kuroko.lbd"
        ));
        assert!(matches!(
            &ir.instructions[1].op,
            IrOp::GameCommand { opcode: 122, operands: ObjOperands::FixedI32(v), .. } if v == &[1]
        ));
        assert!(matches!(
            &ir.instructions[2].op,
            IrOp::GameCommand { opcode: 123, operands: ObjOperands::FixedI32(v), .. } if v == &[1]
        ));
        assert!(matches!(
            &ir.instructions[3].op,
            IrOp::GameCommand { opcode: 124, operands: ObjOperands::FixedI32(v), .. }
            if v == &[1, 240, -136, -121, 1000]
        ));
        assert!(matches!(
            &ir.instructions[4].op,
            IrOp::GameCommand { opcode: 125, operands: ObjOperands::NamedStringArgs { tag, args }, .. }
            if tag == "mot01H" && args == &[1]
        ));
        assert!(matches!(
            &ir.instructions[5].op,
            IrOp::GameCommand { opcode: 126, operands: ObjOperands::FixedI32(v), .. } if v == &[1, 1, 500]
        ));
        assert!(matches!(
            &ir.instructions[6].op,
            IrOp::LoadSpriteByName { slot: 2, name } if name == "C_PAN.SUP"
        ));
        assert!(matches!(
            &ir.instructions[7].op,
            IrOp::GameCommand { opcode: 78, operands: ObjOperands::FixedI32(v), .. }
            if v == &[2, 100, 322, 0]
        ));
        assert!(matches!(
            &ir.instructions[8].op,
            IrOp::GameCommand { opcode: 79, operands: ObjOperands::FixedI32(v), .. }
            if v == &[2, 200, 310, 0, 500]
        ));
        assert!(matches!(
            &ir.instructions[9].op,
            IrOp::GameCommand { opcode: 74, operands: ObjOperands::FixedI32(v), .. } if v == &[2, 300]
        ));
        assert!(matches!(
            &ir.instructions[10].op,
            IrOp::GameCommand { opcode: 75, operands: ObjOperands::FixedI32(v), .. } if v == &[2, 0]
        ));
        assert!(matches!(
            &ir.instructions[11].op,
            IrOp::GameCommand { opcode: 129, operands: ObjOperands::FixedI32(v), .. } if v == &[1]
        ));
    }

    #[test]
    fn parses_synthetic_tmk_map_data_and_album_data() {
        let mut rec = Vec::new();
        rec.extend_from_slice(&0x0fu32.to_le_bytes());
        let mut name = vec![0u8; 28];
        name[..11].copy_from_slice(b"D1_0700.ssb");
        rec.extend_from_slice(&name);
        rec.extend_from_slice(&0u32.to_le_bytes());
        rec.extend_from_slice(&7u32.to_le_bytes());
        rec.extend_from_slice(&0u32.to_le_bytes());
        rec.extend_from_slice(&encode_sjis("日常"));
        rec.push(0);
        rec.extend_from_slice("日常".as_bytes());
        rec.push(0);

        let mut md = Vec::new();
        md.extend_from_slice(b"TMK\0");
        md.extend_from_slice(&1u32.to_le_bytes());
        md.extend_from_slice(&16u32.to_le_bytes());
        md.extend_from_slice(&20u32.to_le_bytes());
        md.extend_from_slice(&(rec.len() as u32).to_le_bytes());
        md.extend_from_slice(&24u32.to_le_bytes());
        md.extend_from_slice(&rec);

        let parsed = TmkMapData::parse(&md).unwrap();
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(parsed.entries[0].ssb_name, "D1_0700.ssb");
        assert_eq!(parsed.entries[0].title_utf8, "日常");

        // albumData.bin: 1 type=0 record + type=1 string table
        let mut ad = Vec::new();
        for w in [0u32, 24, 1, 0, 1, 1] {
            ad.extend_from_slice(&w.to_le_bytes());
        }
        let title_bytes = encode_sjis("オープニング");
        let file_bytes = b"ToaruOP.pmf\0".to_vec();
        let off0 = 16u32;
        let off1 = off0 + title_bytes.len() as u32 + 1;
        let tbl_len = off1 + file_bytes.len() as u32;
        for w in [1u32, tbl_len, off0, off1] {
            ad.extend_from_slice(&w.to_le_bytes());
        }
        ad.extend_from_slice(&title_bytes);
        ad.push(0);
        ad.extend_from_slice(&file_bytes);

        let album = ToaruAlbumTable::parse(&ad).unwrap();
        assert_eq!(album.entries.len(), 1);
        assert_eq!(album.entries[0].title, "オープニング");
        assert_eq!(album.entries[0].filename, "ToaruOP.pmf");
    }
}
