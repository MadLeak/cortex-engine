//! Null models (G(n,m), degree-preserving edge swaps), empirical p-values
//! and Benjamini-Hochberg false-discovery control.
use crate::rng::Rng;
use crate::{adj_from_edges, edges_of, Adj};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NullModel {
    /// Erdos-Renyi G(n, m) with the same node and edge counts.
    Gnm,
    /// Same degree sequence, edges randomised by double edge swaps.
    DegreePreserving,
}

#[derive(Debug, Clone)]
pub struct NullConfig {
    pub enabled: bool,
    pub model: NullModel,
    /// Number of null graphs B.
    pub samples: usize,
    pub seed: u64,
    /// Swap attempts per edge for `DegreePreserving`.
    pub swaps_per_edge: usize,
}

impl Default for NullConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            model: NullModel::DegreePreserving,
            samples: 1000,
            seed: 0,
            swaps_per_edge: 10,
        }
    }
}

/// Simple graph G(n, m): `m` distinct edges `(u, v)`, `u < v`, drawn
/// uniformly (`m` is clamped to `n(n-1)/2`). Sorted output.
pub fn gnm(n: usize, m: usize, seed: u64) -> Vec<(usize, usize)> {
    let max = n * n.saturating_sub(1) / 2;
    let m = m.min(max);
    let mut rng = Rng::new(seed);
    let mut out: Vec<(usize, usize)>;
    if m * 2 > max {
        let mut all: Vec<(usize, usize)> = Vec::with_capacity(max);
        for u in 0..n {
            for v in u + 1..n {
                all.push((u, v));
            }
        }
        for i in 0..m {
            let j = i + rng.below(max - i);
            all.swap(i, j);
        }
        all.truncate(m);
        out = all;
    } else {
        let mut seen: HashSet<(usize, usize)> = HashSet::new();
        while seen.len() < m {
            let a = rng.below(n);
            let b = rng.below(n);
            if a != b {
                seen.insert((a.min(b), a.max(b)));
            }
        }
        out = seen.into_iter().collect();
    }
    out.sort_unstable();
    out
}

/// Degree-preserving randomisation: `attempts` double edge swaps
/// `(a,b),(c,d) -> (a,d),(c,b)`, rejecting any that would create a
/// self-loop or a repeated edge. Every node keeps its exact degree.
pub fn rewire(edges: &[(usize, usize)], attempts: usize, seed: u64) -> Vec<(usize, usize)> {
    let norm = |a: usize, b: usize| (a.min(b), a.max(b));
    let mut e: Vec<(usize, usize)> = edges.iter().map(|&(a, b)| norm(a, b)).collect();
    if e.len() < 2 {
        return e;
    }
    let mut set: HashSet<(usize, usize)> = e.iter().copied().collect();
    let mut rng = Rng::new(seed);
    for _ in 0..attempts {
        let i = rng.below(e.len());
        let j = rng.below(e.len());
        if i == j {
            continue;
        }
        let (a, b) = e[i];
        let (mut c, mut d) = e[j];
        if rng.below(2) == 1 {
            std::mem::swap(&mut c, &mut d);
        }
        if a == d || c == b {
            continue;
        }
        let (n1, n2) = (norm(a, d), norm(c, b));
        if n1 == n2 || set.contains(&n1) || set.contains(&n2) {
            continue;
        }
        set.remove(&e[i]);
        set.remove(&e[j]);
        set.insert(n1);
        set.insert(n2);
        e[i] = n1;
        e[j] = n2;
    }
    e.sort_unstable();
    e
}

/// One null graph of the chosen family, matched to `adj`.
pub fn null_graph(adj: &Adj, cfg: &NullConfig, seed: u64) -> Adj {
    let n = adj.len();
    let edges = edges_of(adj);
    let e = match cfg.model {
        NullModel::Gnm => gnm(n, edges.len(), seed),
        NullModel::DegreePreserving => rewire(&edges, cfg.swaps_per_edge * edges.len(), seed),
    };
    adj_from_edges(n, &e)
}

/// Statistic `stat` measured on `cfg.samples` null graphs (graph `i` uses
/// seed `cfg.seed + i`). Empty when disabled.
pub fn null_statistics<F: Fn(&Adj) -> f64>(adj: &Adj, cfg: &NullConfig, stat: F) -> Vec<f64> {
    if !cfg.enabled {
        return Vec::new();
    }
    (0..cfg.samples as u64)
        .map(|i| stat(&null_graph(adj, cfg, cfg.seed.wrapping_add(i))))
        .collect()
}

/// Empirical one-sided p-value `(1 + #{T_null >= T_obs}) / (1 + B)`; never 0.
pub fn empirical_p(observed: f64, null: &[f64]) -> f64 {
    let ge = null.iter().filter(|&&t| t >= observed).count();
    (1 + ge) as f64 / (1 + null.len()) as f64
}

