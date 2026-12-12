//! Living communities (7.2): the partition is kept alive instead of being
//! recomputed. Changes mark nodes *dirty*; a refresh re-optimises only
//! around them starting from the previous partition (warm start). A weekly
//! full pass recomputes from scratch. A new partition is accepted only if
//! modularity Q and seed-stability do not get worse.
//!
//! Communities are those of the link graph: edges with weight >=
//! `edge_floor` count, unweighted, so Q here is the same Q as everywhere
//! else (`cortex_graph::modularity`).
use crate::place::UNLABELED;
use crate::rng_util::shuffled;
use crate::wgraph::{Ops, WeightedGraph};
use cortex_stats::community::{communities, CommunityConfig};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Clone)]
pub struct LivingConfig {
    pub enabled: bool,
    /// Weight below which an edge is not part of the community structure.
    pub edge_floor: f64,
    /// Seeds (node orders) used to measure stability and pick the best Q.
    pub seeds: usize,
    /// A candidate may lose at most this much Q and still be accepted.
    pub q_tolerance: f64,
    /// A candidate may lose at most this much stability (NMI).
    pub stability_tolerance: f64,
    /// Cap on neighbour visits of one warm refresh (the cycle budget).
    pub max_ops: u64,
    pub seed: u64,
}

impl Default for LivingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            edge_floor: 0.5,
            seeds: 3,
            q_tolerance: 1e-9,
            stability_tolerance: 0.05,
            max_ops: 50_000,
            seed: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub full: bool,
    pub accepted: bool,
    pub q_old: f64,
    pub q_new: f64,
    pub stability_old: Option<f64>,
    pub stability_new: f64,
    pub moved: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Living {
    pub labels: Vec<usize>,
    dirty: BTreeSet<usize>,
    pub q: f64,
    stability_warm: Option<f64>,
    stability_full: Option<f64>,
    cycles: usize,
}

impl Living {
    /// Cold start: a full pass over `g`. `None` when disabled.
    pub fn init(g: &WeightedGraph, cfg: &LivingConfig) -> Option<Self> {
        if !cfg.enabled {
            return None;
        }
        let mut l = Living {
            labels: vec![UNLABELED; g.n()],
            ..Default::default()
        };
        l.refresh(g, cfg, true, &mut Ops::default());
        Some(l)
    }

    pub fn mark_dirty(&mut self, nodes: &[usize]) {
        self.dirty.extend(nodes.iter().copied());
    }

    pub fn dirty_len(&self) -> usize {
        self.dirty.len()
    }

    pub fn dirty_nodes(&self) -> Vec<usize> {
        self.dirty.iter().copied().collect()
    }

    pub fn community_count(&self) -> usize {
        self.labels
            .iter()
            .filter(|&&l| l != UNLABELED)
            .collect::<BTreeSet<_>>()
            .len()
    }

    /// Re-optimises the partition; `force_full` (or every `full_every`
    /// cycles decided by the caller) recomputes from scratch. Returns the
    /// outcome, or `None` when disabled.
    pub fn refresh(
        &mut self,
        g: &WeightedGraph,
        cfg: &LivingConfig,
        force_full: bool,
        ops: &mut Ops,
    ) -> Option<Outcome> {
        if !cfg.enabled {
            return None;
        }
        self.cycles += 1;
        let n = g.n();
        // nodes without a label start alone
        let mut next_label = self
            .labels
            .iter()
            .filter(|&&l| l != UNLABELED)
            .max()
            .map_or(0, |m| m + 1);
        self.labels.resize(n, UNLABELED);
        for l in self.labels.iter_mut() {
            if *l == UNLABELED {
                *l = next_label;
                next_label += 1;
            }
        }
        let adj = g.adj(cfg.edge_floor);
        let csr = cortex_stats::csr_of(&adj);
        let q_old = cortex_graph::modularity(&csr, &self.labels);
        let full = force_full || self.q == 0.0 && self.stability_full.is_none();

        let seeds = cfg.seeds.max(1);
        let mut cands: Vec<Vec<usize>> = Vec::new();
        let mut moved_best = 0;
        let mut moved_all = Vec::new();
        for s in 0..seeds {
            let seed = cfg.seed.wrapping_add(s as u64);
            if full {
                let c = communities(
                    &csr,
                    &CommunityConfig {
                        enabled: true,
                        seed,
                        ..Default::default()
                    },
                )?;
                ops.add(adj.iter().map(Vec::len).sum::<usize>());
                moved_all.push(0);
                cands.push(c.labels);
            } else {
                let (lab, moved) = warm_local_moving(
                    &adj,
                    &self.labels,
                    &self.dirty.iter().copied().collect::<Vec<_>>(),
                    seed,
                    cfg.max_ops,
                    ops,
                );
                moved_all.push(moved);
                cands.push(lab);
            }
        }
        let qs: Vec<f64> = cands
            .iter()
            .map(|c| cortex_graph::modularity(&csr, c))
            .collect();
        let mut best = 0;
        for i in 1..qs.len() {
            if qs[i] > qs[best] + 1e-12 {
                best = i;
            }
        }
        if full {
            moved_best = moved_all[best];
        } else {
            moved_best += moved_all[best];
        }
        let q_new = qs[best];
        let stab_new = mean_pairwise_nmi(&cands);
        let stab_old = if full {
            self.stability_full
        } else {
            self.stability_warm
        };
        let ok_q = q_new >= q_old - cfg.q_tolerance;
        let ok_s = stab_old.is_none_or(|s| stab_new >= s - cfg.stability_tolerance);
        let accepted = ok_q && ok_s;
        if accepted {
            self.labels = renumber(&cands[best]);
            self.q = q_new;
            if full {
                self.stability_full = Some(stab_new);
                self.stability_warm = None;
            } else {
                self.stability_warm = Some(stab_new);
            }
        } else if self.q == 0.0 {
            self.q = q_old;
        }
        self.dirty.clear();
        Some(Outcome {
            full,
            accepted,
            q_old,
            q_new,
            stability_old: stab_old,
            stability_new: stab_new,
            moved: moved_best,
        })
    }

