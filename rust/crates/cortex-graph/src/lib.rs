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
}
