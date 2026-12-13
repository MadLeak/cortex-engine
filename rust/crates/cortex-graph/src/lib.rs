//! Grafo de enlaces en formato CSR y métricas estructurales.
use cortex_core::NodeId;
use std::collections::{BTreeMap, HashSet, VecDeque};

pub mod metrics;

/// Contrato del grafo: solo lectura, índices densos.
pub trait Graph {
    fn node_count(&self) -> usize;
    fn neighbors(&self, n: NodeId) -> &[NodeId];
    fn degree(&self, n: NodeId) -> usize {
        self.neighbors(n).len()
    }
}

/// Grafo CSR inmutable.
pub struct Csr {
    pub offsets: Vec<u32>,
    pub targets: Vec<NodeId>,
}

impl Csr {
    /// Construye desde aristas (origen, destino) para `n` nodos.
    pub fn from_edges(n: usize, edges: &[(NodeId, NodeId)]) -> Self {
        let mut offsets = vec![0u32; n + 1];
        for (from, _) in edges {
            offsets[from.0 as usize + 1] += 1;
        }
        for i in 0..n {
            offsets[i + 1] += offsets[i];
        }
        let mut next = offsets.clone();
        let mut targets = vec![NodeId(0); edges.len()];
        for (from, to) in edges {
            let slot = &mut next[from.0 as usize];
            targets[*slot as usize] = *to;
            *slot += 1;
        }
        Self { offsets, targets }
    }
}

