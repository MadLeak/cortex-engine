//! Living communities (7.2): the partition is kept alive instead of being
//! recomputed. Changes mark nodes *dirty*; a refresh re-optimises only
//! around them starting from the previous partition (warm start). A full
//! pass (weekly, in the sleep cycle) recomputes from scratch. A new
//! partition is accepted only if modularity Q and seed-stability do not get
//! worse.
//!
//! Communities are those of the *strong* link graph, handed in as an
//! adjacency (`WeightedGraph::adj(edge_floor)` or the incrementally
//! maintained copy of the engine), unweighted, so Q is the same Q as
//! everywhere else (`cortex_graph::modularity`). Q is kept from running
//! aggregates (`2m`, degree sum and internal degree sum per community) that
//! the caller updates per edge event, so a warm refresh never walks the
//! whole graph.
use crate::place::UNLABELED;
use crate::rng_util::shuffled;
use crate::wgraph::Ops;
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

/// Running modularity aggregates: `m2 = 2m`, per community the degree sum
/// and twice the internal edge count.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Agg {
    m2: f64,
    vol: BTreeMap<usize, f64>,
    intra2: BTreeMap<usize, f64>,
}

impl Agg {
    pub fn build(adj: &[Vec<usize>], labels: &[usize]) -> Self {
        let mut a = Agg::default();
        for (u, l) in adj.iter().enumerate() {
            for &v in l {
                a.m2 += 1.0;
                *a.vol.entry(labels[u]).or_insert(0.0) += 1.0;
                if labels[u] == labels[v] {
                    *a.intra2.entry(labels[u]).or_insert(0.0) += 1.0;
                }
            }
        }
        a
    }

    /// An edge between communities `lu` and `lv` appears (`+1`) or goes (`-1`).
    fn edge(&mut self, lu: usize, lv: usize, sign: f64) {
        self.m2 += 2.0 * sign;
        *self.vol.entry(lu).or_insert(0.0) += sign;
        *self.vol.entry(lv).or_insert(0.0) += sign;
        if lu == lv {
            *self.intra2.entry(lu).or_insert(0.0) += 2.0 * sign;
        }
    }

    /// Node of degree `deg` leaves `from` for `to`; `k_from` and `k_to` are
    /// its neighbours in each.
    fn shift(&mut self, from: usize, to: usize, deg: f64, k_from: f64, k_to: f64) {
        *self.vol.entry(from).or_insert(0.0) -= deg;
        *self.vol.entry(to).or_insert(0.0) += deg;
        *self.intra2.entry(from).or_insert(0.0) -= 2.0 * k_from;
        *self.intra2.entry(to).or_insert(0.0) += 2.0 * k_to;
    }

