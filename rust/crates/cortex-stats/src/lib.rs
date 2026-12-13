//! Statistical layer over the note graph: personalized PageRank, community
//! detection, betweenness, strength, null models, link prediction and
//! weak-tie-aware pruning. Everything is deterministic: randomness comes from
//! an explicit `u64` seed through [`rng::Rng`].
//!
//! Every feature has a config struct with an `enabled` switch; a disabled
//! feature returns `None` (or an empty vector) without doing any work.
pub mod betweenness;
pub mod community;
pub mod linkpred;
pub mod null;
pub mod pagerank;
pub mod prune;
pub mod rng;
pub mod strength;

/// Undirected simple adjacency lists (no self-loops, no repeated edges).
pub type Adj = Vec<Vec<usize>>;

/// Builds an adjacency from an undirected edge list, dropping self-loops and
/// repeated edges. Neighbour lists are sorted.
pub fn adj_from_edges(n: usize, edges: &[(usize, usize)]) -> Adj {
    let mut adj: Adj = vec![Vec::new(); n];
    for &(u, v) in edges {
        if u != v && u < n && v < n {
            adj[u].push(v);
            adj[v].push(u);
        }
    }
    for l in &mut adj {
        l.sort_unstable();
        l.dedup();
    }
    adj
}

/// Edge list `(u, v)` with `u < v` of an adjacency, in ascending order.
pub fn edges_of(adj: &Adj) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (u, l) in adj.iter().enumerate() {
        for &v in l {
            if u < v {
                out.push((u, v));
            }
        }
    }
    out
}

/// Wraps an adjacency as a [`cortex_graph::Csr`] so the cortex-graph metrics
/// can be applied to it.
pub fn csr_of(adj: &Adj) -> cortex_graph::Csr {
    let mut edges = Vec::new();
    for (u, l) in adj.iter().enumerate() {
        for &v in l {
            edges.push((cortex_core::NodeId(u as u32), cortex_core::NodeId(v as u32)));
        }
    }
    cortex_graph::Csr::from_edges(adj.len(), &edges)
}
