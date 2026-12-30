use crate::error::ScriptError;
use crate::obj::AssignOp;

use super::*;
use crate::obj::{build_synthetic_obj, ObjScript};
use ogw_vfs::EngineGeneration;

struct MapHost {
    scripts: HashMap<usize, IrScript>,
    bgm_events: Vec<(u8, u32)>,
    movie_events: Vec<String>,
}

impl VmHost for MapHost {
    fn load_script(&mut self, script_id: usize) -> Result<IrScript> {
        self.scripts
            .get(&script_id)
            .cloned()
            .ok_or_else(|| ScriptError::VmError(format!("missing script {script_id}")))
    }

    fn on_play_bgm(&mut self, channel: u8, track_id: u32, _volume_pct: u32) {
        self.bgm_events.push((channel, track_id));
    }

    fn on_play_movie(&mut self, filename: &str, _skippable: bool) {
        self.movie_events.push(filename.to_string());
    }
}

fn utf16_prefixed(s: &str) -> Vec<u8> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut b = Vec::new();
    b.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        b.extend_from_slice(&u.to_le_bytes());
    }
    b
}

#[test]
fn executes_ir_with_vars_guards_choices_read_tracking_and_save_restore() {
    // Script 0:
    // [0] L[1] = 10
    // [1] IF L[1] >= 10 -> next (true)
    // [2] BGM_PLAY(3, 80)
    // [3] IF L[1] < 5 -> next (false -> skip [4])
    // [4] BGM_PLAY(99, 100)  (skipped!)
    // [5] MSG "Hello" (zz3 global id = 0)
    // [6] CHOICE ("Go" -> @7, "Skip" -> @8) (zz2 global id = 0)
    // [7] MOVIE "OP.pmf"
    // [8] RETURN
    let mut s0_set = Vec::new();
    for w in [0i32, 1, 0, 10] {
        s0_set.extend_from_slice(&w.to_le_bytes());
    }
    let mut s0_if_true = Vec::new();
    for w in [1i32, 0, 1, 4, 2, 10] {
        s0_if_true.extend_from_slice(&w.to_le_bytes());
    }
    let mut s0_bgm = Vec::new();
    for w in [3i32, 80] {
        s0_bgm.extend_from_slice(&w.to_le_bytes());
    }
    let mut s0_if_false = Vec::new();
    for w in [1i32, 0, 1, 5, 2, 5] {
        s0_if_false.extend_from_slice(&w.to_le_bytes());
    }
    let mut s0_bgm_skip = Vec::new();
    for w in [99i32, 100] {
        s0_bgm_skip.extend_from_slice(&w.to_le_bytes());
    }
    let mut s0_msg = vec![0u8];
    s0_msg.extend_from_slice(&(-1i16).to_le_bytes());
    s0_msg.extend_from_slice(&(-1i16).to_le_bytes());
    s0_msg.extend_from_slice(&utf16_prefixed("Hello"));

    let mut s0_choice = Vec::new();
    s0_choice.extend_from_slice(&2u32.to_le_bytes());
    s0_choice.extend_from_slice(&7u32.to_le_bytes());
    s0_choice.extend_from_slice(&utf16_prefixed("Go"));
    s0_choice.extend_from_slice(&0u32.to_le_bytes());
    s0_choice.extend_from_slice(&8u32.to_le_bytes());
    s0_choice.extend_from_slice(&utf16_prefixed("Skip"));
    s0_choice.extend_from_slice(&0u32.to_le_bytes());

    let mut s0_movie = utf16_prefixed("OP.pmf");
    s0_movie.extend_from_slice(&1u32.to_le_bytes());

    let raw = build_synthetic_obj(
        "2012/01/01",
        &[
            (0, &s0_set),
            (1, &s0_if_true),
            (600, &s0_bgm),
            (1, &s0_if_false),
            (600, &s0_bgm_skip),
            (100, &s0_msg),
            (103, &s0_choice),
            (706, &s0_movie),
            (705, &[0; 4]),
        ],
    );
    let obj = ObjScript::parse(&raw, EngineGeneration::Gen2_1).unwrap();
    let ir = IrScript::lower(&obj, Some(0), Some("START".into()));

    let zz2 = Zz2Table {
        records: vec![[0, 6, 2]],
    };
    let zz3 = Zz3Table {
        records: vec![(0, 5)],
    };

    let mut host = MapHost {
        scripts: HashMap::from([(0, ir)]),
        bgm_events: Vec::new(),
        movie_events: Vec::new(),
    };

    let mut vm = ScriptVm::new(Some(&zz2), Some(&zz3));
    vm.start_script(&mut host, 0).unwrap();

    let y1 = vm.run_until_yield(&mut host, 100).unwrap();
    assert!(matches!(
        y1,
        VmYield::Dialogue {
            global_msg_id: Some(0),
            already_read: false,
            ..
        }
    ));
    assert_eq!(host.bgm_events, vec![(0, 3)]); // bgm 99 was skipped!

    let y2 = vm.run_until_yield(&mut host, 100).unwrap();
    assert!(matches!(
        y2,
        VmYield::Choice {
            global_choice_id: Some(0),
            ..
        }
    ));

    // Save-state JSON round-trip right at the choice prompt
    let json = vm.snapshot().to_json().unwrap();
    let restored_state = VmState::from_json(&json).unwrap();
    let mut vm2 = ScriptVm::new(Some(&zz2), Some(&zz3));
    vm2.restore(&mut host, restored_state).unwrap();
    assert!(vm2.state().read_messages.contains(&0));

    // Choose option 0 ("Go" -> @7 MOVIE)
    vm2.choose(0).unwrap();
    assert!(vm2.state().visited_choices.get(&0).unwrap().contains(&0));

    let y3 = vm2.run_until_yield(&mut host, 100).unwrap();
    assert!(matches!(
        y3,
        VmYield::Movie {
            ref filename,
            skippable: true
        } if filename == "OP.pmf"
    ));
    assert_eq!(host.movie_events, vec!["OP.pmf"]);

    let y4 = vm2.run_until_yield(&mut host, 100).unwrap();
    assert_eq!(y4, VmYield::Halted);
}

