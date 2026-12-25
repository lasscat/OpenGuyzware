use serde::{Deserialize, Serialize};

use crate::ir::IrOp;

use super::{ScriptVm, VmHost};

/// Structured Gen 3.0 (PS3 PhyreEngine) visual/3D/2D/audio/camera/state event emitted via
/// `VmHost::on_gen3_event`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Gen3Event {
    BgImage {
        mode: i32,
        expr_id: String,
        param_a: i32,
        alpha_from: i32,
        alpha_to: i32,
        duration_ms: u32,
        scale_pct: i32,
        extra: Vec<i32>,
    },
    BgOffset {
        expr_id: String,
        mode: i32,
        x: f32,
        y: f32,
        z: f32,
    },
    FadeRule {
        flag: i32,
        rule_id: i32,
        duration_ms: u32,
        color_or_mode: i32,
    },
    EventCg {
        mode: i32,
        expr_id: String,
        param_a: i32,
        cg_id: i32,
        param_b: i32,
        duration_ms: u32,
    },
    Portrait {
        opcode: u16,
        slot_expr: String,
        img_expr: Option<String>,
        var_expr: Option<String>,
        params: Vec<i32>,
    },
    SePlay {
        se_id: u32,
        channel: i32,
        volume_pct: u32,
        loop_flag: i32,
    },
    SeStop {
        channel: i32,
        fade_ms: u32,
    },
    RouteUi {
        text_a: String,
        text_b: String,
        var_expr: String,
        extra_i32: Vec<i32>,
    },
    ActorCmd {
        opcode: u16,
        actor: String,
        secondary: Option<String>,
        mode: Option<i32>,
        floats: Vec<f32>,
        ints: Vec<i32>,
        labels: Vec<String>,
    },
    SceneUnlock {
        scene_id: String,
    },
    RouteSelect {
        route_id: i32,
    },
    Camera {
        subcmd: i32,
        params: [f32; 5],
    },
    StateOp {
        opcode: u16,
        mnemonic: String,
        ints: Vec<i32>,
        strings: Vec<String>,
    },
}

/// Decoded Gen 3.0 `OP 721` (`ROUTE_UI_721`) Yes/No confirmation payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gen3RouteUiConfirm<'a> {
    pub prompt: &'a str,
    pub title: &'a str,
    pub var_expr: &'a str,
    pub extra_i32: &'a [i32],
}

impl Gen3Event {
    /// Returns the stage name when this event is Gen 3.0 `OP 1009` (`STAGE_LOAD`).
    pub fn stage_load_name(&self) -> Option<&str> {
        match self {
            Self::ActorCmd {
                opcode: 1009,
                actor,
                ..
            } => Some(actor.as_str()),
            _ => None,
        }
    }

    /// Returns `(actor, motion_name, is_behave)` when this event is Gen 3.0 `OP 1007`.
    ///
    /// `is_behave` is `false` for `IDLE` (looping, `ints[0] == 0`) and `true` for `BEHAVE`
    /// (one-shot, `ints[0] == 1`).
    pub fn motion_cmd(&self) -> Option<(&str, &str, bool)> {
        match self {
            Self::ActorCmd {
                opcode: 1007,
                actor,
                secondary: Some(motion_name),
                ints,
                ..
            } => Some((
                actor.as_str(),
                motion_name.as_str(),
                ints.first() == Some(&1),
            )),
            _ => None,
        }
    }

    /// Returns `(actor, expr_name)` when this event is Gen 3.0 `OP 1023`.
    pub fn face_expr_cmd(&self) -> Option<(&str, &str)> {
        match self {
            Self::ActorCmd {
                opcode: 1023,
                actor,
                secondary: Some(expr_name),
                ..
            } => Some((actor.as_str(), expr_name.as_str())),
            _ => None,
        }
    }

    /// Returns the decoded confirmation dialog fields when this event is Gen 3.0 `OP 721`.
    pub fn route_ui_confirm(&self) -> Option<Gen3RouteUiConfirm<'_>> {
        match self {
            Self::RouteUi {
                text_a,
                text_b,
                var_expr,
                extra_i32,
            } => Some(Gen3RouteUiConfirm {
                prompt: text_a.as_str(),
                title: text_b.as_str(),
                var_expr: var_expr.as_str(),
                extra_i32: extra_i32.as_slice(),
            }),
            _ => None,
        }
    }

    /// Returns the exact raw 32-bit words of Gen 3.0 `OP 1705` without float interpretation.
    pub fn camera_raw_words(&self) -> Option<[u32; 5]> {
        match self {
            Self::Camera { params, .. } => Some(params.map(f32::to_bits)),
            _ => None,
        }
    }

    /// Returns the raw integer tween/shake duration in milliseconds for `OP 1705` `subcmd` `0` or `4`.
    pub fn camera_dur_ms(&self) -> Option<u32> {
        match self {
            Self::Camera {
                subcmd: 0 | 4,
                params,
            } => Some(params[3].to_bits()),
            _ => None,
        }
    }

    /// Returns the target camera eye `[x, y, z]` for `OP 1705` `subcmd == 0`.
    pub fn camera_eye(&self) -> Option<[f32; 3]> {
        match self {
            Self::Camera { subcmd: 0, params } => Some([params[0], params[1], params[2]]),
            _ => None,
        }
    }

    /// Returns the relative shake delta `[dx, dy, dz]` for `OP 1705` `subcmd == 4`.
    pub fn camera_shake_delta(&self) -> Option<[f32; 3]> {
        match self {
            Self::Camera { subcmd: 4, params } => Some([params[0], params[1], params[2]]),
            _ => None,
        }
    }

    /// Returns the vertical field-of-view in degrees for `OP 1705` `subcmd == 8`.
    pub fn camera_fov_deg(&self) -> Option<f32> {
        match self {
            Self::Camera { subcmd: 8, params } => Some(params[0]),
            _ => None,
        }
    }
}

