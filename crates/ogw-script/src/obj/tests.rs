use ogw_vfs::EngineGeneration;

use crate::error::ScriptError;

use super::*;

fn encode_utf16_str(s: &str) -> Vec<u8> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut out = Vec::with_capacity(4 + units.len() * 2);
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

#[test]
fn parses_and_disassembles_synthetic_gen2_obj() {
    let mut set_var = Vec::new();
    for w in [0i32, 1, 0, 42] {
        set_var.extend_from_slice(&w.to_le_bytes());
    }

    let mut msg = Vec::new();
    msg.push(0u8); // mode=0
    msg.extend_from_slice(&12i16.to_le_bytes()); // voice_id
    msg.extend_from_slice(&3i16.to_le_bytes()); // speaker_id
    msg.extend_from_slice(&encode_utf16_str("桐乃「テスト《漢字：かんじ》」"));

    let mut movie = encode_utf16_str("OIP_OP.pmf");
    movie.extend_from_slice(&1u32.to_le_bytes());

    let jmp = 0u32.to_le_bytes();

    let blob = build_synthetic_obj(
        "2012/01/01 00:00:00",
        &[(0, &set_var), (100, &msg), (706, &movie), (702, &jmp)],
    );

    let script = ObjScript::parse(&blob, EngineGeneration::Gen2_1).unwrap();
    assert_eq!(script.header.instruction_count, 4);
    assert_eq!(script.header.compile_timestamp, "2012/01/01 00:00:00");
    assert_eq!(script.instructions[0].mnemonic, "VAR_SET");
    assert_eq!(script.instructions[1].mnemonic, "MSG");
    assert_eq!(script.instructions[2].mnemonic, "MOVIE_PLAY");
    assert_eq!(script.instructions[3].mnemonic, "JMP");

    let dis = script.disassemble(None);
    assert!(dis.contains("L[1] = 42"));
    assert!(dis.contains("OIP_OP.pmf"));
    assert!(dis.contains("桐乃「テスト《漢字：かんじ》」"));
}

#[test]
fn rejects_unknown_opcode() {
    let blob = build_synthetic_obj("2012/01/01", &[(9999, &[0, 0, 0, 0])]);
    let err = ObjScript::parse(&blob, EngineGeneration::Gen2_1).unwrap_err();
    assert!(matches!(
        err,
        ScriptError::UnknownOpcode { opcode: 9999, .. }
    ));
}

#[test]
fn dispatches_op_1005_and_op_0_by_generation() {
    // Gen 1.1 OP 1005 stays FixedI32
    let mut p1005_g11 = Vec::new();
    p1005_g11.extend_from_slice(&1i32.to_le_bytes());
    p1005_g11.extend_from_slice(&2i32.to_le_bytes());
    let b11 = build_synthetic_obj("2009/03/23", &[(1005, &p1005_g11)]);
    let s11 = ObjScript::parse(&b11, EngineGeneration::Gen1_1).unwrap();
    assert!(
        matches!(s11.instructions[0].operands, ObjOperands::FixedI32(ref v) if v[0] == 1 && v[1] == 2)
    );

    // Gen 2.0c OP 1005 decodes HaganaiMapSelect
    let mut p1005_g20c = encode_utf16_str("12");
    p1005_g20c.extend_from_slice(&2u32.to_le_bytes());
    p1005_g20c.extend_from_slice(&0u32.to_le_bytes());
    p1005_g20c.extend_from_slice(&3u32.to_le_bytes());

    // Gen 2.0c OP 0 6-word VAR_SET (immediate rhs_scope=-1 and var rhs_scope=0)
    let mut op0_imm = Vec::new();
    for w in [0i32, 803, 0, -1, 1, 0] {
        op0_imm.extend_from_slice(&w.to_le_bytes());
    }
    let mut op0_copy = Vec::new();
    for w in [0i32, 703, 0, 0, 704, 0] {
        op0_copy.extend_from_slice(&w.to_le_bytes());
    }

    // Gen 2.0c OP 1500 sub=24 (signed slot_or_all = -1)
    let mut l2d_24 = Vec::new();
    for w in [24i32, -1, 200, 220, 255, 0] {
        l2d_24.extend_from_slice(&w.to_le_bytes());
    }

    let b20c = build_synthetic_obj(
        "2012/01/12",
        &[
            (1005, &p1005_g20c),
            (0, &op0_imm),
            (0, &op0_copy),
            (1500, &l2d_24),
        ],
    );
    let s20c = ObjScript::parse(&b20c, EngineGeneration::Gen2_0c).unwrap();
    assert_eq!(
        s20c.instructions[0].operands,
        ObjOperands::HaganaiMapSelect {
            map_id: "12".into(),
            hide_flags: vec![0, 3],
        }
    );
    assert_eq!(
        s20c.instructions[1].operands,
        ObjOperands::VarAssign {
            scope: VarScope::Local,
            var_id: 803,
            op: AssignOp::Set,
            rhs_scope: None,
            value: 1,
        }
    );
    assert_eq!(
        s20c.instructions[2].operands,
        ObjOperands::VarAssign {
            scope: VarScope::Local,
            var_id: 703,
            op: AssignOp::Set,
            rhs_scope: Some(VarScope::Local),
            value: 704,
        }
    );
    assert!(s20c
        .disassemble(None)
        .contains("sub=24 slot=-1 rgb=(200,220,255)"));
}