/// Benjamini-Hochberg adjusted p-values (q-values), in input order:
/// `q_(i) = min_{j >= i} p_(j) * m / j` over the ascending order, capped at 1.
pub fn bh_adjust(p: &[f64]) -> Vec<f64> {
    let m = p.len();
    let mut idx: Vec<usize> = (0..m).collect();
    idx.sort_by(|&a, &b| p[a].total_cmp(&p[b]).then(a.cmp(&b)));
    let mut q = vec![0.0; m];
    let mut running = 1.0f64;
    for (rank, &i) in idx.iter().enumerate().rev() {
        running = running.min(p[i] * m as f64 / (rank + 1) as f64);
        q[i] = running;
    }
    q
}

/// BH step-up rejection at false-discovery rate `alpha`, in input order.
pub fn bh_reject(p: &[f64], alpha: f64) -> Vec<bool> {
    bh_adjust(p).iter().map(|&q| q <= alpha).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::community::tests::KARATE;
    use crate::community::{communities, CommunityConfig};
    use crate::csr_of;

    fn degrees(e: &[(usize, usize)], n: usize) -> Vec<usize> {
        let mut d = vec![0; n];
        for &(a, b) in e {
            d[a] += 1;
            d[b] += 1;
        }
        d
    }

    #[test]
    fn p_value_formula() {
        let null = [1.0, 2.0, 3.0, 4.0];
        assert_eq!(empirical_p(3.0, &null), 3.0 / 5.0);
        assert_eq!(empirical_p(10.0, &null), 1.0 / 5.0);
        assert_eq!(empirical_p(0.0, &null), 1.0);
        assert_eq!(empirical_p(5.0, &[]), 1.0);
    }

    #[test]
    fn bh_textbook_examples() {
        let q = bh_adjust(&[0.01, 0.04, 0.03, 0.005]);
        let want = [0.02, 0.04, 0.04, 0.02];
        for (a, b) in q.iter().zip(want) {
            assert!((a - b).abs() < 1e-12, "{q:?}");
        }
        // Benjamini & Hochberg (1995) worked example: 15 p-values, q = 0.05
        // rejects exactly the four smallest.
        let p = [
            0.0001, 0.0004, 0.0019, 0.0095, 0.0201, 0.0278, 0.0298, 0.0344, 0.0459, 0.3240, 0.4262,
            0.5719, 0.6528, 0.7590, 1.000,
        ];
        let rej = bh_reject(&p, 0.05);
        assert_eq!(rej.iter().filter(|&&r| r).count(), 4);
        assert!(rej[..4].iter().all(|&r| r));
        let mut shuffled = p;
        shuffled.reverse();
        assert_eq!(bh_reject(&shuffled, 0.05).iter().filter(|&&r| r).count(), 4);
    }

    #[test]
    fn gnm_is_simple_with_exact_edge_count_and_seeded() {
        let e = gnm(20, 40, 3);
        assert_eq!(e.len(), 40);
        assert!(e.iter().all(|&(a, b)| a < b && b < 20));
        assert_eq!(e, gnm(20, 40, 3));
        assert_ne!(e, gnm(20, 40, 4));
        assert_eq!(gnm(5, 100, 1).len(), 10);
        assert_eq!(gnm(10, 40, 1).len(), 40);
    }

    #[test]
    fn rewire_preserves_degrees_and_changes_edges() {
        let before = KARATE.to_vec();
        let after = rewire(&before, 2000, 11);
        assert_eq!(degrees(&before, 34), degrees(&after, 34));
        let set: HashSet<_> = after.iter().collect();
        assert_eq!(set.len(), after.len(), "no repeated edges");
        assert!(after.iter().all(|&(a, b)| a < b));
        assert_ne!(before, after);
        assert_eq!(after, rewire(&before, 2000, 11));
    }

    #[test]
    fn karate_modularity_is_significant_against_degree_preserving_null() {
        let adj = adj_from_edges(34, &KARATE);
        let q = |a: &Adj| {
            communities(&csr_of(a), &CommunityConfig::default())
                .unwrap()
                .modularity
        };
        let obs = q(&adj);
        let cfg = NullConfig {
            samples: 99,
            seed: 5,
            ..NullConfig::default()
        };
        let nulls = null_statistics(&adj, &cfg, q);
        assert_eq!(nulls.len(), 99);
        let p = empirical_p(obs, &nulls);
        assert!(p <= 0.05, "p = {p}");
        assert_eq!(nulls, null_statistics(&adj, &cfg, q));
        let off = NullConfig {
            enabled: false,
            ..cfg
        };
        assert!(null_statistics(&adj, &off, q).is_empty());
    }
}
