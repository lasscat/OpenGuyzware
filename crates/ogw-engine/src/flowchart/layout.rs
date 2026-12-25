use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use super::{FlowchartGraph, FlowchartNode, FlowchartNodeKind};

impl FlowchartGraph {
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

/// Computes deterministic layered `(column, row)` visual coordinates via BFS from roots.
pub(super) fn compute_layered_layout(graph: &mut FlowchartGraph) {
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