    /// Cycles run so far (refresh calls).
    pub fn cycles(&self) -> usize {
        self.cycles
    }
}

/// Labels renumbered 0.. in order of first appearance.
pub fn renumber(labels: &[usize]) -> Vec<usize> {
    let mut map: BTreeMap<usize, usize> = BTreeMap::new();
    labels
        .iter()
        .map(|&l| {
            let k = map.len();
            *map.entry(l).or_insert(k)
        })
        .collect()
}

/// Weighted-free local moving from `start`, visiting only `dirty` nodes at
/// first and then whatever their moves disturb. Returns the new labels and
/// the number of moves. Stops when the queue is empty or `max_ops` neighbour
/// visits were spent.
pub fn warm_local_moving(
    adj: &[Vec<usize>],
    start: &[usize],
    dirty: &[usize],
    seed: u64,
    max_ops: u64,
    ops: &mut Ops,
) -> (Vec<usize>, usize) {
    let n = adj.len();
    let mut labels = start.to_vec();
    let two_m: usize = adj.iter().map(Vec::len).sum();
    if two_m == 0 {
        return (labels, 0);
    }
    let m = two_m as f64 / 2.0;
    let mut tot: BTreeMap<usize, f64> = BTreeMap::new();
    for u in 0..n {
        *tot.entry(labels[u]).or_insert(0.0) += adj[u].len() as f64;
    }
    ops.add(n);
    let order = shuffled(dirty, seed);
    let mut queue: VecDeque<usize> = order.into_iter().filter(|&u| u < n).collect();
    let mut queued = vec![false; n];
    for &u in &queue {
        queued[u] = true;
    }
    let mut moved = 0;
    let mut spent = 0u64;
    while let Some(u) = queue.pop_front() {
        queued[u] = false;
        if spent >= max_ops {
            break;
        }
        let k = adj[u].len() as f64;
        spent += adj[u].len() as u64 + 1;
        ops.add(adj[u].len() + 1);
        if adj[u].is_empty() {
            continue;
        }
        let mut k_in: BTreeMap<usize, f64> = BTreeMap::new();
        for &v in &adj[u] {
            *k_in.entry(labels[v]).or_insert(0.0) += 1.0;
        }
        let cur = labels[u];
        *tot.get_mut(&cur).expect("label has degree sum") -= k;
        let gain = |c: usize, kin: f64, tot: &BTreeMap<usize, f64>| {
            kin / m - k * tot.get(&c).copied().unwrap_or(0.0) / (2.0 * m * m)
        };
        let stay = gain(cur, k_in.get(&cur).copied().unwrap_or(0.0), &tot);
        let mut best = (cur, stay);
        for (&c, &kin) in &k_in {
            let gn = gain(c, kin, &tot);
            if gn > best.1 + 1e-15 {
                best = (c, gn);
            }
        }
        *tot.entry(best.0).or_insert(0.0) += k;
        if best.0 != cur {
            labels[u] = best.0;
            moved += 1;
            for &v in &adj[u] {
                if labels[v] != best.0 && !queued[v] {
                    queued[v] = true;
                    queue.push_back(v);
                }
            }
        }
    }
    (labels, moved)
}

/// Normalised mutual information of two labelings (1.0 when identical up to
/// renaming, also when both are a single block).
pub fn nmi(a: &[usize], b: &[usize]) -> f64 {
    let n = a.len() as f64;
    if a.is_empty() {
        return 1.0;
    }
    let mut ca: BTreeMap<usize, f64> = BTreeMap::new();
    let mut cb: BTreeMap<usize, f64> = BTreeMap::new();
    let mut cab: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for (&x, &y) in a.iter().zip(b) {
        *ca.entry(x).or_insert(0.0) += 1.0;
        *cb.entry(y).or_insert(0.0) += 1.0;
        *cab.entry((x, y)).or_insert(0.0) += 1.0;
    }
    let h = |c: &BTreeMap<usize, f64>| -> f64 {
        -c.values().map(|&k| k / n * (k / n).ln()).sum::<f64>()
    };
    let (ha, hb) = (h(&ca), h(&cb));
    if ha == 0.0 && hb == 0.0 {
        return 1.0;
    }
    let mi: f64 = cab
        .iter()
        .map(|(&(x, y), &k)| k / n * (k * n / (ca[&x] * cb[&y])).ln())
        .sum();
    let d = (ha + hb) / 2.0;
    if d == 0.0 {
        1.0
    } else {
        (mi / d).clamp(0.0, 1.0)
    }
}

