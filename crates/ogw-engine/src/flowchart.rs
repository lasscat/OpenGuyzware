use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use ogw_script::{AnoOp, HennekoFlowchartCsv, ObjOperands, ObjScript, ObjV1Script, TmkMapData};
use ogw_vfs::EngineGeneration;
use serde::{Deserialize, Serialize};

use crate::scene::SceneHost;

/// Semantic node category in an extracted Guyzware scenario route flowchart.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum FlowchartNodeKind {
    Start,
    Chapter,
    Branch,
    Requirement,
    Ending,
    Extra,
}

/// Single jumpable node inside an extracted [`FlowchartGraph`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FlowchartNode {
    /// Stable node identifier (e.g. `BRN2_001` / `NOD_002` in Toradora, `CH_000` in Oreimo).
    pub id: String,
    /// Human-readable title (from `OP 700` `CHAPTER_TITLE`, `envpsp.dat`, or node tag).
    pub title: String,
    /// Target 0-based script ID for one-click jumping.
    pub script_id: usize,
    /// Script stem (e.g. `_0000ESS1`, `AKYO_0010A`).
    pub script_stem: String,
    /// Target instruction index inside `script_id` (0 for script start, or `OP 901`/`1800` index).
    pub insn_index: usize,
    /// Optional Toradora `OP 902` (`FLOW_REQ`) requirement tags associated with this node.
    #[serde(default)]
    pub requirements: Vec<String>,
    /// Optional Oreimo `OP 1800` (`OREIMO_SYS_MODE`) chapter index.
    #[serde(default)]
    pub oreimo_node_id: Option<i32>,
    /// Computed topological column (depth from entry root) for visual flowchart layout.
    pub column: usize,
    /// Computed row index within `column` for visual flowchart layout.
    pub row: usize,
    pub kind: FlowchartNodeKind,
}

/// Directed link between two nodes in a [`FlowchartGraph`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FlowchartEdge {
    pub from_id: String,
    pub to_id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub weight: u32,
}

/// Complete scenario route flowchart graph extracted from a mounted Guyzware disc:
/// - **Toradora! Portable! (Gen 1.1)**: extracts `OP 900` (`FLOW_LINK`), `OP 901` (`FLOW_NODE`),
///   `OP 902` (`FLOW_REQ`), `OP 700` (`CHAPTER_TITLE`), and `OP 703` (`JMP_SCRIPT`).
/// - **Oreimo Portable & Oreimo Tsuzuku (Gen 2.0 / 2.1)**: extracts `OP 1800` (`OREIMO_SYS_MODE`)
///   chapter nodes, `envpsp.dat` chapter title pairs, `OP 700` (`CHAPTER_TITLE`), and `OP 703`
///   (`JMP_SCRIPT`) route transitions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowchartGraph {
    pub disc_id: String,
    pub generation: EngineGeneration,
    pub nodes: Vec<FlowchartNode>,
    pub edges: Vec<FlowchartEdge>,
    pub max_column: usize,
    pub max_row: usize,
}

/// Parsed node record inside Gen 2.0c (*Haganai Portable*) `flowmap.dat/map.dat`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HaganaiFlowmapNode {
    pub index: usize,
    /// `0` = branch/choice point, `1` = scene, `3` = route connector/spacer, `4` = ending.
    pub kind: u8,
    pub grid_x: u16,
    pub grid_y: u8,
    pub cg_ids: Vec<u16>,
    pub keyword_ids: Vec<u16>,
    pub title: String,
    pub description: String,
    pub choices: Vec<String>,
    pub route_name: String,
}

/// Complete parsed Gen 2.0c (*Haganai Portable*) `main_resource.dat/main_resource_data.dat/flowmap.dat/map.dat`.
///
/// Verified 100% byte-exact (65,460 / 65,460 B, 442 nodes, 552 edges) against `ULJS-00459`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HaganaiFlowmap {
    pub nodes: Vec<HaganaiFlowmapNode>,
    pub edges: Vec<(u16, u16)>,
}

/// Parses raw Gen 2.0c `flowmap.dat/map.dat` bytes into [`HaganaiFlowmap`].
pub fn parse_haganai_flowmap_dat(data: &[u8]) -> Result<HaganaiFlowmap, String> {
    let mut pos = 0usize;
    let ru8 = |p: &mut usize| -> Result<u8, String> {
        let b = *data.get(*p).ok_or("unexpected EOF reading u8")?;
        *p += 1;
        Ok(b)
    };
    let ru16le = |p: &mut usize| -> Result<u16, String> {
        if p.saturating_add(2) > data.len() {
            return Err("unexpected EOF reading u16le".into());
        }
        let v = u16::from_le_bytes([data[*p], data[*p + 1]]);
        *p += 2;
        Ok(v)
    };
    let ru16be = |p: &mut usize| -> Result<u16, String> {
        if p.saturating_add(2) > data.len() {
            return Err("unexpected EOF reading u16be".into());
        }
        let v = u16::from_be_bytes([data[*p], data[*p + 1]]);
        *p += 2;
        Ok(v)
    };
    let ru32 = |p: &mut usize| -> Result<u32, String> {
        if p.saturating_add(4) > data.len() {
            return Err("unexpected EOF reading u32".into());
        }
        let v = u32::from_le_bytes([data[*p], data[*p + 1], data[*p + 2], data[*p + 3]]);
        *p += 4;
        Ok(v)
    };
    let rstr = |p: &mut usize| -> Result<String, String> {
        let n = ru32(p)? as usize;
        let byte_len = n.checked_mul(2).ok_or("UTF-16 string length overflow")?;
        if p.saturating_add(byte_len) > data.len() {
            return Err(format!(
                "UTF-16 string len {n} exceeds EOF at offset 0x{:x}",
                *p
            ));
        }
        let units: Vec<u16> = data[*p..*p + byte_len]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        *p += byte_len;
        Ok(String::from_utf16_lossy(&units))
    };

    // Header: (1, 1, 1, "header", 1, 1, "header", node_count)
    let _h0 = ru32(&mut pos)?;
    let _h1 = ru32(&mut pos)?;
    let _h2 = ru32(&mut pos)?;
    let _s0 = rstr(&mut pos)?;
    let _h3 = ru32(&mut pos)?;
    let _h4 = ru32(&mut pos)?;
    let _s1 = rstr(&mut pos)?;
    let node_count = ru32(&mut pos)? as usize;
    if node_count > 4096 {
        return Err(format!("implausible flowmap node_count {node_count}"));
    }

    let mut nodes = Vec::with_capacity(node_count);
    for index in 0..node_count {
        let kind = ru8(&mut pos)?;
        let grid_y = ru8(&mut pos)?;
        let grid_x = ru16be(&mut pos)?;
        let _flag = ru8(&mut pos)?;
        let n_cg = ru16le(&mut pos)? as usize;
        let mut cg_ids = Vec::with_capacity(n_cg);
        for _ in 0..n_cg {
            cg_ids.push(ru16le(&mut pos)?);
        }
        let n_kw = ru16le(&mut pos)? as usize;
        let mut keyword_ids = Vec::with_capacity(n_kw);
        for _ in 0..n_kw {
            keyword_ids.push(ru16le(&mut pos)?);
        }
        let title = rstr(&mut pos)?;
        let description = rstr(&mut pos)?;
        let o1 = rstr(&mut pos)?;
        let o2 = rstr(&mut pos)?;
        let o3 = rstr(&mut pos)?;
        let route_name = rstr(&mut pos)?;
        let choices: Vec<String> = [o1, o2, o3]
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect();
        nodes.push(HaganaiFlowmapNode {
            index,
            kind,
            grid_x,
            grid_y,
            cg_ids,
            keyword_ids,
            title,
            description,
            choices,
            route_name,
        });
    }

    let edge_count = ru32(&mut pos)? as usize;
    let mut edges = Vec::with_capacity(edge_count);
    for _ in 0..edge_count {
        let from = ru16le(&mut pos)?;
        let to = ru16le(&mut pos)?;
        edges.push((from, to));
    }
    Ok(HaganaiFlowmap { nodes, edges })
}

