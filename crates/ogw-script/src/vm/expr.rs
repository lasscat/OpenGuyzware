use crate::error::{Result, ScriptError};
use crate::ir::IrOp;
use crate::obj::{CompareOp, CondClause, VarScope};

use super::{PendingBranch, ScriptVm, VmHost};

/// Validate all explicit local destinations once, when the instruction executes.
/// Choice resolution may happen later without a host reference.
pub(super) fn check_targets(
    host: &mut impl VmHost,
    script_id: usize,
    pc: usize,
    op: &IrOp,
    len: usize,
) {
    let mut check = |kind: &str, target: usize| {
        // The end PC performs an implicit return. Some tables use -1 for absent entries.
        if target > len && target != u32::MAX as usize && target != usize::MAX {
            host.on_invalid_target(script_id, pc, kind, target, len);
        }
    };
    match op {
        IrOp::Jump { target_insn } => check("jump", *target_insn),
        IrOp::CallLocal { target_insn } => check("call", *target_insn),
        IrOp::BranchIf { target_insn, .. } => check("branch", *target_insn),
        IrOp::Gen22IfGuard {
            then_target,
            else_target,
            end_target,
            ..
        } => {
            check("branch", *then_target);
            check("branch", else_target.unwrap_or(*end_target));
        }
        IrOp::Choice {
            options,
            cancel_option,
            ..
        } => {
            for opt in options.iter().chain(cancel_option) {
                check("choice", opt.target_insn as usize);
            }
        }
        IrOp::TimedChoice { options, .. } => {
            for opt in options {
                check("choice", opt.target_insn as usize);
            }
        }
        IrOp::OisChoice { options } => {
            for opt in options {
                check("choice", opt.target_insn as usize);
            }
        }
        IrOp::OisTsukkomi {
            target_hit,
            target_miss,
            ..
        } => {
            check("choice", *target_hit);
            check("choice", *target_miss);
        }
        IrOp::Sos2TopicMenu { groups } => {
            for opt in groups.iter().flat_map(|g| &g.options) {
                check("choice", opt.target_insn as usize);
            }
        }
        IrOp::AaaResult {
            default_target,
            targets,
            ..
        } => {
            check("choice", *default_target);
            for &target in targets {
                check("choice", target);
            }
        }
        IrOp::AnoMapBranch { targets, .. } => {
            for &target in targets {
                check("choice", target as usize);
            }
        }
        _ => {}
    }
}

impl ScriptVm {
    pub fn get_var(&self, scope: VarScope, var_id: u32) -> i32 {
        match scope {
            VarScope::Local => self.state.local_vars.get(&var_id).copied().unwrap_or(0),
            VarScope::Global => self.state.global_vars.get(&var_id).copied().unwrap_or(0),
            VarScope::Other(_) => 0,
        }
    }

    pub fn set_var(&mut self, scope: VarScope, var_id: u32, value: i32) {
        self.store_var(scope, var_id, value);
    }

    fn store_var(&mut self, scope: VarScope, var_id: u32, value: i32) -> Option<i32> {
        let vars = match scope {
            VarScope::Local => &mut self.state.local_vars,
            VarScope::Global => &mut self.state.global_vars,
            VarScope::Other(_) => return None,
        };
        Some(vars.insert(var_id, value).unwrap_or(0))
    }

    pub(super) fn write_var(
        &mut self,
        host: &mut impl VmHost,
        scope: VarScope,
        var_id: u32,
        value: i32,
    ) {
        if let Some(old) = self.store_var(scope, var_id, value) {
            host.on_var_write(scope, var_id, old, value);
        }
    }

    /// Parses a variable reference like `"?L182"` or `"?G4"` into `(VarScope, var_id)`.
    pub(super) fn parse_var_ref(expr: &str) -> Option<(VarScope, u32)> {
        let trimmed = expr.trim();
        let body = trimmed.strip_prefix('?')?;
        if let Some(rest) = body.strip_prefix('L').or_else(|| body.strip_prefix('l')) {
            rest.parse::<u32>().ok().map(|id| (VarScope::Local, id))
        } else if let Some(rest) = body.strip_prefix('G').or_else(|| body.strip_prefix('g')) {
            rest.parse::<u32>().ok().map(|id| (VarScope::Global, id))
        } else {
            None
        }
    }

    /// Evaluates a signed integer literal or variable reference (`"?L182"`, `"?G4"`, `"-1"`, `"42"`).
    pub fn eval_int_expr(&self, expr: &str) -> Option<i32> {
        let trimmed = expr.trim();
        if let Some((scope, id)) = Self::parse_var_ref(trimmed) {
            return Some(self.get_var(scope, id));
        }
        trimmed.parse::<i32>().ok()
    }

