//! Maturation proposals (7.2): promote a provisional note to consolidated
//! only with evidence: independent sessions that used it, significance of
//! that usage against what its overall popularity would give by chance
//! (empirical p-value, Benjamini-Hochberg across candidates) and its
//! centrality inside its own community (degree inside the community relative
//! to the best-connected in-community note of its own neighbourhood). Proposals only: the human
//! consolidates.
use crate::nullsample::{derive_seed, Binomial};
use crate::wgraph::Ops;
use cortex_stats::null::{bh_adjust, empirical_p};
use cortex_stats::Adj;

#[derive(Debug, Clone)]
pub struct MatureConfig {
    pub enabled: bool,
    /// Distinct sessions that must have used the note.
    pub min_sessions: usize,
    /// False-discovery rate over the candidates of a call.
    pub alpha: f64,
    pub null_samples: usize,
    /// In-community degree centrality (degree inside the community divided
    /// by the largest such degree there) must reach this.
    pub min_centrality: f64,
    pub seed: u64,
}

impl Default for MatureConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            min_sessions: 3,
            alpha: 0.05,
            null_samples: 999,
            min_centrality: 0.75,
            seed: 0,
        }
    }
}

/// Usage of one provisional note.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeUse {
    pub node: usize,
    /// Distinct sessions that used it.
    pub sessions: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Maturation {
    pub node: usize,
    pub sessions: usize,
    pub expected_sessions: f64,
    pub p: f64,
    pub q: f64,
    pub centrality: f64,
    pub community: usize,
}

/// `uses` are the provisional notes with usage, `total_sessions` the
/// number of sessions in the window and `mean_rate` the average share of
/// sessions that use a note (the null rate). Ordered by ascending q, then
/// descending centrality, then node. Empty when disabled.
pub fn propose(
    adj: &Adj,
    labels: &[usize],
    uses: &[NodeUse],
    total_sessions: usize,
    mean_rate: f64,
    cfg: &MatureConfig,
    ops: &mut Ops,
) -> Vec<Maturation> {
    if !cfg.enabled || total_sessions == 0 {
        return Vec::new();
    }
    let bin = Binomial::new(total_sessions, mean_rate);
    let mut cand: Vec<(&NodeUse, f64, f64, usize)> = Vec::new();
    for u in uses.iter().filter(|u| u.sessions >= cfg.min_sessions) {
        let null = bin.samples(cfg.null_samples, derive_seed(cfg.seed, u.node, 0));
        ops.add(cfg.null_samples);
        let p = empirical_p(u.sessions as f64, &null);
        let c = labels[u.node];
        let inside = adj[u.node].iter().filter(|&&v| labels[v] == c).count();
        ops.add(adj[u.node].len());
        cand.push((u, p, 0.0, inside));
    }
    let ps: Vec<f64> = cand.iter().map(|c| c.1).collect();
    let qs = bh_adjust(&ps);
    let mut out = Vec::new();
    for ((u, p, _, inside), q) in cand.into_iter().zip(qs) {
        let c = labels[u.node];
        // strongest in-community note of its own neighbourhood (itself and
        // its in-community neighbours): local, O(degree^2)
        let inside_of = |x: usize| adj[x].iter().filter(|&&w| labels[w] == c).count();
        let best = adj[u.node]
            .iter()
            .filter(|&&v| labels[v] == c)
            .map(|&v| inside_of(v))
            .chain(std::iter::once(inside))
            .max()
            .unwrap_or(0);
        ops.add(adj[u.node].iter().map(|&v| adj[v].len()).sum::<usize>());
        let centrality = if best == 0 {
            0.0
        } else {
            inside as f64 / best as f64
        };
        if q <= cfg.alpha && centrality >= cfg.min_centrality {
            out.push(Maturation {
                node: u.node,
                sessions: u.sessions,
                expected_sessions: bin.mean(),
                p,
                q,
                centrality,
                community: c,
            });
        }
    }
    out.sort_by(|a, b| {
        a.q.total_cmp(&b.q)
            .then(b.centrality.total_cmp(&a.centrality))
            .then(a.node.cmp(&b.node))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortex_stats::adj_from_edges;

    fn on() -> MatureConfig {
        MatureConfig {
            enabled: true,
            ..Default::default()
        }
    }

    // star centred on 0 plus a pendant chain, all one community
    fn g() -> (Adj, Vec<usize>) {
        let a = adj_from_edges(6, &[(0, 1), (0, 2), (0, 3), (0, 4), (4, 5)]);
        (a, vec![0; 6])
    }

    #[test]
    fn central_and_clearly_used_note_is_proposed() {
        let (a, l) = g();
        let uses = [
            NodeUse {
                node: 0,
                sessions: 20,
            },
            NodeUse {
                node: 5,
                sessions: 20,
            },
        ];
        let m = propose(&a, &l, &uses, 40, 0.05, &on(), &mut Ops::default());
        let nodes: Vec<usize> = m.iter().map(|x| x.node).collect();
        assert_eq!(nodes, vec![0]); // 5 is peripheral: centrality 0.5 < 0.75
        assert!((m[0].centrality - 1.0).abs() < 1e-12);
        assert!(m[0].q <= 0.05 && m[0].expected_sessions < 3.0);
    }

    #[test]
    fn too_few_sessions_or_chance_level_usage_is_not() {
        let (a, l) = g();
        let few = [NodeUse {
            node: 0,
            sessions: 2,
        }];
        assert!(propose(&a, &l, &few, 40, 0.05, &on(), &mut Ops::default()).is_empty());
        let chance = [NodeUse {
            node: 0,
            sessions: 3,
        }];
        assert!(propose(&a, &l, &chance, 40, 0.2, &on(), &mut Ops::default()).is_empty());
    }

    #[test]
    fn disabled_is_empty_and_output_is_deterministic() {
        let (a, l) = g();
        let uses = [NodeUse {
            node: 0,
            sessions: 20,
        }];
        assert!(propose(
            &a,
            &l,
            &uses,
            40,
            0.05,
            &MatureConfig::default(),
            &mut Ops::default()
        )
        .is_empty());
        assert_eq!(
            propose(&a, &l, &uses, 40, 0.05, &on(), &mut Ops::default()),
            propose(&a, &l, &uses, 40, 0.05, &on(), &mut Ops::default())
        );
    }
}
