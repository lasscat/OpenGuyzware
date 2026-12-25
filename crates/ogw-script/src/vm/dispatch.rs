use crate::error::{Result, ScriptError};
use crate::ir::IrOp;
use crate::obj::{AssignOp, ChoiceOption, ObjOperands, VarScope};

use super::expr::check_targets;
use super::{AaaChoiceEntry, CallFrame, LayerImageCmd, PendingBranch, ScriptVm, VmHost, VmYield};

impl ScriptVm {
    fn game_command(
        &self,
        host: &mut impl VmHost,
        opcode: u16,
        mnemonic: &str,
        operands: &ObjOperands,
    ) {
        if !host.dispatch_game_command(opcode, mnemonic, operands) {
            host.on_unhandled_op(self.state.script_id, self.state.pc, opcode, mnemonic);
        }
    }

    /// Executes a single IR instruction and returns its `VmYield`.
    pub fn step(&mut self, host: &mut impl VmHost) -> Result<VmYield> {
        if self.state.halted {
            return Ok(VmYield::Halted);
        }
        if let Some(ref pending) = self.state.pending_branch {
            return Ok(match pending.clone() {
                PendingBranch::Choice {
                    script_id,
                    insn_index,
                    global_choice_id,
                    options,
                    cancel_option,
                    is_debug_menu,
                } => VmYield::Choice {
                    script_id,
                    insn_index,
                    global_choice_id,
                    options,
                    cancel_option,
                    is_debug_menu,
                },
                PendingBranch::OisChoice {
                    script_id,
                    insn_index,
                    global_choice_id,
                    options,
                    ..
                } => VmYield::OisChoice {
                    script_id,
                    insn_index,
                    global_choice_id,
                    options,
                },
                PendingBranch::OisTsukkomi {
                    target_hit,
                    target_miss,
                } => VmYield::OisTsukkomi {
                    kind: 0,
                    cutin_id: 0,
                    target_hit,
                    target_miss,
                    timeout_ms: 0,
                    rect: [0; 4],
                },
                PendingBranch::Sos2TopicMenu {
                    script_id,
                    insn_index,
                    groups,
                    ..
                } => VmYield::Sos2TopicMenu {
                    script_id,
                    insn_index,
                    groups,
                },
                PendingBranch::MapSelect {
                    script_id,
                    insn_index,
                    map_id,
                    hide_flags,
                    ..
                } => VmYield::MapSelect {
                    script_id,
                    insn_index,
                    map_id,
                    hide_flags,
                },
                PendingBranch::HennekoMapSelect {
                    script_id,
                    insn_index,
                    entries,
                    ..
                } => VmYield::HennekoMapSelect {
                    script_id,
                    insn_index,
                    entries,
                },
                PendingBranch::AaaChoice {
                    script_id,
                    insn_index,
                    options,
                    default_target,
                    targets,
                    mode,
                    flag,
                    voice_id,
                } => VmYield::AaaChoice {
                    script_id,
                    insn_index,
                    options,
                    default_target,
                    targets,
                    mode,
                    flag,
                    voice_id,
                },
            });
        }

        let script = self
            .current_script
            .as_ref()
            .ok_or_else(|| ScriptError::VmError("no script loaded; call start_script()".into()))?;

        // Unwind any Gen 2.2 `if/else` guards whose `then` block fell straight into `else_target`.
        loop {
            let redirect =
                self.state
                    .gen22_if_ends
                    .last()
                    .copied()
                    .and_then(|(depth, _, else_t, end_t)| {
                        if depth == self.state.call_stack.len() && self.state.pc == else_t {
                            Some(end_t)
                        } else {
                            None
                        }
                    });
            let Some(end_t) = redirect else {
                break;
            };
            self.state.gen22_if_ends.pop();
            self.state.pc = end_t;
        }

        if self.state.pc >= script.instructions.len() {
            if let Some(frame) = self.state.call_stack.pop() {
                let caller = host.load_script(frame.script_id)?;
                self.state.script_id = frame.script_id;
                self.state.pc = frame.return_pc;
                self.current_script = Some(caller);
                return Ok(VmYield::Continue);
            }
            self.state.halted = true;
            return Ok(VmYield::Halted);
        }

        let insn = script.instructions[self.state.pc].clone();
        let cur_script_id = self.state.script_id;
        let cur_pc = self.state.pc;
        self.state.steps_executed += 1;
        host.on_ir_step(cur_script_id, cur_pc, &insn.op);
        check_targets(
            host,
            cur_script_id,
            cur_pc,
            &insn.op,
            script.instructions.len(),
        );

        match insn.op {
            IrOp::SetVar {
                scope,
                var_id,
                op,
                rhs_scope,
                value,
            } => {
                let cur = self.get_var(scope, var_id);
                let rhs = match rhs_scope {
                    Some(rs) => self.get_var(rs, value as u32),
                    None => value,
                };
                let next = match op {
                    AssignOp::Set => rhs,
                    AssignOp::Add => cur.saturating_add(rhs),
                    AssignOp::Sub => cur.saturating_sub(rhs),
                    AssignOp::BitOr => cur | rhs,
                    AssignOp::Unknown(_) => cur,
                };
                if matches!(op, AssignOp::Unknown(_))
                    || matches!(scope, VarScope::Other(_))
                    || matches!(rhs_scope, Some(VarScope::Other(_)))
                {
                    host.on_unhandled_op(
                        cur_script_id,
                        cur_pc,
                        insn.opcode,
                        "unsupported assignment",
                    );
                }
                self.write_var(host, scope, var_id, next);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::CondGuard { clauses } => {
                self.state.pc = self.eval_guard(
                    host,
                    insn.opcode,
                    &clauses,
                    "IF_GUARD",
                    cur_pc + 1,
                    cur_pc + 2,
                );
                Ok(VmYield::Continue)
            }
            IrOp::BranchIf {
                clause,
                target_insn,
                jump_when_true,
            } => {
                let (if_true, if_false) = if jump_when_true {
                    (target_insn, cur_pc + 1)
                } else {
                    (cur_pc + 1, target_insn)
                };
                self.state.pc =
                    self.eval_guard(host, insn.opcode, &[clause], "BRANCH_IF", if_true, if_false);
                Ok(VmYield::Continue)
            }
            IrOp::Jump { target_insn } => {
                let depth = self.state.call_stack.len();
                while let Some(&(d, then_t, else_t, _)) = self.state.gen22_if_ends.last() {
                    if d == depth && (target_insn >= else_t || target_insn < then_t) {
                        self.state.gen22_if_ends.pop();
                    } else {
                        break;
                    }
                }
                self.state.pc = target_insn;
                Ok(VmYield::Continue)
            }
            IrOp::CallLocal { target_insn } => {
                self.state.call_stack.push(CallFrame {
                    script_id: cur_script_id,
                    return_pc: cur_pc + 1,
                });
                self.state.pc = target_insn;
                Ok(VmYield::Continue)
            }
            IrOp::RetLocal => {
                if let Some(frame) = self.state.call_stack.pop() {
                    let depth = self.state.call_stack.len();
                    self.state.gen22_if_ends.retain(|&(d, _, _, _)| d <= depth);
                    if frame.script_id != cur_script_id {
                        let caller = host.load_script(frame.script_id)?;
                        self.state.script_id = frame.script_id;
                        self.current_script = Some(caller);
                    }
                    self.state.pc = frame.return_pc;
                    Ok(VmYield::Continue)
                } else {
                    self.state.pc = cur_pc + 1;
                    Ok(VmYield::Continue)
                }
            }
            IrOp::JumpScript { target_script_id } => {
                host.on_script_jump(target_script_id);
                let next_script = host.load_script(target_script_id)?;
                self.state.script_id = target_script_id;
                self.state.pc = 0;
                self.state.gen22_if_ends.clear();
                self.current_script = Some(next_script);
                Ok(VmYield::Continue)
            }
            IrOp::JumpScriptByName { script_name } => {
                if let Some(target_script_id) = host.resolve_script_name(&script_name) {
                    host.on_script_jump(target_script_id);
                    let next_script = host.load_script(target_script_id)?;
                    self.state.script_id = target_script_id;
                    self.state.pc = 0;
                    self.state.call_stack.clear();
                    self.state.gen22_if_ends.clear();
                    self.current_script = Some(next_script);
                    Ok(VmYield::Continue)
                } else {
                    self.state.halted = true;
                    Ok(VmYield::Halted)
                }
            }
            IrOp::CallScript { target_script_id } => {
                let next_script = host.load_script(target_script_id)?;
                self.state.call_stack.push(CallFrame {
                    script_id: cur_script_id,
                    return_pc: cur_pc + 1,
                });
                self.state.script_id = target_script_id;
                self.state.pc = 0;
                self.current_script = Some(next_script);
                Ok(VmYield::Continue)
            }
            IrOp::Return => {
                if let Some(frame) = self.state.call_stack.pop() {
                    let caller = host.load_script(frame.script_id)?;
                    self.state.script_id = frame.script_id;
                    self.state.pc = frame.return_pc;
                    self.current_script = Some(caller);
                    Ok(VmYield::Continue)
                } else {
                    self.state.halted = true;
                    Ok(VmYield::Halted)
                }
            }
            IrOp::Wait { duration_ms } => {
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Wait { duration_ms })
            }
            IrOp::ShowDialogue {
                voice_id,
                speaker_id,
                speaker_expr,
                line,
                auto_wait_ms,
                is_notice,
            } => {
                let resolved_speaker = speaker_expr
                    .as_deref()
                    .and_then(|e| self.eval_int_expr(e))
                    .map(|v| v as i16)
                    .unwrap_or(speaker_id);
                let global_msg_id = if !is_notice {
                    self.zz3_index
                        .get(&(cur_script_id as u32, insn.source_index as u32))
                        .copied()
                } else {
                    None
                };
                let already_read = global_msg_id
                    .map(|gid| !self.state.read_messages.insert(gid))
                    .unwrap_or(false);
                host.on_dialogue(
                    cur_script_id,
                    insn.source_index,
                    voice_id,
                    resolved_speaker,
                    &line,
                    is_notice,
                );
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Dialogue {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_msg_id,
                    already_read,
                    voice_id,
                    speaker_id: resolved_speaker,
                    line,
                    auto_wait_ms,
                    is_notice,
                })
            }
            IrOp::ClearMessage => {
                host.on_clear_message();
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::WindowTransition { open, duration_ms } => {
                self.state.window_open = open;
                host.on_window_transition(open, duration_ms);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::ShowBanner { text } => {
                host.on_banner(&text);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::SetChapterTitle { title } => {
                self.state.chapter_title = Some(title.clone());
                host.on_chapter_title(&title);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::Choice {
                options,
                cancel_option,
                is_debug_menu,
            } => {
                let global_choice_id = if !is_debug_menu {
                    self.zz2_index
                        .get(&(cur_script_id as u32, insn.source_index as u32))
                        .copied()
                } else {
                    None
                };
                self.state.pending_branch = Some(PendingBranch::Choice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id,
                    options: options.clone(),
                    cancel_option: cancel_option.clone(),
                    is_debug_menu,
                });
                Ok(VmYield::Choice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id,
                    options,
                    cancel_option,
                    is_debug_menu,
                })
            }
            IrOp::OisChoice { options } => {
                let global_choice_id = self
                    .zz2_index
                    .get(&(cur_script_id as u32, insn.source_index as u32))
                    .copied();
                self.state.pending_branch = Some(PendingBranch::OisChoice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id,
                    options: options.clone(),
                    fallthrough_pc: cur_pc + 1,
                });
                Ok(VmYield::OisChoice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id,
                    options,
                })
            }
            IrOp::OisTsukkomi {
                kind,
                cutin_id,
                target_hit,
                target_miss,
                timeout_ms,
                rect,
            } => {
                self.state.pending_branch = Some(PendingBranch::OisTsukkomi {
                    target_hit,
                    target_miss,
                });
                Ok(VmYield::OisTsukkomi {
                    kind,
                    cutin_id,
                    target_hit,
                    target_miss,
                    timeout_ms,
                    rect,
                })
            }
            IrOp::Sos2TopicMenu { groups } => {
                self.state.pending_branch = Some(PendingBranch::Sos2TopicMenu {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    groups: groups.clone(),
                    fallthrough_pc: cur_pc + 1,
                });
                Ok(VmYield::Sos2TopicMenu {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    groups,
                })
            }
            IrOp::DualBgEffect {
                mode_a,
                mode_b,
                mode_c,
                id_a,
                id_b,
            } => {
                host.on_dual_bg_effect(mode_a, mode_b, mode_c, id_a, id_b);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::BgPreload { bg_id_a, bg_id_b } => {
                host.on_bg_preload(bg_id_a, bg_id_b);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::LayerFx229 { mode, duration_ms } => {
                host.on_layer_fx_229(mode, duration_ms);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::KeywordUnlock { keyword_id } => {
                self.state.unlocked_keywords.insert(keyword_id);
                host.on_keyword_unlock(keyword_id);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::MapSelect { map_id, hide_flags } => {
                self.state.pending_branch = Some(PendingBranch::MapSelect {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    map_id: map_id.clone(),
                    hide_flags: hide_flags.clone(),
                    fallthrough_pc: cur_pc + 1,
                });
                Ok(VmYield::MapSelect {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    map_id,
                    hide_flags,
                })
            }
            IrOp::AaaDialogue {
                voice_id,
                speaker_id,
                line,
                bubble_count,
                pos_x,
                pos_y,
                scale,
                duration_ms,
                fade_ms,
                bubble_slot,
                bubble_style,
            } => {
                host.on_aaa_dialogue(
                    cur_script_id,
                    insn.source_index,
                    voice_id,
                    speaker_id,
                    &line,
                    pos_x,
                    pos_y,
                    scale,
                    duration_ms,
                    fade_ms,
                );
                self.state.pc = cur_pc + 1;
                Ok(VmYield::AaaDialogue {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    voice_id,
                    speaker_id,
                    line,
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
            IrOp::AaaChoiceOption {
                option_idx,
                flag0,
                flag1,
                target_char,
                text,
            } => {
                self.state.pending_aaa_options.push(AaaChoiceEntry {
                    option_idx,
                    flag0,
                    flag1,
                    target_char,
                    text,
                });
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::AaaResult {
                mode,
                default_target,
                flag,
                voice_id,
                targets,
            } => {
                let options = std::mem::take(&mut self.state.pending_aaa_options);
                self.state.pending_branch = Some(PendingBranch::AaaChoice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    options: options.clone(),
                    default_target,
                    targets: targets.clone(),
                    mode,
                    flag,
                    voice_id,
                });
                Ok(VmYield::AaaChoice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    options,
                    default_target,
                    targets,
                    mode,
                    flag,
                    voice_id,
                })
            }
            IrOp::AaaCommand {
                opcode,
                mnemonic,
                operands,
            } => {
                host.on_aaa_command(opcode, &mnemonic, &operands);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::FlowmapNode { node_id } => {
                self.state.flowmap_node = Some(node_id);
                host.on_flowmap_node(node_id);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::HaganaiMode { enable, mode_id } => {
                host.on_haganai_mode(enable, mode_id);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::TomoRankCheck => {
                // Empirically verified in _tomo_aruaru@159: checks L[997] (VL_TOMO_CHECK).
                if let Some(score) = host.on_tomo_rank_check() {
                    self.write_var(host, VarScope::Local, 997, score);
                } else {
                    host.on_unhandled_op(cur_script_id, cur_pc, insn.opcode, "TOMO_RANK_CHECK");
                }
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::ActpediaUnlock {
                ap_id,
                update_level,
                message,
            } => {
                host.on_actpedia_unlock(ap_id, update_level, &message);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::LayerGroup { begin, group_id } => {
                if !host.on_layer_group(begin, group_id) {
                    host.on_unhandled_op(cur_script_id, cur_pc, insn.opcode, "LAYER_GROUP");
                }
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::Gen22IfGuard {
                expr,
                then_target,
                else_target,
                end_target,
            } => {
                let cond = crate::obj::eval_gen22_expr(&expr, &self.state);
                self.state.pc = if cond {
                    if let Some(else_t) = else_target {
                        if else_t > then_target && end_target > else_t {
                            let frame =
                                (self.state.call_stack.len(), then_target, else_t, end_target);
                            if self.state.gen22_if_ends.last().copied() != Some(frame) {
                                self.state.gen22_if_ends.push(frame);
                            }
                        }
                    }
                    then_target
                } else {
                    else_target.unwrap_or(end_target)
                };
                host.on_branch_eval(cur_script_id, cur_pc, &expr, cond, self.state.pc);
                Ok(VmYield::Continue)
            }
            IrOp::MapSelectChoice { entries } => {
                self.state.pending_branch = Some(PendingBranch::HennekoMapSelect {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    entries: entries.clone(),
                    fallthrough_pc: cur_pc + 1,
                });
                Ok(VmYield::HennekoMapSelect {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    entries,
                })
            }
            IrOp::DaihinminLaunch { match_id } => {
                host.on_daihinmin(1004, match_id, None);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::DaihinminReturn {
                next_script_id,
                match_id,
            } => {
                host.on_daihinmin(1005, match_id, Some(next_script_id));
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::TimedChoice { options, .. } => {
                let global_choice_id = self
                    .zz2_index
                    .get(&(cur_script_id as u32, insn.source_index as u32))
                    .copied();
                self.state.pending_branch = Some(PendingBranch::Choice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id,
                    options: options.clone(),
                    cancel_option: None,
                    is_debug_menu: false,
                });
                Ok(VmYield::Choice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id,
                    options,
                    cancel_option: None,
                    is_debug_menu: false,
                })
            }
            IrOp::Live2dInteractive { opcode, words } => {
                self.game_command(
                    host,
                    opcode,
                    if opcode == 1007 {
                        "LIVE2D_INTERACTIVE"
                    } else {
                        "LIVE2D_BRANCH"
                    },
                    &ObjOperands::FixedI32(words.clone()),
                );
                if opcode == 1008 {
                    let count = words.first().copied().unwrap_or(0).max(0) as usize;
                    let max_items = count.min(words.len().saturating_sub(1));
                    let script_len = self
                        .current_script
                        .as_ref()
                        .map_or(usize::MAX, |s| s.instructions.len());
                    let options: Vec<ChoiceOption> = words
                        .get(1..1 + max_items)
                        .unwrap_or(&[])
                        .iter()
                        .copied()
                        .filter(|&t| t >= 0 && (t as usize) < script_len)
                        .enumerate()
                        .map(|(i, t)| ChoiceOption {
                            target_insn: t as u32,
                            text: format!("反応 {}", i + 1),
                            condition: None,
                        })
                        .collect();
                    if !options.is_empty() {
                        let global_choice_id = self
                            .zz2_index
                            .get(&(cur_script_id as u32, insn.source_index as u32))
                            .copied();
                        self.state.pending_branch = Some(PendingBranch::Choice {
                            script_id: cur_script_id,
                            insn_index: insn.source_index,
                            global_choice_id,
                            options: options.clone(),
                            cancel_option: None,
                            is_debug_menu: false,
                        });
                        return Ok(VmYield::Choice {
                            script_id: cur_script_id,
                            insn_index: insn.source_index,
                            global_choice_id,
                            options,
                            cancel_option: None,
                            is_debug_menu: false,
                        });
                    }
                }
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::Manpu {
                manpu_id,
                slot,
                ox,
                oy,
                flag,
            } => {
                host.on_manpu(manpu_id, slot, ox, oy, flag);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::SetSpeakerName { name } => {
                host.on_speaker_name(&name);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::PlayVoiceByName { name } => {
                host.on_play_voice_by_name(&name);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::PlayBgmByName { name, fade_ms } => {
                host.on_play_bgm_by_name(&name, fade_ms);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::PlaySeByName { name } => {
                host.on_play_se_by_name(&name);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::LoadBgByName { name, sub } => {
                host.on_load_bg_by_name(&name, sub);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::LoadSpriteByName { slot, name } => {
                host.on_load_sprite_by_name(slot, &name);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::AnoKeywordUnlock { raw } => {
                host.on_keyword_unlock_raw(&raw);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::AnoMapBranch { targets, .. } => {
                let options: Vec<ChoiceOption> = targets
                    .iter()
                    .enumerate()
                    .map(|(i, &t)| ChoiceOption {
                        target_insn: t,
                        text: format!("target:{i}"),
                        condition: None,
                    })
                    .collect();
                self.state.pending_branch = Some(PendingBranch::Choice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id: None,
                    options: options.clone(),
                    cancel_option: None,
                    is_debug_menu: false,
                });
                Ok(VmYield::Choice {
                    script_id: cur_script_id,
                    insn_index: insn.source_index,
                    global_choice_id: None,
                    options,
                    cancel_option: None,
                    is_debug_menu: false,
                })
            }
            IrOp::ScreenFade {
                color_idx,
                alpha_from,
                alpha_to,
                duration_ms,
                mode,
                is_flash,
            } => {
                host.on_screen_fade(color_idx, alpha_from, alpha_to, duration_ms, mode, is_flash);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::SetLayerImage {
                layer,
                image_id,
                alpha_from,
                alpha_to,
                duration_ms,
                mode,
                scale_pct,
            } => {
                if image_id < 0 {
                    self.state.active_layers.remove(&layer);
                } else {
                    self.state.active_layers.insert(layer, image_id);
                }
                host.on_layer_image(&LayerImageCmd {
                    layer,
                    image_id,
                    alpha_from,
                    alpha_to,
                    duration_ms,
                    mode,
                    scale_pct,
                });
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::CameraEffect {
                opcode,
                mnemonic,
                words,
            } => {
                host.on_camera_effect(opcode, &mnemonic, &words);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::Portrait(pop) => {
                host.on_portrait(&pop);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::PlayBgm {
                channel,
                track_id,
                volume_pct,
            } => {
                if let Some(slot) = self.state.active_bgm.get_mut(channel as usize) {
                    *slot = Some(track_id);
                }
                host.on_play_bgm(channel, track_id, volume_pct);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::StopBgm { channel, fade_ms } => {
                if let Some(slot) = self.state.active_bgm.get_mut(channel as usize) {
                    *slot = None;
                }
                host.on_stop_bgm(channel, fade_ms);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::PlaySe { se_id, volume_pct } => {
                host.on_play_se(se_id, volume_pct);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::StopSe { fade_ms } => {
                host.on_stop_se(fade_ms);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            IrOp::PlayMovie {
                filename,
                skippable,
            } => {
                host.on_play_movie(&filename, skippable);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Movie {
                    filename,
                    skippable,
                })
            }
            IrOp::ScriptHeader { .. } => {
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
            op @ (IrOp::Gen3BgImage { .. }
            | IrOp::Gen3BgOffset { .. }
            | IrOp::Gen3FadeRule { .. }
            | IrOp::Gen3EventCg { .. }
            | IrOp::Gen3Portrait { .. }
            | IrOp::Gen3BgmPlay { .. }
            | IrOp::Gen3SePlay { .. }
            | IrOp::Gen3SeStop { .. }
            | IrOp::Gen3TableSelect { .. }
            | IrOp::Gen3RouteUi { .. }
            | IrOp::Gen3ActorCmd { .. }
            | IrOp::Gen3SceneUnlock { .. }
            | IrOp::Gen3RouteSelect { .. }
            | IrOp::Gen3Camera { .. }
            | IrOp::Gen3StateOp { .. }) => {
                self.dispatch_gen3_op(host, cur_pc, op);
                Ok(VmYield::Continue)
            }
            IrOp::GameCommand {
                opcode,
                mnemonic,
                operands,
            } => {
                self.game_command(host, opcode, &mnemonic, &operands);
                self.state.pc = cur_pc + 1;
                Ok(VmYield::Continue)
            }
        }
    }

    /// Runs instructions until the VM yields (dialogue, choice, wait, movie, halt) or hits `max_steps`.
    pub fn run_until_yield(&mut self, host: &mut impl VmHost, max_steps: usize) -> Result<VmYield> {
        for _ in 0..max_steps {
            match self.step(host)? {
                VmYield::Continue => continue,
                other => return Ok(other),
            }
        }
        Ok(VmYield::StepLimitReached)
    }
}
