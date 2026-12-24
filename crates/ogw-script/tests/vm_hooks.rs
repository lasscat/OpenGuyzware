use ogw_script::{
    AssignOp, ChoiceOption, CompareOp, CondClause, IrInstruction, IrOp, IrScript, ObjOperands,
    Result, ScriptVm, VarScope, VmHost, VmYield,
};
use ogw_vfs::EngineGeneration;

#[derive(Default)]
struct Recorder {
    ops: Vec<(u16, IrOp)>,
    steps: Vec<usize>,
    writes: Vec<(VarScope, u32, i32, i32)>,
    branches: Vec<(usize, String, bool, usize)>,
    unhandled: Vec<(usize, u16, String)>,
    invalid: Vec<(usize, String, usize)>,
}

impl VmHost for Recorder {
    fn load_script(&mut self, id: usize) -> Result<IrScript> {
        Ok(IrScript {
            script_id: Some(id),
            name: None,
            generation: EngineGeneration::Gen2_2,
            compile_timestamp: String::new(),
            instructions: self
                .ops
                .iter()
                .enumerate()
                .map(|(pc, (opcode, op))| IrInstruction {
                    source_index: 100 + pc,
                    opcode: *opcode,
                    op: op.clone(),
                })
                .collect(),
        })
    }

    fn on_ir_step(&mut self, id: usize, pc: usize, op: &IrOp) {
        assert_eq!(id, 7);
        assert_eq!(op, &self.ops[pc].1);
        self.steps.push(pc);
    }

    fn on_var_write(&mut self, scope: VarScope, var: u32, old: i32, new: i32) {
        self.writes.push((scope, var, old, new));
    }

    fn wants_branch_expressions(&self) -> bool {
        true
    }

    fn on_branch_eval(&mut self, id: usize, pc: usize, expr: &str, result: bool, target: usize) {
        assert_eq!(id, 7);
        self.branches.push((pc, expr.into(), result, target));
    }

    fn on_unhandled_op(&mut self, id: usize, pc: usize, opcode: u16, detail: &str) {
        assert_eq!(id, 7);
        self.unhandled.push((pc, opcode, detail.into()));
    }

    fn on_invalid_target(&mut self, id: usize, pc: usize, kind: &str, target: usize, len: usize) {
        assert_eq!((id, len), (7, self.ops.len()));
        self.invalid.push((pc, kind.into(), target));
    }

    fn dispatch_game_command(&mut self, opcode: u16, _: &str, _: &ObjOperands) -> bool {
        opcode == 713
    }

    fn on_tomo_rank_check(&mut self) -> Option<i32> {
        Some(45)
    }
}

fn start(ops: Vec<(u16, IrOp)>) -> (ScriptVm, Recorder) {
    let mut host = Recorder {
        ops,
        ..Default::default()
    };
    let mut vm = ScriptVm::new(None, None);
    vm.start_script(&mut host, 7).unwrap();
    (vm, host)
}

#[test]
fn reports_writes_and_actual_branch_destinations_only_for_executed_instructions() {
    let add = IrOp::SetVar {
        scope: VarScope::Global,
        var_id: 3,
        op: AssignOp::Add,
        rhs_scope: None,
        value: 2,
    };
    let clause = CondClause {
        scope: VarScope::Global,
        var_id: 3,
        cmp: CompareOp::Eq,
        rhs_type: 2,
        rhs_value: 4,
    };
    let (mut vm, mut host) = start(vec![
        (0, add.clone()),
        (0, add.clone()),
        (
            1,
            IrOp::CondGuard {
                clauses: vec![clause.clone()],
            },
        ),
        (
            0x12,
            IrOp::BranchIf {
                clause: CondClause {
                    rhs_type: 0,
                    rhs_value: 1,
                    ..clause
                },
                target_insn: 5,
                jump_when_true: false,
            },
        ),
        (0, add.clone()),
        (
            1,
            IrOp::Gen22IfGuard {
                expr: "?G3==5".into(),
                then_target: 6,
                else_target: None,
                end_target: 7,
            },
        ),
        (0, add),
        (1901, IrOp::TomoRankCheck),
        (705, IrOp::Return),
    ]);
    assert_eq!(vm.run_until_yield(&mut host, 20).unwrap(), VmYield::Halted);
    assert_eq!(vm.step(&mut host).unwrap(), VmYield::Halted);
    assert_eq!(host.steps, [0, 1, 2, 3, 5, 7, 8]);
    assert_eq!(vm.state().steps_executed as usize, host.steps.len());
    assert_eq!(
        host.writes,
        [
            (VarScope::Global, 3, 0, 2),
            (VarScope::Global, 3, 2, 4),
            (VarScope::Local, 997, 0, 45),
        ]
    );
    assert_eq!(
        host.branches,
        [
            (2, "G[3] == 4".into(), true, 3),
            (3, "G[3] == L[1]".into(), false, 5),
            (5, "?G3==5".into(), false, 7),
        ]
    );
    assert!(host.invalid.is_empty());
    assert!(host.unhandled.is_empty());
}

#[test]
fn fallback_reports_unknown_commands_and_stubs_but_skips_handled_commands() {
    let command = |opcode, name: &str| {
        (
            opcode,
            IrOp::GameCommand {
                opcode,
                mnemonic: name.into(),
                operands: ObjOperands::FixedI32(vec![0]),
            },
        )
    };
    let (mut vm, mut host) = start(vec![
        command(713, "PLACE_DISPLAY"),
        command(9000, "UNKNOWN"),
        (
            1008,
            IrOp::Live2dInteractive {
                opcode: 1008,
                words: vec![],
            },
        ),
        (
            222,
            IrOp::LayerGroup {
                begin: true,
                group_id: 1,
            },
        ),
    ]);
    assert_eq!(vm.run_until_yield(&mut host, 10).unwrap(), VmYield::Halted);
    assert_eq!(
        host.unhandled,
        [
            (1, 9000, "UNKNOWN".into()),
            (2, 1008, "LIVE2D_BRANCH".into()),
            (3, 222, "LAYER_GROUP".into()),
        ]
    );
}

#[test]
fn checks_targets_once_even_when_polling_a_pending_choice() {
    let option = |target_insn| ChoiceOption {
        target_insn,
        text: String::new(),
        condition: None,
    };
    let (mut vm, mut host) = start(vec![
        (
            103,
            IrOp::Choice {
                options: vec![option(1), option(2), option(u32::MAX), option(33)],
                cancel_option: Some(option(42)),
                is_debug_menu: false,
            },
        ),
        (702, IrOp::Jump { target_insn: 90 }),
    ]);
    for _ in 0..2 {
        assert!(matches!(
            vm.step(&mut host).unwrap(),
            VmYield::Choice { .. }
        ));
    }
    vm.choose(0).unwrap();
    assert_eq!(vm.run_until_yield(&mut host, 10).unwrap(), VmYield::Halted);
    assert_eq!(host.steps, [0, 1]);
    assert_eq!(
        host.invalid,
        [
            (0, "choice".into(), 33),
            (0, "choice".into(), 42),
            (1, "jump".into(), 90),
        ]
    );
}