impl FlowchartGraph {
    /// Extracts the full scenario flowchart graph directly from a live [`SceneHost`].
    pub fn extract_from_host(host: &mut SceneHost) -> Self {
        let generation = host.generation();
        let disc_id = host.disc_id().to_string();
        let script_count = host.resolved_scripts().len();

        if generation == EngineGeneration::Gen1_0 {
            let mut v1_scripts: Vec<(usize, String, ObjV1Script)> =
                Vec::with_capacity(script_count);
            for sid in 0..script_count {
                let stem = host.resolved_scripts()[sid].stem.clone();
                if let Ok(v1) = host.parse_obj_v1_public(sid) {
                    v1_scripts.push((sid, stem, v1));
                }
            }
            return Self::extract_from_v1_scripts(&disc_id, &v1_scripts);
        }

        if generation == EngineGeneration::CpkAno {
            let mut ano_entries: Vec<(usize, String, Vec<String>)> =
                Vec::with_capacity(script_count);
            for sid in 0..script_count {
                let stem = host.resolved_scripts()[sid].stem.clone();
                let mut targets = Vec::new();
                if let Ok((ano, _)) = host.parse_ano_public(sid) {
                    for insn in &ano.instructions {
                        if let AnoOp::JumpScript {
                            chap_scene, sub, ..
                        } = &insn.op
                        {
                            let target_name = format!(
                                "ANO{:02}_{:02}_{:02}_{:02}",
                                (chap_scene >> 8) & 0xFF,
                                chap_scene & 0xFF,
                                (sub >> 8) & 0xFF,
                                sub & 0xFF
                            );
                            targets.push(target_name);
                        }
                    }
                }
                ano_entries.push((sid, stem, targets));
            }
            return Self::extract_from_anohana_scripts(&disc_id, &ano_entries);
        }

        if generation == EngineGeneration::CpkSsb {
            let map_data = host.tables().toaru_map_data.clone();
            let scripts: Vec<(usize, String)> = host
                .resolved_scripts()
                .iter()
                .map(|r| (r.script_id, r.stem.clone()))
                .collect();
            return Self::extract_from_toaru_map(&disc_id, map_data.as_ref(), &scripts);
        }

        if generation == EngineGeneration::Gen2_2 {
            let charts = host.tables().henneko_flowcharts.clone();
            if !charts.is_empty() {
                let scripts: Vec<(usize, String)> = host
                    .resolved_scripts()
                    .iter()
                    .map(|r| (r.script_id, r.stem.clone()))
                    .collect();
                return Self::extract_from_henneko_charts(&disc_id, &charts, &scripts);
            }
        }

        if generation == EngineGeneration::Gen3_0 {
            let scene_list = host.tables().gen3_scene_list.clone();
            let event_lists = host.tables().gen3_event_lists.clone();
            let scripts: Vec<(usize, String)> = host
                .resolved_scripts()
                .iter()
                .map(|r| (r.script_id, r.stem.clone()))
                .collect();
            return Self::extract_from_gen3_tables(
                &disc_id,
                scene_list.as_ref(),
                &event_lists,
                &scripts,
            );
        }

        let envpsp_titles = extract_envpsp_chapter_titles(host);
        let mut parsed_scripts: Vec<(usize, String, ObjScript)> = Vec::with_capacity(script_count);
        for sid in 0..script_count {
            let stem = host.resolved_scripts()[sid].stem.clone();
            if let Ok(obj) = host.parse_obj_public(sid) {
                parsed_scripts.push((sid, stem, obj));
            }
        }

        if generation == EngineGeneration::Gen1_1b {
            return Self::extract_from_ookami_scripts(&disc_id, &parsed_scripts);
        }

        if generation == EngineGeneration::Gen2_0c {
            if let Some(raw_map) = host.read_haganai_flowmap_dat() {
                if let Ok(flowmap) = parse_haganai_flowmap_dat(&raw_map) {
                    return Self::extract_from_haganai_flowmap(&disc_id, &flowmap, &parsed_scripts);
                }
            }
        }

        Self::extract_from_scripts(&disc_id, generation, &parsed_scripts, &envpsp_titles)
    }

    /// Builds the route flowchart for Gen 1.1b (*Ookami Kakushi*, `ULJM-05413`) from `A_`/`B_`/`C_`/`D_`
    /// story chapters (excluding debug `StartPoint`) and `OP 703` jump edges.
    pub fn extract_from_ookami_scripts(
        disc_id: &str,
        scripts: &[(usize, String, ObjScript)],
    ) -> Self {
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        let mut seen_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
        let mut valid_sids: BTreeSet<usize> = BTreeSet::new();

        for (sid, stem, obj) in scripts {
            if stem.eq_ignore_ascii_case("StartPoint") {
                continue;
            }
            valid_sids.insert(*sid);
            let title = find_first_chapter_title(obj).unwrap_or_else(|| stem.clone());
            let upper = stem.to_ascii_uppercase();
            let col = if upper.starts_with("A_") {
                0
            } else if upper.starts_with("B_") {
                1
            } else if upper.starts_with("C_") {
                2
            } else if upper.starts_with("D_") {
                3
            } else {
                4
            };
            let kind = if upper == "A_AA01A" {
                FlowchartNodeKind::Start
            } else if upper.starts_with("D_") && upper.ends_with("12A") {
                FlowchartNodeKind::Ending
            } else {
                FlowchartNodeKind::Chapter
            };
            nodes.push(FlowchartNode {
                id: format!("OOKAMI_{stem}"),
                title,
                script_id: *sid,
                script_stem: stem.clone(),
                insn_index: 0,
                requirements: Vec::new(),
                oreimo_node_id: None,
                column: col,
                row: 0,
                kind,
            });
        }

        let id_by_sid: HashMap<usize, String> =
            nodes.iter().map(|n| (n.script_id, n.id.clone())).collect();
        for (sid, _stem, obj) in scripts {
            if !valid_sids.contains(sid) {
                continue;
            }
            for insn in &obj.instructions {
                if insn.opcode == 703 {
                    if let ObjOperands::SingleU32(target) = insn.operands {
                        let tgt = target as usize;
                        if tgt != *sid
                            && valid_sids.contains(&tgt)
                            && seen_edges.insert((*sid, tgt))
                        {
                            edges.push(FlowchartEdge {
                                from_id: id_by_sid[sid].clone(),
                                to_id: id_by_sid[&tgt].clone(),
                                label: None,
                                weight: 1,
                            });
                        }
                    }
                }
            }
        }

        let mut graph = Self {
            disc_id: disc_id.to_string(),
            generation: EngineGeneration::Gen1_1b,
            nodes,
            edges,
            max_column: 0,
            max_row: 0,
        };
        compute_layered_layout(&mut graph);
        graph
    }