#[test]
fn parses_all_17_haganai_opcodes() {
    let p_226: Vec<u8> = [0i32, 3, 2, 14, 15, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let p_227: Vec<u8> = [14i32, 15].into_iter().flat_map(i32::to_le_bytes).collect();
    let p_229: Vec<u8> = [245i32, 400, 0, 0, 0, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let p_1007: Vec<u8> = [0i32, 4].into_iter().flat_map(i32::to_le_bytes).collect();
    let p_1008: Vec<u8> = [1i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
    let p_1010: Vec<u8> = [0u32, 145, 0, 16959, 3, 95, 105, 115]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let p_1011: Vec<u8> = [0i32, 255, 12, 1, 0, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();

    let mut p_1012 = Vec::new();
    p_1012.extend_from_slice(&13996u32.to_le_bytes());
    p_1012.extend_from_slice(&3i32.to_le_bytes());
    p_1012.extend_from_slice(&encode_utf16_str(
        "≪RUBY≫隣人部≪RT COLOR=#FFFFFF≫りんじんぶ≪/RUBY≫",
    ));
    p_1012.extend_from_slice(&2u32.to_le_bytes()); // bubble_count
    p_1012.extend_from_slice(&340u32.to_le_bytes()); // pos_x
    p_1012.extend_from_slice(&200u32.to_le_bytes()); // pos_y
    p_1012.extend_from_slice(&0.6f32.to_bits().to_le_bytes()); // scale
    p_1012.extend_from_slice(&3320u32.to_le_bytes()); // duration_ms
    p_1012.extend_from_slice(&200u32.to_le_bytes()); // fade_ms
    p_1012.extend_from_slice(&0u32.to_le_bytes()); // bubble_slot
    p_1012.extend_from_slice(&1u32.to_le_bytes()); // bubble_style

    let mut p_1013 = Vec::new();
    for w in [2u32, 1, 0, 4] {
        p_1013.extend_from_slice(&w.to_le_bytes());
    }
    p_1013.extend_from_slice(&encode_utf16_str("それな"));

    let p_1014: Vec<u8> = [1u32, 22, 3, 45, 47, 49]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let p_1015: Vec<u8> = [4i32, 2, 0, 0, 0, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let p_1016: Vec<u8> = [0i32, -94, -31, 0, 0, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let p_1017: Vec<u8> = [2i32, 103].into_iter().flat_map(i32::to_le_bytes).collect();
    let p_1019: Vec<u8> = [0u32, 0.22f32.to_bits(), 0.22f32.to_bits(), 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let p_1026: Vec<u8> = [3i32, 140, 3320, 0, 0, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let p_1027: Vec<u8> = [3i32, 2, 3320, 0, 0, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let p_1901: Vec<u8> = [0i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();

    let blob = build_synthetic_obj(
        "2012/01/12",
        &[
            (226, &p_226),
            (227, &p_227),
            (229, &p_229),
            (1007, &p_1007),
            (1008, &p_1008),
            (1010, &p_1010),
            (1011, &p_1011),
            (1012, &p_1012),
            (1013, &p_1013),
            (1014, &p_1014),
            (1015, &p_1015),
            (1016, &p_1016),
            (1017, &p_1017),
            (1019, &p_1019),
            (1026, &p_1026),
            (1027, &p_1027),
            (1901, &p_1901),
        ],
    );

    let script = ObjScript::parse(&blob, EngineGeneration::Gen2_0c).unwrap();
    assert_eq!(script.instructions.len(), 17);
    assert!(matches!(
        script.instructions[5].operands,
        ObjOperands::HaganaiAaaResult {
            mode: 0,
            default_target: 145,
            voice_id: 16959,
            ref targets,
            ..
        } if targets == &[95, 105, 115]
    ));
    assert!(matches!(
        script.instructions[7].operands,
        ObjOperands::HaganaiAaaDialogue {
            voice_id: 13996,
            speaker_id: 3,
            ref parsed,
            scale,
            ..
        } if parsed.has_ruby() && (scale - 0.6).abs() < 1e-5
    ));
    assert!(matches!(
        script.instructions[8].operands,
        ObjOperands::HaganaiAaaChoice {
            option_idx: 2,
            flag0: 1,
            flag1: 0,
            target_char: 4,
            ref text,
        } if text == "それな"
    ));
    assert!(matches!(
        script.instructions[9].operands,
        ObjOperands::HaganaiAaaExprPreset {
            slot: 1,
            base_expr: 22,
            ref expr_ids,
        } if expr_ids == &[45, 47, 49]
    ));
    assert!(matches!(
        script.instructions[13].operands,
        ObjOperands::MixedWords { ref words }
            if (f32::from_bits(words[1]) - 0.22).abs() < 1e-5
    ));
}

#[test]
fn parses_gen11b_ookami_opcodes_and_lowers_actpedia() {
    let mut op100 = Vec::new();
    op100.extend_from_slice(&5i16.to_le_bytes()); // voice_id
    op100.extend_from_slice(&12i16.to_le_bytes()); // speaker_id
    op100.extend_from_slice(&encode_utf16_str("テスト《神人：かみびと》"));
    op100.extend_from_slice(&2u32.to_le_bytes()); // wait_flag = 2

    let mut op101 = Vec::new();
    op101.extend_from_slice(&2u32.to_le_bytes());
    op101.extend_from_slice(&3u32.to_le_bytes());
    op101.extend_from_slice(&encode_utf16_str("上へ"));
    op101.extend_from_slice(&4u32.to_le_bytes());
    op101.extend_from_slice(&encode_utf16_str("下へ"));

    let op102 = [0u8; 8];
    let layer: Vec<u8> = [1i32, 0, 255, 500, 0, 100]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let grp: Vec<u8> = [42i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
    let fx403: Vec<u8> = [1i32, 45, 0, 0, 0, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let mut op700 = encode_utf16_str("黄泉比良坂編");
    op700.extend_from_slice(&1u16.to_le_bytes()); // is_alt
    op700.extend_from_slice(&1u32.to_le_bytes()); // flag
    let op708 = [0u8; 8];
    let mut op709 = Vec::new();
    op709.extend_from_slice(&7u32.to_le_bytes());
    op709.extend_from_slice(&2u32.to_le_bytes());
    op709.extend_from_slice(&encode_utf16_str("登録完了"));

    let blob = build_synthetic_obj(
        "2009/06/01",
        &[
            (700, &op700),
            (708, &op708),
            (222, &grp),
            (207, &layer),
            (210, &layer),
            (217, &layer),
            (224, &grp),
            (403, &fx403),
            (100, &op100),
            (102, &op102),
            (101, &op101),
            (709, &op709),
        ],
    );

    let script = ObjScript::parse(&blob, EngineGeneration::Gen1_1b).unwrap();
    assert_eq!(script.instructions.len(), 12);
    assert!(matches!(
        script.instructions[0].operands,
        ObjOperands::SingleString { ref extra_u32, .. } if extra_u32 == &[1, 1]
    ));
    assert!(matches!(
        script.instructions[8].operands,
        ObjOperands::Dialogue {
            voice_id: 5,
            speaker_id: 12,
            auto_wait_ms: Some(2),
            ..
        }
    ));
    assert!(matches!(
        script.instructions[10].operands,
        ObjOperands::ChoiceMenu { ref options, .. } if options.len() == 2 && options[0].text == "上へ"
    ));
    assert!(matches!(
        script.instructions[11].operands,
        ObjOperands::ActpediaUnlock {
            ap_id: 7,
            update_level: 2,
            ref message
        } if message == "登録完了"
    ));
}

#[test]
fn parses_gen22_henneko_opcodes_footer_and_eval_expr() {
    let op0: Vec<u8> = [0i32, 310, 0, 2, 1, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let mut op1 = encode_utf16_str("(?L310==1&&?G9==0)||?L1>=10");
    op1.extend_from_slice(&2u32.to_le_bytes());
    op1.extend_from_slice(&(-1i32).to_le_bytes());
    op1.extend_from_slice(&5u32.to_le_bytes());

    let mut op100 = Vec::new();
    op100.extend_from_slice(&0u32.to_le_bytes());
    op100.extend_from_slice(&8714i32.to_le_bytes());
    op100.extend_from_slice(&0i32.to_le_bytes());
    op100.extend_from_slice(&encode_utf16_str("横寺「テスト」"));

    let mut op101 = Vec::new();
    op101.extend_from_slice(&2u32.to_le_bytes());
    op101.extend_from_slice(&10u32.to_le_bytes());
    op101.extend_from_slice(&encode_utf16_str("A"));
    op101.extend_from_slice(&0u32.to_le_bytes());
    op101.extend_from_slice(&11u32.to_le_bytes());
    op101.extend_from_slice(&encode_utf16_str("B"));
    op101.extend_from_slice(&0u32.to_le_bytes());

    let mut op1006 = Vec::new();
    op1006.extend_from_slice(&2u32.to_le_bytes());
    op1006.extend_from_slice(&(-1i32).to_le_bytes());
    op1006.extend_from_slice(&6000u32.to_le_bytes());
    op1006.extend_from_slice(&20u32.to_le_bytes());
    op1006.extend_from_slice(&(-1i32).to_le_bytes());
    op1006.extend_from_slice(&encode_utf16_str("選択なし"));
    op1006.extend_from_slice(&21u32.to_le_bytes());
    op1006.extend_from_slice(&0i32.to_le_bytes());
    op1006.extend_from_slice(&encode_utf16_str("見に行く"));

    let op1003: Vec<u8> = [2i32, 3, 0, 2, 6, 1, -1]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let op1004: Vec<u8> = [8i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
    let op1005: Vec<u8> = [276i32, 0, -1, 1, 8, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let op1009: Vec<u8> = [4i32, 5, 35, -10, 1, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let op1080: Vec<u8> = [7i32, 1, 2, 0, 0, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let op512: Vec<u8> = [255u16, 229, 178, 0]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();

    let records: &[(u16, &[u8])] = &[
        (0, &op0),
        (1, &op1),
        (100, &op100),
        (101, &op101),
        (1006, &op1006),
        (1003, &op1003),
        (1004, &op1004),
        (1005, &op1005),
        (1009, &op1009),
        (1080, &op1080),
        (512, &op512),
    ];
    let mut blob = build_synthetic_obj("2013/07/01", records);
    for line in 1u32..=(records.len() as u32) {
        blob.extend_from_slice(&line.to_le_bytes());
    }
    blob.extend_from_slice(&encode_utf16_str("A_K00_prologue.txt"));

    let script = ObjScript::parse(&blob, EngineGeneration::Gen2_2).unwrap();
    assert_eq!(script.source_lines.len(), records.len());
    assert_eq!(
        script.source_filename.as_deref(),
        Some("A_K00_prologue.txt")
    );
    assert!(matches!(
        script.instructions[2].operands,
        ObjOperands::Dialogue {
            voice_id: 8714,
            speaker_id: 0,
            ..
        }
    ));
    assert!(matches!(
        script.instructions[4].operands,
        ObjOperands::TimedChoice {
            timeout_ms: 6000,
            ref options,
            ..
        } if options.len() == 2 && options[1].2 == "見に行く"
    ));
    assert!(matches!(
        script.instructions[8].operands,
        ObjOperands::Manpu {
            manpu_id: 4,
            slot: 5,
            ox: 35,
            oy: -10,
            flag: 1
        }
    ));

    let mut state = crate::vm::VmState::default();
    state.local_vars.insert(310, 1);
    state.global_vars.insert(9, 0);
    assert!(eval_gen22_expr("(?L310==1&&?G9==0)||?L1>=10", &state));
    state.global_vars.insert(9, 1);
    assert!(!eval_gen22_expr("(?L310==1&&?G9==0)||?L1>=10", &state));
    state.local_vars.insert(1, 10);
    assert!(eval_gen22_expr("(?L310==1&&?G9==0)||?L1>=10", &state));
    assert!(eval_gen22_expr("?L1!=5 && !(?G9==0)", &state));
    assert!(!eval_gen22_expr("?L1<<bad", &state));
}

#[test]
fn parses_gen30_ps3_opcodes_footer_and_unaligned_fields() {
    let build_exact = |timestamp: &str, records: &[(u16, &[u8])], stem: &str| {
        let mut out = Vec::new();
        out.extend_from_slice(&(records.len() as u32).to_le_bytes());
        out.extend_from_slice(&48u32.to_le_bytes());
        for u in timestamp.encode_utf16() {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.resize(48, 0);
        for &(op, payload) in records {
            let rec_len = 6 + payload.len();
            out.extend_from_slice(&(rec_len as u32).to_le_bytes());
            out.extend_from_slice(&op.to_le_bytes());
            out.extend_from_slice(payload);
        }
        for line in 1u32..=(records.len() as u32) {
            out.extend_from_slice(&line.to_le_bytes());
        }
        out.extend_from_slice(&encode_utf16_str(stem));
        out
    };

    // OP 0 BitOr: L[10] |= 0x04
    let op0_bitor: Vec<u8> = [0i32, 10, 3, 2, 4, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    // OP 1 Gen22IfGuard
    let mut op1 = encode_utf16_str("?L10==4");
    op1.extend_from_slice(&2u32.to_le_bytes());
    op1.extend_from_slice(&(-1i32).to_le_bytes());
    op1.extend_from_slice(&3u32.to_le_bytes());
    // OP 100 dynamic speaker_expr
    let mut op100 = Vec::new();
    op100.extend_from_slice(&0i32.to_le_bytes());
    op100.extend_from_slice(&123i32.to_le_bytes());
    op100.extend_from_slice(&encode_utf16_str("?L182"));
    op100.extend_from_slice(&encode_utf16_str("《RUBY》兄《RT》あに《/RUBY》"));
    op100.extend_from_slice(&1u32.to_le_bytes());
    // OP 101 choice with 2 cond strings
    let mut op101 = Vec::new();
    op101.extend_from_slice(&1u32.to_le_bytes());
    op101.extend_from_slice(&10u32.to_le_bytes());
    op101.extend_from_slice(&encode_utf16_str("選ぶ"));
    op101.extend_from_slice(&2u32.to_le_bytes());
    op101.extend_from_slice(&encode_utf16_str("264)"));
    op101.extend_from_slice(&encode_utf16_str("?L10 >= 4"));
    // OP 203 BG image
    let mut op203 = 1i32.to_le_bytes().to_vec();
    op203.extend_from_slice(&encode_utf16_str("BG001"));
    for w in [0i32, 0, 255, 500, 100, 0] {
        op203.extend_from_slice(&w.to_le_bytes());
    }
    // OP 206 BG 3D offset
    let mut op206 = encode_utf16_str("BG001");
    op206.extend_from_slice(&2i32.to_le_bytes());
    for f in [1.0f32, -2.5, 3.0] {
        op206.extend_from_slice(&f.to_bits().to_le_bytes());
    }
    // OP 207 Fade rule
    let op207: Vec<u8> = [1i32, 12, 400, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    // OP 208 Event CG
    let mut op208 = 1i32.to_le_bytes().to_vec();
    op208.extend_from_slice(&encode_utf16_str("EV"));
    for w in [0i32, 55, 0, 300] {
        op208.extend_from_slice(&w.to_le_bytes());
    }
    // OP 508 unaligned i32 right after second utf16 (len 3 chars = 6 bytes => offset 4+6=10)
    let mut op508 = encode_utf16_str("?L1");
    op508.extend_from_slice(&encode_utf16_str("A"));
    op508.extend_from_slice(&77i32.to_le_bytes());
    // OP 600 unaligned i32 right after utf16 ("1" => 4 + 2 = 6 bytes)
    let mut op600 = encode_utf16_str("5");
    op600.extend_from_slice(&80i32.to_le_bytes());
    // OP 604 SE play
    let op604: Vec<u8> = [12i32, 2, 90, 1]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    // OP 706 movie .usm
    let mut op706 = encode_utf16_str("op.usm");
    op706.extend_from_slice(&1u32.to_le_bytes());
    // OP 718 table select
    let mut op718 = encode_utf16_str("?L20");
    op718.extend_from_slice(&encode_utf16_str("?L21"));
    op718.extend_from_slice(&3u32.to_le_bytes());
    for v in [10i32, 20, 30] {
        op718.extend_from_slice(&v.to_le_bytes());
    }
    // OP 1003 actor offset
    let mut op1003 = encode_utf16_str("kirino");
    op1003.extend_from_slice(&0.5f32.to_bits().to_le_bytes());
    // OP 1007 actor motion
    let mut op1007 = encode_utf16_str("kirino");
    op1007.extend_from_slice(&encode_utf16_str("m_idle"));
    // OP 1011 scene unlock
    let op1011 = encode_utf16_str("SC_001");
    // OP 1016 route select
    let op1016: Vec<u8> = [2i32, 0].into_iter().flat_map(i32::to_le_bytes).collect();
    // OP 1022 costume table
    let mut op1022 = encode_utf16_str("kirino");
    op1022.extend_from_slice(&encode_utf16_str("?L5"));
    op1022.extend_from_slice(&2u32.to_le_bytes());
    op1022.extend_from_slice(&encode_utf16_str("uniform"));
    op1022.extend_from_slice(&encode_utf16_str("casual"));
    // OP 1023 face expr
    let mut op1023 = encode_utf16_str("kirino");
    op1023.extend_from_slice(&encode_utf16_str("smile"));
    // OP 1705 camera
    let mut op1705 = 0i32.to_le_bytes().to_vec();
    for f in [1.0f32, 2.0, 3.0, 4.0, 5.0] {
        op1705.extend_from_slice(&f.to_bits().to_le_bytes());
    }
    // OP 2201 install UI
    let mut op2201 = encode_utf16_str("KINSTALL1");
    op2201.extend_from_slice(&1i32.to_le_bytes());
    let zero2 = [0u8; 8];

    let records: &[(u16, &[u8])] = &[
        (0, &op0_bitor),
        (1, &op1),
        (100, &op100),
        (101, &op101),
        (203, &op203),
        (206, &op206),
        (207, &op207),
        (208, &op208),
        (303, &zero2),
        (508, &op508),
        (600, &op600),
        (604, &op604),
        (706, &op706),
        (718, &op718),
        (1003, &op1003),
        (1007, &op1007),
        (1010, &zero2),
        (1011, &op1011),
        (1014, &zero2),
        (1016, &op1016),
        (1017, &zero2),
        (1022, &op1022),
        (1023, &op1023),
        (1031, &zero2),
        (1705, &op1705),
        (2201, &op2201),
    ];

    let blob = build_exact("2013/09/26 12:00:00", records, "PROLOGUE.txt");
    let script = ObjScript::parse(&blob, EngineGeneration::Gen3_0).unwrap();
    assert_eq!(script.instructions.len(), records.len());
    assert_eq!(script.source_lines.len(), records.len());
    assert_eq!(script.source_filename.as_deref(), Some("PROLOGUE.txt"));

    assert!(matches!(
        script.instructions[0].operands,
        ObjOperands::VarAssign {
            op: AssignOp::BitOr,
            value: 4,
            ..
        }
    ));
    assert!(matches!(
        script.instructions[2].operands,
        ObjOperands::Dialogue {
            voice_id: 123,
            speaker_id: -1,
            speaker_expr: Some(ref e),
            ref parsed,
            ..
        } if e == "?L182" && parsed.has_ruby()
    ));
    assert!(matches!(
        script.instructions[3].operands,
        ObjOperands::ChoiceMenu { ref options, .. }
            if options[0].conditions() == vec!["264)", "?L10 >= 4"]
    ));
    assert!(matches!(
        script.instructions[9].operands,
        ObjOperands::Gen3Portrait {
            opcode: 508,
            ref slot_expr,
            var_expr: Some(ref v),
            ref params,
            ..
        } if slot_expr == "A" && v == "?L1" && params == &[77]
    ));
    assert!(matches!(
        script.instructions[10].operands,
        ObjOperands::Gen3BgmPlay {
            ref track_expr,
            volume_pct: 80
        } if track_expr == "5"
    ));
    assert!(matches!(
        script.instructions[12].operands,
        ObjOperands::MovieCall {
            ref filename,
            skippable: true
        } if filename == "op.usm"
    ));
    assert!(matches!(
        script.instructions[13].operands,
        ObjOperands::Gen3TableSelect {
            ref out_var,
            ref idx_var,
            ref table
        } if out_var == "?L20" && idx_var == "?L21" && table == &[10, 20, 30]
    ));
    assert!(matches!(
        script.instructions[21].operands,
        ObjOperands::Gen3ActorCmd {
            opcode: 1022,
            ref labels,
            ..
        } if labels == &["uniform", "casual"]
    ));
    assert!(matches!(
        script.instructions[25].operands,
        ObjOperands::Gen3InstallUi {
            opcode: 2201,
            ref strings,
            ref ints
        } if strings == &["KINSTALL1"] && ints == &[1]
    ));
}
