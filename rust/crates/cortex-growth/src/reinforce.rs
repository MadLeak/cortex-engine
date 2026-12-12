//! Gated reinforcement (7.2): a co-activation only counts when it beats the
//! null expectation given how often each of the two notes is used.
//!
//! Null: across `S` sessions, note `u` appears in `a_u` of them and `v` in
//! `a_v`; if the two were independent the number of sessions containing both
//! is Binomial(S, (a_u/S)(a_v/S)). The p-value is the empirical upper tail
//! against seeded samples of that null (`cortex_stats::null::empirical_p`),
//! corrected across all tested pairs with Benjamini-Hochberg.
use crate::nullsample::{derive_seed, Binomial};
use crate::wgraph::{pair, Ops, Pair};
use cortex_stats::null::{bh_adjust, empirical_p};
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct ReinforceConfig {
    pub enabled: bool,
    /// False-discovery rate of the gate.
    pub alpha: f64,
    /// Null samples per pair (B); the smallest reachable p is 1/(1+B).
    pub null_samples: usize,
    /// Pairs seen together in fewer sessions are not tested at all.
    pub min_count: usize,
    /// Weight added per accepted pair.
    pub delta: f64,
    pub seed: u64,
}

impl Default for ReinforceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            alpha: 0.05,
            null_samples: 999,
            min_count: 2,
            delta: 1.0,
            seed: 0,
        }
    }
}

/// Session-level counts over a window of sessions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CoCounts {
    pub sessions: usize,
    pub node_sessions: BTreeMap<usize, usize>,
    pub pair_sessions: BTreeMap<Pair, usize>,
}