    /// Newman modularity from the aggregates (0 on an edgeless graph).
    pub fn q(&self) -> f64 {
        if self.m2 == 0.0 {
            return 0.0;
        }
        self.vol
            .iter()
            .map(|(c, &d)| {
                self.intra2.get(c).copied().unwrap_or(0.0) / self.m2 - (d / self.m2).powi(2)
            })
            .sum()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Living {
    pub labels: Vec<usize>,
    dirty: BTreeSet<usize>,
    agg: Agg,
    stability_warm: Option<f64>,
    stability_full: Option<f64>,
    cycles: usize,
    started: bool,
}

impl Living {
    /// Cold start: a full pass over `adj`. `None` when disabled.
    pub fn init(adj: &[Vec<usize>], cfg: &LivingConfig) -> Option<Self> {
        if !cfg.enabled {
            return None;
        }
        let mut l = Living {
            labels: vec![UNLABELED; adj.len()],
            ..Default::default()
        };
        l.agg = Agg::build(adj, &l.labels);
        l.refresh(adj, cfg, true, &mut Ops::default());
        Some(l)
    }

    /// Current modularity (from the aggregates).
    pub fn q(&self) -> f64 {
        self.agg.q()
    }

    pub fn mark_dirty(&mut self, nodes: &[usize]) {
        self.dirty.extend(nodes.iter().copied());
    }

    pub fn dirty_len(&self) -> usize {
        self.dirty.len()
    }

    pub fn community_count(&self) -> usize {
        self.labels
            .iter()
            .filter(|&&l| l != UNLABELED)
            .collect::<BTreeSet<_>>()
            .len()
    }

    /// Cycles run so far (refresh calls).
    pub fn cycles(&self) -> usize {
        self.cycles
    }

    /// A new, unlabelled, edgeless node appended to the graph.
    pub fn add_node(&mut self) {
        self.labels.push(UNLABELED);
    }

    /// An edge between `u` and `v` appeared or disappeared in the strong
    /// graph.
    pub fn edge_event(&mut self, u: usize, v: usize, added: bool) {
        let s = if added { 1.0 } else { -1.0 };
        self.agg.edge(self.labels[u], self.labels[v], s);
    }

    /// Puts `u` into community `to`, keeping the aggregates right. `adj`
    /// must already reflect the current edges.
    pub fn set_label(&mut self, u: usize, to: usize, adj: &[Vec<usize>]) {
        let from = self.labels[u];
        if from == to {
            return;
        }
        let k_from = adj[u].iter().filter(|&&v| self.labels[v] == from).count();
        let k_to = adj[u].iter().filter(|&&v| self.labels[v] == to).count();
        self.agg
            .shift(from, to, adj[u].len() as f64, k_from as f64, k_to as f64);
        self.labels[u] = to;
    }

    /// Re-optimises the partition; `force_full` recomputes from scratch.
    /// Returns the outcome, or `None` when disabled.
    pub fn refresh(
        &mut self,
        adj: &[Vec<usize>],
        cfg: &LivingConfig,
        force_full: bool,
        ops: &mut Ops,
    ) -> Option<Outcome> {
        if !cfg.enabled {
            return None;
        }
        self.cycles += 1;
        // nodes without a community start alone
        let mut next = self
            .labels
            .iter()
            .filter(|&&l| l != UNLABELED)
            .max()
            .map_or(0, |m| m + 1);
        for u in 0..self.labels.len() {
            if self.labels[u] == UNLABELED {
                self.set_label(u, next, adj);
                next += 1;
            }
        }
        let q_old = self.agg.q();
        let full = force_full || !self.started;
        let seeds = cfg.seeds.max(1);
        let stab_old = if full {
            self.stability_full
        } else {
            self.stability_warm
        };
        if full {
            let csr = cortex_stats::csr_of(&adj.to_vec());
            ops.add(adj.iter().map(Vec::len).sum::<usize>() * seeds);
            let mut cands: Vec<(Vec<usize>, Agg)> = Vec::new();
            for s in 0..seeds {
                let c = communities(
                    &csr,
                    &CommunityConfig {
                        enabled: true,
                        seed: cfg.seed.wrapping_add(s as u64),
                        ..Default::default()
                    },
                )?;
                let agg = Agg::build(adj, &c.labels);
                cands.push((c.labels, agg));
            }
            let best = best_by_q(cands.iter().map(|c| c.1.q()));
            let q_new = cands[best].1.q();
            let all: Vec<Vec<usize>> = cands.iter().map(|c| c.0.clone()).collect();
            let stab_new = mean_pairwise_nmi(&all);
            let first = !self.started;
            let accepted = first || self.accept(q_old, q_new, stab_old, stab_new, cfg);
            if accepted {
                let (lab, _) = cands.swap_remove(best);
                self.labels = renumber(&lab);
                self.agg = Agg::build(adj, &self.labels);
                self.stability_full = Some(stab_new);
                self.stability_warm = None;
            }
            self.started = true;
            self.dirty.clear();
            return Some(Outcome {
                full,
                accepted,
                q_old,
                q_new,
                stability_old: stab_old,
                stability_new: stab_new,
                moved: 0,
            });
        }
        let dirty: Vec<usize> = self.dirty.iter().copied().collect();
        let mut cands: Vec<(BTreeMap<usize, usize>, Agg, usize)> = Vec::new();
        for s in 0..seeds {
            cands.push(warm_moves(
                adj,
                &self.labels,
                &self.agg,
                &dirty,
                cfg.seed.wrapping_add(s as u64),
                cfg.max_ops,
                ops,
            ));
        }
        let best = best_by_q(cands.iter().map(|c| c.1.q()));
        let q_new = cands[best].1.q();
        // stability over the region the candidates touched
        let mut region: BTreeSet<usize> = dirty.iter().copied().collect();
        for c in &cands {
            region.extend(c.0.keys().copied());
        }
        let views: Vec<Vec<usize>> = cands
            .iter()
            .map(|c| {
                region
                    .iter()
                    .map(|v| c.0.get(v).copied().unwrap_or(self.labels[*v]))
                    .collect()
            })
            .collect();
        ops.add(region.len() * seeds);
        let stab_new = mean_pairwise_nmi(&views);
        let accepted = self.accept(q_old, q_new, stab_old, stab_new, cfg);
        let moved = cands[best].2;
        if accepted {
            let (overlay, agg, _) = cands.swap_remove(best);
            for (v, l) in overlay {
                self.labels[v] = l;
            }
            self.agg = agg;
            self.stability_warm = Some(stab_new);
        }
        self.dirty.clear();
        Some(Outcome {
            full,
            accepted,
            q_old,
            q_new,
            stability_old: stab_old,
            stability_new: stab_new,
            moved,
        })
    }

    fn accept(
        &self,
        q_old: f64,
        q_new: f64,
        stab_old: Option<f64>,
        stab_new: f64,
        cfg: &LivingConfig,
    ) -> bool {
        q_new >= q_old - cfg.q_tolerance
            && stab_old.is_none_or(|s| stab_new >= s - cfg.stability_tolerance)
    }
}

fn best_by_q(qs: impl Iterator<Item = f64>) -> usize {
    let qs: Vec<f64> = qs.collect();
    let mut best = 0;
    for i in 1..qs.len() {
        if qs[i] > qs[best] + 1e-12 {
            best = i;
        }
    }
    best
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

/// Local moving from `base`, starting with the `dirty` nodes and spreading
/// to whatever their moves disturb. Works on an overlay of the labels (only
/// nodes that moved are stored) and on a copy of the aggregates, so the cost
/// is that of the visited neighbourhoods. Stops when the queue is empty or
/// `max_ops` neighbour visits were spent. Returns the overlay, the new
/// aggregates and the number of moves.
pub fn warm_moves(
    adj: &[Vec<usize>],
    base: &[usize],
    agg: &Agg,
    dirty: &[usize],
    seed: u64,
    max_ops: u64,
    ops: &mut Ops,
) -> (BTreeMap<usize, usize>, Agg, usize) {
    let n = adj.len();
    let mut overlay: BTreeMap<usize, usize> = BTreeMap::new();
    let mut agg = agg.clone();
    ops.add(agg.vol.len());
    if agg.m2 == 0.0 {
        return (overlay, agg, 0);
    }
    let m = agg.m2 / 2.0;
    let mut queue: VecDeque<usize> = shuffled(dirty, seed)
        .into_iter()
        .filter(|&u| u < n)
        .collect();
    let mut queued: BTreeSet<usize> = queue.iter().copied().collect();
    let mut moved = 0;
    let mut spent = 0u64;
    while let Some(u) = queue.pop_front() {
        queued.remove(&u);
        if spent >= max_ops {
            break;
        }
        spent += adj[u].len() as u64 + 1;
        ops.add(adj[u].len() + 1);
        if adj[u].is_empty() {
            continue;
        }
        let lab = |v: usize, o: &BTreeMap<usize, usize>| o.get(&v).copied().unwrap_or(base[v]);
        let k = adj[u].len() as f64;
        let mut k_in: BTreeMap<usize, f64> = BTreeMap::new();
        for &v in &adj[u] {
            *k_in.entry(lab(v, &overlay)).or_insert(0.0) += 1.0;
        }
        let cur = lab(u, &overlay);
        let tot = |c: usize, agg: &Agg| {
            agg.vol.get(&c).copied().unwrap_or(0.0) - if c == cur { k } else { 0.0 }
        };
        let gain = |c: usize, kin: f64, agg: &Agg| kin / m - k * tot(c, agg) / (2.0 * m * m);
        let stay = gain(cur, k_in.get(&cur).copied().unwrap_or(0.0), &agg);
        let mut best = (cur, stay);
        for (&c, &kin) in &k_in {
            let gn = gain(c, kin, &agg);
            if gn > best.1 + 1e-15 {
                best = (c, gn);
            }
        }
        if best.0 != cur {
            let k_from = k_in.get(&cur).copied().unwrap_or(0.0);
            let k_to = k_in.get(&best.0).copied().unwrap_or(0.0);
            agg.shift(cur, best.0, k, k_from, k_to);
            overlay.insert(u, best.0);
            moved += 1;
            for &v in &adj[u] {
                if lab(v, &overlay) != best.0 && queued.insert(v) {
                    queue.push_back(v);
                }
            }
        }
    }
    (overlay, agg, moved)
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
    use crate::wgraph::WeightedGraph;

    fn on() -> LivingConfig {
        LivingConfig {
            enabled: true,
            edge_floor: 0.5,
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

    fn q_ref(adj: &[Vec<usize>], labels: &[usize]) -> f64 {
        cortex_graph::modularity(&cortex_stats::csr_of(&adj.to_vec()), labels)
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
    fn aggregate_q_equals_reference_modularity() {
        let g = cliques(4, 5);
        let adj = g.adj(0.5);
        let labels: Vec<usize> = (0..20).map(|i| (i / 5).min(2)).collect();
        let a = Agg::build(&adj, &labels);
        assert!((a.q() - q_ref(&adj, &labels)).abs() < 1e-12);
    }

    #[test]
    fn disabled_is_none() {
        let adj = cliques(2, 4).adj(0.5);
        assert!(Living::init(&adj, &LivingConfig::default()).is_none());
    }

    #[test]
    fn init_finds_the_cliques() {
        let adj = cliques(4, 5).adj(0.5);
        let l = Living::init(&adj, &on()).unwrap();
        assert_eq!(l.community_count(), 4);
        assert!(l.q() > 0.5, "{}", l.q());
        assert!((l.q() - q_ref(&adj, &l.labels)).abs() < 1e-12);
        for c in 0..4 {
            let first = l.labels[c * 5];
            assert!((0..5).all(|i| l.labels[c * 5 + i] == first));
        }
    }

    #[test]
    fn incremental_aggregates_track_edits_and_moves() {
        let mut g = cliques(3, 5);
        let mut adj = g.adj(0.5);
        let mut l = Living::init(&adj, &on()).unwrap();
        // new node, linked to three nodes of clique 1
        let x = g.add_node();
        adj.push(Vec::new());
        l.add_node();
        for v in 5..8 {
            g.set_weight(x, v, 1.0);
            adj[x].push(v);
            adj[x].sort_unstable();
            adj[v].push(x);
            adj[v].sort_unstable();
            l.edge_event(x, v, true);
        }
        l.set_label(x, l.labels[5], &adj);
        assert!((l.q() - q_ref(&adj, &l.labels)).abs() < 1e-12);
        // drop an internal edge
        g.set_weight(0, 1, 0.0);
        adj[0].retain(|&v| v != 1);
        adj[1].retain(|&v| v != 0);
        l.edge_event(0, 1, false);
        assert!((l.q() - q_ref(&adj, &l.labels)).abs() < 1e-12);
    }

    #[test]
    fn warm_start_touches_only_the_dirty_region() {
        let mut g = cliques(4, 5);
        let mut adj = g.adj(0.5);
        let mut l = Living::init(&adj, &on()).unwrap();
        let before = l.labels.clone();
        let x = g.add_node();
        adj.push(Vec::new());
        l.add_node();
        for v in 10..13 {
            adj[x].push(v);
            adj[v].push(x);
            adj[v].sort_unstable();
            l.edge_event(x, v, true);
        }
        l.mark_dirty(&[x]);
        let mut ops = Ops::default();
        let out = l.refresh(&adj, &on(), false, &mut ops).unwrap();
        assert!(out.accepted && !out.full);
        assert_eq!(l.labels[x], l.labels[10]);
        assert_eq!(&l.labels[..20], &before[..20]);
        assert!(ops.0 < 200, "warm refresh must be local: {}", ops.0);
        assert_eq!(l.dirty_len(), 0);
        assert!((l.q() - q_ref(&adj, &l.labels)).abs() < 1e-12);
    }

    #[test]
    fn worse_partitions_are_rejected() {
        let adj = cliques(3, 5).adj(0.5);
        let mut l = Living::init(&adj, &on()).unwrap();
        let q0 = l.q();
        let cfg = LivingConfig {
            q_tolerance: -1.0, // demand an improvement of 1.0: impossible
            ..on()
        };
        let before = l.labels.clone();
        l.mark_dirty(&[0, 1, 2]);
        let out = l.refresh(&adj, &cfg, false, &mut Ops::default()).unwrap();
        assert!(!out.accepted);
        assert_eq!(l.labels, before);
        assert_eq!(l.q(), q0);
    }

    #[test]
    fn unstable_candidates_are_rejected() {
        let adj = cliques(3, 5).adj(0.5);
        let mut l = Living::init(&adj, &on()).unwrap();
        // pretend the previous partition was perfectly stable, then demand
        // that stability may not drop at all
        l.stability_warm = Some(2.0);
        let cfg = LivingConfig {
            stability_tolerance: 0.0,
            ..on()
        };
        l.mark_dirty(&[0]);
        let out = l.refresh(&adj, &cfg, false, &mut Ops::default()).unwrap();
        assert!(!out.accepted);
    }

    #[test]
    fn full_pass_recovers_from_a_bad_partition() {
        let adj = cliques(3, 5).adj(0.5);
        let mut l = Living::init(&adj, &on()).unwrap();
        l.labels = (0..15).map(|i| i % 3).collect();
        l.agg = Agg::build(&adj, &l.labels);
        let out = l.refresh(&adj, &on(), true, &mut Ops::default()).unwrap();
        assert!(out.full && out.accepted);
        assert!(out.q_new > out.q_old);
        assert_eq!(l.community_count(), 3);
        assert!((l.q() - q_ref(&adj, &l.labels)).abs() < 1e-12);
    }

    #[test]
    fn deterministic() {
        let adj = cliques(5, 4).adj(0.5);
        let a = Living::init(&adj, &on()).unwrap();
        let b = Living::init(&adj, &on()).unwrap();
        assert_eq!(a.labels, b.labels);
    }
}
