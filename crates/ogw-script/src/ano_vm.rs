//! *Anohana* (`ULJM-06115`, `EngineGeneration::CpkAno`) bytecode & table parsers.
//!
//! Covers:
//! - `ANO*_CMD.DAT` (`AnoScript`, `AnoInstruction`, `AnoOp`): all 35 `(u8 sub, u8 op)` pairs
//!   (verified 534/534 scripts, 209,261 instructions, 0 errors).
//! - `ANO*_MES.DAT` (`AnoMesTable`): fixed 144-byte `3×48` B CP932 dialogue records
//!   (verified 534/534 files, 27,519 records, 0 CP932 errors).
//! - `3d_start_*.dat` & `ano3d_*.dat` (`Ano3dScript`): 20-byte header + ASCII opcode stream
//!   + voice cue extraction (verified 59/59 files).
//! - Data tables: `AnoKeyTable` (`KEY.DAT` / `dat_key.dat` / `dat_key_doc.dat` / `dat_key_flag.dat`),
//!   `AnoMapTable` (`dat_map.dat`), `AnoUvTable` (`dat_uv.dat`).
//! - `AnoScript::to_ir`: lowers *Anohana* scenes directly into unified `IrScript`.

use ogw_vfs::EngineGeneration;
use serde::{Deserialize, Serialize};

use crate::dialogue::DialogueLine;
use crate::error::{Result, ScriptError};
use crate::ir::{IrInstruction, IrOp, IrScript};
use crate::obj::{AssignOp, ChoiceOption, CompareOp, CondClause, ObjOperands, VarScope};
use crate::text::decode_shift_jis;

fn read_u16(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

fn read_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn decode_cstr_sjis_aligned(buf: &[u8], start: usize, str_off: usize) -> Result<(String, usize)> {
    let mut p = start + str_off;
    if p > buf.len() {
        return Err(ScriptError::InvalidObj(format!(
            "ANO string start 0x{p:x} out of bounds (len=0x{:x})",
            buf.len()
        )));
    }
    let s_start = p;
    while p < buf.len() && buf[p] != 0 {
        p += 1;
    }
    let text = decode_shift_jis(&buf[s_start..p]);
    if p < buf.len() {
        p += 1; // consume NUL
    }
    if (p - start) % 2 != 0 {
        p += 1;
    }
    while p + 2 <= buf.len() && buf[p] == 0 && buf[p + 1] == 0 {
        p += 2;
    }
    let end = p.min(buf.len());
    Ok((text, end - start))
}

/// Decoded operation inside an *Anohana* `ANO*_CMD.DAT` script.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum AnoOp {
    /// `(0x00, 0xD8)` transition/chapter marker (2 B).
    ChapterMarker,
    /// `(0x00, 0xD9)` clear/reset sprites (2 B).
    ClearSprites,
    /// `(0x00, 0xDB)` sprite/layer toggle (4 B).
    LayerToggle(u16),
    /// `(0x00, 0xDC)` return from `ANO80` memory scene (2 B).
    ReturnMemory,
    /// `(0x00, 0xDD)` unlock keyword / "Kyou no Omoide" / diary entry (12 B).
    UnlockKeyword([u8; 10]),
    /// `(0x00, 0xDF)` time-of-day / header argument (4 B).
    TimeOfDay(u16),
    /// `(0x00, 0xE0)` scene-end toggle (4 B).
    SceneEndToggle(u16),
    /// `(0x00, 0xE1)` scene title string (variable, CP932).
    SceneTitle(String),
    /// `(0x00, 0xE2)` script terminator (4 B).
    ScriptEnd(u16),
    /// `(0x00, 0xE4)` memory/event trigger (6 B).
    MemoryTrigger(u16, u16),
    /// `(0x00, 0xE7)` sprite control command (variable by `sub`).
    SpriteCtrl {
        slot: u16,
        sub: u16,
        params: Vec<u16>,
    },
    /// `(0x00, 0xEA)` ending marker (2 B).
    EndingMark,
    /// `(0x00, 0xEC)` load BG / special graphic (`sub=2,3` are 4 B; others carry ASCII `.PSP`).
    LoadBg { sub: u16, filename: Option<String> },
    /// `(0x00, 0xED)` screen shake `(dur, amp_x, amp_y)` (8 B).
    ScreenShake { dur: u16, amp_x: u16, amp_y: u16 },
    /// `(0x00, 0xF0)` mode toggle (4 B).
    ModeToggle(u16),
    /// `(0x00, 0xF1)` keyword/map multi-way branch (`count` 6-byte targets).
    MapBranch { flag: u16, targets: Vec<[u16; 3]> },
    /// `(0x00, 0xF2)` fade/transition (`sub=6` is 4 B; else 6 B).
    Fade { sub: u16, frames: Option<u16> },
    /// `(0x00, 0xF3)` flag/variable assignment (12 B).
    SetFlag {
        mode: u16,
        flag_id: u16,
        op: u16,
        value: u16,
        extra: u16,
    },
    /// `(0x00, 0xF4)` conditional branch (18 B).
    BranchIf { raw: [u8; 16] },
    /// `(0x00, 0xF5)` choice menu (`n × (pad, target, mes_idx)` + optional `00 FF` trailer).
    Choice {
        options: Vec<(u32, u16)>,
        has_cancel_trailer: bool,
    },
    /// `(0x00, 0xF6)` jump to next script `(pad, chap_scene_hi, sub_lo)` (8 B).
    JumpScript {
        pad: u16,
        chap_scene: u16,
        sub: u16,
    },
    /// `(0x00, 0xF7)` wait `(frames)` (4 B).
    Wait(u16),
    /// `(0x00, 0xF8)` set speaker name (CP932 string).
    SetSpeaker(String),
    /// `(0x00, 0xF9)` dialogue window / speaker mode (4 B).
    WindowMode(u8, u8),
    /// `(0x00, 0xFA)` display message `(mes_idx)` (4 B).
    ShowMessage(u16),
    /// `(0x00, 0xFB)` play voice cue (ASCII string matching `VOICE.acb`).
    PlayVoice(String),
    /// `(0x01..=0x03, 0xFC)` play SE `(sub, mode, delay, se_cpk_id)` (8 B).
    PlaySe {
        channel: u8,
        mode: u16,
        delay: u16,
        se_id: u16,
    },
    /// `(0x10, 0xFC)` stop SE channel (4 B).
    StopSe(u16),
    /// `(0x30, 0xFC)` fade SE channel (6 B).
    FadeSe(u16, u16),
    /// `(0x00, 0xFD)` play BGM (ASCII cue name, e.g. `"BGM013"`).
    PlayBgm(String),
    /// `(0x10, 0xFD)` stop BGM (4 B).
    StopBgm(u16),
    /// `(0x00, 0xFE)` load sprite `(slot, ASCII .PSP filename)`.
    LoadSprite { slot: u16, filename: String },
    /// `(0x00, 0xFF)` scene header `(unk, chap_scene, sub)` (8 B).
    SceneHeader { unk: u16, chap_scene: u16, sub: u16 },
}