    /// Builds the route flowchart for Gen 2.2 (*Henneko*, `ULJM-06305`) from `flowchart_data_c00..c06.csv`.
    pub fn extract_from_henneko_charts(
        disc_id: &str,
        charts: &[HennekoFlowchartCsv],
        scripts: &[(usize, String)],
    ) -> Self {
        let sid_by_stem: HashMap<String, (usize, String)> = scripts
            .iter()
            .map(|(id, stem)| (stem.to_ascii_lowercase(), (*id, stem.clone())))
            .collect();
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        let mut max_column = 0usize;
        let mut max_row = 0usize;

        for (chart_idx, chart) in charts.iter().enumerate() {
            let mut prev_id: Option<String> = None;
            for (row_idx, cols) in chart.rows.iter().enumerate() {
                let id = format!("HEN_C{chart_idx:02}_{row_idx:03}");
                let title = cols
                    .iter()
                    .skip(1)
                    .find(|c| !c.is_empty() && c.parse::<i32>().is_err())
                    .cloned()
                    .unwrap_or_else(|| format!("Route {chart_idx} #{row_idx}"));
                let (script_id, script_stem) = cols
                    .iter()
                    .find_map(|c| {
                        let clean = c.trim_end_matches(".txt").to_ascii_lowercase();
                        sid_by_stem.get(&clean).cloned()
                    })
                    .unwrap_or_else(|| {
                        scripts
                            .first()
                            .cloned()
                            .unwrap_or((0, "A_K00_prologue".to_string()))
                    });
                let kind = if chart_idx == 0 && row_idx == 0 {
                    FlowchartNodeKind::Start
                } else {
                    FlowchartNodeKind::Chapter
                };
                max_column = max_column.max(chart_idx);
                max_row = max_row.max(row_idx);
                nodes.push(FlowchartNode {
                    id: id.clone(),
                    title,
                    script_id,
                    script_stem,
                    insn_index: 0,
                    requirements: Vec::new(),
                    oreimo_node_id: None,
                    column: chart_idx,
                    row: row_idx,
                    kind,
                });
                if let Some(prev) = prev_id.take() {
                    edges.push(FlowchartEdge {
                        from_id: prev,
                        to_id: id.clone(),
                        label: None,
                        weight: 1,
                    });
                }
                prev_id = Some(id);
            }
        }

        Self {
            disc_id: disc_id.to_string(),
            generation: EngineGeneration::Gen2_2,
            nodes,
            edges,
            max_column,
            max_row,
        }
    }

    /// Builds the route/scene flowchart for Gen 3.0 (*Oreimo Happy End*, `BLJS-10238`)
    /// from `FIRST.DAT/text.dat/scene_list.csv` (grouped by heroine/route) and `EventList_01..05.csv`.
    pub fn extract_from_gen3_tables(
        disc_id: &str,
        scene_list: Option<&ogw_script::SceneListCsv>,
        event_lists: &[ogw_script::EventListCsv],
        scripts: &[(usize, String)],
    ) -> Self {
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        let sid_by_stem: HashMap<String, usize> = scripts
            .iter()
            .map(|(sid, stem)| (stem.to_ascii_uppercase(), *sid))
            .collect();

        let mut route_col: BTreeMap<String, usize> = BTreeMap::new();
        let mut route_prev: HashMap<String, String> = HashMap::new();
        let mut route_rows: HashMap<String, usize> = HashMap::new();
        let mut max_column = 0usize;
        let mut max_row = 0usize;

        if let Some(list) = scene_list {
            for e in &list.entries {
                let stem = e
                    .script_filename
                    .rsplit('/')
                    .next()
                    .unwrap_or(&e.script_filename)
                    .trim_end_matches(".obj")
                    .trim_end_matches(".dat")
                    .trim_end_matches(".OBJ")
                    .trim_end_matches(".DAT")
                    .to_string();
                let script_id = sid_by_stem
                    .get(&stem.to_ascii_uppercase())
                    .copied()
                    .unwrap_or(0);
                let route_key = if e.chara_label.trim().is_empty() {
                    "COMMON".to_string()
                } else {
                    e.chara_label.trim().to_ascii_uppercase()
                };
                let next_col = route_col.len();
                let column = *route_col.entry(route_key.clone()).or_insert(next_col);
                let row = *route_rows.entry(route_key.clone()).or_insert(0);
                route_rows.insert(route_key.clone(), row + 1);
                max_column = max_column.max(column);
                max_row = max_row.max(row);

                let id = format!("G3_{}", e.scene_id.trim());
                let kind = if e.index == 0 && nodes.is_empty() {
                    FlowchartNodeKind::Start
                } else if e.type_flag == 2 || stem.to_ascii_uppercase().contains("END") {
                    FlowchartNodeKind::Ending
                } else if e.type_flag == 1 {
                    FlowchartNodeKind::Branch
                } else {
                    FlowchartNodeKind::Chapter
                };
                let title = if !e.title.trim().is_empty() {
                    e.title.trim().to_string()
                } else if !e.date_str.trim().is_empty() {
                    format!("{} ({})", e.date_str.trim(), stem)
                } else {
                    stem.clone()
                };
                nodes.push(FlowchartNode {
                    id: id.clone(),
                    title,
                    script_id,
                    script_stem: stem,
                    insn_index: 0,
                    requirements: Vec::new(),
                    oreimo_node_id: None,
                    column,
                    row,
                    kind,
                });
                if let Some(prev) = route_prev.insert(route_key, id.clone()) {
                    edges.push(FlowchartEdge {
                        from_id: prev,
                        to_id: id,
                        label: None,
                        weight: 1,
                    });
                }
            }
        }

        // Supplement any enabled EventList entries not already represented in `scene_list.csv`.
        let mut seen_stems: BTreeSet<String> = nodes
            .iter()
            .map(|n| n.script_stem.to_ascii_uppercase())
            .collect();
        for (list_idx, ev_list) in event_lists.iter().enumerate() {
            let route_key = format!("EVENT_{:02}", list_idx + 1);
            let next_col = route_col.len();
            let column = *route_col.entry(route_key.clone()).or_insert(next_col);
            for (ei, e) in ev_list.entries.iter().enumerate() {
                if !e.enabled {
                    continue;
                }
                let up = e.script_stem.to_ascii_uppercase();
                if seen_stems.contains(&up) {
                    continue;
                }
                let Some(&script_id) = sid_by_stem.get(&up) else {
                    continue;
                };
                seen_stems.insert(up);
                let row = *route_rows.entry(route_key.clone()).or_insert(0);
                route_rows.insert(route_key.clone(), row + 1);
                max_column = max_column.max(column);
                max_row = max_row.max(row);
                let id = format!("G3EV_{:02}_{ei:03}", list_idx + 1);
                nodes.push(FlowchartNode {
                    id: id.clone(),
                    title: format!("{:02}/{:02} {}", e.month, e.day, e.script_stem),
                    script_id,
                    script_stem: e.script_stem.clone(),
                    insn_index: 0,
                    requirements: Vec::new(),
                    oreimo_node_id: None,
                    column,
                    row,
                    kind: FlowchartNodeKind::Extra,
                });
                if let Some(prev) = route_prev.insert(route_key.clone(), id.clone()) {
                    edges.push(FlowchartEdge {
                        from_id: prev,
                        to_id: id,
                        label: None,
                        weight: 1,
                    });
                }
            }
        }

        Self {
            disc_id: disc_id.to_string(),
            generation: EngineGeneration::Gen3_0,
            nodes,
            edges,
            max_column,
            max_row,
        }
    }

    /// Builds the route flowchart for `CpkAno` (*Anohana*, `ULJM-06115`) from `ANO00_*`, `ANO80_*`,
    /// and `ANO90_*` script stems and `0x00F6` jump edges.
    pub fn extract_from_anohana_scripts(
        disc_id: &str,
        scripts: &[(usize, String, Vec<String>)],
    ) -> Self {
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        let mut id_by_stem: HashMap<String, String> = HashMap::new();
        let mut seen_edges: BTreeSet<(String, String)> = BTreeSet::new();

        for (sid, stem, _) in scripts {
            let upper = stem.to_ascii_uppercase();
            let id = format!("ANO_{upper}");
            let kind = if upper == "ANO00_00_00_00" {
                FlowchartNodeKind::Start
            } else if upper.starts_with("ANO90_") {
                FlowchartNodeKind::Ending
            } else if upper.starts_with("ANO80_") {
                FlowchartNodeKind::Extra
            } else {
                FlowchartNodeKind::Chapter
            };
            id_by_stem.insert(upper, id.clone());
            nodes.push(FlowchartNode {
                id,
                title: stem.clone(),
                script_id: *sid,
                script_stem: stem.clone(),
                insn_index: 0,
                requirements: Vec::new(),
                oreimo_node_id: None,
                column: 0,
                row: 0,
                kind,
            });
        }

        for (_sid, stem, targets) in scripts {
            let from_key = stem.to_ascii_uppercase();
            let Some(from_id) = id_by_stem.get(&from_key) else {
                continue;
            };
            for tgt in targets {
                let tgt_key = tgt.to_ascii_uppercase();
                if let Some(to_id) = id_by_stem.get(&tgt_key) {
                    if from_id != to_id && seen_edges.insert((from_id.clone(), to_id.clone())) {
                        edges.push(FlowchartEdge {
                            from_id: from_id.clone(),
                            to_id: to_id.clone(),
                            label: None,
                            weight: 1,
                        });
                    }
                }
            }
        }

        let mut graph = Self {
            disc_id: disc_id.to_string(),
            generation: EngineGeneration::CpkAno,
            nodes,
            edges,
            max_column: 0,
            max_row: 0,
        };
        compute_layered_layout(&mut graph);
        graph
    }

