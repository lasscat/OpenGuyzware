use std::fmt::Write as _;

use super::{AssignOp, CondClause, ObjOperands, ObjScript, VarScope};

impl ObjScript {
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
