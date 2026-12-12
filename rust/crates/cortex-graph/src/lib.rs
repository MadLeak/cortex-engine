//! Grafo de enlaces en formato CSR y métricas estructurales.
use cortex_core::NodeId;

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
}