impl CoCounts {
    /// Counts each session once per note and per pair (duplicates inside a
    /// session are collapsed).
    pub fn from_sessions(sessions: &[Vec<usize>]) -> Self {
        let mut c = CoCounts {
            sessions: sessions.len(),
            ..Default::default()
        };
        for s in sessions {
            let mut s = s.clone();
            s.sort_unstable();
            s.dedup();
            for (i, &a) in s.iter().enumerate() {
                *c.node_sessions.entry(a).or_insert(0) += 1;
                for &b in &s[i + 1..] {
                    *c.pair_sessions.entry(pair(a, b)).or_insert(0) += 1;
                }
            }
        }
        c
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reinforcement {
    pub pair: Pair,
    pub observed: usize,
    pub expected: f64,
    pub p: f64,
    /// BH-adjusted p-value.
    pub q: f64,
    pub accepted: bool,
}

/// Tests every pair seen at least `min_count` times; returns one record per
/// tested pair in ascending pair order. Empty when disabled.
pub fn gate(counts: &CoCounts, cfg: &ReinforceConfig, ops: &mut Ops) -> Vec<Reinforcement> {
    let all: Vec<Pair> = counts.pair_sessions.keys().copied().collect();
    gate_subset(counts, &all, cfg, ops)
}

/// Same as [`gate`] but tests only `pairs` (ascending, deduplicated), the
/// ones with fresh evidence this cycle; BH runs over that family. The cost
/// is proportional to `pairs.len()`, not to the graph.
pub fn gate_subset(
    counts: &CoCounts,
    pairs: &[Pair],
    cfg: &ReinforceConfig,
    ops: &mut Ops,
) -> Vec<Reinforcement> {
    if !cfg.enabled || counts.sessions == 0 {
        return Vec::new();
    }
    let s = counts.sessions;
    let mut tested: Vec<(Pair, usize, f64, f64)> = Vec::new();
    for &(u, v) in pairs {
        let c = counts.pair_sessions.get(&(u, v)).copied().unwrap_or(0);
        if c < cfg.min_count {
            continue;
        }
        let pu = counts.node_sessions[&u] as f64 / s as f64;
        let pv = counts.node_sessions[&v] as f64 / s as f64;
        let bin = Binomial::new(s, pu * pv);
        let null = bin.samples(cfg.null_samples, derive_seed(cfg.seed, u, v));
        ops.add(s + cfg.null_samples);
        tested.push(((u, v), c, bin.mean(), empirical_p(c as f64, &null)));
    }
    let ps: Vec<f64> = tested.iter().map(|t| t.3).collect();
    let qs = bh_adjust(&ps);
    tested
        .into_iter()
        .zip(qs)
        .map(|((pair, observed, expected, p), q)| Reinforcement {
            pair,
            observed,
            expected,
            p,
            q,
            accepted: q <= cfg.alpha,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> ReinforceConfig {
        ReinforceConfig {
            enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn disabled_does_nothing() {
        let c = CoCounts::from_sessions(&[vec![0, 1], vec![0, 1]]);
        let mut ops = Ops::default();
        assert!(gate(&c, &ReinforceConfig::default(), &mut ops).is_empty());
        assert_eq!(ops, Ops(0));
    }

    #[test]
    fn counts_collapse_duplicates() {
        let c = CoCounts::from_sessions(&[vec![2, 0, 0, 1], vec![1, 0]]);
        assert_eq!(c.sessions, 2);
        assert_eq!(c.node_sessions[&0], 2);
        assert_eq!(c.pair_sessions[&(0, 1)], 2);
        assert_eq!(c.pair_sessions[&(0, 2)], 1);
    }

    #[test]
    fn real_association_passes_and_chance_does_not() {
        // 40 sessions: 0 and 1 always together (8 times); hubs 2 and 3 are
        // each in 80% of sessions but independently (overlap below chance).
        let mut sessions: Vec<Vec<usize>> = Vec::new();
        for i in 0..40 {
            let mut s = Vec::new();
            if i < 8 {
                s.extend([0, 1]);
            }
            if i % 5 != 0 {
                s.push(2);
            }
            if i % 5 != 1 {
                s.push(3);
            }
            sessions.push(s);
        }
        let c = CoCounts::from_sessions(&sessions);
        let r = gate(&c, &on(), &mut Ops::default());
        let by = |p: Pair| r.iter().find(|x| x.pair == p).unwrap().clone();
        assert!(by((0, 1)).accepted, "{:?}", by((0, 1)));
        assert!(!by((2, 3)).accepted, "{:?}", by((2, 3)));
        assert_eq!(by((2, 3)).observed, 24);
    }

    #[test]
    fn deterministic_and_seed_dependent_only_through_samples() {
        let sessions: Vec<Vec<usize>> = (0..30).map(|i| vec![i % 3, 3 + i % 2]).collect();
        let c = CoCounts::from_sessions(&sessions);
        let a = gate(&c, &on(), &mut Ops::default());
        let b = gate(&c, &on(), &mut Ops::default());
        assert_eq!(a, b);
    }

    #[test]
    fn false_discoveries_are_controlled_on_pure_noise() {
        // 60 sessions of 4 independent uniform notes out of 40.
        let mut rng = cortex_stats::rng::Rng::new(5);
        let sessions: Vec<Vec<usize>> = (0..60)
            .map(|_| (0..4).map(|_| rng.below(40)).collect())
            .collect();
        let c = CoCounts::from_sessions(&sessions);
        let r = gate(
            &c,
            &ReinforceConfig {
                min_count: 1,
                ..on()
            },
            &mut Ops::default(),
        );
        assert!(!r.is_empty());
        let fp = r.iter().filter(|x| x.accepted).count();
        assert!(fp <= 1, "{fp} false discoveries among {}", r.len());
    }
}

#[cfg(test)]
mod subset_tests {
    use super::*;

    #[test]
    fn subset_tests_only_the_requested_pairs() {
        let sessions: Vec<Vec<usize>> = (0..30).map(|i| vec![i % 3, 3 + i % 2, 6]).collect();
        let c = CoCounts::from_sessions(&sessions);
        let cfg = ReinforceConfig {
            enabled: true,
            ..Default::default()
        };
        let mut ops = Ops::default();
        let r = gate_subset(&c, &[(0, 3), (0, 99)], &cfg, &mut ops);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].pair, (0, 3));
        let all = gate(&c, &cfg, &mut Ops::default());
        assert!(all.len() > 1);
    }
}