/// Single instruction in an *Anohana* `ANO*_CMD.DAT` file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnoInstruction {
    pub index: usize,
    pub offset: usize,
    pub len: usize,
    pub sub: u8,
    pub opcode: u8,
    pub op: AnoOp,
}

/// Complete parsed *Anohana* `ANO*_CMD.DAT` bytecode script.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnoScript {
    pub instructions: Vec<AnoInstruction>,
}

impl AnoScript {
    /// Parses an *Anohana* `ANO*_CMD.DAT` byte buffer covering all 35 `(sub, op)` pairs.
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut instructions = Vec::new();
        let mut pos = 0usize;
        while pos + 2 <= data.len() {
            let sub = data[pos];
            let opcode = data[pos + 1];
            let (op, len) = match (sub, opcode) {
                (0x00, 0xD8) => (AnoOp::ChapterMarker, 2),
                (0x00, 0xD9) => (AnoOp::ClearSprites, 2),
                (0x00, 0xDC) => (AnoOp::ReturnMemory, 2),
                (0x00, 0xEA) => (AnoOp::EndingMark, 2),
                (0x00, 0xDB) => (AnoOp::LayerToggle(need_u16(data, pos + 2)?), 4),
                (0x00, 0xDF) => (AnoOp::TimeOfDay(need_u16(data, pos + 2)?), 4),
                (0x00, 0xE0) => (AnoOp::SceneEndToggle(need_u16(data, pos + 2)?), 4),
                (0x00, 0xE2) => (AnoOp::ScriptEnd(need_u16(data, pos + 2)?), 4),
                (0x00, 0xF0) => (AnoOp::ModeToggle(need_u16(data, pos + 2)?), 4),
                (0x00, 0xF7) => (AnoOp::Wait(need_u16(data, pos + 2)?), 4),
                (0x00, 0xF9) => {
                    ensure_len(data, pos, 4)?;
                    (AnoOp::WindowMode(data[pos + 2], data[pos + 3]), 4)
                }
                (0x00, 0xFA) => (AnoOp::ShowMessage(need_u16(data, pos + 2)?), 4),
                (0x10, 0xFC) => (AnoOp::StopSe(need_u16(data, pos + 2)?), 4),
                (0x10, 0xFD) => (AnoOp::StopBgm(need_u16(data, pos + 2)?), 4),
                (0x00, 0xE4) => {
                    ensure_len(data, pos, 6)?;
                    (
                        AnoOp::MemoryTrigger(read_u16(data, pos + 2), read_u16(data, pos + 4)),
                        6,
                    )
                }
                (0x30, 0xFC) => {
                    ensure_len(data, pos, 6)?;
                    (
                        AnoOp::FadeSe(read_u16(data, pos + 2), read_u16(data, pos + 4)),
                        6,
                    )
                }
                (0x00, 0xED) => {
                    ensure_len(data, pos, 8)?;
                    (
                        AnoOp::ScreenShake {
                            dur: read_u16(data, pos + 2),
                            amp_x: read_u16(data, pos + 4),
                            amp_y: read_u16(data, pos + 6),
                        },
                        8,
                    )
                }
                (0x00, 0xF6) => {
                    ensure_len(data, pos, 8)?;
                    (
                        AnoOp::JumpScript {
                            pad: read_u16(data, pos + 2),
                            chap_scene: read_u16(data, pos + 4),
                            sub: read_u16(data, pos + 6),
                        },
                        8,
                    )
                }
                (0x00, 0xFF) => {
                    ensure_len(data, pos, 8)?;
                    (
                        AnoOp::SceneHeader {
                            unk: read_u16(data, pos + 2),
                            chap_scene: read_u16(data, pos + 4),
                            sub: read_u16(data, pos + 6),
                        },
                        8,
                    )
                }
                (0x01 | 0x02 | 0x03, 0xFC) => {
                    ensure_len(data, pos, 8)?;
                    (
                        AnoOp::PlaySe {
                            channel: sub,
                            mode: read_u16(data, pos + 2),
                            delay: read_u16(data, pos + 4),
                            se_id: read_u16(data, pos + 6),
                        },
                        8,
                    )
                }
                (0x00, 0xDD) => {
                    ensure_len(data, pos, 12)?;
                    let mut raw = [0u8; 10];
                    raw.copy_from_slice(&data[pos + 2..pos + 12]);
                    (AnoOp::UnlockKeyword(raw), 12)
                }
                (0x00, 0xF3) => {
                    ensure_len(data, pos, 12)?;
                    (
                        AnoOp::SetFlag {
                            mode: read_u16(data, pos + 2),
                            flag_id: read_u16(data, pos + 4),
                            op: read_u16(data, pos + 6),
                            value: read_u16(data, pos + 8),
                            extra: read_u16(data, pos + 10),
                        },
                        12,
                    )
                }
                (0x00, 0xF4) => {
                    ensure_len(data, pos, 18)?;
                    let mut raw = [0u8; 16];
                    raw.copy_from_slice(&data[pos + 2..pos + 18]);
                    (AnoOp::BranchIf { raw }, 18)
                }
                (0x00, 0xF2) => {
                    let s = need_u16(data, pos + 2)?;
                    if s == 6 {
                        (
                            AnoOp::Fade {
                                sub: s,
                                frames: None,
                            },
                            4,
                        )
                    } else {
                        ensure_len(data, pos, 6)?;
                        (
                            AnoOp::Fade {
                                sub: s,
                                frames: Some(read_u16(data, pos + 4)),
                            },
                            6,
                        )
                    }
                }
                (0x00, 0xE7) => {
                    ensure_len(data, pos, 6)?;
                    let slot = read_u16(data, pos + 2);
                    let s = read_u16(data, pos + 4);
                    let len = match s {
                        0 => 12,
                        1 => 16,
                        2 => 6,
                        3 | 4 | 5 | 9 | 10 => 8,
                        _ => {
                            return Err(ScriptError::InvalidObj(format!(
                                "unknown ANO E7 sub={s} at offset 0x{pos:x}"
                            )))
                        }
                    };
                    ensure_len(data, pos, len)?;
                    let params = data[pos + 6..pos + len]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&c| u16::from_le_bytes(c))
                        .collect();
                    (
                        AnoOp::SpriteCtrl {
                            slot,
                            sub: s,
                            params,
                        },
                        len,
                    )
                }
                (0x00, 0xE1) => {
                    let (s, l) = decode_cstr_sjis_aligned(data, pos, 2)?;
                    (AnoOp::SceneTitle(s), l)
                }
                (0x00, 0xF8) => {
                    let (s, l) = decode_cstr_sjis_aligned(data, pos, 2)?;
                    (AnoOp::SetSpeaker(s), l)
                }
                (0x00, 0xFB) => {
                    let (s, l) = decode_cstr_sjis_aligned(data, pos, 2)?;
                    (AnoOp::PlayVoice(s), l)
                }
                (0x00, 0xFD) => {
                    let (s, l) = decode_cstr_sjis_aligned(data, pos, 2)?;
                    (AnoOp::PlayBgm(s), l)
                }
                (0x00, 0xFE) => {
                    let slot = need_u16(data, pos + 2)?;
                    let (s, l) = decode_cstr_sjis_aligned(data, pos, 4)?;
                    (AnoOp::LoadSprite { slot, filename: s }, l)
                }
                (0x00, 0xEC) => {
                    let s = need_u16(data, pos + 2)?;
                    if matches!(s, 2 | 3) {
                        (
                            AnoOp::LoadBg {
                                sub: s,
                                filename: None,
                            },
                            4,
                        )
                    } else {
                        let (name, l) = decode_cstr_sjis_aligned(data, pos, 4)?;
                        (
                            AnoOp::LoadBg {
                                sub: s,
                                filename: Some(name),
                            },
                            l,
                        )
                    }
                }
                (0x00, 0xF1) => {
                    ensure_len(data, pos, 6)?;
                    let flag = read_u16(data, pos + 2);
                    let count = read_u16(data, pos + 4) as usize;
                    let len = 6 + count * 6;
                    ensure_len(data, pos, len)?;
                    let mut targets = Vec::with_capacity(count);
                    for k in 0..count {
                        let base = pos + 6 + k * 6;
                        targets.push([
                            read_u16(data, base),
                            read_u16(data, base + 2),
                            read_u16(data, base + 4),
                        ]);
                    }
                    (AnoOp::MapBranch { flag, targets }, len)
                }
                (0x00, 0xF5) => {
                    ensure_len(data, pos, 4)?;
                    let count = read_u16(data, pos + 2) as usize;
                    let mut len = 4 + count * 8;
                    ensure_len(data, pos, len)?;
                    let mut options = Vec::with_capacity(count);
                    for k in 0..count {
                        let base = pos + 4 + k * 8;
                        let target = read_u32(data, base + 2);
                        let mes_idx = read_u16(data, base + 6);
                        options.push((target, mes_idx));
                    }
                    let has_cancel_trailer = if pos + len + 2 <= data.len()
                        && data[pos + len] == 0x00
                        && data[pos + len + 1] == 0xFF
                    {
                        len += 8;
                        ensure_len(data, pos, len)?;
                        true
                    } else {
                        false
                    };
                    (
                        AnoOp::Choice {
                            options,
                            has_cancel_trailer,
                        },
                        len,
                    )
                }
                _ => {
                    return Err(ScriptError::InvalidObj(format!(
                        "unknown ANO opcode (0x{sub:02x}, 0x{opcode:02x}) at offset 0x{pos:x} (len=0x{:x})",
                        data.len()
                    )));
                }
            };
            ensure_len(data, pos, len)?;
            instructions.push(AnoInstruction {
                index: instructions.len(),
                offset: pos,
                len,
                sub,
                opcode,
                op,
            });
            pos += len;
        }
        if pos != data.len() {
            return Err(ScriptError::InvalidObj(format!(
                "ANO trailing bytes: ended at 0x{pos:x} of 0x{:x}",
                data.len()
            )));
        }
        Ok(Self { instructions })
    }

    /// Lowers an *Anohana* `ANO*_CMD.DAT` + `ANO*_MES.DAT` pair into unified `IrScript`.
    pub fn to_ir(
        &self,
        mes: &AnoMesTable,
        script_id: usize,
        script_name: &str,
        script_id_lookup: &dyn Fn(&str) -> Option<usize>,
    ) -> IrScript {
        let mut out = Vec::with_capacity(self.instructions.len());
        for insn in &self.instructions {
            let op = match &insn.op {
                AnoOp::SceneTitle(title) => IrOp::SetChapterTitle {
                    title: title.clone(),
                },
                AnoOp::SetSpeaker(name) => IrOp::SetSpeakerName { name: name.clone() },
                AnoOp::PlayVoice(name) => IrOp::PlayVoiceByName { name: name.clone() },
                AnoOp::ShowMessage(idx) => {
                    let raw = mes
                        .get(*idx as usize)
                        .map(|s| s.to_string())
                        .unwrap_or_default();
                    IrOp::ShowDialogue {
                        voice_id: -1,
                        speaker_id: -1,
                        line: DialogueLine::parse(&raw),
                        auto_wait_ms: None,
                        is_notice: false,
                    }
                }
                AnoOp::LoadBg { sub, filename } => IrOp::LoadBgByName {
                    name: filename.clone().unwrap_or_default(),
                    sub: *sub,
                },
                AnoOp::LoadSprite { slot, filename } => IrOp::LoadSpriteByName {
                    slot: *slot,
                    name: filename.clone(),
                },
                AnoOp::ClearSprites => IrOp::LoadSpriteByName {
                    slot: u16::MAX,
                    name: String::new(),
                },
                AnoOp::PlayBgm(name) => IrOp::PlayBgmByName {
                    name: name.clone(),
                    fade_ms: 0,
                },
                AnoOp::StopBgm(fade) => IrOp::StopBgm {
                    channel: 0,
                    fade_ms: *fade as u32 * 16,
                },
                AnoOp::PlaySe { se_id, .. } => IrOp::PlaySe {
                    se_id: *se_id as u32,
                    volume_pct: 100,
                },
                AnoOp::StopSe(fade) | AnoOp::FadeSe(fade, _) => IrOp::StopSe {
                    fade_ms: *fade as u32 * 16,
                },
                AnoOp::Fade { sub, frames } => IrOp::ScreenFade {
                    color_idx: 0,
                    alpha_from: if *sub == 0 { 0 } else { 255 },
                    alpha_to: if *sub == 0 { 255 } else { 0 },
                    duration_ms: frames.unwrap_or(0) as u32 * 16,
                    mode: *sub as i32,
                    is_flash: false,
                },
                AnoOp::Wait(frames) => IrOp::Wait {
                    duration_ms: *frames as u32 * 16,
                },
                AnoOp::ScreenShake { dur, amp_x, amp_y } => IrOp::CameraEffect {
                    opcode: 0x00ED,
                    mnemonic: "ANO_SHAKE".into(),
                    words: vec![*dur as u32, *amp_x as u32, *amp_y as u32],
                },
                AnoOp::Choice { options, .. } => IrOp::Choice {
                    options: options
                        .iter()
                        .map(|&(target, mes_idx)| ChoiceOption {
                            target_insn: target,
                            text: mes
                                .get(mes_idx as usize)
                                .map(|s| s.to_string())
                                .unwrap_or_default(),
                            condition: None,
                        })
                        .collect(),
                    cancel_option: None,
                    is_debug_menu: false,
                },
                AnoOp::SetFlag {
                    flag_id, op, value, ..
                } => IrOp::SetVar {
                    scope: VarScope::Global,
                    var_id: *flag_id as u32,
                    op: AssignOp::from_raw(*op as u32),
                    rhs_scope: None,
                    value: *value as i32,
                },
                AnoOp::BranchIf { raw } => {
                    let flag_id = read_u16(raw, 2) as u32;
                    let val = read_u16(raw, 8) as i32;
                    let target = read_u16(raw, 12) as usize;
                    IrOp::BranchIf {
                        clause: CondClause {
                            scope: VarScope::Global,
                            var_id: flag_id,
                            cmp: CompareOp::Eq,
                            rhs_type: 2,
                            rhs_value: val,
                        },
                        target_insn: target,
                        jump_when_true: true,
                    }
                }
                AnoOp::JumpScript {
                    chap_scene, sub, ..
                } => {
                    let chap = (*chap_scene >> 8) & 0xFF;
                    let scene = *chap_scene & 0xFF;
                    let sub_hi = (*sub >> 8) & 0xFF;
                    let sub_lo = *sub & 0xFF;
                    let candidate = format!("ANO00_{chap:02}_{scene:02}_{sub_hi:02}{sub_lo:02}");
                    if let Some(target_id) = script_id_lookup(&candidate) {
                        IrOp::JumpScript {
                            target_script_id: target_id,
                        }
                    } else {
                        IrOp::JumpScriptByName {
                            script_name: candidate,
                        }
                    }
                }
                AnoOp::UnlockKeyword(raw) => IrOp::AnoKeywordUnlock { raw: raw.to_vec() },
                AnoOp::MapBranch { targets, .. } => IrOp::AnoMapBranch {
                    count: targets.len() as u16,
                    targets: targets.iter().map(|t| t[1] as u32).collect(),
                },
                AnoOp::ReturnMemory | AnoOp::ScriptEnd(_) | AnoOp::EndingMark => IrOp::Return,
                _ => IrOp::GameCommand {
                    opcode: ((insn.sub as u16) << 8) | insn.opcode as u16,
                    mnemonic: format!("ANO_{:02X}_{:02X}", insn.sub, insn.opcode),
                    operands: ObjOperands::FixedI32(Vec::new()),
                },
            };
            out.push(IrInstruction {
                source_index: insn.index,
                opcode: ((insn.sub as u16) << 8) | insn.opcode as u16,
                op,
            });
        }
        IrScript {
            script_id: Some(script_id),
            name: Some(script_name.to_string()),
            generation: EngineGeneration::CpkAno,
            compile_timestamp: String::new(),
            instructions: out,
        }
    }
}

