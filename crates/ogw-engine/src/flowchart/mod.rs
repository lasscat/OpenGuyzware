use ogw_vfs::EngineGeneration;
use serde::{Deserialize, Serialize};

mod extract;
mod layout;

#[cfg(test)]
mod tests;

pub use extract::parse_haganai_flowmap_dat;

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
