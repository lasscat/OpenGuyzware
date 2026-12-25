use std::collections::{BTreeSet, HashMap};

use ogw_script::{build_synthetic_obj, HennekoFlowchartCsv, ObjScript, TmkMapData};
use ogw_vfs::EngineGeneration;

use super::{FlowchartGraph, FlowchartNodeKind};

fn utf16_prefixed(s: &str) -> Vec<u8> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut out = Vec::with_capacity(4 + units.len() * 2);
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

#[test]
fn extracts_toradora_op900_901_902_flowchart_graph() {
    let title1 = utf16_prefixed("プロローグ");
    let req1 = utf16_prefixed("RQ_BRN2_001");
    let node1 = utf16_prefixed("BRN2_001");
    let mut link12 = utf16_prefixed("BRN2_001");
    link12.extend_from_slice(&utf16_prefixed("NOD_002"));
    link12.extend_from_slice(&120u32.to_le_bytes());
    let jmp2 = 2u32.to_le_bytes();

    let obj1_raw = build_synthetic_obj(
        "2009/03/23 00:00:00",
        &[
            (700, &title1),
            (902, &req1),
            (901, &node1),
            (900, &link12),
            (703, &jmp2),
        ],
    );
    let obj1 = ObjScript::parse(&obj1_raw, EngineGeneration::Gen1_1).unwrap();

    let title2 = utf16_prefixed("帰宅");
    let req2 = utf16_prefixed("RQ_BRN2_001");
    let node2 = utf16_prefixed("NOD_002");
    let end_flag = 1i32.to_le_bytes();
    let obj2_raw = build_synthetic_obj(
        "2009/03/23 00:00:00",
        &[
            (700, &title2),
            (902, &req2),
            (901, &node2),
            (1005, &end_flag),
            (705, &[0; 4]),
        ],
    );
    let obj2 = ObjScript::parse(&obj2_raw, EngineGeneration::Gen1_1).unwrap();

    let graph = FlowchartGraph::extract_from_scripts(
        "ULJS-00186",
        EngineGeneration::Gen1_1,
        &[(1, "_0000ESS1".into(), obj1), (2, "_0001ESS2".into(), obj2)],
        &HashMap::new(),
    );
    assert_eq!(graph.nodes.len(), 2);
    assert_eq!(graph.nodes[0].id, "BRN2_001");
    assert_eq!(graph.nodes[0].kind, FlowchartNodeKind::Start);
    assert_eq!(graph.nodes[1].id, "NOD_002");
    assert_eq!(graph.nodes[1].kind, FlowchartNodeKind::Ending);
    assert_eq!(graph.edges.len(), 1);
    assert_eq!(graph.edges[0].from_id, "BRN2_001");
    assert_eq!(graph.edges[0].to_id, "NOD_002");
    assert_eq!(graph.edges[0].weight, 120);
    assert_eq!(graph.nodes[0].column, 0);
    assert_eq!(graph.nodes[1].column, 1);

    // Unlock tracking: Start node unlocked by default, NOD_002 locked until visited or unlock_all
    let mut visited = BTreeSet::new();
    assert!(graph.is_node_unlocked(&graph.nodes[0], &visited, false));
    assert!(!graph.is_node_unlocked(&graph.nodes[1], &visited, false));
    assert!(graph.is_node_unlocked(&graph.nodes[1], &visited, true));
    visited.insert("NOD_002".into());
    assert!(graph.is_node_unlocked(&graph.nodes[1], &visited, false));
}