fn ensure_len(data: &[u8], pos: usize, need: usize) -> Result<()> {
    if pos.saturating_add(need) > data.len() {
        Err(ScriptError::InvalidObj(format!(
            "ANO instruction truncated at 0x{pos:x} (need {need}, len=0x{:x})",
            data.len()
        )))
    } else {
        Ok(())
    }
}

fn need_u16(data: &[u8], off: usize) -> Result<u16> {
    ensure_len(data, off, 2)?;
    Ok(read_u16(data, off))
}

/// Parsed *Anohana* `ANO*_MES.DAT` message table (fixed 144 B = `3×48` B CP932 records).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnoMesTable {
    pub messages: Vec<String>,
}

impl AnoMesTable {
    pub const RECORD_SIZE: usize = 144;
    pub const LINE_SIZE: usize = 48;

    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() % Self::RECORD_SIZE != 0 {
            return Err(ScriptError::InvalidTable {
                table: "ANO*_MES.DAT",
                reason: format!(
                    "size {} is not a multiple of {} bytes",
                    data.len(),
                    Self::RECORD_SIZE
                ),
            });
        }
        let count = data.len() / Self::RECORD_SIZE;
        let mut messages = Vec::with_capacity(count);
        for i in 0..count {
            let rec = &data[i * Self::RECORD_SIZE..(i + 1) * Self::RECORD_SIZE];
            let mut lines = Vec::with_capacity(3);
            for l in 0..3 {
                let slot = &rec[l * Self::LINE_SIZE..(l + 1) * Self::LINE_SIZE];
                let end = slot.iter().position(|&b| b == 0).unwrap_or(slot.len());
                if end > 0 {
                    lines.push(decode_shift_jis(&slot[..end]));
                }
            }
            messages.push(lines.join("\n"));
        }
        Ok(Self { messages })
    }

    pub fn get(&self, idx: usize) -> Option<&str> {
        self.messages.get(idx).map(String::as_str)
    }
}

