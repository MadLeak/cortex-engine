//! Louvain community detection: weighted local moving in a seeded random
//! node order, then aggregation of communities into super-nodes, repeated
//! until no node moves. (The cortex-graph `local_moving` is unweighted and
//! cannot run on aggregated graphs, so the weighted phase lives here.)
use crate::rng::Rng;
use cortex_graph::{modularity, undirected_simple, Graph};
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct CommunityConfig {
    pub enabled: bool,
    /// Resolution gamma of the generalised modularity optimised (1.0 = Newman).
    pub resolution: f64,
    pub seed: u64,
    /// Cap on aggregation levels.
    pub max_levels: usize,
}

impl Default for CommunityConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            resolution: 1.0,
            seed: 0,
            max_levels: 32,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Communities {
    /// Label per node, 0.. in order of first appearance.
    pub labels: Vec<usize>,
    pub count: usize,
    /// Newman modularity (resolution 1) of `labels`, as computed by
    /// `cortex_graph::modularity`.
    pub modularity: f64,
    pub levels: usize,
}

/// Weighted graph with self-loops. `loops[i]` is the internal weight of
/// super-node `i` (each internal edge counted once).
struct Wg {
    adj: Vec<Vec<(usize, f64)>>,
    loops: Vec<f64>,
    deg: Vec<f64>,
    m2: f64,
}

impl Wg {
    fn new(adj: Vec<Vec<(usize, f64)>>, loops: Vec<f64>) -> Self {
        let deg: Vec<f64> = adj
            .iter()
            .zip(&loops)
            .map(|(l, &lp)| l.iter().map(|&(_, w)| w).sum::<f64>() + 2.0 * lp)
            .collect();
        let m2 = deg.iter().sum();
        Self {
            adj,
            loops,
            deg,
            m2,
        }
    }
}

/// One local-moving phase. Returns the community of every node (labels are
/// node ids, not renumbered) and whether any node moved.
fn local_move(g: &Wg, gamma: f64, rng: &mut Rng) -> (Vec<usize>, bool) {
    let n = g.adj.len();
    let mut comm: Vec<usize> = (0..n).collect();
    let mut tot: Vec<f64> = g.deg.clone();
    let mut order: Vec<usize> = (0..n).collect();
    rng.shuffle(&mut order);
    let mut w_to = vec![0.0f64; n];
    let mut any = false;
    for _ in 0..100 {
        let mut moved = false;
        for &i in &order {
            let ci = comm[i];
            let mut touched: Vec<usize> = Vec::new();
            for &(j, w) in &g.adj[i] {
                let cj = comm[j];
                if w_to[cj] == 0.0 {
                    touched.push(cj);
                }
                w_to[cj] += w;
            }
            tot[ci] -= g.deg[i];
            let gain =
                |c: usize, w_to: &[f64], tot: &[f64]| w_to[c] - gamma * g.deg[i] * tot[c] / g.m2;
            let mut best = ci;
            let mut best_gain = gain(ci, &w_to, &tot);
            for &c in &touched {
                let cand = gain(c, &w_to, &tot);
                if cand > best_gain + 1e-12 {
                    best_gain = cand;
                    best = c;
                }
            }
            tot[best] += g.deg[i];
            if best != ci {
                comm[i] = best;
                moved = true;
                any = true;
            }
            w_to[ci] = 0.0;
            for &c in &touched {
                w_to[c] = 0.0;
            }
        }
        if !moved {
            break;
        }
    }
    (comm, any)
}

/// Renumbers labels 0.. in order of first appearance; returns count.
fn renumber(labels: &mut [usize]) -> usize {
    let mut map: BTreeMap<usize, usize> = BTreeMap::new();
    for l in labels.iter_mut() {
        let next = map.len();
        *l = *map.entry(*l).or_insert(next);
    }
    map.len()
}

fn aggregate(g: &Wg, comm: &[usize], k: usize) -> Wg {
    let mut loops = vec![0.0f64; k];
    let mut between: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for (u, l) in g.adj.iter().enumerate() {
        loops[comm[u]] += g.loops[u];
        for &(v, w) in l {
            let (cu, cv) = (comm[u], comm[v]);
            if cu == cv {
                loops[cu] += w / 2.0;
            } else if cu < cv {
                *between.entry((cu, cv)).or_insert(0.0) += w;
            }
        }
    }
    let mut adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); k];
    for (&(a, b), &w) in &between {
        adj[a].push((b, w));
        adj[b].push((a, w));
    }
    Wg::new(adj, loops)
}