#[test]
fn executes_haganai_var_copy_map_select_aaa_and_tomo_rank() {
    struct HaganaiTestHost {
        scripts: HashMap<usize, IrScript>,
        names: HashMap<String, usize>,
        keywords: Vec<u32>,
        flownodes: Vec<u32>,
        modes: Vec<(bool, u32)>,
        aaa_cmds: Vec<u16>,
        tomo_rank: i32,
    }

    impl VmHost for HaganaiTestHost {
        fn load_script(&mut self, script_id: usize) -> Result<IrScript> {
            self.scripts
                .get(&script_id)
                .cloned()
                .ok_or_else(|| ScriptError::VmError(format!("missing {script_id}")))
        }
        fn resolve_script_name(&mut self, name: &str) -> Option<usize> {
            self.names.get(name).copied()
        }
        fn on_keyword_unlock(&mut self, keyword_id: u32) {
            self.keywords.push(keyword_id);
        }
        fn on_flowmap_node(&mut self, node_id: u32) {
            self.flownodes.push(node_id);
        }
        fn on_haganai_mode(&mut self, enable: bool, mode_id: u32) {
            self.modes.push((enable, mode_id));
        }
        fn on_aaa_command(&mut self, opcode: u16, _mnemonic: &str, _operands: &ObjOperands) {
            self.aaa_cmds.push(opcode);
        }
        fn on_tomo_rank_check(&mut self) -> Option<i32> {
            Some(self.tomo_rank)
        }
    }

    // Script 0: VAR_SET L[704] = 5, L[703] = L[704], KEYWORD(9), FLOWMAP(42),
    //           MODE(1, 2), TOMO_RANK_CHECK, IF L[997] >= 85 -> JMP @8, MAP_SELECT("0", [0])
    let op0_a: Vec<u8> = [0i32, 704, 0, -1, 5, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let op0_b: Vec<u8> = [0i32, 703, 0, 0, 704, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let op1004: Vec<u8> = [9i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
    let op1800: Vec<u8> = [42i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
    let op1900: Vec<u8> = [1i32, 2].into_iter().flat_map(i32::to_le_bytes).collect();
    let op1901: Vec<u8> = [0i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
    let op1_rank: Vec<u8> = [1i32, 0, 997, 4, 2, 85]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let mut op1005 = utf16_prefixed("0");
    op1005.extend_from_slice(&1u32.to_le_bytes());
    op1005.extend_from_slice(&0u32.to_le_bytes());
    let op705 = [0u8; 4];

    let raw0 = build_synthetic_obj(
        "2012/01/12",
        &[
            (0, &op0_a),
            (0, &op0_b),
            (1004, &op1004),
            (1800, &op1800),
            (1900, &op1900),
            (1901, &op1901),
            (1, &op1_rank),
            (1005, &op1005),
            (705, &op705),
        ],
    );
    let ir0 = IrScript::lower(
        &ObjScript::parse(&raw0, EngineGeneration::Gen2_0c).unwrap(),
        Some(0),
        Some("START".into()),
    );

    // Script 1: AAA conversation
    let p_1007: Vec<u8> = [0i32, 4].into_iter().flat_map(i32::to_le_bytes).collect();
    let mut p_1013_a = Vec::new();
    for w in [0u32, 0, 0, 4] {
        p_1013_a.extend_from_slice(&w.to_le_bytes());
    }
    p_1013_a.extend_from_slice(&utf16_prefixed("OptA"));
    let mut p_1013_b = Vec::new();
    for w in [2u32, 1, 0, 1] {
        p_1013_b.extend_from_slice(&w.to_le_bytes());
    }
    p_1013_b.extend_from_slice(&utf16_prefixed("OptB"));

    let mut p_1012 = Vec::new();
    p_1012.extend_from_slice(&13996u32.to_le_bytes());
    p_1012.extend_from_slice(&3i32.to_le_bytes());
    p_1012.extend_from_slice(&utf16_prefixed("Bubble!"));
    for w in [1u32, 100, 120, 0.6f32.to_bits(), 2000, 200, 0, 1] {
        p_1012.extend_from_slice(&w.to_le_bytes());
    }
    // OP 1010: targets = [5, 6, 7], default = 8
    let p_1010: Vec<u8> = [0u32, 8, 0, 16959, 3, 5, 6, 7]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let raw1 = build_synthetic_obj(
        "2012/01/12",
        &[
            (1007, &p_1007),
            (1013, &p_1013_a),
            (1013, &p_1013_b),
            (1012, &p_1012),
            (1010, &p_1010),
            (705, &[0; 4]),                    // @5
            (705, &[0; 4]),                    // @6
            (1004, &[7, 0, 0, 0, 0, 0, 0, 0]), // @7 (opt 2 target!)
            (705, &[0; 4]),                    // @8 (default)
        ],
    );
    let ir1 = IrScript::lower(
        &ObjScript::parse(&raw1, EngineGeneration::Gen2_0c).unwrap(),
        Some(1),
        Some("_0021yoz0".into()),
    );

    let mut host = HaganaiTestHost {
        scripts: HashMap::from([(0, ir0), (1, ir1)]),
        names: HashMap::from([("_0021yoz0".into(), 1)]),
        keywords: Vec::new(),
        flownodes: Vec::new(),
        modes: Vec::new(),
        aaa_cmds: Vec::new(),
        tomo_rank: 90,
    };

    let mut vm = ScriptVm::new(None, None);
    vm.start_script(&mut host, 0).unwrap();

    let y_map = vm.run_until_yield(&mut host, 50).unwrap();
    assert_eq!(vm.get_var(VarScope::Local, 703), 5);
    assert_eq!(vm.get_var(VarScope::Local, 997), 90);
    assert_eq!(host.keywords, vec![9]);
    assert_eq!(host.flownodes, vec![42]);
    assert_eq!(host.modes, vec![(true, 2)]);
    assert!(matches!(
        y_map,
        VmYield::MapSelect {
            ref map_id,
            ref hide_flags,
            ..
        } if map_id == "0" && hide_flags == &[0]
    ));

    // JSON snapshot round-trip while paused at MapSelect
    let snap_json = vm.snapshot().to_json().unwrap();
    let mut vm2 = ScriptVm::new(None, None);
    vm2.restore(&mut host, VmState::from_json(&snap_json).unwrap())
        .unwrap();
    assert!(vm2.state().unlocked_keywords.contains(&9));
    assert_eq!(vm2.state().flowmap_node, Some(42));

    // Pick map destination -> jumps to _0021yoz0 (script 1)
    vm2.resolve_map_select(&mut host, Some("_0021yoz0"))
        .unwrap();
    let y_dlg = vm2.run_until_yield(&mut host, 50).unwrap();
    assert!(matches!(
        y_dlg,
        VmYield::AaaDialogue {
            voice_id: 13996,
            speaker_id: 3,
            ..
        }
    ));
    assert_eq!(host.aaa_cmds, vec![1007]);

    let y_aaa = vm2.run_until_yield(&mut host, 50).unwrap();
    assert!(matches!(
        y_aaa,
        VmYield::AaaChoice { ref options, default_target: 8, .. } if options.len() == 2
    ));

    // JSON snapshot round-trip while paused at AaaChoice
    let snap2 = VmState::from_json(&vm2.snapshot().to_json().unwrap()).unwrap();
    vm2.restore(&mut host, snap2).unwrap();

    // Pick second collected option (option_idx=2 -> targets[2] = @7 which unlocks keyword 7)
    vm2.choose(1).unwrap();
    let y_end = vm2.run_until_yield(&mut host, 50).unwrap();
    assert_eq!(y_end, VmYield::Halted);
    assert_eq!(host.keywords, vec![9, 7]);
}

#[test]
fn executes_gen11b_actpedia_and_gen22_guard_timed_choice_manpu_daihinmin() {
    struct M11Host {
        scripts: HashMap<usize, IrScript>,
        actpedia: Vec<(u32, u32, String)>,
        manpu: Vec<(i32, i32)>,
        daihinmin: Vec<(u16, i32, Option<i32>)>,
    }
    impl VmHost for M11Host {
        fn load_script(&mut self, script_id: usize) -> Result<IrScript> {
            self.scripts
                .get(&script_id)
                .cloned()
                .ok_or_else(|| ScriptError::VmError(format!("missing {script_id}")))
        }
        fn on_actpedia_unlock(&mut self, ap_id: u32, update_level: u32, message: &str) {
            self.actpedia
                .push((ap_id, update_level, message.to_string()));
        }
        fn on_manpu(&mut self, manpu_id: i32, slot: i32, _ox: i32, _oy: i32, _flag: i32) {
            self.manpu.push((manpu_id, slot));
        }
        fn on_daihinmin(&mut self, opcode: u16, match_id: i32, next_script_id: Option<i32>) {
            self.daihinmin.push((opcode, match_id, next_script_id));
        }
    }

    let ir = IrScript {
        script_id: Some(0),
        name: Some("M11".into()),
        generation: EngineGeneration::Gen2_2,
        compile_timestamp: String::new(),
        instructions: vec![
            crate::ir::IrInstruction {
                source_index: 0,
                opcode: 709,
                op: IrOp::ActpediaUnlock {
                    ap_id: 1,
                    update_level: 3,
                    message: "AP1".into(),
                },
            },
            crate::ir::IrInstruction {
                source_index: 1,
                opcode: 0,
                op: IrOp::SetVar {
                    scope: VarScope::Local,
                    var_id: 310,
                    op: AssignOp::Set,
                    rhs_scope: None,
                    value: 1,
                },
            },
            crate::ir::IrInstruction {
                source_index: 2,
                opcode: 1,
                op: IrOp::Gen22IfGuard {
                    expr: "?L310==1".into(),
                    then_target: 3,
                    else_target: None,
                    end_target: 6,
                },
            },
            crate::ir::IrInstruction {
                source_index: 3,
                opcode: 1009,
                op: IrOp::Manpu {
                    manpu_id: 4,
                    slot: 2,
                    ox: 10,
                    oy: -5,
                    flag: 1,
                },
            },
            crate::ir::IrInstruction {
                source_index: 4,
                opcode: 1004,
                op: IrOp::DaihinminLaunch { match_id: 8 },
            },
            crate::ir::IrInstruction {
                source_index: 5,
                opcode: 1006,
                op: IrOp::TimedChoice {
                    default_flag: -1,
                    timeout_ms: 6000,
                    options: vec![
                        ChoiceOption {
                            target_insn: 7,
                            text: "Timeout".into(),
                            condition: None,
                        },
                        ChoiceOption {
                            target_insn: 6,
                            text: "Pick".into(),
                            condition: None,
                        },
                    ],
                },
            },
            crate::ir::IrInstruction {
                source_index: 6,
                opcode: 1005,
                op: IrOp::DaihinminReturn {
                    next_script_id: 276,
                    match_id: 8,
                },
            },
            crate::ir::IrInstruction {
                source_index: 7,
                opcode: 705,
                op: IrOp::Return,
            },
        ],
    };
    let mut host = M11Host {
        scripts: HashMap::from([(0, ir)]),
        actpedia: Vec::new(),
        manpu: Vec::new(),
        daihinmin: Vec::new(),
    };
    let mut vm = ScriptVm::new(None, None);
    vm.start_script(&mut host, 0).unwrap();
    let y = vm.run_until_yield(&mut host, 50).unwrap();
    assert!(matches!(y, VmYield::Choice { ref options, .. } if options.len() == 2));
    vm.choose(1).unwrap();
    assert_eq!(vm.run_until_yield(&mut host, 50).unwrap(), VmYield::Halted);
    assert_eq!(host.actpedia, vec![(1, 3, "AP1".into())]);
    assert_eq!(host.manpu, vec![(4, 2)]);
    assert_eq!(host.daihinmin, vec![(1004, 8, None), (1005, 8, Some(276))]);
}

#[test]
fn henneko_map_select_and_live2d_branch_and_layer_group() {
    struct BranchHost {
        scripts: HashMap<usize, IrScript>,
        layer_groups: Vec<(bool, i32)>,
        game_cmds: Vec<u16>,
        unhandled: Vec<u16>,
    }
    impl VmHost for BranchHost {
        fn load_script(&mut self, script_id: usize) -> Result<IrScript> {
            self.scripts
                .get(&script_id)
                .cloned()
                .ok_or_else(|| ScriptError::VmError(format!("missing script {script_id}")))
        }
        fn on_layer_group(&mut self, begin: bool, group_id: i32) -> bool {
            self.layer_groups.push((begin, group_id));
            true
        }
        fn dispatch_game_command(
            &mut self,
            opcode: u16,
            _mnemonic: &str,
            _operands: &ObjOperands,
        ) -> bool {
            self.game_cmds.push(opcode);
            matches!(opcode, 1007 | 1008)
        }
        fn on_unhandled_op(&mut self, _script_id: usize, _pc: usize, opcode: u16, _detail: &str) {
            self.unhandled.push(opcode);
        }
    }

    let s0 = IrScript {
        script_id: Some(0),
        name: Some("MAP".into()),
        generation: EngineGeneration::Gen2_2,
        compile_timestamp: String::new(),
        instructions: vec![
            crate::ir::IrInstruction {
                source_index: 0,
                opcode: 222,
                op: IrOp::LayerGroup {
                    begin: true,
                    group_id: 26,
                },
            },
            crate::ir::IrInstruction {
                source_index: 1,
                opcode: 224,
                op: IrOp::LayerGroup {
                    begin: false,
                    group_id: 26,
                },
            },
            crate::ir::IrInstruction {
                source_index: 2,
                opcode: 1003,
                op: IrOp::MapSelectChoice {
                    entries: vec![(1, 3, -1), (2, 7, 1)],
                },
            },
        ],
    };
    let s1 = IrScript {
        script_id: Some(1),
        name: Some("DST".into()),
        generation: EngineGeneration::Gen2_2,
        compile_timestamp: String::new(),
        instructions: vec![
            crate::ir::IrInstruction {
                source_index: 0,
                opcode: 1007,
                op: IrOp::Live2dInteractive {
                    opcode: 1007,
                    words: vec![1, 1, 2, 0, 0, 0],
                },
            },
            crate::ir::IrInstruction {
                source_index: 1,
                opcode: 1008,
                op: IrOp::Live2dInteractive {
                    opcode: 1008,
                    words: vec![2, 2, 3, 0, 0, 0],
                },
            },
            crate::ir::IrInstruction {
                source_index: 2,
                opcode: 705,
                op: IrOp::Return,
            },
            crate::ir::IrInstruction {
                source_index: 3,
                opcode: 705,
                op: IrOp::Return,
            },
        ],
    };
    let mut host = BranchHost {
        scripts: HashMap::from([(0, s0), (1, s1)]),
        layer_groups: Vec::new(),
        game_cmds: Vec::new(),
        unhandled: Vec::new(),
    };
    let mut vm = ScriptVm::new(None, None);
    vm.start_script(&mut host, 0).unwrap();
    let y = vm.run_until_yield(&mut host, 20).unwrap();
    assert_eq!(
        y,
        VmYield::HennekoMapSelect {
            script_id: 0,
            insn_index: 2,
            entries: vec![(1, 3, -1), (2, 7, 1)],
        }
    );
    assert!(vm.choose(0).is_err());
    assert_eq!(
        vm.resolve_henneko_map_select(&mut host, 0).unwrap(),
        Some(3)
    );
    assert_eq!(vm.state().script_id, 1);
    assert_eq!(vm.state().pc, 0);

    let y2 = vm.run_until_yield(&mut host, 20).unwrap();
    assert!(matches!(
        y2,
        VmYield::Choice { ref options, .. }
            if options.len() == 2 && options[0].target_insn == 2 && options[1].target_insn == 3
    ));
    vm.choose(1).unwrap();
    assert_eq!(vm.state().pc, 3);
    assert_eq!(vm.run_until_yield(&mut host, 20).unwrap(), VmYield::Halted);
    assert_eq!(host.layer_groups, vec![(true, 26), (false, 26)]);
    assert_eq!(host.game_cmds, vec![1007, 1008]);
    assert!(host.unhandled.is_empty());
}

#[test]
fn gen22_if_guard_skips_else_block_when_then_falls_through() {
    struct IfHost(IrScript);
    impl VmHost for IfHost {
        fn load_script(&mut self, _script_id: usize) -> Result<IrScript> {
            Ok(self.0.clone())
        }
    }
    let script = IrScript {
        script_id: Some(0),
        name: Some("GEN22_IF_TEST".into()),
        generation: EngineGeneration::Gen2_2,
        compile_timestamp: String::new(),
        instructions: vec![
            // 0: if (?L400 < 2) { L400 += 1; } else { L400 = 99; }
            crate::ir::IrInstruction {
                source_index: 0,
                opcode: 1,
                op: IrOp::Gen22IfGuard {
                    expr: "?L400<2".into(),
                    then_target: 1,
                    else_target: Some(2),
                    end_target: 3,
                },
            },
            crate::ir::IrInstruction {
                source_index: 1,
                opcode: 0,
                op: IrOp::SetVar {
                    scope: VarScope::Local,
                    var_id: 400,
                    op: AssignOp::Add,
                    rhs_scope: None,
                    value: 1,
                },
            },
            crate::ir::IrInstruction {
                source_index: 2,
                opcode: 0,
                op: IrOp::SetVar {
                    scope: VarScope::Local,
                    var_id: 400,
                    op: AssignOp::Set,
                    rhs_scope: None,
                    value: 99,
                },
            },
            crate::ir::IrInstruction {
                source_index: 3,
                opcode: 705,
                op: IrOp::Return,
            },
        ],
    };
    let mut host = IfHost(script);
    let mut vm = ScriptVm::new(None, None);
    vm.start_script(&mut host, 0).unwrap();
    assert_eq!(vm.run_until_yield(&mut host, 20).unwrap(), VmYield::Halted);
    assert_eq!(vm.get_var(VarScope::Local, 400), 1);
    assert!(vm.state().gen22_if_ends.is_empty());

    // When condition is false, the else branch executes normally.
    vm.start_script(&mut host, 0).unwrap();
    vm.set_var(VarScope::Local, 400, 2);
    assert_eq!(vm.run_until_yield(&mut host, 20).unwrap(), VmYield::Halted);
    assert_eq!(vm.get_var(VarScope::Local, 400), 99);
}

#[test]
fn gen22_if_guard_explicit_jump_out_clears_guard_frame() {
    struct IfHost(IrScript);
    impl VmHost for IfHost {
        fn load_script(&mut self, _script_id: usize) -> Result<IrScript> {
            Ok(self.0.clone())
        }
    }
    let script = IrScript {
        script_id: Some(0),
        name: Some("GEN22_IF_JUMP_TEST".into()),
        generation: EngineGeneration::Gen2_2,
        compile_timestamp: String::new(),
        instructions: vec![
            // 0: if (?L1 == 0) { L1 = 1; jump 4; } else { L1 = 50; }
            crate::ir::IrInstruction {
                source_index: 0,
                opcode: 1,
                op: IrOp::Gen22IfGuard {
                    expr: "?L1==0".into(),
                    then_target: 1,
                    else_target: Some(3),
                    end_target: 4,
                },
            },
            crate::ir::IrInstruction {
                source_index: 1,
                opcode: 0,
                op: IrOp::SetVar {
                    scope: VarScope::Local,
                    var_id: 1,
                    op: AssignOp::Set,
                    rhs_scope: None,
                    value: 1,
                },
            },
            crate::ir::IrInstruction {
                source_index: 2,
                opcode: 702,
                op: IrOp::Jump { target_insn: 4 },
            },
            crate::ir::IrInstruction {
                source_index: 3,
                opcode: 0,
                op: IrOp::SetVar {
                    scope: VarScope::Local,
                    var_id: 1,
                    op: AssignOp::Set,
                    rhs_scope: None,
                    value: 50,
                },
            },
            crate::ir::IrInstruction {
                source_index: 4,
                opcode: 705,
                op: IrOp::Return,
            },
        ],
    };
    let mut host = IfHost(script);
    let mut vm = ScriptVm::new(None, None);
    vm.start_script(&mut host, 0).unwrap();
    assert_eq!(vm.run_until_yield(&mut host, 20).unwrap(), VmYield::Halted);
    assert_eq!(vm.get_var(VarScope::Local, 1), 1);
    assert!(vm.state().gen22_if_ends.is_empty());
}

#[test]
fn executes_gen30_bitor_table_select_dynamic_speaker_audio_and_events() {
    struct Gen3Host {
        script: IrScript,
        bgm: Vec<(u32, u32)>,
        se: Vec<(u32, u32)>,
        gen3: Vec<Gen3Event>,
        unhandled: Vec<u16>,
    }
    impl VmHost for Gen3Host {
        fn load_script(&mut self, _script_id: usize) -> Result<IrScript> {
            Ok(self.script.clone())
        }
        fn on_play_bgm(&mut self, _ch: u8, track_id: u32, volume_pct: u32) {
            self.bgm.push((track_id, volume_pct));
        }
        fn on_play_se(&mut self, se_id: u32, volume_pct: u32) {
            self.se.push((se_id, volume_pct));
        }
        fn on_gen3_event(&mut self, event: &Gen3Event) {
            self.gen3.push(event.clone());
        }
        fn on_unhandled_op(&mut self, _sid: usize, _pc: usize, opcode: u16, _detail: &str) {
            self.unhandled.push(opcode);
        }
    }

    let op0_init: Vec<u8> = [0i32, 10, 0, 2, 0b0011, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let op0_bitor: Vec<u8> = [0i32, 10, 3, 2, 0b0110, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let op0_idx: Vec<u8> = [0i32, 21, 0, 2, 2, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let mut op718 = utf16_prefixed("?L182");
    op718.extend_from_slice(&utf16_prefixed("?L21"));
    op718.extend_from_slice(&3u32.to_le_bytes());
    for v in [10i32, 20, 42] {
        op718.extend_from_slice(&v.to_le_bytes());
    }
    let mut op100 = Vec::new();
    op100.extend_from_slice(&0i32.to_le_bytes());
    op100.extend_from_slice(&55i32.to_le_bytes());
    op100.extend_from_slice(&utf16_prefixed("?L182"));
    op100.extend_from_slice(&utf16_prefixed("テスト"));
    let mut op600 = utf16_prefixed("7");
    op600.extend_from_slice(&85i32.to_le_bytes());
    let op604: Vec<u8> = [9i32, 3, 70, 1]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let mut op706 = utf16_prefixed("op.usm");
    op706.extend_from_slice(&1u32.to_le_bytes());
    let op1011 = utf16_prefixed("SC_001");
    let op1016: Vec<u8> = [3i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
    let mut op1705 = 2i32.to_le_bytes().to_vec();
    for f in [45.0f32, 0.0, 0.0, 0.0, 0.0] {
        op1705.extend_from_slice(&f.to_bits().to_le_bytes());
    }
    let zero2 = [0u8; 8];

    let raw = build_synthetic_obj(
        "2013/09/26",
        &[
            (0, &op0_init),
            (0, &op0_bitor),
            (0, &op0_idx),
            (718, &op718),
            (100, &op100),
            (600, &op600),
            (604, &op604),
            (1011, &op1011),
            (1016, &op1016),
            (1705, &op1705),
            (1010, &zero2),
            (1014, &zero2),
            (303, &zero2),
            (706, &op706),
            (705, &zero2),
        ],
    );
    let obj = ObjScript::parse(&raw, EngineGeneration::Gen3_0).unwrap();
    let ir = IrScript::lower(&obj, Some(0), Some("GEN3".into()));

    let mut host = Gen3Host {
        script: ir,
        bgm: Vec::new(),
        se: Vec::new(),
        gen3: Vec::new(),
        unhandled: Vec::new(),
    };
    let mut vm = ScriptVm::new(None, None);
    vm.start_script(&mut host, 0).unwrap();

    let y1 = vm.run_until_yield(&mut host, 50).unwrap();
    assert_eq!(vm.get_var(VarScope::Local, 10), 0b0111);
    assert_eq!(vm.get_var(VarScope::Local, 182), 42);
    assert!(matches!(
        y1,
        VmYield::Dialogue {
            voice_id: 55,
            speaker_id: 42,
            ..
        }
    ));

    let y2 = vm.run_until_yield(&mut host, 50).unwrap();
    assert!(matches!(
        y2,
        VmYield::Movie {
            ref filename,
            skippable: true
        } if filename == "op.usm"
    ));
    assert_eq!(host.bgm, vec![(7, 85)]);
    assert_eq!(host.se, vec![(9, 70)]);
    assert!(host.unhandled.is_empty());
    assert!(host.gen3.iter().any(|e| matches!(
        e,
        Gen3Event::SePlay {
            se_id: 9,
            channel: 3,
            volume_pct: 70,
            loop_flag: 1
        }
    )));
    assert!(host
        .gen3
        .iter()
        .any(|e| matches!(e, Gen3Event::SceneUnlock { scene_id } if scene_id == "SC_001")));
    assert!(host
        .gen3
        .iter()
        .any(|e| matches!(e, Gen3Event::RouteSelect { route_id: 3 })));
    assert!(host.gen3.iter().any(
        |e| matches!(e, Gen3Event::Camera { subcmd: 2, params } if (params[0] - 45.0).abs() < 1e-4)
    ));

    assert_eq!(vm.run_until_yield(&mut host, 50).unwrap(), VmYield::Halted);

    // Verify OP 101 multi-condition evaluation (conds[1])
    assert!(vm.eval_choice_condition("264)\n?L10 >= 7"));
    assert!(!vm.eval_choice_condition("264)\n?L10 >= 8"));
    assert!(vm.eval_choice_condition("264)\nVL_CHARA_PARAM_1 >= 100"));
    assert!(vm.eval_choice_condition("264)"));
}

#[test]
fn resolves_gen3_visual_expressions_and_preserves_symbolic_actor_strings() {
    struct RecordingHost {
        script: IrScript,
        gen3: Vec<Gen3Event>,
    }

    impl VmHost for RecordingHost {
        fn load_script(&mut self, _script_id: usize) -> Result<IrScript> {
            Ok(self.script.clone())
        }

        fn on_gen3_event(&mut self, event: &Gen3Event) {
            self.gen3.push(event.clone());
        }
    }

    let ops = vec![
        (
            718,
            IrOp::Gen3TableSelect {
                out_var: "?L203".into(),
                idx_var: "?L1".into(),
                table: vec![10, 66, 99],
            },
        ),
        (
            718,
            IrOp::Gen3TableSelect {
                out_var: "?G7".into(),
                idx_var: "0".into(),
                table: vec![42],
            },
        ),
        (
            203,
            IrOp::Gen3BgImage {
                mode: 0,
                expr_id: "?L203".into(),
                param_a: 0,
                alpha_from: 0,
                alpha_to: 100,
                duration_ms: 300,
                scale_pct: 100,
                extra: vec![],
            },
        ),
        (
            206,
            IrOp::Gen3BgOffset {
                expr_id: "193)".into(),
                mode: 0,
                x: 1.0,
                y: 2.0,
                z: 3.0,
            },
        ),
        (
            208,
            IrOp::Gen3EventCg {
                mode: 0,
                expr_id: "?G7".into(),
                param_a: 0,
                cg_id: 5,
                param_b: 0,
                duration_ms: 200,
            },
        ),
        (
            500,
            IrOp::Gen3Portrait {
                opcode: 500,
                slot_expr: "?L203".into(),
                img_expr: Some("193)".into()),
                var_expr: Some("?L255".into()),
                params: vec![],
            },
        ),
        (
            1022,
            IrOp::Gen3ActorCmd {
                opcode: 1022,
                actor: "ayase".into(),
                secondary: Some("?L255".into()),
                mode: Some(0),
                floats: vec![],
                ints: vec![],
                labels: vec![],
            },
        ),
        (
            1007,
            IrOp::Gen3ActorCmd {
                opcode: 1007,
                actor: "kirito".into(),
                secondary: Some("KIR_A1".into()),
                mode: Some(0),
                floats: vec![],
                ints: vec![],
                labels: vec![],
            },
        ),
        (
            1023,
            IrOp::Gen3ActorCmd {
                opcode: 1023,
                actor: "ayase".into(),
                secondary: Some("ayase_grumpiness".into()),
                mode: Some(0),
                floats: vec![],
                ints: vec![],
                labels: vec![],
            },
        ),
        (705, IrOp::Return),
    ];

    let mut host = RecordingHost {
        script: IrScript {
            script_id: Some(0),
            name: Some("GEN3_EXPR".into()),
            generation: EngineGeneration::Gen3_0,
            compile_timestamp: "2013/09/26".into(),
            instructions: ops
                .into_iter()
                .enumerate()
                .map(|(source_index, (opcode, op))| crate::IrInstruction {
                    source_index,
                    opcode,
                    op,
                })
                .collect(),
        },
        gen3: Vec::new(),
    };
    let mut vm = ScriptVm::new(None, None);
    vm.set_var(VarScope::Local, 1, 1);
    vm.set_var(VarScope::Local, 255, 0);
    vm.start_script(&mut host, 0).unwrap();

    assert_eq!(vm.run_until_yield(&mut host, 50).unwrap(), VmYield::Halted);
    assert_eq!(vm.get_var(VarScope::Local, 203), 66);
    assert_eq!(vm.get_var(VarScope::Global, 7), 42);

    assert!(host
        .gen3
        .iter()
        .any(|e| matches!(e, Gen3Event::BgImage { expr_id, .. } if expr_id == "66")));
    assert!(host
        .gen3
        .iter()
        .any(|e| matches!(e, Gen3Event::BgOffset { expr_id, .. } if expr_id == "193")));
    assert!(host
        .gen3
        .iter()
        .any(|e| matches!(e, Gen3Event::EventCg { expr_id, .. } if expr_id == "42")));
    assert!(host.gen3.iter().any(|e| matches!(
        e,
        Gen3Event::Portrait {
            slot_expr,
            img_expr: Some(img),
            var_expr: Some(var),
            ..
        } if slot_expr == "66" && img == "193" && var == "0"
    )));
    assert!(host.gen3.iter().any(|e| matches!(
        e,
        Gen3Event::ActorCmd {
            opcode: 1022,
            secondary: Some(sec),
            ..
        } if sec == "0"
    )));
    assert!(host.gen3.iter().any(|e| matches!(
        e,
        Gen3Event::ActorCmd {
            opcode: 1007,
            secondary: Some(sec),
            ..
        } if sec == "KIR_A1"
    )));
    assert!(host.gen3.iter().any(|e| matches!(
        e,
        Gen3Event::ActorCmd {
            opcode: 1023,
            secondary: Some(sec),
            ..
        } if sec == "ayase_grumpiness"
    )));
}

#[test]
fn gen3_event_helpers_preserve_stage_motion_face_route_and_camera_raw_bits() {
    let stage = Gen3Event::ActorCmd {
        opcode: 1009,
        actor: "STAGE_A".into(),
        secondary: None,
        mode: None,
        floats: Vec::new(),
        ints: Vec::new(),
        labels: Vec::new(),
    };
    assert_eq!(stage.stage_load_name(), Some("STAGE_A"));

    let idle_motion = Gen3Event::ActorCmd {
        opcode: 1007,
        actor: "ACTOR_A".into(),
        secondary: Some("ACT_A1".into()),
        mode: None,
        floats: Vec::new(),
        ints: vec![0],
        labels: Vec::new(),
    };
    assert_eq!(idle_motion.motion_cmd(), Some(("ACTOR_A", "ACT_A1", false)));

    let behave_motion = Gen3Event::ActorCmd {
        opcode: 1007,
        actor: "ACTOR_A".into(),
        secondary: Some("ACT_A1_B".into()),
        mode: None,
        floats: Vec::new(),
        ints: vec![1],
        labels: Vec::new(),
    };
    assert_eq!(
        behave_motion.motion_cmd(),
        Some(("ACTOR_A", "ACT_A1_B", true))
    );

    let face = Gen3Event::ActorCmd {
        opcode: 1023,
        actor: "ACTOR_A".into(),
        secondary: Some("actor_smile".into()),
        mode: None,
        floats: Vec::new(),
        ints: Vec::new(),
        labels: Vec::new(),
    };
    assert_eq!(face.face_expr_cmd(), Some(("ACTOR_A", "actor_smile")));

    let route = Gen3Event::RouteUi {
        text_a: "Proceed?".into(),
        text_b: "Confirm".into(),
        var_expr: "?L41".into(),
        extra_i32: vec![1, 1, -1, -1, 0, 0],
    };
    let confirm = route.route_ui_confirm().expect("route confirm");
    assert_eq!(confirm.prompt, "Proceed?");
    assert_eq!(confirm.title, "Confirm");
    assert_eq!(confirm.var_expr, "?L41");
    assert_eq!(confirm.extra_i32, &[1, 1, -1, -1, 0, 0]);

    let cam_pos = Gen3Event::Camera {
        subcmd: 0,
        params: [0.33, 1.23, 8.0, f32::from_bits(500), f32::from_bits(1)],
    };
    assert_eq!(cam_pos.camera_eye(), Some([0.33, 1.23, 8.0]));
    assert_eq!(cam_pos.camera_dur_ms(), Some(500));
    assert_eq!(cam_pos.camera_raw_words().unwrap()[4], 1);

    let cam_shake = Gen3Event::Camera {
        subcmd: 4,
        params: [-0.09, -0.09, -0.02, f32::from_bits(80), f32::from_bits(0)],
    };
    assert_eq!(cam_shake.camera_shake_delta(), Some([-0.09, -0.09, -0.02]));
    assert_eq!(cam_shake.camera_dur_ms(), Some(80));

    let cam_fov = Gen3Event::Camera {
        subcmd: 8,
        params: [7.5, 0.0, f32::from_bits(1), 0.0, 0.0],
    };
    assert_eq!(cam_fov.camera_fov_deg(), Some(7.5));
    assert_eq!(cam_fov.camera_dur_ms(), None);

    // Verify JSON round-trip preserves subnormal integer duration bits identically.
    let json = serde_json::to_string(&cam_pos).unwrap();
    let decoded: Gen3Event = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded.camera_dur_ms(), Some(500));
    assert_eq!(decoded.camera_raw_words().unwrap()[4], 1);
}

#[test]
fn start_script_clears_call_stack() {
    use crate::ir::IrInstruction;

    let script_a = IrScript {
        script_id: Some(0),
        name: Some("s_a".into()),
        generation: EngineGeneration::Gen1_0,
        compile_timestamp: String::new(),
        instructions: vec![
            IrInstruction {
                source_index: 0,
                opcode: 0x14,
                op: IrOp::CallLocal { target_insn: 1 },
            },
            IrInstruction {
                source_index: 1,
                opcode: 0x00,
                op: IrOp::Return,
            },
        ],
    };
    let script_b = IrScript {
        script_id: Some(1),
        name: Some("s_b".into()),
        generation: EngineGeneration::Gen1_0,
        compile_timestamp: String::new(),
        instructions: vec![IrInstruction {
            source_index: 0,
            opcode: 0x00,
            op: IrOp::Return,
        }],
    };
    let mut host = MapHost {
        scripts: HashMap::from([(0, script_a), (1, script_b)]),
        bgm_events: Vec::new(),
        movie_events: Vec::new(),
    };
    let mut vm = ScriptVm::new(None, None);
    vm.start_script(&mut host, 0).unwrap();
    assert_eq!(vm.step(&mut host).unwrap(), VmYield::Continue);
    assert_eq!(vm.state().call_stack.len(), 1);

    vm.start_script(&mut host, 1).unwrap();
    assert_eq!(vm.state().script_id, 1);
    assert_eq!(vm.state().pc, 0);
    assert!(vm.state().call_stack.is_empty());
}