/// Parsed *Anohana* `3d_start_*.dat` / `ano3d_*.dat` 3D choreography script.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Ano3dScript {
    pub total_size: u32,
    pub header_size: u32,
    pub table_offsets: [u32; 3],
    pub voice_cues: Vec<String>,
    pub raw_body_len: usize,
}

impl Ano3dScript {
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 20 {
            return Err(ScriptError::InvalidTable {
                table: "ano3d_*.dat",
                reason: "shorter than 20-byte header".into(),
            });
        }
        let total_size = read_u32(data, 0);
        let header_size = read_u32(data, 4);
        let table_offsets = [read_u32(data, 8), read_u32(data, 12), read_u32(data, 16)];
        if total_size as usize != data.len() || header_size != 0x14 {
            return Err(ScriptError::InvalidTable {
                table: "ano3d_*.dat",
                reason: format!(
                    "invalid header total_size={total_size} (file={}), header_size=0x{header_size:x}",
                    data.len()
                ),
            });
        }
        // Extract ASCII voice cue identifiers (e.g. `MNM_0123`, `JNT_0045`, `TTD_0001_B`).
        let mut voice_cues = Vec::new();
        let body = &data[20..];
        let mut i = 0usize;
        while i < body.len() {
            if body[i].is_ascii_uppercase() {
                let start = i;
                while i < body.len()
                    && (body[i].is_ascii_uppercase()
                        || body[i].is_ascii_digit()
                        || body[i] == b'_')
                {
                    i += 1;
                }
                let slice = &body[start..i];
                if slice.len() >= 6 && slice.contains(&b'_') {
                    if let Ok(s) = std::str::from_utf8(slice) {
                        let has_digits = s.bytes().filter(|b| b.is_ascii_digit()).count() >= 3;
                        if has_digits && !voice_cues.contains(&s.to_string()) {
                            voice_cues.push(s.to_string());
                        }
                    }
                }
            } else {
                i += 1;
            }
        }
        Ok(Self {
            total_size,
            header_size,
            table_offsets,
            voice_cues,
            raw_body_len: body.len(),
        })
    }
}

