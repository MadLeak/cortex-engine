//! Selective forgetting (7.2): a note is an archive *candidate* when its
//! coreness is low, it has gone unused for N half-lives, and it is not a
//! bridge. Everything decays; only what is peripheral, idle and not a
//! connector is proposed. Proposals only: nothing is archived here.
use crate::wgraph::Ops;
use cortex_stats::betweenness::{betweenness_adj, BetweennessConfig};
use cortex_stats::Adj;

#[derive(Debug, Clone)]
pub struct ForgetConfig {
    pub enabled: bool,
    /// Candidates need `coreness <= max_core`.
    pub max_core: usize,
    /// Candidates need `idle >= idle_half_lives` half-lives without use.
    pub idle_half_lives: f64,
    pub half_life_days: f64,
    /// A note is a bridge when its betweenness is at least this fraction of
    /// the maximum, or when its neighbours span more than one community.
    pub bridge_fraction: f64,
    /// BFS sources for the sampled betweenness.
    pub bc_sources: usize,
    /// At most this many candidates per cycle (the budget).
    pub max_candidates: usize,
    pub seed: u64,
}

impl Default for ForgetConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_core: 1,
            idle_half_lives: 4.0,
            half_life_days: 30.0,
            bridge_fraction: 0.05,
            bc_sources: 32,
            max_candidates: 10,
            seed: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ForgetCandidate {
    pub node: usize,
    pub coreness: usize,
    pub idle_half_lives: f64,
    pub betweenness: f64,
}

/// `last_touch[i]` is the day note `i` was last used (or created), `now`
/// the current day. `labels` (optional) lets a note whose neighbours span
/// several communities count as a bridge. Ordered by idleness (longest
/// first, then node id), cut to `max_candidates`. Empty when disabled.
pub fn candidates(
    adj: &Adj,
    labels: Option<&[usize]>,
    last_touch: &[f64],
    now: f64,
    cfg: &ForgetConfig,
    ops: &mut Ops,
) -> Vec<ForgetCandidate> {
    if !cfg.enabled || adj.is_empty() {
        return Vec::new();
    }
    let n = adj.len();
    let csr = cortex_stats::csr_of(adj);
    let core = cortex_graph::core_numbers(&csr);
    let bc = betweenness_adj(
        adj,
        &BetweennessConfig {
            enabled: true,
            sources: cfg.bc_sources,
            seed: cfg.seed,
        },
    );
    ops.add(cfg.bc_sources.min(n) * (n + adj.iter().map(Vec::len).sum::<usize>()));
    let bmax = bc.iter().copied().fold(0.0, f64::max);
    let mut out = Vec::new();
    for u in 0..n {
        let idle = (now - last_touch[u]) / cfg.half_life_days;
        if core[u] > cfg.max_core || idle < cfg.idle_half_lives {
            continue;
        }
        let spans = labels.is_some_and(|l| {
            let mut it = adj[u].iter().map(|&v| l[v]);
            it.next().is_some_and(|first| it.any(|x| x != first))
        });
        let central = bmax > 0.0 && bc[u] >= cfg.bridge_fraction * bmax;
        if spans || central {
            continue;
        }
        out.push(ForgetCandidate {
            node: u,
            coreness: core[u],
            idle_half_lives: idle,
            betweenness: bc[u],
        });
    }
    out.sort_by(|a, b| {
        b.idle_half_lives
            .total_cmp(&a.idle_half_lives)
            .then(a.node.cmp(&b.node))
    });
    out.truncate(cfg.max_candidates);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortex_stats::adj_from_edges;

    fn on() -> ForgetConfig {
        ForgetConfig {
            enabled: true,
            bc_sources: usize::MAX,
            ..Default::default()
        }
    }

    // Two triangles {0,1,2} and {4,5,6} joined by the path 2-3-4, and a
    // leaf 7 hanging off 0.
    fn g() -> Adj {
        adj_from_edges(
            8,
            &[
                (0, 1),
                (1, 2),
                (0, 2),
                (2, 3),
                (3, 4),
                (4, 5),
                (5, 6),
                (4, 6),
                (0, 7),
            ],
        )
    }

    #[test]
    fn disabled_is_empty() {
        let a = g();
        let t = vec![0.0; 8];
        assert!(candidates(
            &a,
            None,
            &t,
            1e6,
            &ForgetConfig::default(),
            &mut Ops::default()
        )
        .is_empty());
    }

    #[test]
    fn idle_peripheral_leaf_is_a_candidate_but_the_bridge_is_not() {
        let a = g();
        // everything idle for 10 half-lives
        let t = vec![0.0; 8];
        let c = candidates(&a, None, &t, 300.0, &on(), &mut Ops::default());
        let nodes: Vec<usize> = c.iter().map(|x| x.node).collect();
        assert!(nodes.contains(&7), "{nodes:?}");
        assert!(!nodes.contains(&3), "bridge must be kept: {nodes:?}");
        assert!(!nodes.contains(&2) && !nodes.contains(&4));
        // triangle members have coreness 2 > max_core
        assert!(!nodes.contains(&1) && !nodes.contains(&5));
    }

    #[test]
    fn recently_used_notes_are_kept() {
        let a = g();
        let mut t = vec![0.0; 8];
        t[7] = 299.0;
        let c = candidates(&a, None, &t, 300.0, &on(), &mut Ops::default());
        assert!(c.iter().all(|x| x.node != 7));
    }

    #[test]
    fn community_spanning_neighbours_make_a_bridge() {
        let a = adj_from_edges(4, &[(0, 1), (0, 2), (0, 3)]);
        let t = vec![0.0; 4];
        let cfg = ForgetConfig {
            max_core: 5,
            bridge_fraction: 2.0,
            ..on()
        };
        let labels = [0usize, 0, 1, 1];
        let c = candidates(&a, Some(&labels), &t, 1e4, &cfg, &mut Ops::default());
        assert!(c.iter().all(|x| x.node != 0));
        assert_eq!(c.len(), 3);
    }

    #[test]
    fn budget_and_order() {
        let a = adj_from_edges(6, &[(0, 1), (2, 3), (4, 5)]);
        let t = [0.0, 10.0, 20.0, 30.0, 40.0, 50.0];
        let cfg = ForgetConfig {
            max_candidates: 2,
            idle_half_lives: 0.0,
            ..on()
        };
        let c = candidates(&a, None, &t, 100.0, &cfg, &mut Ops::default());
        assert_eq!(c.iter().map(|x| x.node).collect::<Vec<_>>(), vec![0, 1]);
    }
}
