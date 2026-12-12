//! Personalized PageRank by forward push (Andersen, Chung, Lang).
use cortex_graph::{undirected_simple, Graph};
use std::collections::VecDeque;

#[derive(Debug, Clone)]
pub struct PprConfig {
    pub enabled: bool,
    /// Teleport (restart) probability, in (0, 1).
    pub alpha: f64,
    /// Residual threshold per unit of degree: a node is pushed while
    /// `residual > epsilon * max(degree, 1)`.
    pub epsilon: f64,
}

impl Default for PprConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            alpha: 0.15,
            epsilon: 1e-6,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PprResult {
    /// Approximate PPR per node (a lower bound of the exact value).
    pub p: Vec<f64>,
    /// Mass not yet pushed, per node.
    pub residual: Vec<f64>,
    /// Sum of `residual`; `sum(p) + residual_mass == 1`.
    pub residual_mass: f64,
    pub pushes: usize,
}

/// PPR from `seeds` (restart distribution uniform over the distinct, valid
/// seeds) over the undirected view of `g`, walking uniformly over neighbours.
///
/// Residual bound: for every node `v`, `0 <= ppr(v) - p(v) <= epsilon *
/// max(degree(v), 1)` (undirected graphs). Returns `None` when disabled or
/// when no seed is a valid node.
pub fn personalized_pagerank<G: Graph>(
    g: &G,
    seeds: &[usize],
    cfg: &PprConfig,
) -> Option<PprResult> {
    if !cfg.enabled {
        return None;
    }
    let adj = undirected_simple(g);
    ppr_adj(&adj, seeds, cfg)
}

/// Same as [`personalized_pagerank`] over an adjacency.
pub fn ppr_adj(adj: &[Vec<usize>], seeds: &[usize], cfg: &PprConfig) -> Option<PprResult> {
    if !cfg.enabled {
        return None;
    }
    let n = adj.len();
    let mut seeds: Vec<usize> = seeds.iter().copied().filter(|&s| s < n).collect();
    seeds.sort_unstable();
    seeds.dedup();
    if seeds.is_empty() {
        return None;
    }
    let mut p = vec![0.0f64; n];
    let mut r = vec![0.0f64; n];
    let share = 1.0 / seeds.len() as f64;
    let mut queue: VecDeque<usize> = VecDeque::new();
    let mut queued = vec![false; n];
    for &s in &seeds {
        r[s] = share;
        queue.push_back(s);
        queued[s] = true;
    }
    let mut pushes = 0usize;
    while let Some(u) = queue.pop_front() {
        queued[u] = false;
        let deg = adj[u].len();
        if r[u] <= cfg.epsilon * deg.max(1) as f64 {
            continue;
        }
        pushes += 1;
        let ru = r[u];
        r[u] = 0.0;
        if deg == 0 {
            p[u] += ru;
            continue;
        }
        p[u] += cfg.alpha * ru;
        let each = (1.0 - cfg.alpha) * ru / deg as f64;
        for &v in &adj[u] {
            r[v] += each;
            if !queued[v] && r[v] > cfg.epsilon * adj[v].len().max(1) as f64 {
                queued[v] = true;
                queue.push_back(v);
            }
        }
    }
    let residual_mass = r.iter().sum();
    Some(PprResult {
        p,
        residual: r,
        residual_mass,
        pushes,
    })
}

/// Indices of the `k` largest scores, descending; ties by ascending index.
pub fn top_k(scores: &[f64], k: usize) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..scores.len()).collect();
    idx.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then(a.cmp(&b)));
    idx.truncate(k);
    idx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adj_from_edges;

    fn power_iteration(adj: &[Vec<usize>], seed: usize, alpha: f64) -> Vec<f64> {
        let n = adj.len();
        let mut pi = vec![0.0; n];
        pi[seed] = 1.0;
        for _ in 0..3000 {
            let mut next = vec![0.0; n];
            next[seed] += alpha;
            for u in 0..n {
                let d = adj[u].len();
                if d == 0 {
                    next[u] += (1.0 - alpha) * pi[u];
                    continue;
                }
                for &v in &adj[u] {
                    next[v] += (1.0 - alpha) * pi[u] / d as f64;
                }
            }
            pi = next;
        }
        pi
    }

    fn sample() -> Vec<Vec<usize>> {
        adj_from_edges(
            7,
            &[
                (0, 1),
                (0, 2),
                (1, 2),
                (2, 3),
                (3, 4),
                (4, 5),
                (4, 6),
                (5, 6),
                (3, 5),
            ],
        )
    }

    #[test]
    fn matches_power_iteration_within_epsilon_bound() {
        let adj = sample();
        for &eps in &[1e-3, 1e-5, 1e-8] {
            let cfg = PprConfig {
                enabled: true,
                alpha: 0.2,
                epsilon: eps,
            };
            let res = ppr_adj(&adj, &[0], &cfg).unwrap();
            let exact = power_iteration(&adj, 0, 0.2);
            for v in 0..adj.len() {
                let gap = exact[v] - res.p[v];
                assert!(gap >= -1e-12, "p must be a lower bound: {gap}");
                assert!(
                    gap <= eps * adj[v].len() as f64 + 1e-12,
                    "eps={eps} v={v} gap={gap}"
                );
            }
            let total: f64 = res.p.iter().sum::<f64>() + res.residual_mass;
            assert!((total - 1.0).abs() < 1e-12);
        }
    }

    #[test]
    fn tight_epsilon_converges_to_power_iteration() {
        let adj = sample();
        let cfg = PprConfig {
            enabled: true,
            alpha: 0.15,
            epsilon: 1e-12,
        };
        let res = ppr_adj(&adj, &[3], &cfg).unwrap();
        let exact = power_iteration(&adj, 3, 0.15);
        for v in 0..adj.len() {
            assert!((exact[v] - res.p[v]).abs() < 1e-9);
        }
    }

    #[test]
    fn isolated_seed_keeps_all_mass_and_disabled_returns_none() {
        let adj = adj_from_edges(3, &[(0, 1)]);
        let res = ppr_adj(&adj, &[2], &PprConfig::default()).unwrap();
        assert!((res.p[2] - 1.0).abs() < 1e-12);
        let off = PprConfig {
            enabled: false,
            ..PprConfig::default()
        };
        assert!(ppr_adj(&adj, &[0], &off).is_none());
        assert!(ppr_adj(&adj, &[99], &PprConfig::default()).is_none());
    }

    #[test]
    fn top_k_orders_descending_with_index_ties() {
        assert_eq!(top_k(&[0.1, 0.5, 0.5, 0.2], 3), vec![1, 2, 3]);
    }
}