/// *Anohana* keyword table combining `ANO00_00_00_00_KEY.DAT`, `dat_key.dat`, `dat_key_doc.dat`, and `dat_key_flag.dat`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnoKeyTable {
    pub keys: Vec<String>,
    pub titles: Vec<String>,
    pub descriptions: Vec<String>,
    pub flag_map: Vec<u16>,
}

impl AnoKeyTable {
    pub fn parse_key_dat(data: &[u8]) -> Result<Vec<String>> {
        if data.len() % 48 != 0 {
            return Err(ScriptError::InvalidTable {
                table: "KEY.DAT",
                reason: format!("size {} is not a multiple of 48", data.len()),
            });
        }
        Ok(data
            .chunks_exact(48)
            .map(|c| {
                let end = c.iter().position(|&b| b == 0).unwrap_or(48);
                decode_shift_jis(&c[..end])
            })
            .collect())
    }

    pub fn parse_nul_delimited(data: &[u8]) -> Vec<String> {
        let trimmed = if data.ends_with(&[0xFF, 0xFF]) {
            &data[..data.len() - 2]
        } else {
            data
        };
        trimmed
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(decode_shift_jis)
            .collect()
    }

    pub fn parse_flag_map(data: &[u8]) -> Result<Vec<u16>> {
        if data.len() % 2 != 0 {
            return Err(ScriptError::InvalidTable {
                table: "dat_key_flag.dat",
                reason: format!("odd byte length {}", data.len()),
            });
        }
        Ok(data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect())
    }

