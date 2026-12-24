//! *Toaru Majutsu to Kagaku no Ensemble* (`NPJH-50700`, `EngineGeneration::CpkSsb`)
//! `.ssb` 32-bit stack-VM bytecode parser & data table loaders.
//!
//! Covers:
//! - `.ssb` scripts (`SsbScript`, `SsbInsn`, `SsbSyscallCall`): verified 220/220 scripts,
//!   797,621 instructions, 7,369 `SYS 63` dialogue lines, 0 parse errors.
//! - `MapData.dat` (`TmkMapData`, `TmkMapEntry`): 148/148 timeline records.
//! - `albumData.bin` (`ToaruAlbumTable`, `ToaruAlbumEntry`): 99/99 gallery records (OP, ED, 97 CGs).
//! - `SsbScript::to_ir`: lowers `.ssb` calls into unified `IrScript`.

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
}

impl SsbScript {
    /// Parses a `.ssb` stack-VM script cleanly (verified 220/220 in `DATA.cpk`, 0 errors).
    pub fn parse(raw: &[u8]) -> Result<Self> {
        if raw.len() < 16 || raw.len() % 4 != 0 {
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
        let mut stack: Vec<SsbArg> = Vec::new();
        let mut pending_argc: Option<u32> = None;

        while pc < code_end {
            let start_pc = pc;
            let op = words[pc];

            if let Some(argc) = pending_argc.take() {
                let is_explicit_sys = pc + 1 < code_end && words[pc + 1] == 0x06;
                let drain = stack.len().saturating_sub(argc as usize);
                let args: Vec<SsbArg> = stack.drain(drain..).collect();
                syscalls.push(SsbSyscallCall {
                    word_offset: start_pc,
                    id: op,
                    args,
                });
                if is_explicit_sys {
                    instructions.push((start_pc, SsbInsn::Syscall { id: op, argc }));
                    pc += 2;
                } else {
                    instructions.push((start_pc, SsbInsn::Sysfunc { id: op, argc }));
                    pc += 1;
                }
                continue;
            }

            if op == 0x0e && pc + 1 < code_end {
                let argc = words[pc + 1];
                instructions.push((start_pc, SsbInsn::Argc(argc)));
                pending_argc = Some(argc);
                pc += 2;
                continue;
            }

            if op == 0x0d && pc + 1 < code_end {
                let argc = words[pc + 1];
                if pc + 3 < code_end && words[pc + 3] == 0x06 {
                    instructions.push((start_pc, SsbInsn::Argc(argc)));
                    pending_argc = Some(argc);
                    pc += 2;
                } else if pc + 2 < code_end
                    && argc <= 16
                    && words[pc + 2] >= 4
                    && (words[pc + 2] as usize) < code_end
                {
                    instructions.push((
                        start_pc,
                        SsbInsn::CallLocal {
                            argc,
                            target_word: words[pc + 2],
                        },
                    ));
                    pc += 3;
                } else {
                    instructions.push((start_pc, SsbInsn::Argc(argc)));
                    pc += 2;
                }
                continue;
            }

            if op == 0x03 && pc + 1 < code_end {
                let word_off = words[pc + 1];
                if (word_off as usize) > pc && (word_off as usize) < code_end {
                    code_end = word_off as usize;
                }
                let value = read_cstr_sjis_at(raw, word_off);
                stack.push(SsbArg::Str(value.clone()));
                instructions.push((start_pc, SsbInsn::PushStr { word_off, value }));
                pc += 2;
                continue;
            }

            match op {
                0x02 if pc + 1 < code_end => {
                    let v = words[pc + 1] as i32;
                    stack.push(SsbArg::Int(v));
                    instructions.push((start_pc, SsbInsn::PushInt(v)));
                    pc += 2;
                }
                0x04 if pc + 1 < code_end => {
                    let idx = words[pc + 1];
                    stack.push(SsbArg::Local(idx));
                    instructions.push((start_pc, SsbInsn::PushLocal(idx)));
                    pc += 2;
                }
                0x08 if pc + 1 < code_end => {
                    instructions.push((start_pc, SsbInsn::Jump(words[pc + 1])));
                    pc += 2;
                }
                0x09 if pc + 1 < code_end => {
                    instructions.push((start_pc, SsbInsn::JumpIfFalse(words[pc + 1])));
                    pc += 2;
                }
                0x0f => {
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
                0x12 => {
                    instructions.push((start_pc, SsbInsn::Op12));
                    pc += 1;
                }
                0x30..=0x45 => {
                    instructions.push((start_pc, SsbInsn::Alu(op)));
                    pc += 1;
                }
                _ if pc + 1 < code_end && words[pc + 1] == 0x06 => {
                    syscalls.push(SsbSyscallCall {
                        word_offset: start_pc,
                        id: op,
                        args: Vec::new(),
                    });
                    instructions.push((start_pc, SsbInsn::Syscall { id: op, argc: 0 }));
                    pc += 2;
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
        })
    }

    /// Lowers reconstructed `.ssb` syscalls into unified `IrScript` so `ScriptVm`
    /// can execute *Toaru Ensemble* dialogue, speaker, voice, BG, BGM, SE, and flag cues.
    pub fn to_ir(&self, script_id: usize, script_name: &str) -> IrScript {
        let mut out = Vec::new();
        let mut current_speaker: i16 = -1;
        for (idx, call) in self.syscalls.iter().enumerate() {
            match call.id {
                // SYS 66: speaker ID
                66 => {
                    if let Some(SsbArg::Int(spk)) = call.args.first() {
                        current_speaker = *spk as i16;
                    }
                }
                // SYS 63: dialogue `(voice_hca, text, line_id)`
                63 => {
                    let voice = match call.args.first() {
                        Some(SsbArg::Str(s)) => s.clone(),
                        _ => String::new(),
                    };
                    let raw_text = match call.args.get(1) {
                        Some(SsbArg::Str(s)) => s.clone(),
                        _ => String::new(),
                    };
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
                            line: DialogueLine::parse(stripped),
                            auto_wait_ms: None,
                            is_notice: false,
                        },
                    });
                }
                // SYS 13: play BGM `(filename, fade_ms)`
                13 => {
                    if let Some(SsbArg::Str(name)) = call.args.first() {
                        let fade_ms = match call.args.get(1) {
                            Some(SsbArg::Int(v)) => (*v).max(0) as u32,
                            _ => 0,
                        };
                        out.push(IrInstruction {
                            source_index: idx,
                            opcode: 13,
                            op: IrOp::PlayBgmByName {
                                name: name.clone(),
                                fade_ms,
                            },
                        });
                    }
                }
                // SYS 14: stop BGM `(fade_ms)`
                14 => {
                    let fade_ms = match call.args.first() {
                        Some(SsbArg::Int(v)) => (*v).max(0) as u32,
                        _ => 0,
                    };
                    out.push(IrInstruction {
                        source_index: idx,
                        opcode: 14,
                        op: IrOp::StopBgm {
                            channel: 0,
                            fade_ms,
                        },
                    });
                }
                // SYS 17: BG load / transition
                17 => {
                    let name = match call.args.first() {
                        Some(SsbArg::Str(s)) => s.clone(),
                        Some(SsbArg::Int(n)) => format!("{n}"),
                        _ => String::new(),
                    };
                    out.push(IrInstruction {
                        source_index: idx,
                        opcode: 17,
                        op: IrOp::LoadBgByName { name, sub: 0 },
                    });
                }
                // SYS 19: SE play
                19 => {
                    if let Some(SsbArg::Str(name)) = call.args.first() {
                        out.push(IrInstruction {
                            source_index: idx,
                            opcode: 19,
                            op: IrOp::PlaySeByName { name: name.clone() },
                        });
                    }
                }
                // SYS 201: SET_FLAG `(flag_id, value)`
                201 => {
                    if let (Some(SsbArg::Int(flag_id)), Some(SsbArg::Int(value))) =
                        (call.args.first(), call.args.get(1))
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
                        // Commit / wait for player advance (paired with SYS 63)
                        continue;
                    }
                    // Preserve string sprite/asset loads if referenced
                    if let Some(SsbArg::Str(s)) = call.args.first() {
                        if s.ends_with(".sup") || s.ends_with(".lbd") {
                            out.push(IrInstruction {
                                source_index: idx,
                                opcode: other as u16,
                                op: IrOp::LoadSpriteByName {
                                    slot: 0,
                                    name: s.clone(),
                                },
                            });
                            continue;
                        }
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
        assert!(matches!(ir.instructions[0].op, IrOp::PlayVoiceByName { ref name } if name == "V_TEST.hca"));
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