    /// Evaluates an optional choice condition expression (e.g. `"?L1"` -> `L[1] != 0`,
    /// `"?G5"` -> `G[5] != 0`, or Gen 3.0 multi-line `conds[1]` boolean expression).
    /// Unparseable / symbolic expressions return `true` so choices remain enabled.
    pub fn eval_choice_condition(&self, cond: &str) -> bool {
        let target = if cond.contains('\n') {
            match cond.split('\n').nth(1) {
                Some(second) if !second.trim().is_empty() => second,
                _ => return true,
            }
        } else {
            cond
        };
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return true;
        }
        if let Some((scope, id)) = Self::parse_var_ref(trimmed) {
            return self.get_var(scope, id) != 0;
        }
        if trimmed.contains("==")
            || trimmed.contains("!=")
            || trimmed.contains(">=")
            || trimmed.contains("<=")
            || trimmed.contains('>')
            || trimmed.contains('<')
            || trimmed.contains("&&")
            || trimmed.contains("||")
        {
            return crate::obj::try_eval_gen22_expr(trimmed, &self.state).unwrap_or(true);
        }
        if let Some(rest) = trimmed
            .strip_prefix('L')
            .or_else(|| trimmed.strip_prefix('l'))
        {
            if let Ok(id) = rest.parse::<u32>() {
                return self.get_var(VarScope::Local, id) != 0;
            }
        }
        if let Some(rest) = trimmed
            .strip_prefix('G')
            .or_else(|| trimmed.strip_prefix('g'))
        {
            if let Ok(id) = rest.parse::<u32>() {
                return self.get_var(VarScope::Global, id) != 0;
            }
        }
        true
    }

    pub(super) fn eval_guard(
        &self,
        host: &mut impl VmHost,
        opcode: u16,
        clauses: &[CondClause],
        label: &str,
        if_true: usize,
        if_false: usize,
    ) -> usize {
        let mut unsupported = false;
        let passed = clauses.iter().all(|clause| {
            unsupported |= matches!(clause.scope, VarScope::Other(_))
                || matches!(clause.cmp, CompareOp::Unknown(_));
            let lhs = self.get_var(clause.scope, clause.var_id);
            let rhs = match clause.rhs_type {
                0 => self.get_var(VarScope::Local, clause.rhs_value as u32),
                1 => self.get_var(VarScope::Global, clause.rhs_value as u32),
                _ => clause.rhs_value,
            };
            clause.cmp.eval(lhs, rhs)
        });
        let target = if passed { if_true } else { if_false };
        let script_id = self.state.script_id;
        let pc = self.state.pc;
        if unsupported {
            host.on_unhandled_op(script_id, pc, opcode, "unsupported comparison");
        }
        let expr;
        let desc = if host.wants_branch_expressions() {
            expr = crate::obj::format_clauses(clauses);
            &expr
        } else {
            label
        };
        host.on_branch_eval(script_id, pc, desc, passed, target);
        target
    }

    /// Resolves a pending `Choice` or `OisChoice` by selecting `option_index`.
    pub fn choose(&mut self, option_index: usize) -> Result<()> {
        let pending = self
            .state
            .pending_branch
            .take()
            .ok_or_else(|| ScriptError::VmError("no pending choice to resolve".into()))?;
        match pending {
            PendingBranch::Choice {
                global_choice_id,
                options,
                cancel_option,
                ..
            } => {
                let target = if let Some(opt) = options.get(option_index) {
                    opt.target_insn as usize
                } else if option_index == options.len() {
                    cancel_option
                        .map(|c| c.target_insn as usize)
                        .ok_or_else(|| {
                            ScriptError::VmError(format!(
                                "choice option {option_index} out of bounds (len={})",
                                options.len()
                            ))
                        })?
                } else {
                    return Err(ScriptError::VmError(format!(
                        "choice option {option_index} out of bounds (len={})",
                        options.len()
                    )));
                };
                if let Some(cid) = global_choice_id {
                    self.state
                        .visited_choices
                        .entry(cid)
                        .or_default()
                        .insert(option_index);
                }
                self.state.pc = target;
                Ok(())
            }
            PendingBranch::OisChoice {
                global_choice_id,
                options,
                fallthrough_pc,
                ..
            } => {
                let target = if let Some(opt) = options.get(option_index) {
                    opt.target_insn as usize
                } else {
                    fallthrough_pc
                };
                if let Some(cid) = global_choice_id {
                    self.state
                        .visited_choices
                        .entry(cid)
                        .or_default()
                        .insert(option_index);
                }
                self.state.pc = target;
                Ok(())
            }
            PendingBranch::OisTsukkomi { .. } => {
                self.state.pending_branch = Some(pending);
                Err(ScriptError::VmError(
                    "pending branch is OisTsukkomi; call resolve_tsukkomi()".into(),
                ))
            }
            PendingBranch::Sos2TopicMenu {
                groups,
                fallthrough_pc,
                ..
            } => {
                let target = groups
                    .iter()
                    .flat_map(|g| g.options.iter())
                    .nth(option_index)
                    .map(|o| o.target_insn as usize)
                    .unwrap_or(fallthrough_pc);
                self.state.pc = target;
                Ok(())
            }
            PendingBranch::MapSelect { .. } => {
                self.state.pending_branch = Some(pending);
                Err(ScriptError::VmError(
                    "pending branch is MapSelect; call resolve_map_select()".into(),
                ))
            }
            PendingBranch::HennekoMapSelect { .. } => {
                self.state.pending_branch = Some(pending);
                Err(ScriptError::VmError(
                    "pending branch is HennekoMapSelect; call resolve_henneko_map_select()".into(),
                ))
            }
            PendingBranch::AaaChoice {
                options,
                default_target,
                targets,
                ..
            } => {
                let target = options
                    .get(option_index)
                    .and_then(|opt| targets.get(opt.option_idx as usize).copied())
                    .unwrap_or(default_target);
                self.state.pc = target;
                Ok(())
            }
        }
    }

    /// Resolves a pending Gen 2.0c `AaaChoice` via timeout/default branch (`default_target`).
    pub fn resolve_aaa_timeout(&mut self) -> Result<()> {
        let pending = self
            .state
            .pending_branch
            .take()
            .ok_or_else(|| ScriptError::VmError("no pending AAA choice to resolve".into()))?;
        match pending {
            PendingBranch::AaaChoice { default_target, .. } => {
                self.state.pc = default_target;
                Ok(())
            }
            other => {
                self.state.pending_branch = Some(other);
                Err(ScriptError::VmError(
                    "pending branch is not AaaChoice".into(),
                ))
            }
        }
    }

    /// Resolves a pending Gen 2.0c `MapSelect` (`OP 1005`) by jumping to the chosen
    /// destination's `script_stem` from `map*.csv` (via `host.resolve_script_name`).
    pub fn resolve_map_select(
        &mut self,
        host: &mut impl VmHost,
        target_script_name: Option<&str>,
    ) -> Result<()> {
        let pending = self
            .state
            .pending_branch
            .take()
            .ok_or_else(|| ScriptError::VmError("no pending MapSelect to resolve".into()))?;
        match pending {
            PendingBranch::MapSelect { fallthrough_pc, .. } => {
                if let Some(name) = target_script_name {
                    if let Some(target_sid) = host.resolve_script_name(name) {
                        let next_script = host.load_script(target_sid)?;
                        self.state.script_id = target_sid;
                        self.state.pc = 0;
                        self.state.pending_aaa_options.clear();
                        self.current_script = Some(next_script);
                        return Ok(());
                    }
                }
                self.state.pc = fallthrough_pc;
                Ok(())
            }
            other => {
                self.state.pending_branch = Some(other);
                Err(ScriptError::VmError(
                    "pending branch is not MapSelect".into(),
                ))
            }
        }
    }

    /// Resolves a pending Gen 2.2 `HennekoMapSelect` (`OP 1003`) by jumping to the selected
    /// entry's `target_script_id` and returning its `place_id`.
    pub fn resolve_henneko_map_select(
        &mut self,
        host: &mut impl VmHost,
        option_index: usize,
    ) -> Result<Option<i32>> {
        let pending =
            self.state.pending_branch.take().ok_or_else(|| {
                ScriptError::VmError("no pending HennekoMapSelect to resolve".into())
            })?;
        match pending {
            PendingBranch::HennekoMapSelect {
                script_id,
                insn_index,
                entries,
                fallthrough_pc,
            } => {
                let Some(&(target_script_id, place_id, _icon)) = entries.get(option_index) else {
                    self.state.pending_branch = Some(PendingBranch::HennekoMapSelect {
                        script_id,
                        insn_index,
                        entries,
                        fallthrough_pc,
                    });
                    return Err(ScriptError::VmError(format!(
                        "Henneko map select option {option_index} out of bounds"
                    )));
                };
                if target_script_id >= 0 {
                    let target_sid = target_script_id as usize;
                    let next_script = host.load_script(target_sid)?;
                    self.state.script_id = target_sid;
                    self.state.pc = 0;
                    self.current_script = Some(next_script);
                } else {
                    self.state.pc = fallthrough_pc;
                }
                Ok(Some(place_id))
            }
            other => {
                self.state.pending_branch = Some(other);
                Err(ScriptError::VmError(
                    "pending branch is not HennekoMapSelect".into(),
                ))
            }
        }
    }

    /// Resolves a pending `OisTsukkomi` interactive cut-in (true = player hit, false = timed out).
    pub fn resolve_tsukkomi(&mut self, hit: bool) -> Result<()> {
        let pending =
            self.state.pending_branch.take().ok_or_else(|| {
                ScriptError::VmError("no pending Tsukkomi prompt to resolve".into())
            })?;
        match pending {
            PendingBranch::OisTsukkomi {
                target_hit,
                target_miss,
            } => {
                self.state.pc = if hit { target_hit } else { target_miss };
                Ok(())
            }
            other => {
                self.state.pending_branch = Some(other);
                Err(ScriptError::VmError(
                    "pending branch is not OisTsukkomi".into(),
                ))
            }
        }
    }
}