    pub fn from_parts(
        key_dat: &[u8],
        dat_key: &[u8],
        dat_key_doc: &[u8],
        dat_key_flag: &[u8],
    ) -> Result<Self> {
        Ok(Self {
            keys: Self::parse_key_dat(key_dat)?,
            titles: Self::parse_nul_delimited(dat_key),
            descriptions: Self::parse_nul_delimited(dat_key_doc),
            flag_map: Self::parse_flag_map(dat_key_flag)?,
        })
    }
}

/// Chichibu map pin record inside *Anohana* `dat_map.dat`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnoMapPin {
    pub slot: u16,
    pub x: u16,
    pub y: u16,
    pub loc_id: u16,
    pub icon_type: u16,
}

/// Parsed *Anohana* `dat_map.dat` map pin table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnoMapTable {
    pub header_tag: u32,
    pub pins: Vec<AnoMapPin>,
}

impl AnoMapTable {
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 4 {
            return Err(ScriptError::InvalidTable {
                table: "dat_map.dat",
                reason: "shorter than 4-byte header".into(),
            });
        }
        let header_tag = read_u32(data, 0);
        let mut pins = Vec::new();
        let mut pos = 4usize;
        while pos + 10 <= data.len() {
            let slot = read_u16(data, pos);
            let x = read_u16(data, pos + 2);
            let y = read_u16(data, pos + 4);
            let loc_id = read_u16(data, pos + 6);
            let icon_type = read_u16(data, pos + 8);
            if slot == 0 && x == 0 && y == 0 && loc_id == 0 && icon_type == 0 {
                pos += 10;
                continue;
            }
            pins.push(AnoMapPin {
                slot,
                x,
                y,
                loc_id,
                icon_type,
            });
            pos += 10;
        }
        Ok(Self { header_tag, pins })
    }
}

