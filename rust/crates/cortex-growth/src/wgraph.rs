//! Weighted undirected synapse graph with incrementally maintained
//! strengths, plus the structural metrics the growth loop watches.
use cortex_stats::Adj;
use std::collections::BTreeMap;

/// Operation counter: the unit in which the cost of growth is measured
/// (neighbour visits, pairs tested, samples drawn), never wall clock.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ops(pub u64);

impl Ops {
    pub fn add(&mut self, n: usize) {
        self.0 += n as u64;
    }
}

/// Unordered node pair stored as `(min, max)`.
pub type Pair = (usize, usize);

pub fn pair(a: usize, b: usize) -> Pair {
    (a.min(b), a.max(b))
}

/// Undirected weighted graph; edges exist only while their weight is > 0.
#[derive(Debug, Clone, Default)]
pub struct WeightedGraph {
    nbrs: Vec<BTreeMap<usize, f64>>,
    strength: Vec<f64>,
    edge_count: usize,
}

impl WeightedGraph {
    pub fn new(n: usize) -> Self {
        Self {
            nbrs: vec![BTreeMap::new(); n],
            strength: vec![0.0; n],
            edge_count: 0,
        }
    }

    pub fn n(&self) -> usize {
        self.nbrs.len()
    }

    pub fn edge_count(&self) -> usize {
        self.edge_count
    }

    /// Appends an isolated node and returns its id.
    pub fn add_node(&mut self) -> usize {
        self.nbrs.push(BTreeMap::new());
        self.strength.push(0.0);
        self.nbrs.len() - 1
    }

    pub fn weight(&self, u: usize, v: usize) -> f64 {
        self.nbrs[u].get(&v).copied().unwrap_or(0.0)
    }

    pub fn neighbors(&self, u: usize) -> &BTreeMap<usize, f64> {
        &self.nbrs[u]
    }

    pub fn degree(&self, u: usize) -> usize {
        self.nbrs[u].len()
    }

    pub fn strength(&self, u: usize) -> f64 {
        self.strength[u]
    }

    pub fn strengths(&self) -> &[f64] {
        &self.strength
    }

    /// Sets the weight of `{u, v}`; a weight <= 0 removes the edge.
    /// Self-loops are ignored.
    pub fn set_weight(&mut self, u: usize, v: usize, w: f64) {
        if u == v {
            return;
        }
        let old = self.weight(u, v);
        if w > 0.0 {
            if old == 0.0 {
                self.edge_count += 1;
            }
            self.nbrs[u].insert(v, w);
            self.nbrs[v].insert(u, w);
        } else if old > 0.0 {
            self.edge_count -= 1;
            self.nbrs[u].remove(&v);
            self.nbrs[v].remove(&u);
        }
        let new = w.max(0.0);
        self.strength[u] += new - old;
        self.strength[v] += new - old;
        if self.nbrs[u].is_empty() {
            self.strength[u] = 0.0;
        }
        if self.nbrs[v].is_empty() {
            self.strength[v] = 0.0;
        }
    }

    pub fn add_weight(&mut self, u: usize, v: usize, delta: f64) {
        let w = self.weight(u, v) + delta;
        self.set_weight(u, v, w);
    }

    /// Edges `(u, v, w)` with `u < v`, ascending.
    pub fn edges(&self) -> Vec<(usize, usize, f64)> {
        let mut out = Vec::with_capacity(self.edge_count);
        for (u, m) in self.nbrs.iter().enumerate() {
            for (&v, &w) in m {
                if u < v {
                    out.push((u, v, w));
                }
            }
        }
        out
    }

    /// Unweighted adjacency of the edges with weight >= `floor`, neighbour
    /// lists sorted.
    pub fn adj(&self, floor: f64) -> Adj {
        self.nbrs
            .iter()
            .map(|m| {
                m.iter()
                    .filter(|(_, &w)| w >= floor)
                    .map(|(&v, _)| v)
                    .collect()
            })
            .collect()
    }

    /// Edge density `2m / (n (n - 1))`.
    pub fn density(&self) -> f64 {
        let n = self.n() as f64;
        if n < 2.0 {
            return 0.0;
        }
        2.0 * self.edge_count as f64 / (n * (n - 1.0))
    }

    /// Gini coefficient of node strengths (quantised to 1/1000).
    pub fn strength_gini(&self) -> f64 {
        let v: Vec<usize> = self
            .strength
            .iter()
            .map(|s| (s * 1000.0).round() as usize)
            .collect();
        cortex_graph::gini(&v)
    }

    /// Fraction of nodes with degree 0.
    pub fn orphan_fraction(&self) -> f64 {
        if self.n() == 0 {
            return 0.0;
        }
        self.nbrs.iter().filter(|m| m.is_empty()).count() as f64 / self.n() as f64
    }

    /// Newman modularity of `labels` over the edges with weight >= `floor`.
    pub fn modularity(&self, labels: &[usize], floor: f64) -> f64 {
        let csr = cortex_stats::csr_of(&self.adj(floor));
        cortex_graph::modularity(&csr, labels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strength_and_counts_follow_edits() {
        let mut g = WeightedGraph::new(3);
        g.set_weight(0, 1, 2.0);
        g.add_weight(1, 2, 1.5);
        g.add_weight(0, 1, 1.0);
        assert_eq!(g.edge_count(), 2);
        assert!((g.strength(1) - 4.5).abs() < 1e-12);
        g.set_weight(0, 1, 0.0);
        assert_eq!(g.edge_count(), 1);
        assert!((g.strength(1) - 1.5).abs() < 1e-12);
        assert_eq!(g.strength(0), 0.0);
        g.set_weight(2, 2, 5.0);
        assert_eq!(g.edge_count(), 1);
    }

    #[test]
    fn metrics_on_a_star() {
        let mut g = WeightedGraph::new(5);
        for v in 1..4 {
            g.set_weight(0, v, 1.0);
        }
        assert!((g.density() - 0.3).abs() < 1e-12);
        assert!((g.orphan_fraction() - 0.2).abs() < 1e-12);
        assert!(g.strength_gini() > 0.3);
        let a = g.adj(0.0);
        assert_eq!(a[0], vec![1, 2, 3]);
        assert_eq!(g.adj(1.5)[0], Vec::<usize>::new());
    }
}