/// Gini coefficient of a list of non-negative values.
///
/// Returns 0.0 for an empty list or when the sum is 0. With values sorted
/// ascending x_1..x_n: G = (2 * sum(i * x_i)) / (n * sum(x_i)) - (n + 1) / n,
/// with i starting at 1.
pub fn gini(values: &[usize]) -> f64 {
    let n = values.len();
    if n == 0 {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let sum: usize = sorted.iter().sum();
    if sum == 0 {
        return 0.0;
    }
    let weighted: usize = sorted
        .iter()
        .enumerate()
        .map(|(idx, v)| (idx + 1) * v)
        .sum();
    let g = 2.0 * weighted as f64 / (n as f64 * sum as f64) - (n as f64 + 1.0) / n as f64;
    g.max(0.0)
}

/// Structural summary of a graph's out-degrees.
pub struct DegreeStats {
    pub n: usize,
    pub edges: usize,
    pub mean: f64,
    pub max: usize,
    pub gini: f64,
}

/// Computes [`DegreeStats`] over the out-degree of every node of `g`.
pub fn degree_stats<G: Graph>(g: &G) -> DegreeStats {
    let n = g.node_count();
    let degrees: Vec<usize> = (0..n).map(|i| g.degree(NodeId(i as u32))).collect();
    let edges: usize = degrees.iter().sum();
    let mean = if n == 0 { 0.0 } else { edges as f64 / n as f64 };
    let max = degrees.iter().copied().max().unwrap_or(0);
    DegreeStats {
        n,
        edges,
        mean,
        max,
        gini: gini(&degrees),
    }
}

/// Builds the undirected adjacency of `g`: every edge is joined with its
/// reverse, self-loops are ignored and repeated edges are collapsed into one.
fn undirected_adjacency<G: Graph>(g: &G) -> Vec<Vec<usize>> {
    let n = g.node_count();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    for u in 0..n {
        for &v in g.neighbors(NodeId(u as u32)) {
            let v = v.0 as usize;
            if v == u || v >= n {
                continue;
            }
            let key = (u.min(v), u.max(v));
            if seen.insert(key) {
                adj[u].push(v);
                adj[v].push(u);
            }
        }
    }
    adj
}

/// Undirected simple adjacency of `g`: every edge joined with its reverse,
/// self-loops dropped and repeated edges collapsed. Neighbour order follows
/// the scan order of `g`, so it is deterministic.
pub fn undirected_simple<G: Graph>(g: &G) -> Vec<Vec<usize>> {
    undirected_adjacency(g)
}

/// Link graph of a loaded vault: nodes are the notes in key order (dense
/// ids 0..n) and an edge goes from a note to every note its `[[links]]`
/// resolve to (by normalised title; unresolved links and self-links are
/// ignored). Returns the note titles, indexed by node id, and the CSR graph.
pub fn vault_graph(v: &cortex_core::vault::Vault) -> (Vec<String>, Csr) {
    let index: BTreeMap<&str, usize> = v
        .notes
        .keys()
        .enumerate()
        .map(|(i, k)| (k.as_str(), i))
        .collect();
    let titles: Vec<String> = v.notes.values().map(|n| n.title.clone()).collect();
    let mut edges: Vec<(NodeId, NodeId)> = Vec::new();
    for (i, note) in v.notes.values().enumerate() {
        for target in &note.body.links {
            if let Some(&j) = index.get(cortex_core::norm(target).as_str()) {
                if j != i {
                    edges.push((NodeId(i as u32), NodeId(j as u32)));
                }
            }
        }
    }
    let csr = Csr::from_edges(titles.len(), &edges);
    (titles, csr)
}

/// Connected-component label of every node of `g`, computed with a
/// breadth-first search over the undirected view of the graph. Labels are
/// 0, 1, 2, ... assigned in order of the first node of each component.
pub fn components<G: Graph>(g: &G) -> Vec<usize> {
    let adj = undirected_adjacency(g);
    let mut labels = vec![usize::MAX; adj.len()];
    let mut next = 0usize;
    for start in 0..adj.len() {
        if labels[start] != usize::MAX {
            continue;
        }
        labels[start] = next;
        let mut queue = VecDeque::new();
        queue.push_back(start);
        while let Some(u) = queue.pop_front() {
            for &v in &adj[u] {
                if labels[v] == usize::MAX {
                    labels[v] = next;
                    queue.push_back(v);
                }
            }
        }
        next += 1;
    }
    labels
}

/// Number of connected components of the undirected view of `g`.
pub fn component_count<G: Graph>(g: &G) -> usize {
    components(g).into_iter().max().map_or(0, |label| label + 1)
}

/// Global clustering coefficient (transitivity) of the undirected view of
/// `g`: 3 * triangles / connected triples, where the number of connected
/// triples is the sum of d * (d - 1) / 2 over undirected degrees d.
/// Returns 0.0 when there are no triples.
pub fn transitivity<G: Graph>(g: &G) -> f64 {
    let adj = undirected_adjacency(g);
    let edges: HashSet<(usize, usize)> = adj
        .iter()
        .enumerate()
        .flat_map(|(u, nbrs)| nbrs.iter().map(move |&v| (u.min(v), u.max(v))))
        .collect();
    let mut triples = 0usize;
    let mut closed = 0usize;
    for nbrs in &adj {
        let d = nbrs.len();
        triples += d * d.saturating_sub(1) / 2;
        for (i, &v) in nbrs.iter().enumerate() {
            for &w in &nbrs[i + 1..] {
                if edges.contains(&(v.min(w), v.max(w))) {
                    closed += 1;
                }
            }
        }
    }
    if triples == 0 {
        return 0.0;
    }
    closed as f64 / triples as f64
}

/// Core number of every node of the undirected view of `g`, computed by
/// iterative peeling: each step takes the node with the smallest remaining
/// degree `d`, assigns it the core number `max(d, highest core assigned so
/// far)`, removes it and decrements the degree of its remaining neighbours.
/// Returns the core numbers indexed by node id.
pub fn core_numbers<G: Graph>(g: &G) -> Vec<usize> {
    let adj = undirected_adjacency(g);
    let n = adj.len();
    let mut degree: Vec<usize> = adj.iter().map(|nbrs| nbrs.len()).collect();
    let mut removed = vec![false; n];
    let mut core = vec![0usize; n];
    let mut highest = 0usize;
    for _ in 0..n {
        let mut pick = usize::MAX;
        let mut best = usize::MAX;
        for u in 0..n {
            if !removed[u] && degree[u] < best {
                best = degree[u];
                pick = u;
            }
        }
        removed[pick] = true;
        highest = highest.max(best);
        core[pick] = highest;
        for &v in &adj[pick] {
            if !removed[v] {
                degree[v] -= 1;
            }
        }
    }
    core
}

/// Newman's modularity Q of the given partition of the undirected view of
/// `g`, where `community` holds one community label per node of `g`. With
/// `m` the number of undirected edges, `k_i` the degree of node `i`, `L_c`
/// the number of edges with both ends in community `c` and `D_c` the sum
/// of the degrees of the nodes of `c`, it is `Q = sum_c [ L_c/m -
/// (D_c/(2m))^2 ]`. Returns 0.0 when the graph has no edges. Panics when
/// `community` does not hold exactly one label per node of `g`.
pub fn modularity<G: Graph>(g: &G, community: &[usize]) -> f64 {
    let adj = undirected_adjacency(g);
    if community.len() != adj.len() {
        panic!(
            "modularity: community holds {} labels but the graph has {} nodes",
            community.len(),
            adj.len()
        );
    }
    let m = adj.iter().map(|nbrs| nbrs.len()).sum::<usize>() / 2;
    if m == 0 {
        return 0.0;
    }
    let mut labels: Vec<usize> = community.to_vec();
    labels.sort_unstable();
    labels.dedup();
    let index_of = |label: usize| labels.binary_search(&label).unwrap();
    let mut degree_sum = vec![0usize; labels.len()];
    for (i, nbrs) in adj.iter().enumerate() {
        degree_sum[index_of(community[i])] += nbrs.len();
    }
    let mut internal = vec![0usize; labels.len()];
    for (u, nbrs) in adj.iter().enumerate() {
        for &v in nbrs {
            if u < v && community[u] == community[v] {
                internal[index_of(community[u])] += 1;
            }
        }
    }
    let m_f = m as f64;
    let two_m = (2 * m) as f64;
    (0..labels.len())
        .map(|c| internal[c] as f64 / m_f - (degree_sum[c] as f64 / two_m).powi(2))
        .sum()
}

/// First phase of the Louvain algorithm: deterministic local moving of
/// single nodes over the undirected view of `g`, returning one community
/// label per node.
///
/// Every node starts in its own community, labelled with its own node id.
/// Nodes are then scanned in id order for at most 100 passes, moving each
/// node to the neighbouring community with the highest modularity gain,
/// `k_i_in / m - k_i * D_c / (2 * m^2)`, only when that gain is strictly
/// greater than the gain of staying put. `k_i_in` is the number of edges
/// of node `i` to community `c`, `k_i` its degree, `D_c` the sum of the
/// degrees of the nodes of `c` without counting `i`, and `m` the number of
/// undirected edges; ties go to the smallest label. Afterwards the labels
/// are renumbered to 0, 1, 2, ... in order of the first node of each
/// community, and a graph without edges leaves every node in its own one.
pub fn local_moving<G: Graph>(g: &G) -> Vec<usize> {
    let adj = undirected_adjacency(g);
    let n = adj.len();
    let mut community: Vec<usize> = (0..n).collect();
    let m: usize = adj.iter().map(|nbrs| nbrs.len()).sum::<usize>() / 2;
    if m == 0 {
        return community;
    }
    let mut degree_sum: Vec<usize> = vec![0; n];
    for (i, nbrs) in adj.iter().enumerate() {
        degree_sum[community[i]] += nbrs.len();
    }
    let m_f = m as f64;
    let two_m_squared = 2.0 * m_f * m_f;
    for _ in 0..100 {
        let mut moved = false;
        for i in 0..n {
            let k_i = adj[i].len();
            let current = community[i];
            let mut edges_to: BTreeMap<usize, usize> = BTreeMap::new();
            for &v in &adj[i] {
                *edges_to.entry(community[v]).or_insert(0) += 1;
            }
            let gain = |c: usize, k_in: usize| -> f64 {
                let without_i = if c == current { k_i } else { 0 };
                (k_in as f64) / m_f
                    - (k_i as f64) * (degree_sum[c] - without_i) as f64 / two_m_squared
            };
            let mut best = current;
            let mut best_gain = gain(current, edges_to.get(&current).copied().unwrap_or(0));
            for (&c, &k_in) in &edges_to {
                let candidate = gain(c, k_in);
                if candidate > best_gain {
                    best_gain = candidate;
                    best = c;
                }
            }
            if best != current {
                degree_sum[current] -= k_i;
                degree_sum[best] += k_i;
                community[i] = best;
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    let mut labels: Vec<usize> = vec![usize::MAX; n];
    let mut next = 0usize;
    for i in 0..n {
        if labels[community[i]] == usize::MAX {
            labels[community[i]] = next;
            next += 1;
        }
    }
    community.iter().map(|&c| labels[c]).collect()
}

impl Graph for Csr {
    fn node_count(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }
    fn neighbors(&self, n: NodeId) -> &[NodeId] {
        let i = n.0 as usize;
        &self.targets[self.offsets[i] as usize..self.offsets[i + 1] as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csr_degree() {
        let g = Csr::from_edges(3, &[(NodeId(0), NodeId(1)), (NodeId(0), NodeId(2))]);
        assert_eq!(g.degree(NodeId(0)), 2);
        assert_eq!(g.degree(NodeId(1)), 0);
        assert_eq!(g.neighbors(NodeId(0)), &[NodeId(1), NodeId(2)]);
        assert_eq!(g.node_count(), 3);
    }

    #[test]
    fn csr_keeps_edge_order_per_node() {
        let e = [
            (NodeId(1), NodeId(0)),
            (NodeId(0), NodeId(2)),
            (NodeId(1), NodeId(2)),
            (NodeId(0), NodeId(1)),
        ];
        let g = Csr::from_edges(3, &e);
        assert_eq!(g.neighbors(NodeId(0)), &[NodeId(2), NodeId(1)]);
        assert_eq!(g.neighbors(NodeId(1)), &[NodeId(0), NodeId(2)]);
    }

    #[test]
    fn gini_equal_values_is_zero() {
        assert_eq!(gini(&[1, 1, 1, 1]), 0.0);
    }

    #[test]
    fn gini_single_occupied_slot() {
        assert_eq!(gini(&[0, 0, 0, 4]), 0.75);
    }

    #[test]
    fn gini_empty_is_zero() {
        assert_eq!(gini(&[]), 0.0);
    }

    #[test]
    fn degree_stats_of_small_csr() {
        let g = Csr::from_edges(3, &[(NodeId(0), NodeId(1)), (NodeId(0), NodeId(2))]);
        let s = degree_stats(&g);
        assert_eq!(s.n, 3);
        assert_eq!(s.edges, 2);
        assert!((s.mean - 2.0 / 3.0).abs() < 1e-12);
        assert_eq!(s.max, 2);
        assert!((s.gini - 2.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    fn triangle_is_one_component_with_full_transitivity() {
        let g = Csr::from_edges(
            3,
            &[
                (NodeId(0), NodeId(1)),
                (NodeId(1), NodeId(2)),
                (NodeId(2), NodeId(0)),
            ],
        );
        assert_eq!(components(&g), vec![0, 0, 0]);
        assert_eq!(component_count(&g), 1);
        assert!((transitivity(&g) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn path_has_zero_transitivity() {
        let g = Csr::from_edges(3, &[(NodeId(0), NodeId(1)), (NodeId(1), NodeId(2))]);
        assert!((transitivity(&g) - 0.0).abs() < 1e-12);
    }

    #[test]
    fn disjoint_edges_yield_three_components() {
        let g = Csr::from_edges(5, &[(NodeId(0), NodeId(1)), (NodeId(2), NodeId(3))]);
        assert_eq!(component_count(&g), 3);
    }

    #[test]
    fn empty_graph_has_no_components_and_zero_transitivity() {
        let g = Csr::from_edges(0, &[]);
        assert_eq!(component_count(&g), 0);
        assert!((transitivity(&g) - 0.0).abs() < 1e-12);
    }

    #[test]
    fn core_numbers_of_triangle_are_two() {
        let g = Csr::from_edges(
            3,
            &[
                (NodeId(0), NodeId(1)),
                (NodeId(1), NodeId(2)),
                (NodeId(2), NodeId(0)),
            ],
        );
        assert_eq!(core_numbers(&g), vec![2, 2, 2]);
    }

    #[test]
    fn core_numbers_of_path_are_one() {
        let g = Csr::from_edges(3, &[(NodeId(0), NodeId(1)), (NodeId(1), NodeId(2))]);
        assert_eq!(core_numbers(&g), vec![1, 1, 1]);
    }

    #[test]
    fn core_numbers_of_triangle_with_pendant_node() {
        let g = Csr::from_edges(
            4,
            &[
                (NodeId(0), NodeId(1)),
                (NodeId(1), NodeId(2)),
                (NodeId(2), NodeId(0)),
                (NodeId(2), NodeId(3)),
            ],
        );
        assert_eq!(core_numbers(&g), vec![2, 2, 2, 1]);
    }

    #[test]
    fn core_numbers_of_isolated_node_is_zero() {
        let g = Csr::from_edges(1, &[]);
        assert_eq!(core_numbers(&g), vec![0]);
    }

    #[test]
    fn core_numbers_of_empty_graph_is_empty() {
        let g = Csr::from_edges(0, &[]);
        assert_eq!(core_numbers(&g), Vec::<usize>::new());
    }

    #[test]
    fn modularity_of_two_disjoint_triangles_is_half() {
        let g = Csr::from_edges(
            6,
            &[
                (NodeId(0), NodeId(1)),
                (NodeId(1), NodeId(2)),
                (NodeId(2), NodeId(0)),
                (NodeId(3), NodeId(4)),
                (NodeId(4), NodeId(5)),
                (NodeId(5), NodeId(3)),
            ],
        );
        assert!((modularity(&g, &[0, 0, 0, 1, 1, 1]) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn modularity_of_two_triangles_in_one_community_is_zero() {
        let g = Csr::from_edges(
            6,
            &[
                (NodeId(0), NodeId(1)),
                (NodeId(1), NodeId(2)),
                (NodeId(2), NodeId(0)),
                (NodeId(3), NodeId(4)),
                (NodeId(4), NodeId(5)),
                (NodeId(5), NodeId(3)),
            ],
        );
        assert!((modularity(&g, &[0, 0, 0, 0, 0, 0]) - 0.0).abs() < 1e-12);
    }

    #[test]
    fn modularity_of_graph_without_edges_is_zero() {
        let g = Csr::from_edges(3, &[]);
        assert_eq!(modularity(&g, &[0, 0, 0]), 0.0);
    }

    #[test]
    fn local_moving_of_two_triangles_joined_by_one_edge() {
        let g = Csr::from_edges(
            6,
            &[
                (NodeId(0), NodeId(1)),
                (NodeId(1), NodeId(2)),
                (NodeId(2), NodeId(0)),
                (NodeId(3), NodeId(4)),
                (NodeId(4), NodeId(5)),
                (NodeId(5), NodeId(3)),
                (NodeId(2), NodeId(3)),
            ],
        );
        assert_eq!(local_moving(&g), vec![0, 0, 0, 1, 1, 1]);
        let singletons: Vec<usize> = (0..6).collect();
        assert!(modularity(&g, &local_moving(&g)) >= modularity(&g, &singletons));
    }

    #[test]
    fn local_moving_of_a_triangle_keeps_everything_together() {
        let g = Csr::from_edges(
            3,
            &[
                (NodeId(0), NodeId(1)),
                (NodeId(1), NodeId(2)),
                (NodeId(2), NodeId(0)),
            ],
        );
        assert_eq!(local_moving(&g), vec![0, 0, 0]);
        let singletons: Vec<usize> = (0..3).collect();
        assert!(modularity(&g, &local_moving(&g)) >= modularity(&g, &singletons));
    }
}