/// Single sprite eye/mouth UV record in *Anohana* `dat_uv.dat` (28 bytes).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnoUvEntry {
    pub tex_id: u16,
    pub eye_rect: [u16; 4],
    pub eye_flag: u16,
    pub mouth_rect: [u16; 4],
    pub mouth_flag: u16,
}

/// Parsed *Anohana* `dat_uv.dat` (45 × 28 B sprite UV table).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnoUvTable {
    pub entries: Vec<AnoUvEntry>,
}

impl AnoUvTable {
    pub const RECORD_SIZE: usize = 28;

    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() % Self::RECORD_SIZE != 0 {
            return Err(ScriptError::InvalidTable {
                table: "dat_uv.dat",
                reason: format!(
                    "size {} is not a multiple of {}",
                    data.len(),
                    Self::RECORD_SIZE
                ),
            });
        }
        let mut entries = Vec::with_capacity(data.len() / Self::RECORD_SIZE);
        for chunk in data.chunks_exact(Self::RECORD_SIZE) {
            entries.push(AnoUvEntry {
                tex_id: read_u16(chunk, 0),
                eye_rect: [
                    read_u16(chunk, 4),
                    read_u16(chunk, 6),
                    read_u16(chunk, 8),
                    read_u16(chunk, 10),
                ],
                eye_flag: read_u16(chunk, 12),
                mouth_rect: [
                    read_u16(chunk, 16),
                    read_u16(chunk, 18),
                    read_u16(chunk, 20),
                    read_u16(chunk, 22),
                ],
                mouth_flag: read_u16(chunk, 24),
            });
        }
        Ok(Self { entries })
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
    fn parses_synthetic_ano_cmd_mes_and_lowers_to_ir() {
        let mut cmd = Vec::new();
        // (00, FF) SceneHeader
        cmd.extend_from_slice(&[0x00, 0xFF, 0, 0, 1, 1, 0, 0]);
        // (00, E1) SceneTitle "永遠の夏" (8 B) + 00 00
        cmd.extend_from_slice(&[0x00, 0xE1]);
        cmd.extend_from_slice(&encode_sjis("永遠の夏"));
        cmd.extend_from_slice(&[0x00, 0x00]);
        // (00, EC) LoadBg "BG051.PSP" (9 B + 1 NUL + 2 align/pad)
        cmd.extend_from_slice(&[0x00, 0xEC, 0x00, 0x00]);
        cmd.extend_from_slice(b"BG051.PSP\0\0\0");
        // (00, F8) SetSpeaker "めんま" (6 B) + 00 00
        cmd.extend_from_slice(&[0x00, 0xF8]);
        cmd.extend_from_slice(&encode_sjis("めんま"));
        cmd.extend_from_slice(&[0x00, 0x00]);
        // (00, FB) PlayVoice "MNM_0001" + 00 00
        cmd.extend_from_slice(&[0x00, 0xFB]);
        cmd.extend_from_slice(b"MNM_0001\0\0");
        // (00, FA) ShowMessage(0)
        cmd.extend_from_slice(&[0x00, 0xFA, 0x00, 0x00]);
        // (00, DC) ReturnMemory
        cmd.extend_from_slice(&[0x00, 0xDC]);

        let script = AnoScript::parse(&cmd).unwrap();
        assert_eq!(script.instructions.len(), 7);

        let mut mes_buf = vec![0u8; 144];
        let l1 = encode_sjis("じんたん、みーつけた");
        mes_buf[..l1.len()].copy_from_slice(&l1);
        let mes = AnoMesTable::parse(&mes_buf).unwrap();
        assert_eq!(mes.get(0), Some("じんたん、みーつけた"));

        let ir = script.to_ir(&mes, 0, "ANO00_00_01_01", &|_| None);
        assert!(matches!(ir.instructions[1].op, IrOp::SetChapterTitle { ref title } if title == "永遠の夏"));
        assert!(matches!(ir.instructions[2].op, IrOp::LoadBgByName { ref name, .. } if name == "BG051.PSP"));
        assert!(matches!(ir.instructions[3].op, IrOp::SetSpeakerName { ref name } if name == "めんま"));
        assert!(matches!(ir.instructions[4].op, IrOp::PlayVoiceByName { ref name } if name == "MNM_0001"));
        assert!(matches!(ir.instructions[5].op, IrOp::ShowDialogue { .. }));
        assert_eq!(ir.instructions[6].op, IrOp::Return);
    }