impl ScriptVm {
    /// Resolves a Gen 3.0 integer/variable expression (trimming whitespace and stray trailing `)`)
    /// to its decimal string when evaluable, leaving symbolic names untouched.
    fn resolve_gen3_expr(&self, expr: &str) -> String {
        let trimmed = expr.trim().trim_end_matches(')').trim();
        if let Some(val) = self.eval_int_expr(trimmed) {
            val.to_string()
        } else {
            expr.to_string()
        }
    }

    pub(super) fn dispatch_gen3_op(&mut self, host: &mut impl VmHost, cur_pc: usize, op: IrOp) {
        match op {
            IrOp::Gen3BgImage {
                mode,
                expr_id,
                param_a,
                alpha_from,
                alpha_to,
                duration_ms,
                scale_pct,
                extra,
            } => {
                let expr_id = self.resolve_gen3_expr(&expr_id);
                host.on_gen3_event(&Gen3Event::BgImage {
                    mode,
                    expr_id,
                    param_a,
                    alpha_from,
                    alpha_to,
                    duration_ms,
                    scale_pct,
                    extra,
                });
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3BgOffset {
                expr_id,
                mode,
                x,
                y,
                z,
            } => {
                let expr_id = self.resolve_gen3_expr(&expr_id);
                host.on_gen3_event(&Gen3Event::BgOffset {
                    expr_id,
                    mode,
                    x,
                    y,
                    z,
                });
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3FadeRule {
                flag,
                rule_id,
                duration_ms,
                color_or_mode,
            } => {
                host.on_gen3_event(&Gen3Event::FadeRule {
                    flag,
                    rule_id,
                    duration_ms,
                    color_or_mode,
                });
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3EventCg {
                mode,
                expr_id,
                param_a,
                cg_id,
                param_b,
                duration_ms,
            } => {
                let expr_id = self.resolve_gen3_expr(&expr_id);
                host.on_gen3_event(&Gen3Event::EventCg {
                    mode,
                    expr_id,
                    param_a,
                    cg_id,
                    param_b,
                    duration_ms,
                });
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3Portrait {
                opcode,
                slot_expr,
                img_expr,
                var_expr,
                params,
            } => {
                let slot_expr = self.resolve_gen3_expr(&slot_expr);
                let img_expr = img_expr.as_deref().map(|s| self.resolve_gen3_expr(s));
                let var_expr = var_expr.as_deref().map(|s| self.resolve_gen3_expr(s));
                host.on_gen3_event(&Gen3Event::Portrait {
                    opcode,
                    slot_expr,
                    img_expr,
                    var_expr,
                    params,
                });
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3BgmPlay {
                track_expr,
                volume_pct,
            } => {
                if let Some(track_id) = self.eval_int_expr(&track_expr).filter(|&v| v >= 0) {
                    let tid = track_id as u32;
                    self.state.active_bgm[0] = Some(tid);
                    host.on_play_bgm(0, tid, volume_pct);
                }
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3SePlay {
                se_id,
                channel,
                volume_pct,
                loop_flag,
            } => {
                host.on_gen3_event(&Gen3Event::SePlay {
                    se_id,
                    channel,
                    volume_pct,
                    loop_flag,
                });
                host.on_play_se(se_id, volume_pct);
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3SeStop { channel, fade_ms } => {
                host.on_gen3_event(&Gen3Event::SeStop { channel, fade_ms });
                host.on_stop_se(fade_ms);
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3TableSelect {
                out_var,
                idx_var,
                table,
            } => {
                if !table.is_empty() {
                    if let (Some((out_scope, out_id)), Some(raw_idx)) =
                        (Self::parse_var_ref(&out_var), self.eval_int_expr(&idx_var))
                    {
                        let idx = raw_idx.clamp(0, (table.len() - 1) as i32) as usize;
                        self.write_var(host, out_scope, out_id, table[idx]);
                    }
                }
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3RouteUi {
                text_a,
                text_b,
                var_expr,
                extra_i32,
            } => {
                host.on_gen3_event(&Gen3Event::RouteUi {
                    text_a,
                    text_b,
                    var_expr,
                    extra_i32,
                });
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3ActorCmd {
                opcode,
                actor,
                secondary,
                mode,
                floats,
                ints,
                labels,
            } => {
                let secondary = if opcode == 1022 {
                    secondary.as_deref().map(|s| self.resolve_gen3_expr(s))
                } else {
                    secondary
                };
                host.on_gen3_event(&Gen3Event::ActorCmd {
                    opcode,
                    actor,
                    secondary,
                    mode,
                    floats,
                    ints,
                    labels,
                });
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3SceneUnlock { scene_id } => {
                host.on_gen3_event(&Gen3Event::SceneUnlock { scene_id });
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3RouteSelect { route_id } => {
                host.on_gen3_event(&Gen3Event::RouteSelect { route_id });
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3Camera { subcmd, params } => {
                host.on_gen3_event(&Gen3Event::Camera { subcmd, params });
                self.state.pc = cur_pc + 1;
            }
            IrOp::Gen3StateOp {
                opcode,
                mnemonic,
                ints,
                strings,
            } => {
                host.on_gen3_event(&Gen3Event::StateOp {
                    opcode,
                    mnemonic,
                    ints,
                    strings,
                });
                self.state.pc = cur_pc + 1;
            }
            _ => unreachable!("non-Gen3 IrOp passed to dispatch_gen3_op"),
        }
    }
}
