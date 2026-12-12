//! Suggested links (7.2): open triads two hops from the notes touched this
//! cycle, scored with Adamic-Adar, top-K per cycle. A pair is never tested
//! against the whole graph; candidates only come from the neighbourhood of
//! the focus notes. Proposals only.
use crate::wgraph::{pair, Ops, Pair};
use cortex_stats::linkpred::{adamic_adar, common_neighbours};
use cortex_stats::Adj;
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub struct SuggestConfig {
    pub enabled: bool,
    /// Suggestions per cycle.
    pub top_k: usize,
    pub min_score: f64,
    /// Ranking multiplier for pairs with an endpoint of degree <= 1 (the
    /// homeostasis loop raises it when orphans grow).
    pub low_degree_boost: f64,
    /// Cap on candidate pairs examined per call (the cycle budget).
    pub max_pairs: usize,
}

impl Default for SuggestConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            top_k: 10,
            min_score: 0.0,
            low_degree_boost: 1.0,
            max_pairs: 5000,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub pair: Pair,
    /// Adamic-Adar score (evidence).
    pub score: f64,
    pub common_neighbours: usize,
    /// Score used for ranking (`score` times the low-degree boost).
    pub rank_score: f64,
    pub same_community: Option<bool>,
}

/// Open-triad suggestions around `focus`: non-adjacent `(x, z)` with `x` in
/// focus and a common neighbour. Best `rank_score` first, ties by pair.
/// Empty when disabled.
pub fn suggest(
    adj: &Adj,
    focus: &[usize],
    labels: Option<&[usize]>,
    cfg: &SuggestConfig,
    ops: &mut Ops,
) -> Vec<Suggestion> {
    if !cfg.enabled {
        return Vec::new();
    }
    let mut seen: BTreeSet<Pair> = BTreeSet::new();
    'outer: for &x in focus {
        for &y in &adj[x] {
            for &z in &adj[y] {
                ops.add(1);
                if z == x || adj[x].binary_search(&z).is_ok() {
                    continue;
                }
                seen.insert(pair(x, z));
                if seen.len() >= cfg.max_pairs {
                    break 'outer;
                }
            }
        }
    }
    let mut out: Vec<Suggestion> = seen
        .into_iter()
        .filter_map(|(a, b)| {
            let score = adamic_adar(adj, a, b);
            ops.add(adj[a].len() + adj[b].len());
            if score < cfg.min_score || score <= 0.0 {
                return None;
            }
            let low = adj[a].len() <= 1 || adj[b].len() <= 1;
            Some(Suggestion {
                pair: (a, b),
                score,
                common_neighbours: common_neighbours(adj, a, b),
                rank_score: if low {
                    score * cfg.low_degree_boost
                } else {
                    score
                },
                same_community: labels.map(|l| l[a] == l[b]),
            })
        })
        .collect();
    out.sort_by(|p, q| {
        q.rank_score
            .total_cmp(&p.rank_score)
            .then(p.pair.cmp(&q.pair))
    });
    out.truncate(cfg.top_k);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortex_stats::adj_from_edges;

    fn on() -> SuggestConfig {
        SuggestConfig {
            enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn open_triad_is_scored_with_adamic_adar() {
        // 0-1, 1-2: the open triad 0-2 through 1 (degree 2).
        let a = adj_from_edges(3, &[(0, 1), (1, 2)]);
        let s = suggest(&a, &[0], None, &on(), &mut Ops::default());
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].pair, (0, 2));
        assert!((s[0].score - 1.0 / 2f64.ln()).abs() < 1e-12);
        assert_eq!(s[0].common_neighbours, 1);
    }

    #[test]
    fn closed_triads_and_existing_edges_are_not_suggested() {
        let a = adj_from_edges(3, &[(0, 1), (1, 2), (0, 2)]);
        assert!(suggest(&a, &[0, 1, 2], None, &on(), &mut Ops::default()).is_empty());
    }

    #[test]
    fn top_k_ranks_by_score_and_is_local() {
        // 0 reaches 3 through two hubs-of-two (1 and 2): two common
        // neighbours beat 0-4 through one.
        let a = adj_from_edges(6, &[(0, 1), (0, 2), (1, 3), (2, 3), (1, 4), (5, 5), (4, 4)]);
        let s = suggest(&a, &[0], None, &on(), &mut Ops::default());
        assert_eq!(s[0].pair, (0, 3));
        assert!(s.iter().any(|x| x.pair == (0, 4)));
        // focus on a far node examines nothing near 0
        let s2 = suggest(&a, &[5], None, &on(), &mut Ops::default());
        assert!(s2.is_empty());
        let k1 = SuggestConfig { top_k: 1, ..on() };
        assert_eq!(suggest(&a, &[0], None, &k1, &mut Ops::default()).len(), 1);
    }

    #[test]
    fn boost_promotes_low_degree_endpoints_and_disabled_is_empty() {
        // 0-1, 1-2, 1-3, 3-4, 3-5, 5-6: from 1, candidates 1-4,1-5 (via 3)
        // and 0-2, 0-3, 2-3 (via 1).
        let a = adj_from_edges(7, &[(0, 1), (1, 2), (1, 3), (3, 4), (3, 5), (5, 6)]);
        let plain = suggest(&a, &[0, 2], None, &on(), &mut Ops::default());
        assert!(plain.iter().all(|s| s.rank_score == s.score));
        let boosted = suggest(
            &a,
            &[0, 2, 4],
            None,
            &SuggestConfig {
                low_degree_boost: 10.0,
                ..on()
            },
            &mut Ops::default(),
        );
        assert!(boosted[0].rank_score > boosted[0].score);
        assert!(suggest(
            &a,
            &[0],
            None,
            &SuggestConfig::default(),
            &mut Ops::default()
        )
        .is_empty());
    }

    #[test]
    fn pair_budget_bounds_the_work() {
        let mut e = Vec::new();
        for i in 1..50 {
            e.push((0, i));
        }
        let a = adj_from_edges(50, &e);
        let cfg = SuggestConfig {
            max_pairs: 10,
            top_k: 100,
            ..on()
        };
        let s = suggest(&a, &[1], None, &cfg, &mut Ops::default());
        assert!(s.len() <= 10);
    }

    #[test]
    fn reports_community_agreement() {
        let a = adj_from_edges(3, &[(0, 1), (1, 2)]);
        let s = suggest(&a, &[0], Some(&[0, 0, 1]), &on(), &mut Ops::default());
        assert_eq!(s[0].same_community, Some(false));
    }
}