    #[test]
    fn parses_synthetic_ano_3d_key_map_and_uv() {
        let mut td = Vec::new();
        let body = b"P\0MNM_0042\0";
        let total = (20 + body.len()) as u32;
        for w in [total, 0x14, 20, 24, 28] {
            td.extend_from_slice(&w.to_le_bytes());
        }
        td.extend_from_slice(body);
        let parsed_td = Ano3dScript::parse(&td).unwrap();
        assert_eq!(parsed_td.voice_cues, vec!["MNM_0042"]);

        let mut key_dat = vec![0u8; 48];
        let kw = encode_sjis("うんてい");
        key_dat[..kw.len()].copy_from_slice(&kw);
        let mut dat_key = encode_sjis("願い事");
        dat_key.extend_from_slice(&[0x00, 0xFF, 0xFF]);
        let mut flag_map = Vec::new();
        flag_map.extend_from_slice(&0u16.to_le_bytes());
        let kt = AnoKeyTable::from_parts(&key_dat, &dat_key, &dat_key, &flag_map).unwrap();
        assert_eq!(kt.keys, vec!["うんてい"]);
        assert_eq!(kt.flag_map, vec![0]);

        let mut map_buf = Vec::new();
        map_buf.extend_from_slice(&0u32.to_le_bytes());
        for w in [1u16, 100, 120, 4, 2] {
            map_buf.extend_from_slice(&w.to_le_bytes());
        }
        let mt = AnoMapTable::parse(&map_buf).unwrap();
        assert_eq!(mt.pins.len(), 1);
        assert_eq!(mt.pins[0].x, 100);

        let uv_buf = vec![0u8; 28];
        let uv = AnoUvTable::parse(&uv_buf).unwrap();
        assert_eq!(uv.entries.len(), 1);
    }
}