#[test]
fn extracts_oreimo_op1800_and_envpsp_chapter_flowchart_graph() {
    let t1 = utf16_prefixed("俺の妹");
    let op1800_0 = [0i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
    let jmp2 = 2u32.to_le_bytes();
    let jmp3 = 3u32.to_le_bytes();
    let obj1 = ObjScript::parse(
        &build_synthetic_obj(
            "2012/01/01 00:00:00",
            &[(700, &t1), (1800, &op1800_0), (703, &jmp2), (703, &jmp3)],
        ),
        EngineGeneration::Gen2_1,
    )
    .unwrap();

    let op1800_1 = [1i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
    let obj2 = ObjScript::parse(
        &build_synthetic_obj("2012/01/01 00:00:00", &[(1800, &op1800_1), (705, &[0; 4])]),
        EngineGeneration::Gen2_1,
    )
    .unwrap();

    let t3 = utf16_prefixed("黒猫ルート");
    let op1800_2 = [2i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
    let obj3 = ObjScript::parse(
        &build_synthetic_obj(
            "2012/01/01 00:00:00",
            &[(700, &t3), (1800, &op1800_2), (705, &[0; 4])],
        ),
        EngineGeneration::Gen2_1,
    )
    .unwrap();

    let mut env_titles = HashMap::new();
    env_titles.insert("akyo_0010a".into(), "バーストする部屋".into());

    let graph = FlowchartGraph::extract_from_scripts(
        "NPJH-50568",
        EngineGeneration::Gen2_1,
        &[
            (1, "AKYO_0000A".into(), obj1),
            (2, "AKYO_0010A".into(), obj2),
            (3, "AKUR_0001A".into(), obj3),
        ],
        &env_titles,
    );
    assert_eq!(graph.nodes.len(), 3);
    assert_eq!(graph.nodes[0].id, "CH_000");
    assert_eq!(graph.nodes[1].title, "バーストする部屋");
    assert_eq!(graph.nodes[2].title, "黒猫ルート");
    assert_eq!(graph.edges.len(), 2);
    assert_eq!(graph.nodes[1].column, 1);
    assert_eq!(graph.nodes[2].column, 1);
    assert_ne!(graph.nodes[1].row, graph.nodes[2].row);
}

#[test]
fn extracts_milestone11_flowcharts_for_all_four_titles() {
    use ogw_script::{build_synthetic_obj, TmkMapEntry};

    // 1. Gen 1.1b (Ookami Kakushi) — skips StartPoint, links A_AA01A -> D_AA12A
    let utf16_s = |s: &str| {
        let u: Vec<u16> = s.encode_utf16().collect();
        let mut b = Vec::with_capacity(4 + u.len() * 2);
        b.extend_from_slice(&(u.len() as u32).to_le_bytes());
        for ch in u {
            b.extend_from_slice(&ch.to_le_bytes());
        }
        b
    };
    let mut t0 = utf16_s("始まりの朝");
    t0.extend_from_slice(&0u16.to_le_bytes());
    t0.extend_from_slice(&1u32.to_le_bytes());
    let a0 = ObjScript::parse(
        &build_synthetic_obj(
            "2009/05/01 00:00:00",
            &[(700, &t0), (703, &1u32.to_le_bytes())],
        ),
        EngineGeneration::Gen1_1b,
    )
    .unwrap();
    let d12 = ObjScript::parse(
        &build_synthetic_obj("2009/05/01 00:00:00", &[(705, &[0; 4])]),
        EngineGeneration::Gen1_1b,
    )
    .unwrap();
    let dbg = ObjScript::parse(
        &build_synthetic_obj("2009/05/01 00:00:00", &[(705, &[0; 4])]),
        EngineGeneration::Gen1_1b,
    )
    .unwrap();
    let ookami_g = FlowchartGraph::extract_from_ookami_scripts(
        "ULJM-05413",
        &[
            (0, "A_AA01A".into(), a0),
            (1, "D_AA12A".into(), d12),
            (2, "StartPoint".into(), dbg),
        ],
    );
    assert_eq!(ookami_g.nodes.len(), 2);
    assert_eq!(ookami_g.nodes[0].kind, FlowchartNodeKind::Start);
    assert_eq!(ookami_g.nodes[1].kind, FlowchartNodeKind::Ending);
    assert_eq!(ookami_g.edges.len(), 1);

    // 2. Gen 2.2 (Henneko) — sequential rows from flowchart_data_c00.csv
    let chart = HennekoFlowchartCsv {
        rows: vec![
            vec![
                "ON".into(),
                "A_K00_prologue.txt".into(),
                "宿命の始まり".into(),
            ],
            vec!["ON".into(), "A_K01_main.txt".into(), "変態王子".into()],
        ],
    };
    let hen_g = FlowchartGraph::extract_from_henneko_charts(
        "ULJM-06305",
        &[chart],
        &[(0, "A_K00_prologue".into()), (1, "A_K01_main".into())],
    );
    assert_eq!(hen_g.nodes.len(), 2);
    assert_eq!(hen_g.edges.len(), 1);
    assert_eq!(hen_g.nodes[0].kind, FlowchartNodeKind::Start);

    // 3. CpkAno (Anohana) — ANO00 start, ANO80 extra, ANO90 ending
    let ano_g = FlowchartGraph::extract_from_anohana_scripts(
        "ULJM-06115",
        &[
            (0, "ANO00_00_00_00".into(), vec!["ANO00_00_01_01".into()]),
            (
                1,
                "ANO00_00_01_01".into(),
                vec!["ANO80_00_00_01".into(), "ANO90_02_00_00".into()],
            ),
            (2, "ANO80_00_00_01".into(), vec![]),
            (3, "ANO90_02_00_00".into(), vec![]),
        ],
    );
    assert_eq!(ano_g.nodes.len(), 4);
    assert_eq!(ano_g.edges.len(), 3);
    assert_eq!(ano_g.nodes[0].kind, FlowchartNodeKind::Start);
    assert_eq!(ano_g.nodes[2].kind, FlowchartNodeKind::Extra);
    assert_eq!(ano_g.nodes[3].kind, FlowchartNodeKind::Ending);

    // 4. CpkSsb (Toaru Ensemble) — skips D1_0700_PAN debug entry
    let map_data = TmkMapData {
        entries: vec![
            TmkMapEntry {
                tag: 0x0f,
                ssb_name: "D1_0700_KMJ.ssb".into(),
                index: 0,
                hour: 700,
                flags: 0,
                title_sjis: "Day 1".into(),
                title_utf8: "1日目 朝".into(),
            },
            TmkMapEntry {
                tag: 0x0f,
                ssb_name: "D1_0700_PAN.ssb".into(),
                index: 147,
                hour: 700,
                flags: 0,
                title_sjis: "Debug".into(),
                title_utf8: "デバッグ".into(),
            },
            TmkMapEntry {
                tag: 0x0f,
                ssb_name: "D4_1100_KMJ.ssb".into(),
                index: 146,
                hour: 1100,
                flags: 0,
                title_sjis: "End".into(),
                title_utf8: "エピローグ".into(),
            },
        ],
    };
    let toaru_g = FlowchartGraph::extract_from_toaru_map(
        "NPJH-50700",
        Some(&map_data),
        &[
            (0, "D1_0700_KMJ".into()),
            (1, "D4_1100_KMJ".into()),
            (2, "D1_0700_PAN".into()),
        ],
    );
    assert_eq!(toaru_g.nodes.len(), 2);
    assert_eq!(toaru_g.edges.len(), 1);
    assert_eq!(toaru_g.nodes[0].kind, FlowchartNodeKind::Start);
    assert_eq!(toaru_g.nodes[1].kind, FlowchartNodeKind::Ending);
}