    /// Builds the route flowchart for `CpkSsb` (*Toaru Ensemble*, `NPJH-50700`) directly from
    /// `MapData.dat` (`TMK\0`, excluding debug node `D1_0700_PAN.ssb`).
    pub fn extract_from_toaru_map(
        disc_id: &str,
        map_data: Option<&TmkMapData>,
        scripts: &[(usize, String)],
    ) -> Self {
        let sid_by_stem: HashMap<String, (usize, String)> = scripts
            .iter()
            .map(|(id, stem)| (stem.to_ascii_uppercase(), (*id, stem.clone())))
            .collect();
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        let mut col_rows: BTreeMap<usize, usize> = BTreeMap::new();
        let mut max_column = 0usize;
        let mut max_row = 0usize;
        let mut prev_id: Option<String> = None;

        if let Some(map) = map_data {
            for (idx, entry) in map.entries.iter().enumerate() {
                let stem = entry
                    .ssb_name
                    .strip_suffix(".ssb")
                    .or_else(|| entry.ssb_name.strip_suffix(".SSB"))
                    .unwrap_or(&entry.ssb_name);
                if stem.eq_ignore_ascii_case("D1_0700_PAN") {
                    continue;
                }
                let (script_id, script_stem) = sid_by_stem
                    .get(&stem.to_ascii_uppercase())
                    .cloned()
                    .unwrap_or((idx, stem.to_string()));
                let col = if stem.starts_with("D1_") {
                    0
                } else if stem.starts_with("D2_") {
                    1
                } else if stem.starts_with("D3_") {
                    2
                } else {
                    3
                };
                let row = *col_rows.get(&col).unwrap_or(&0);
                col_rows.insert(col, row + 1);
                max_column = max_column.max(col);
                max_row = max_row.max(row);
                let id = format!("TOARU_{stem}");
                let title = if !entry.title_utf8.trim().is_empty() {
                    entry.title_utf8.trim().to_string()
                } else if !entry.title_sjis.trim().is_empty() {
                    entry.title_sjis.trim().to_string()
                } else {
                    stem.to_string()
                };
                let kind = if nodes.is_empty() {
                    FlowchartNodeKind::Start
                } else if stem.starts_with("D4_") {
                    FlowchartNodeKind::Ending
                } else {
                    FlowchartNodeKind::Chapter
                };
                nodes.push(FlowchartNode {
                    id: id.clone(),
                    title,
                    script_id,
                    script_stem,
                    insn_index: 0,
                    requirements: Vec::new(),
                    oreimo_node_id: None,
                    column: col,
                    row,
                    kind,
                });
                if let Some(prev) = prev_id.take() {
                    edges.push(FlowchartEdge {
                        from_id: prev,
                        to_id: id.clone(),
                        label: None,
                        weight: 1,
                    });
                }
                prev_id = Some(id);
            }
        }

        Self {
            disc_id: disc_id.to_string(),
            generation: EngineGeneration::CpkSsb,
            nodes,
            edges,
            max_column,
            max_row,
        }
    }

    /// Builds the full Gen 2.0c (*Haganai Portable*) flowchart from parsed `flowmap.dat/map.dat`
    /// joined with `OP 1800` node references across the scenario scripts.
    pub fn extract_from_haganai_flowmap(
        disc_id: &str,
        flowmap: &HaganaiFlowmap,
        scripts: &[(usize, String, ObjScript)],
    ) -> Self {
        let mut node_to_script: HashMap<u32, (usize, String, usize)> = HashMap::new();
        for (sid, stem, obj) in scripts {
            for insn in &obj.instructions {
                if insn.opcode == 1800 {
                    if let ObjOperands::FixedI32(vals) = &insn.operands {
                        if let Some(&nid) = vals.first() {
                            if nid >= 0 {
                                node_to_script
                                    .entry(nid as u32)
                                    .or_insert_with(|| (*sid, stem.clone(), insn.index));
                            }
                        }
                    }
                }
            }
        }

        let mut max_column = 0usize;
        let mut max_row = 0usize;
        let mut nodes = Vec::with_capacity(flowmap.nodes.len());
        for fn_node in &flowmap.nodes {
            let (script_id, script_stem, insn_index) = node_to_script
                .get(&(fn_node.index as u32))
                .cloned()
                .unwrap_or_else(|| (1, "_0011ess0".to_string(), 0));
            let col = usize::from(fn_node.grid_x);
            let row = usize::from(fn_node.grid_y);
            max_column = max_column.max(col);
            max_row = max_row.max(row);
            let kind = match fn_node.kind {
                0 => FlowchartNodeKind::Branch,
                4 => FlowchartNodeKind::Ending,
                3 => FlowchartNodeKind::Extra,
                _ if fn_node.index == 0 => FlowchartNodeKind::Start,
                _ => FlowchartNodeKind::Chapter,
            };
            let title = if !fn_node.title.trim().is_empty() {
                fn_node.title.trim().to_string()
            } else if !fn_node.route_name.trim().is_empty() && fn_node.route_name != "0" {
                format!("{} #{}", fn_node.route_name.trim(), fn_node.index)
            } else {
                format!("Node #{:03}", fn_node.index)
            };
            let mut requirements = Vec::new();
            if !fn_node.route_name.trim().is_empty() && fn_node.route_name != "0" {
                requirements.push(fn_node.route_name.trim().to_string());
            }
            for &kw in &fn_node.keyword_ids {
                requirements.push(format!("KW#{kw}"));
            }
            nodes.push(FlowchartNode {
                id: format!("HAGANAI_NODE_{:03}", fn_node.index),
                title,
                script_id,
                script_stem,
                insn_index,
                requirements,
                oreimo_node_id: Some(fn_node.index as i32),
                column: col,
                row,
                kind,
            });
        }

        let edges: Vec<FlowchartEdge> = flowmap
            .edges
            .iter()
            .filter_map(|&(from, to)| {
                if usize::from(from) < flowmap.nodes.len() && usize::from(to) < flowmap.nodes.len()
                {
                    Some(FlowchartEdge {
                        from_id: format!("HAGANAI_NODE_{from:03}"),
                        to_id: format!("HAGANAI_NODE_{to:03}"),
                        label: None,
                        weight: 1,
                    })
                } else {
                    None
                }
            })
            .collect();

        Self {
            disc_id: disc_id.to_string(),
            generation: EngineGeneration::Gen2_0c,
            nodes,
            edges,
            max_column,
            max_row,
        }
    }