/// Louvain over the undirected view of `g`. Deterministic for a given seed.
/// Returns `None` when disabled.
pub fn communities<G: Graph>(g: &G, cfg: &CommunityConfig) -> Option<Communities> {
    if !cfg.enabled {
        return None;
    }
    let simple = undirected_simple(g);
    let n = simple.len();
    let adj: Vec<Vec<(usize, f64)>> = simple
        .iter()
        .map(|l| l.iter().map(|&v| (v, 1.0)).collect())
        .collect();
    let mut level_graph = Wg::new(adj, vec![0.0; n]);
    let mut labels: Vec<usize> = (0..n).collect();
    let mut rng = Rng::new(cfg.seed);
    let mut levels = 0;
    if level_graph.m2 > 0.0 {
        for _ in 0..cfg.max_levels {
            let (mut comm, moved) = local_move(&level_graph, cfg.resolution, &mut rng);
            if !moved {
                break;
            }
            let k = renumber(&mut comm);
            for l in labels.iter_mut() {
                *l = comm[*l];
            }
            levels += 1;
            level_graph = aggregate(&level_graph, &comm, k);
        }
    }
    let count = renumber(&mut labels);
    let q = modularity(g, &labels);
    Some(Communities {
        labels,
        count,
        modularity: q,
        levels,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{adj_from_edges, csr_of};

    pub(crate) const KARATE: [(usize, usize); 78] = [
        (0, 1),
        (0, 2),
        (0, 3),
        (0, 4),
        (0, 5),
        (0, 6),
        (0, 7),
        (0, 8),
        (0, 10),
        (0, 11),
        (0, 12),
        (0, 13),
        (0, 17),
        (0, 19),
        (0, 21),
        (0, 31),
        (1, 2),
        (1, 3),
        (1, 7),
        (1, 13),
        (1, 17),
        (1, 19),
        (1, 21),
        (1, 30),
        (2, 3),
        (2, 7),
        (2, 8),
        (2, 9),
        (2, 13),
        (2, 27),
        (2, 28),
        (2, 32),
        (3, 7),
        (3, 12),
        (3, 13),
        (4, 6),
        (4, 10),
        (5, 6),
        (5, 10),
        (5, 16),
        (6, 16),
        (8, 30),
        (8, 32),
        (8, 33),
        (9, 33),
        (13, 33),
        (14, 32),
        (14, 33),
        (15, 32),
        (15, 33),
        (18, 32),
        (18, 33),
        (19, 33),
        (20, 32),
        (20, 33),
        (22, 32),
        (22, 33),
        (23, 25),
        (23, 27),
        (23, 29),
        (23, 32),
        (23, 33),
        (24, 25),
        (24, 27),
        (24, 31),
        (25, 31),
        (26, 29),
        (26, 33),
        (27, 33),
        (28, 31),
        (28, 33),
        (29, 32),
        (29, 33),
        (30, 32),
        (30, 33),
        (31, 32),
        (31, 33),
        (32, 33),
    ];

    fn two_cliques() -> crate::Adj {
        let mut e = Vec::new();
        for a in 0..6 {
            for b in a + 1..6 {
                e.push((a, b));
                e.push((a + 6, b + 6));
            }
        }
        e.push((0, 6));
        adj_from_edges(12, &e)
    }

    #[test]
    fn recovers_two_planted_cliques() {
        let adj = two_cliques();
        let g = csr_of(&adj);
        for seed in 0..10 {
            let cfg = CommunityConfig {
                seed,
                ..CommunityConfig::default()
            };
            let c = communities(&g, &cfg).unwrap();
            assert_eq!(c.count, 2, "seed {seed}");
            assert!(c.labels[..6].iter().all(|&l| l == c.labels[0]));
            assert!(c.labels[6..].iter().all(|&l| l == c.labels[6]));
            assert_ne!(c.labels[0], c.labels[6]);
            assert!((c.modularity - modularity(&g, &c.labels)).abs() < 1e-15);
            assert!(c.modularity > 0.4);
        }
    }

    #[test]
    fn same_seed_same_output() {
        let g = csr_of(&adj_from_edges(34, &KARATE));
        let cfg = CommunityConfig {
            seed: 42,
            ..CommunityConfig::default()
        };
        assert_eq!(communities(&g, &cfg), communities(&g, &cfg));
    }

    #[test]
    fn karate_modularity_beats_threshold_for_every_seed() {
        let g = csr_of(&adj_from_edges(34, &KARATE));
        assert_eq!(cortex_graph::degree_stats(&g).edges, 156, "directed arcs");
        let mut best = 0.0f64;
        for seed in 0..20 {
            let cfg = CommunityConfig {
                seed,
                ..CommunityConfig::default()
            };
            let c = communities(&g, &cfg).unwrap();
            assert!(c.modularity > 0.37, "seed {seed}: {}", c.modularity);
            assert!((3..=5).contains(&c.count), "seed {seed}: {}", c.count);
            best = best.max(c.modularity);
        }
        assert!(best > 0.41, "best {best}");
    }

    #[test]
    fn resolution_controls_granularity() {
        let g = csr_of(&adj_from_edges(34, &KARATE));
        let at = |r: f64| {
            communities(
                &g,
                &CommunityConfig {
                    resolution: r,
                    seed: 1,
                    ..CommunityConfig::default()
                },
            )
            .unwrap()
            .count
        };
        assert!(at(0.2) < at(3.0));
    }

    #[test]
    fn edgeless_and_disabled() {
        let g = csr_of(&adj_from_edges(4, &[]));
        let c = communities(&g, &CommunityConfig::default()).unwrap();
        assert_eq!(c.count, 4);
        assert_eq!(c.modularity, 0.0);
        let off = CommunityConfig {
            enabled: false,
            ..CommunityConfig::default()
        };
        assert!(communities(&g, &off).is_none());
    }
}