fn mean_pairwise_nmi(c: &[Vec<usize>]) -> f64 {
    if c.len() < 2 {
        return 1.0;
    }
    let mut s = 0.0;
    let mut k = 0.0;
    for i in 0..c.len() {
        for j in i + 1..c.len() {
            s += nmi(&c[i], &c[j]);
            k += 1.0;
        }
    }
    s / k
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> LivingConfig {
        LivingConfig {
            enabled: true,
            edge_floor: 0.0,
            ..Default::default()
        }
    }

    /// `k` cliques of size `s`, chained by single edges.
    fn cliques(k: usize, s: usize) -> WeightedGraph {
        let mut g = WeightedGraph::new(k * s);
        for c in 0..k {
            for i in 0..s {
                for j in i + 1..s {
                    g.set_weight(c * s + i, c * s + j, 1.0);
                }
            }
            if c + 1 < k {
                g.set_weight(c * s, (c + 1) * s + 1, 1.0);
            }
        }
        g
    }

    #[test]
    fn nmi_identity_and_independence() {
        let a = [0, 0, 1, 1, 2, 2];
        assert!((nmi(&a, &[5, 5, 7, 7, 9, 9]) - 1.0).abs() < 1e-12);
        let b = [0, 1, 0, 1, 0, 1];
        assert!(nmi(&[0, 0, 0, 1, 1, 1], &b) < 0.1);
        assert_eq!(nmi(&[0, 0], &[3, 3]), 1.0);
    }

    #[test]
    fn disabled_is_none() {
        let g = cliques(2, 4);
        assert!(Living::init(&g, &LivingConfig::default()).is_none());
    }

    #[test]
    fn init_finds_the_cliques() {
        let g = cliques(4, 5);
        let l = Living::init(&g, &on()).unwrap();
        assert_eq!(l.community_count(), 4);
        assert!(l.q > 0.5, "{}", l.q);
        for c in 0..4 {
            let first = l.labels[c * 5];
            assert!((0..5).all(|i| l.labels[c * 5 + i] == first));
        }
    }

    #[test]
    fn warm_start_touches_only_the_dirty_region() {
        let mut g = cliques(4, 5);
        let mut l = Living::init(&g, &on()).unwrap();
        let before = l.labels.clone();
        // a new note linked into clique 2
        let x = g.add_node();
        for v in 10..13 {
            g.set_weight(x, v, 1.0);
        }
        l.mark_dirty(&[x]);
        let mut ops = Ops::default();
        let out = l.refresh(&g, &on(), false, &mut ops).unwrap();
        assert!(out.accepted && !out.full);
        assert_eq!(l.labels[x], l.labels[10]);
        assert_eq!(&l.labels[..20], &before[..20]);
        assert!(ops.0 < 200, "warm refresh must be local: {}", ops.0);
        assert_eq!(l.dirty_len(), 0);
    }

    #[test]
    fn worse_partitions_are_rejected() {
        let g = cliques(3, 5);
        let mut l = Living::init(&g, &on()).unwrap();
        let q0 = l.q;
        // scramble the stored partition so that it is bad, then forbid any
        // improvement by zero budget: the candidate equals the scrambled
        // labels, Q(candidate) < Q(old) cannot happen, so instead check the
        // acceptance rule directly with a tolerance that rejects.
        let cfg = LivingConfig {
            q_tolerance: -1.0, // demand strict improvement by 1.0: impossible
            ..on()
        };
        let before = l.labels.clone();
        let out = l.refresh(&g, &cfg, false, &mut Ops::default()).unwrap();
        assert!(!out.accepted);
        assert_eq!(l.labels, before);
        assert_eq!(l.q, q0);
    }

    #[test]
    fn full_pass_recovers_from_a_bad_partition() {
        let g = cliques(3, 5);
        let mut l = Living::init(&g, &on()).unwrap();
        l.labels = (0..15).map(|i| i % 3).collect();
        let out = l.refresh(&g, &on(), true, &mut Ops::default()).unwrap();
        assert!(out.full && out.accepted);
        assert!(out.q_new > out.q_old);
        assert_eq!(l.community_count(), 3);
    }

    #[test]
    fn deterministic() {
        let g = cliques(5, 4);
        let a = Living::init(&g, &on()).unwrap();
        let b = Living::init(&g, &on()).unwrap();
        assert_eq!(a.labels, b.labels);
    }
}