    /// Pure deterministic extractor for Gen 1.0 (*Suzumiya Haruhi no Yakusoku*) `OBJ\0` scripts:
    /// extracts entry (`s_0000ess0`), chapter titles (`0x75`), S.O.S. hubs (`0x20`), map hubs (`0x21`),
    /// endings (`0x7c`), and inter-script `0x18 JMP_SCRIPT` transitions.
    pub fn extract_from_v1_scripts(
        disc_id: &str,
        scripts: &[(usize, String, ObjV1Script)],
    ) -> Self {
        let mut stem_to_sid: HashMap<String, usize> = HashMap::new();
        for (sid, stem, _) in scripts {
            stem_to_sid.insert(stem.to_ascii_lowercase(), *sid);
        }

        let mut nodes = Vec::new();
        let mut node_id_by_sid: HashMap<usize, String> = HashMap::new();
        let mut raw_jumps: Vec<(usize, usize)> = Vec::new();

        for (sid, stem, v1) in scripts {
            let mut chapter_title: Option<String> = None;
            let mut has_sos = false;
            let mut has_map = false;
            let mut has_ending = false;
            let mut has_choice = false;
            let mut outgoing: Vec<usize> = Vec::new();

            for insn in &v1.instructions {
                match insn.opcode {
                    0x75 => {
                        if chapter_title.is_none() {
                            if let Some(ref t) = insn.text {
                                if !t.trim().is_empty() {
                                    chapter_title = Some(t.trim().to_string());
                                }
                            }
                        }
                    }
                    0x20 => has_sos = true,
                    0x21 => has_map = true,
                    0x7c => has_ending = true,
                    0x1c => has_choice = true,
                    0x18 => {
                        if let Some(ref tgt_name) = insn.text {
                            let clean = tgt_name
                                .trim()
                                .strip_suffix(".dat")
                                .or_else(|| tgt_name.trim().strip_suffix(".DAT"))
                                .unwrap_or(tgt_name.trim())
                                .to_ascii_lowercase();
                            if let Some(&tgt_sid) = stem_to_sid.get(&clean) {
                                if tgt_sid != *sid && !outgoing.contains(&tgt_sid) {
                                    outgoing.push(tgt_sid);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }

            let is_start = stem.eq_ignore_ascii_case("s_0000ess0");
            let is_key_node = is_start
                || chapter_title.is_some()
                || has_sos
                || has_map
                || has_ending
                || outgoing.len() > 1;
            if is_key_node {
                let id = format!("YAKU_{stem}");
                let title = chapter_title.unwrap_or_else(|| {
                    if has_sos {
                        format!("S.O.S. [{stem}]")
                    } else if has_map {
                        format!("Festival Map [{stem}]")
                    } else if has_ending {
                        format!("Ending [{stem}]")
                    } else {
                        stem.clone()
                    }
                });
                let kind = if is_start {
                    FlowchartNodeKind::Start
                } else if has_ending {
                    FlowchartNodeKind::Ending
                } else if has_sos || has_map || has_choice || outgoing.len() > 1 {
                    FlowchartNodeKind::Branch
                } else {
                    FlowchartNodeKind::Chapter
                };
                node_id_by_sid.insert(*sid, id.clone());
                nodes.push(FlowchartNode {
                    id,
                    title,
                    script_id: *sid,
                    script_stem: stem.clone(),
                    insn_index: 0,
                    requirements: Vec::new(),
                    oreimo_node_id: None,
                    column: 0,
                    row: 0,
                    kind,
                });
            }

            for tgt in outgoing {
                raw_jumps.push((*sid, tgt));
            }
        }

        // Collapse bridge scripts up to 4 hops so key story/S.O.S./map/ending nodes connect cleanly
        let mut adj: HashMap<usize, Vec<usize>> = HashMap::new();
        for &(u, v) in &raw_jumps {
            adj.entry(u).or_default().push(v);
        }
        let mut edge_set: BTreeSet<(String, String)> = BTreeSet::new();
        let mut edges = Vec::new();
        for (&src_sid, src_id) in &node_id_by_sid {
            let mut q: VecDeque<(usize, usize)> = VecDeque::new();
            let mut seen: BTreeSet<usize> = BTreeSet::new();
            if let Some(nexts) = adj.get(&src_sid) {
                for &n in nexts {
                    if seen.insert(n) {
                        q.push_back((n, 1));
                    }
                }
            }
            while let Some((cur, depth)) = q.pop_front() {
                if let Some(dst_id) = node_id_by_sid.get(&cur) {
                    if src_id != dst_id && edge_set.insert((src_id.clone(), dst_id.clone())) {
                        edges.push(FlowchartEdge {
                            from_id: src_id.clone(),
                            to_id: dst_id.clone(),
                            label: None,
                            weight: 0,
                        });
                    }
                } else if depth < 4 {
                    if let Some(nexts) = adj.get(&cur) {
                        for &n in nexts {
                            if seen.insert(n) {
                                q.push_back((n, depth + 1));
                            }
                        }
                    }
                }
            }
        }

        // Put the Start node first so layout roots on `s_0000ess0`
        if let Some(pos) = nodes
            .iter()
            .position(|n| n.kind == FlowchartNodeKind::Start)
        {
            if pos > 0 {
                let start = nodes.remove(pos);
                nodes.insert(0, start);
            }
        } else if let Some(first) = nodes.first_mut() {
            first.kind = FlowchartNodeKind::Start;
        }

        let mut graph = FlowchartGraph {
            disc_id: disc_id.to_string(),
            generation: EngineGeneration::Gen1_0,
            nodes,
            edges,
            max_column: 0,
            max_row: 0,
        };
        compute_layered_layout(&mut graph);
        graph
    }

    /// Pure deterministic extractor operating over parsed `.obj` scripts + optional `envpsp.dat`
    /// `(script_stem_lowercase -> title)` hints. Easily unit-testable with synthetic scripts!
    pub fn extract_from_scripts(
        disc_id: &str,
        generation: EngineGeneration,
        scripts: &[(usize, String, ObjScript)],
        envpsp_titles: &HashMap<String, String>,
    ) -> Self {
        let has_toradora_flow_ops = scripts.iter().any(|(_, _, obj)| {
            obj.instructions
                .iter()
                .any(|i| matches!(i.opcode, 900..=902))
        });

        let mut graph = if generation == EngineGeneration::Gen2_0b {
            extract_tsuisou_timeline_flowchart(disc_id, generation, scripts)
        } else if has_toradora_flow_ops || generation == EngineGeneration::Gen1_1 {
            extract_toradora_flowchart(disc_id, generation, scripts)
        } else {
            extract_oreimo_flowchart(disc_id, generation, scripts, envpsp_titles)
        };

        // Fallback when a tiny synthetic disc has neither OP 900-902 nor OP 1800: emit one node per script.
        if graph.nodes.is_empty() {
            for (sid, stem, obj) in scripts {
                let title = find_first_chapter_title(obj).unwrap_or_else(|| stem.clone());
                graph.nodes.push(FlowchartNode {
                    id: format!("SCRIPT_{sid:03}"),
                    title,
                    script_id: *sid,
                    script_stem: stem.clone(),
                    insn_index: 0,
                    requirements: Vec::new(),
                    oreimo_node_id: None,
                    column: *sid,
                    row: 0,
                    kind: if *sid <= 1 {
                        FlowchartNodeKind::Start
                    } else {
                        FlowchartNodeKind::Chapter
                    },
                });
            }
        }

        compute_layered_layout(&mut graph);
        graph
    }

    /// Returns `true` if `node` is unlocked (always true for start/root nodes, visited nodes in
    /// `visited_nodes`, or when `unlock_all` is enabled).
    pub fn is_node_unlocked(
        &self,
        node: &FlowchartNode,
        visited_nodes: &BTreeSet<String>,
        unlock_all: bool,
    ) -> bool {
        if unlock_all || node.kind == FlowchartNodeKind::Start {
            return true;
        }
        if self.nodes.first().is_some_and(|first| first.id == node.id) {
            return true;
        }
        visited_nodes.contains(&node.id)
            || visited_nodes.contains(&format!("SCRIPT_{:03}", node.script_id))
            || node
                .oreimo_node_id
                .is_some_and(|oid| visited_nodes.contains(&format!("CH_{oid:03}")))
    }

    /// Finds a node index by stable ID.
    pub fn find_node_index(&self, id: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.id == id)
    }

    /// Counts how many nodes are currently visited/unlocked (excluding `unlock_all`).
    pub fn visited_count(&self, visited_nodes: &BTreeSet<String>) -> usize {
        self.nodes
            .iter()
            .filter(|n| self.is_node_unlocked(n, visited_nodes, false))
            .count()
    }
}

/// Scans `envpsp.dat` `ui_strings` for Gen 2.1 `(script_name.txt, chapter_title)` pairs.
fn extract_envpsp_chapter_titles(host: &SceneHost) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(ref envpsp) = host.tables().envpsp else {
        return map;
    };
    let strings = &envpsp.ui_strings;
    for i in 0..strings.len() {
        let cur = strings[i].trim();
        if let Some(stem) = cur
            .strip_suffix(".txt")
            .or_else(|| cur.strip_suffix(".TXT"))
        {
            if let Some(next) = strings.get(i + 1) {
                let next_t = next.trim();
                if !next_t.is_empty()
                    && !next_t.ends_with(".txt")
                    && !next_t.ends_with(".TXT")
                    && !next_t.starts_with("-----")
                {
                    let key = stem.to_ascii_lowercase();
                    map.entry(key).or_insert_with(|| next_t.to_string());
                    map.entry(stem.trim_start_matches('_').to_ascii_lowercase())
                        .or_insert_with(|| next_t.to_string());
                }
            }
        }
    }
    map
}

fn find_first_chapter_title(obj: &ObjScript) -> Option<String> {
    for insn in &obj.instructions {
        if insn.opcode == 700 {
            if let ObjOperands::SingleString { ref text, .. } = insn.operands {
                let t = text.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    None
}

fn is_debug_startpoint_stem(stem: &str) -> bool {
    let up = stem.to_ascii_uppercase();
    matches!(up.as_str(), "STARTPOINT" | "AASTARTPOINT" | "_AASTARTPOINT")
}

/// Extracts Toradora! Portable! route flowchart from `OP 900` (`FLOW_LINK`), `OP 901` (`FLOW_NODE`),
/// `OP 902` (`FLOW_REQ`), `OP 700` (`CHAPTER_TITLE`), and `OP 703` (`JMP_SCRIPT`).
fn extract_toradora_flowchart(
    disc_id: &str,
    generation: EngineGeneration,
    scripts: &[(usize, String, ObjScript)],
) -> FlowchartGraph {
    let mut nodes_by_id: BTreeMap<String, FlowchartNode> = BTreeMap::new();
    let mut node_order: Vec<String> = Vec::new();
    let mut primary_node_by_script: HashMap<usize, String> = HashMap::new();
    let mut last_node_by_script: HashMap<usize, String> = HashMap::new();
    let mut raw_flow_links: Vec<(String, String, u32)> = Vec::new();
    let mut script_jumps: Vec<(usize, usize)> = Vec::new();

    for (sid, stem, obj) in scripts {
        if is_debug_startpoint_stem(stem) {
            continue;
        }
        let chapter_title = find_first_chapter_title(obj);
        let mut pending_reqs: Vec<String> = Vec::new();
        let mut prev_node_in_script: Option<String> = None;
        let mut has_ending_flag = false;

        for insn in &obj.instructions {
            match (insn.opcode, &insn.operands) {
                (902, ObjOperands::SingleString { text, .. }) => {
                    let req = text.trim();
                    if !req.is_empty() && !pending_reqs.contains(&req.to_string()) {
                        pending_reqs.push(req.to_string());
                    }
                }
                (901, ObjOperands::SingleString { text, .. }) => {
                    let node_id = text.trim().to_string();
                    if node_id.is_empty() {
                        continue;
                    }
                    let kind = classify_toradora_node(&node_id, *sid, has_ending_flag);
                    let display_title = match chapter_title {
                        Some(ref ch) if !ch.is_empty() => format!("{ch} ({node_id})"),
                        _ => format!("{stem} ({node_id})"),
                    };
                    if let Some(existing) = nodes_by_id.get_mut(&node_id) {
                        for r in pending_reqs.drain(..) {
                            if !existing.requirements.contains(&r) {
                                existing.requirements.push(r);
                            }
                        }
                    } else {
                        node_order.push(node_id.clone());
                        nodes_by_id.insert(
                            node_id.clone(),
                            FlowchartNode {
                                id: node_id.clone(),
                                title: display_title,
                                script_id: *sid,
                                script_stem: stem.clone(),
                                insn_index: insn.index,
                                requirements: std::mem::take(&mut pending_reqs),
                                oreimo_node_id: None,
                                column: 0,
                                row: 0,
                                kind,
                            },
                        );
                    }
                    primary_node_by_script
                        .entry(*sid)
                        .or_insert_with(|| node_id.clone());
                    if let Some(ref prev) = prev_node_in_script {
                        if prev != &node_id {
                            raw_flow_links.push((prev.clone(), node_id.clone(), 0));
                        }
                    }
                    prev_node_in_script = Some(node_id.clone());
                    last_node_by_script.insert(*sid, node_id);
                }
                (
                    900,
                    ObjOperands::DualStringTag {
                        first,
                        second,
                        extra,
                    },
                ) => {
                    let a = first.trim().to_string();
                    let b = second.trim().to_string();
                    if !a.is_empty() && !b.is_empty() {
                        raw_flow_links.push((a, b, *extra));
                    }
                }
                (703, ObjOperands::SingleU32(target_sid)) => {
                    let tgt = *target_sid as usize;
                    if tgt != *sid {
                        script_jumps.push((*sid, tgt));
                    }
                }
                (1005, ObjOperands::FixedI32(vals)) if vals.first().copied().unwrap_or(0) > 0 => {
                    has_ending_flag = true;
                    if let Some(last_id) = last_node_by_script.get(sid) {
                        if let Some(n) = nodes_by_id.get_mut(last_id) {
                            n.kind = FlowchartNodeKind::Ending;
                        }
                    }
                }
                _ => {}
            }
        }

        // If a script had a meaningful chapter title (excluding generic map hub duplicates)
        // and no OP 901 node, add a script-level chapter node so jumps stay connected.
        if !primary_node_by_script.contains_key(sid) {
            if let Some(ch) = chapter_title {
                let node_id = format!("SCRIPT_{sid:03}");
                node_order.push(node_id.clone());
                nodes_by_id.insert(
                    node_id.clone(),
                    FlowchartNode {
                        id: node_id.clone(),
                        title: format!("{ch} [{stem}]"),
                        script_id: *sid,
                        script_stem: stem.clone(),
                        insn_index: 0,
                        requirements: pending_reqs,
                        oreimo_node_id: None,
                        column: 0,
                        row: 0,
                        kind: if has_ending_flag {
                            FlowchartNodeKind::Ending
                        } else if *sid == 1 {
                            FlowchartNodeKind::Start
                        } else {
                            FlowchartNodeKind::Chapter
                        },
                    },
                );
                primary_node_by_script.insert(*sid, node_id.clone());
                last_node_by_script.insert(*sid, node_id);
            }
        }
    }

    // Build deduplicated directed edges from OP 900 FLOW_LINK + OP 902 RQ_* + OP 703 JMP_SCRIPT
    let mut edge_set: BTreeSet<(String, String)> = BTreeSet::new();
    let mut edges: Vec<FlowchartEdge> = Vec::new();

    let mut push_edge = |from: String, to: String, label: Option<String>, weight: u32| {
        if from != to
            && nodes_by_id.contains_key(&from)
            && nodes_by_id.contains_key(&to)
            && edge_set.insert((from.clone(), to.clone()))
        {
            edges.push(FlowchartEdge {
                from_id: from,
                to_id: to,
                label,
                weight,
            });
        }
    };

    for (a, b, weight) in raw_flow_links {
        let lbl = if weight > 0 {
            Some(format!("FLOW_LINK({weight})"))
        } else {
            None
        };
        push_edge(a, b, lbl, weight);
    }

    // Connect OP 902 `RQ_<SRC>` requirement tags to matching `<SRC>` nodes
    let req_links: Vec<(String, String)> = nodes_by_id
        .values()
        .flat_map(|n| {
            n.requirements.iter().filter_map(move |rq| {
                let stripped = rq.strip_prefix("RQ_").unwrap_or(rq);
                if stripped != n.id {
                    Some((stripped.to_string(), n.id.clone()))
                } else {
                    None
                }
            })
        })
        .collect();
    for (src, dst) in req_links {
        push_edge(src, dst, Some("REQ".into()), 0);
    }

    // Connect cross-script OP 703 jumps
    for (src_sid, dst_sid) in script_jumps {
        if let (Some(src_node), Some(dst_node)) = (
            last_node_by_script.get(&src_sid),
            primary_node_by_script.get(&dst_sid),
        ) {
            push_edge(src_node.clone(), dst_node.clone(), None, 0);
        }
    }

    // Mark the first node as Start so players always have an entry point unlocked
    let mut nodes: Vec<FlowchartNode> = node_order
        .into_iter()
        .filter_map(|id| nodes_by_id.remove(&id))
        .collect();
    if let Some(first) = nodes.first_mut() {
        first.kind = FlowchartNodeKind::Start;
    }

    FlowchartGraph {
        disc_id: disc_id.to_string(),
        generation,
        nodes,
        edges,
        max_column: 0,
        max_row: 0,
    }
}

fn classify_toradora_node(node_id: &str, script_id: usize, is_ending: bool) -> FlowchartNodeKind {
    if is_ending || node_id.starts_with("END") {
        FlowchartNodeKind::Ending
    } else if script_id <= 1 && node_id.starts_with("BRN2_001") {
        FlowchartNodeKind::Start
    } else if node_id.starts_with("BRN") || node_id.starts_with("SEL") {
        FlowchartNodeKind::Branch
    } else if node_id.starts_with("ITM") || node_id.starts_with("SFT") {
        FlowchartNodeKind::Requirement
    } else {
        FlowchartNodeKind::Chapter
    }
}

/// Extracts Oreimo 1 / Oreimo 2 Disc 1 & Disc 2 route flowchart from `OP 1800` (`OREIMO_SYS_MODE`),
/// `envpsp.dat` chapter nodes, `OP 700` (`CHAPTER_TITLE`), and `OP 703` (`JMP_SCRIPT`).
fn extract_oreimo_flowchart(
    disc_id: &str,
    generation: EngineGeneration,
    scripts: &[(usize, String, ObjScript)],
    envpsp_titles: &HashMap<String, String>,
) -> FlowchartGraph {
    let mut nodes: Vec<FlowchartNode> = Vec::new();
    let mut node_id_by_script: HashMap<usize, String> = HashMap::new();
    let mut seen_node_ids: BTreeSet<String> = BTreeSet::new();
    let mut script_jumps: Vec<(usize, usize)> = Vec::new();

    for (sid, stem, obj) in scripts {
        if is_debug_startpoint_stem(stem) {
            continue;
        }
        let op700_title = find_first_chapter_title(obj);
        let stem_low = stem.to_ascii_lowercase();
        let env_title = envpsp_titles
            .get(&stem_low)
            .or_else(|| envpsp_titles.get(stem_low.trim_start_matches('_')))
            .cloned();

        let mut op1800_node: Option<(i32, usize)> = None;
        let mut outgoing: Vec<usize> = Vec::new();
        let mut has_choice = false;

        for insn in &obj.instructions {
            match (insn.opcode, &insn.operands) {
                (1800, ObjOperands::FixedI32(vals)) => {
                    if op1800_node.is_none() {
                        let cid = vals.first().copied().unwrap_or(0);
                        op1800_node = Some((cid, insn.index));
                    }
                }
                (703, ObjOperands::SingleU32(target_sid)) => {
                    let tgt = *target_sid as usize;
                    if tgt != *sid && !outgoing.contains(&tgt) {
                        outgoing.push(tgt);
                    }
                }
                (103 | 1301 | 1400, _) => {
                    has_choice = true;
                }
                _ => {}
            }
        }

        // Include scripts that declare an OP 1800 flowchart chapter node, appear in envpsp.dat's
        // flowchart table, OR represent a chapter root / ending (`sid == 1` or outgoing == 0 with title).
        let is_flowchart_entry =
            op1800_node.is_some() || env_title.is_some() || *sid == 1 || outgoing.is_empty();
        if !is_flowchart_entry {
            for tgt in outgoing {
                script_jumps.push((*sid, tgt));
            }
            continue;
        }

        let base_id = if let Some((cid, _)) = op1800_node {
            format!("CH_{cid:03}")
        } else {
            format!("SCRIPT_{sid:03}")
        };
        let node_id = if seen_node_ids.insert(base_id.clone()) {
            base_id
        } else {
            let unique = format!("{base_id}_S{sid:03}");
            seen_node_ids.insert(unique.clone());
            unique
        };

        let title = env_title.or(op700_title).unwrap_or_else(|| stem.clone());

        let stem_up = stem.to_ascii_uppercase();
        let kind = if *sid == 1 || op1800_node.is_some_and(|(cid, _)| cid == 0) {
            FlowchartNodeKind::Start
        } else if stem_up.contains("_JDAI") || title.contains("おまけ") {
            FlowchartNodeKind::Extra
        } else if outgoing.is_empty() || stem_up.contains("END") || stem_up.contains("_ED") {
            FlowchartNodeKind::Ending
        } else if outgoing.len() > 1 || has_choice {
            FlowchartNodeKind::Branch
        } else {
            FlowchartNodeKind::Chapter
        };

        node_id_by_script.insert(*sid, node_id.clone());
        nodes.push(FlowchartNode {
            id: node_id,
            title,
            script_id: *sid,
            script_stem: stem.clone(),
            insn_index: 0,
            requirements: Vec::new(),
            oreimo_node_id: op1800_node.map(|(cid, _)| cid),
            column: 0,
            row: 0,
            kind,
        });

        for tgt in outgoing {
            script_jumps.push((*sid, tgt));
        }
    }

    // Resolve transitive jumps across intermediate non-flowchart bridge scripts (up to 4 hops)
    // so chapter nodes connect cleanly across split scenes (`AKYO_0010A` -> `AKYO_0010B` -> `AKYO_0025A`).
    let mut direct_adj: HashMap<usize, Vec<usize>> = HashMap::new();
    for &(src, dst) in &script_jumps {
        direct_adj.entry(src).or_default().push(dst);
    }

    let mut edge_set: BTreeSet<(String, String)> = BTreeSet::new();
    let mut edges: Vec<FlowchartEdge> = Vec::new();
    for (&src_sid, src_node_id) in &node_id_by_script {
        let mut queue: VecDeque<(usize, usize)> = VecDeque::new();
        let mut visited_sids: BTreeSet<usize> = BTreeSet::new();
        if let Some(nexts) = direct_adj.get(&src_sid) {
            for &n in nexts {
                if visited_sids.insert(n) {
                    queue.push_back((n, 1));
                }
            }
        }
        while let Some((cur_sid, depth)) = queue.pop_front() {
            if let Some(dst_node_id) = node_id_by_script.get(&cur_sid) {
                if src_node_id != dst_node_id
                    && edge_set.insert((src_node_id.clone(), dst_node_id.clone()))
                {
                    edges.push(FlowchartEdge {
                        from_id: src_node_id.clone(),
                        to_id: dst_node_id.clone(),
                        label: None,
                        weight: 0,
                    });
                }
            } else if depth < 6 {
                if let Some(nexts) = direct_adj.get(&cur_sid) {
                    for &n in nexts {
                        if visited_sids.insert(n) {
                            queue.push_back((n, depth + 1));
                        }
                    }
                }
            }
        }
    }

    if let Some(first) = nodes.first_mut() {
        first.kind = FlowchartNodeKind::Start;
    }

    FlowchartGraph {
        disc_id: disc_id.to_string(),
        generation,
        nodes,
        edges,
        max_column: 0,
        max_row: 0,
    }
}

/// Extracts *Suzumiya Haruhi no Tsuisou* (Gen 2.0b) Timeline / Phase-Jump Flowchart from
/// Phase prefixes (`A01..F01`), `OP 1800` chapter banners, `OP 1100` Phase-Jump bookmarks,
/// `OP 1700` S.O.S. II hubs, `OP 2200` endings, and `OP 703` route transitions.
fn extract_tsuisou_timeline_flowchart(
    disc_id: &str,
    generation: EngineGeneration,
    scripts: &[(usize, String, ObjScript)],
) -> FlowchartGraph {
    let mut nodes: Vec<FlowchartNode> = Vec::new();
    let mut node_id_by_script: HashMap<usize, String> = HashMap::new();
    let mut script_jumps: Vec<(usize, usize)> = Vec::new();

    for (sid, stem, obj) in scripts {
        let up = stem.to_ascii_uppercase();
        // Skip developer debug menus (`A00_00AA0`, `A00_00AA1`)
        if up.starts_with("A00_") || is_debug_startpoint_stem(stem) {
            continue;
        }
        let op700_title = find_first_chapter_title(obj);
        let mut banner_title: Option<String> = None;
        let mut bookmark_reqs: Vec<String> = Vec::new();
        let mut has_sos2 = false;
        let mut has_ending = false;
        let mut has_choice = false;
        let mut outgoing: Vec<usize> = Vec::new();

        for insn in &obj.instructions {
            match (insn.opcode, &insn.operands) {
                (1800, ObjOperands::Sos2ChapterBanner { asset_name, .. }) => {
                    if banner_title.is_none() && !asset_name.trim().is_empty() {
                        banner_title = Some(asset_name.trim().to_string());
                    }
                }
                (1100, ObjOperands::FixedI32(vals)) => {
                    let bm = format!("PHASE_BM_{:03}", vals.first().copied().unwrap_or(0));
                    if !bookmark_reqs.contains(&bm) {
                        bookmark_reqs.push(bm);
                    }
                }
                (1700 | 1702, _) => has_sos2 = true,
                (2200, _) => has_ending = true,
                (103 | 107, _) => has_choice = true,
                (703, ObjOperands::SingleU32(tgt)) => {
                    let t = *tgt as usize;
                    if t != *sid && !outgoing.contains(&t) {
                        outgoing.push(t);
                    }
                }
                _ => {}
            }
        }

        let phase_prefix = up.split('_').next().unwrap_or("A01");
        let is_start = up == "A01_07AA0";
        let is_phase_node = is_start
            || banner_title.is_some()
            || !bookmark_reqs.is_empty()
            || has_sos2
            || has_ending
            || outgoing.len() > 1
            || outgoing.is_empty();

        if is_phase_node {
            let id = format!("PHASE_{stem}");
            let title = op700_title
                .or(banner_title)
                .map(|t| format!("[{phase_prefix}] {t}"))
                .unwrap_or_else(|| {
                    if has_sos2 {
                        format!("[{phase_prefix}] S.O.S. II ({stem})")
                    } else if has_ending {
                        format!("[{phase_prefix}] Ending ({stem})")
                    } else {
                        format!("[{phase_prefix}] {stem}")
                    }
                });
            let kind = if is_start {
                FlowchartNodeKind::Start
            } else if has_ending || outgoing.is_empty() {
                FlowchartNodeKind::Ending
            } else if has_sos2 || has_choice || outgoing.len() > 1 {
                FlowchartNodeKind::Branch
            } else if !bookmark_reqs.is_empty() {
                FlowchartNodeKind::Requirement
            } else {
                FlowchartNodeKind::Chapter
            };
            node_id_by_script.insert(*sid, id.clone());
            nodes.push(FlowchartNode {
                id,
                title,
                script_id: *sid,
                script_stem: stem.clone(),
                insn_index: 0,
                requirements: bookmark_reqs,
                oreimo_node_id: None,
                column: 0,
                row: 0,
                kind,
            });
        }

        for tgt in outgoing {
            script_jumps.push((*sid, tgt));
        }
    }

    let mut direct_adj: HashMap<usize, Vec<usize>> = HashMap::new();
    for &(src, dst) in &script_jumps {
        direct_adj.entry(src).or_default().push(dst);
    }

    let mut edge_set: BTreeSet<(String, String)> = BTreeSet::new();
    let mut edges: Vec<FlowchartEdge> = Vec::new();
    for (&src_sid, src_node_id) in &node_id_by_script {
        let mut queue: VecDeque<(usize, usize)> = VecDeque::new();
        let mut visited_sids: BTreeSet<usize> = BTreeSet::new();
        if let Some(nexts) = direct_adj.get(&src_sid) {
            for &n in nexts {
                if visited_sids.insert(n) {
                    queue.push_back((n, 1));
                }
            }
        }
        while let Some((cur_sid, depth)) = queue.pop_front() {
            if let Some(dst_node_id) = node_id_by_script.get(&cur_sid) {
                if src_node_id != dst_node_id
                    && edge_set.insert((src_node_id.clone(), dst_node_id.clone()))
                {
                    edges.push(FlowchartEdge {
                        from_id: src_node_id.clone(),
                        to_id: dst_node_id.clone(),
                        label: None,
                        weight: 0,
                    });
                }
            } else if depth < 6 {
                if let Some(nexts) = direct_adj.get(&cur_sid) {
                    for &n in nexts {
                        if visited_sids.insert(n) {
                            queue.push_back((n, depth + 1));
                        }
                    }
                }
            }
        }
    }

    if let Some(pos) = nodes
        .iter()
        .position(|n| n.kind == FlowchartNodeKind::Start)
    {
        if pos > 0 {
            let start = nodes.remove(pos);
            nodes.insert(0, start);
        }
    } else if let Some(first) = nodes.first_mut() {
        first.kind = FlowchartNodeKind::Start;
    }

    FlowchartGraph {
        disc_id: disc_id.to_string(),
        generation,
        nodes,
        edges,
        max_column: 0,
        max_row: 0,
    }
}

/// Computes deterministic layered `(column, row)` visual coordinates via BFS from roots.
fn compute_layered_layout(graph: &mut FlowchartGraph) {
    if graph.nodes.is_empty() {
        return;
    }
    let id_to_idx: HashMap<String, usize> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.clone(), i))
        .collect();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); graph.nodes.len()];
    let mut in_deg: Vec<usize> = vec![0; graph.nodes.len()];
    for e in &graph.edges {
        if let (Some(&u), Some(&v)) = (id_to_idx.get(&e.from_id), id_to_idx.get(&e.to_id)) {
            if u != v {
                adj[u].push(v);
                in_deg[v] += 1;
            }
        }
    }

    let mut depth: Vec<Option<usize>> = vec![None; graph.nodes.len()];
    let mut queue: VecDeque<usize> = VecDeque::new();

    for i in 0..graph.nodes.len() {
        if (in_deg[i] == 0 || graph.nodes[i].kind == FlowchartNodeKind::Start) && depth[i].is_none()
        {
            depth[i] = Some(0);
            queue.push_back(i);
        }
    }
    if queue.is_empty() {
        depth[0] = Some(0);
        queue.push_back(0);
    }

    while let Some(u) = queue.pop_front() {
        let d = depth[u].unwrap_or(0);
        for &v in &adj[u] {
            if depth[v].is_none() {
                depth[v] = Some(d + 1);
                queue.push_back(v);
            }
        }
    }

    // Assign any disconnected cycle/island nodes sequential columns after BFS
    let mut fallback_col = depth.iter().flatten().copied().max().unwrap_or(0);
    for d in &mut depth {
        if d.is_none() {
            *d = Some(fallback_col);
            fallback_col = fallback_col.saturating_add(1).min(graph.nodes.len());
        }
    }

    let mut col_counts: BTreeMap<usize, usize> = BTreeMap::new();
    let mut max_col = 0usize;
    let mut max_row = 0usize;
    for (i, node) in graph.nodes.iter_mut().enumerate() {
        let col = depth[i].unwrap_or(0);
        let row = *col_counts.entry(col).or_insert(0);
        *col_counts.get_mut(&col).unwrap() += 1;
        node.column = col;
        node.row = row;
        max_col = max_col.max(col);
        max_row = max_row.max(row);
    }
    graph.max_column = max_col;
    graph.max_row = max_row;
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogw_script::build_synthetic_obj;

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
}
