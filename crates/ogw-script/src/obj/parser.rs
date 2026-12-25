use ogw_vfs::{maybe_gunzip, EngineGeneration};

use crate::dialogue::DialogueLine;
use crate::error::{Result, ScriptError};
use crate::opcode::{OpcodeTable, OperandFormat};
use crate::text::decode_utf16le;

use super::{
    AssignOp, ChoiceOption, CompareOp, CondClause, ObjHeader, ObjInstruction, ObjOperands,
    ObjScript, OisChoiceOption, Sos2TopicGroup, Sos2TopicOption, TopicMenuOption, VarScope,
};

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
