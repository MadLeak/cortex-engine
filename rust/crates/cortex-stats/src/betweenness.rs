//! Betweenness centrality by Brandes' algorithm with optional source sampling.
use crate::rng::Rng;
use cortex_graph::{undirected_simple, Graph};
use std::collections::VecDeque;

#[derive(Debug, Clone)]
pub struct BetweennessConfig {
    pub enabled: bool,
    /// Number of BFS sources. Exact (all nodes) when `sources >= n`.
    pub sources: usize,
    pub seed: u64,
}

impl Default for BetweennessConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            sources: usize::MAX,
            seed: 0,
        }
    }
}

/// Betweenness of every node of the undirected view of `g` (each unordered
/// pair counted once). With sampled sources the dependencies are scaled by
/// `n / sources`, an unbiased estimator of the exact value. Empty when
/// disabled.
pub fn betweenness<G: Graph>(g: &G, cfg: &BetweennessConfig) -> Vec<f64> {
    if !cfg.enabled {
        return Vec::new();
    }
    betweenness_adj(&undirected_simple(g), cfg)
}

/// Same as [`betweenness`] over an adjacency.
pub fn betweenness_adj(adj: &[Vec<usize>], cfg: &BetweennessConfig) -> Vec<f64> {
    if !cfg.enabled {
        return Vec::new();
    }
    let n = adj.len();
    let mut bc = vec![0.0f64; n];
    if n == 0 {
        return bc;
    }
    let sources: Vec<usize> = if cfg.sources >= n {
        (0..n).collect()
    } else {
        let mut all: Vec<usize> = (0..n).collect();
        let mut rng = Rng::new(cfg.seed);
        for i in 0..cfg.sources {
            let j = i + rng.below(n - i);
            all.swap(i, j);
        }
        all.truncate(cfg.sources);
        all.sort_unstable();
        all
    };
    let mut sigma = vec![0.0f64; n];
    let mut dist = vec![-1i64; n];
    let mut delta = vec![0.0f64; n];
    for &s in &sources {
        sigma.fill(0.0);
        dist.fill(-1);
        delta.fill(0.0);
        sigma[s] = 1.0;
        dist[s] = 0;
        let mut stack: Vec<usize> = Vec::new();
        let mut queue = VecDeque::from([s]);
        while let Some(v) = queue.pop_front() {
            stack.push(v);
            for &w in &adj[v] {
                if dist[w] < 0 {
                    dist[w] = dist[v] + 1;
                    queue.push_back(w);
                }
                if dist[w] == dist[v] + 1 {
                    sigma[w] += sigma[v];
                }
            }
        }
        while let Some(w) = stack.pop() {
            for &v in &adj[w] {
                if dist[v] == dist[w] - 1 {
                    delta[v] += sigma[v] / sigma[w] * (1.0 + delta[w]);
                }
            }
            if w != s {
                bc[w] += delta[w];
            }
        }
    }
    let scale = n as f64 / sources.len() as f64 / 2.0;
    for b in &mut bc {
        *b *= scale;
    }
    bc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adj_from_edges;
    use crate::null::gnm;

    /// All-pairs BFS, then sum over pairs s<t of sigma_st(v)/sigma_st.
    fn brute_force(adj: &[Vec<usize>]) -> Vec<f64> {
        let n = adj.len();
        let mut dist = vec![vec![-1i64; n]; n];
        let mut sig = vec![vec![0.0f64; n]; n];
        for s in 0..n {
            dist[s][s] = 0;
            sig[s][s] = 1.0;
            let mut q = VecDeque::from([s]);
            while let Some(v) = q.pop_front() {
                for &w in &adj[v] {
                    if dist[s][w] < 0 {
                        dist[s][w] = dist[s][v] + 1;
                        q.push_back(w);
                    }
                    if dist[s][w] == dist[s][v] + 1 {
                        sig[s][w] += sig[s][v];
                    }
                }
            }
        }
        let mut bc = vec![0.0; n];
        for s in 0..n {
            for t in s + 1..n {
                if dist[s][t] < 0 {
                    continue;
                }
                for (v, b) in bc.iter_mut().enumerate() {
                    if v != s
                        && v != t
                        && dist[s][v] >= 0
                        && dist[v][t] >= 0
                        && dist[s][v] + dist[v][t] == dist[s][t]
                    {
                        *b += sig[s][v] * sig[v][t] / sig[s][t];
                    }
                }
            }
        }
        bc
    }

    #[test]
    fn path_and_star_known_values() {
        let path = adj_from_edges(5, &[(0, 1), (1, 2), (2, 3), (3, 4)]);
        let bc = betweenness_adj(&path, &BetweennessConfig::default());
        assert_eq!(bc, vec![0.0, 3.0, 4.0, 3.0, 0.0]);
        let star = adj_from_edges(5, &[(0, 1), (0, 2), (0, 3), (0, 4)]);
        let bc = betweenness_adj(&star, &BetweennessConfig::default());
        assert_eq!(bc, vec![6.0, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn exact_equals_brute_force_on_random_graphs() {
        for seed in 0..8u64 {
            let adj = adj_from_edges(14, &gnm(14, 22, seed));
            let exact = betweenness_adj(&adj, &BetweennessConfig::default());
            let brute = brute_force(&adj);
            for (a, b) in exact.iter().zip(&brute) {
                assert!((a - b).abs() < 1e-9, "seed {seed}: {a} vs {b}");
            }
        }
    }

    #[test]
    fn sources_at_least_n_is_exact_and_sampling_is_seeded() {
        let adj = adj_from_edges(14, &gnm(14, 22, 5));
        let all = betweenness_adj(&adj, &BetweennessConfig::default());
        let n_src = BetweennessConfig {
            sources: 14,
            ..BetweennessConfig::default()
        };
        assert_eq!(all, betweenness_adj(&adj, &n_src));
        let s = BetweennessConfig {
            sources: 6,
            seed: 9,
            enabled: true,
        };
        assert_eq!(betweenness_adj(&adj, &s), betweenness_adj(&adj, &s));
        let s2 = BetweennessConfig {
            seed: 10,
            ..s.clone()
        };
        assert_ne!(betweenness_adj(&adj, &s), betweenness_adj(&adj, &s2));
        let star = adj_from_edges(9, &(1..9).map(|i| (0, i)).collect::<Vec<_>>());
        let est = betweenness_adj(
            &star,
            &BetweennessConfig {
                sources: 4,
                seed: 1,
                enabled: true,
            },
        );
        assert!(est[0] > 0.0 && est[1..].iter().all(|&x| x == 0.0));
    }

    #[test]
    fn disabled_is_empty() {
        let adj = adj_from_edges(3, &[(0, 1)]);
        let off = BetweennessConfig {
            enabled: false,
            ..BetweennessConfig::default()
        };
        assert!(betweenness_adj(&adj, &off).is_empty());
    }
}
