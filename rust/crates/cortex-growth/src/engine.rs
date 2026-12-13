//! The growth loop: one `cycle` per batch of sessions ties the mechanisms
//! together. With every switch off the loop degenerates to the plain,
//! ungated behaviour (every co-read pair is reinforced, every declared link
//! is taken at full weight), which is what the simulator uses as the
//! uncontrolled baseline.
//!
//! The hot path of a cycle is local: it works on the notes and sessions of
//! the cycle and on their neighbourhoods, through an adjacency of the strong
//! edges and community aggregates that are updated per edge event, never
//! rebuilt. Whole-graph work (full community pass, forgetting candidates,
//! split and merge proposals) happens only in the periodic *sleep* pass and
//! is accounted separately (`sleep_ops`). The metrics the controller reads
//! at the end of a cycle are diagnostics: Gini and the orphan count scan the
//! node arrays (O(n), no edge traversal) and are not counted as ops.
use crate::config::GrowthConfig;
use crate::forget::{self, ForgetCandidate};
use crate::homeostasis::{Controller, Decision, Metrics, Violation};
use crate::living::Living;
use crate::mature::{self, Maturation, NodeUse};
use crate::place::{place_batch, Placement};
use crate::reinforce::{gate_subset, CoCounts};
use crate::restructure::{propose_merges, propose_splits, MergeProposal, SplitProposal};
use crate::suggest::{suggest, SuggestConfig, Suggestion};
use crate::wgraph::{pair, Ops, Pair, WeightedGraph};
use cortex_stats::Adj;
use std::collections::{BTreeSet, VecDeque};

/// A note arriving in the cycle, with the links its author declared, most
/// important first.
#[derive(Debug, Clone, PartialEq)]
pub struct NewNote {
    pub links: Vec<usize>,
}

/// Proposals of a cycle: data with evidence, never applied by the engine.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Proposals {
    pub links: Vec<Suggestion>,
    pub maturations: Vec<Maturation>,
    pub splits: Vec<SplitProposal>,
    pub merges: Vec<MergeProposal>,
    pub archive: Vec<ForgetCandidate>,
}

#[derive(Debug, Clone)]
pub struct CycleReport {
    pub cycle: usize,
    /// Operations of the hot path.
    pub ops: Ops,
    /// Operations of the sleep pass (zero in most cycles).
    pub sleep_ops: Ops,
    pub metrics: Metrics,
    pub decision: Decision,
    pub edges_admitted: usize,
    pub edges_held_back: usize,
    pub edges_pruned: usize,
    pub placements: Vec<Placement>,
    pub proposals: Proposals,
}

pub struct Engine {
    pub cfg: GrowthConfig,
    pub g: WeightedGraph,
    /// Adjacency of the edges with weight >= `edge_floor`, kept in step
    /// with `g` on every write.
    pub adj: Adj,
    pub layers: Vec<u8>,
    pub provisional: Vec<bool>,
    pub last_touch: Vec<f64>,
    /// Distinct sessions that used each note, over its lifetime.
    pub sessions_used: Vec<usize>,
    pub living: Option<Living>,
    pub controller: Controller,
    window: VecDeque<Vec<usize>>,
    total_sessions: usize,
    incidences: usize,
    cycle: usize,
    decision: Decision,
    strong_edges: usize,
}

/// Keeps `adj` and the community aggregates in step with a weight change.
fn sync(
    adj: &mut Adj,
    living: &mut Option<Living>,
    strong: &mut usize,
    floor: f64,
    (u, v): Pair,
    old: f64,
    new: f64,
) {
    let (was, is) = (old >= floor, new >= floor);
    if was == is {
        return;
    }
    if is {
        for (a, b) in [(u, v), (v, u)] {
            if let Err(i) = adj[a].binary_search(&b) {
                adj[a].insert(i, b);
            }
        }
        *strong += 1;
    } else {
        for (a, b) in [(u, v), (v, u)] {
            if let Ok(i) = adj[a].binary_search(&b) {
                adj[a].remove(i);
            }
        }
        *strong -= 1;
    }
    if let Some(l) = living {
        l.edge_event(u, v, is);
    }
}

impl Engine {
    pub fn new(cfg: GrowthConfig, g: WeightedGraph, layers: Vec<u8>) -> Self {
        let n = g.n();
        let adj = g.adj(cfg.living.edge_floor);
        let strong_edges = adj.iter().map(Vec::len).sum::<usize>() / 2;
        let living = Living::init(&adj, &cfg.living);
        let controller = Controller::new(cfg.homeostasis.clone());
        let decision = controller.decision();
        Self {
            cfg,
            g,
            adj,
            layers,
            provisional: vec![false; n],
            last_touch: vec![0.0; n],
            sessions_used: vec![0; n],
            living,
            controller,
            window: VecDeque::new(),
            total_sessions: 0,
            incidences: 0,
            cycle: 0,
            decision,
            strong_edges,
        }
    }

    pub fn decision(&self) -> &Decision {
        &self.decision
    }

    /// Community labels (empty when the living partition is off).
    pub fn labels(&self) -> &[usize] {
        self.living.as_ref().map_or(&[], |l| &l.labels)
    }

    /// Owner feedback on a proposal (feeds the acceptance posterior).
    pub fn feedback(&mut self, accepted: bool) {
        self.controller.record_proposal(accepted);
    }

    fn set_w(&mut self, u: usize, v: usize, w: f64) {
        let old = self.g.weight(u, v);
        self.g.set_weight(u, v, w);
        sync(
            &mut self.adj,
            &mut self.living,
            &mut self.strong_edges,
            self.cfg.living.edge_floor,
            pair(u, v),
            old,
            w.max(0.0),
        );
    }

    /// Reinforces `{u, v}` by `delta`, subject to scaling and to the budget
    /// of strong edges. A `force`d link (the orphan guard) ignores the
    /// budget and is never weaker than 1.5 times the edge floor. Returns
    /// `true` when applied in full, `false` when the budget held it back.
    fn apply(
        &mut self,
        u: usize,
        v: usize,
        delta: f64,
        force: bool,
        budget: &mut usize,
        ops: &mut Ops,
    ) -> bool {
        ops.add(1);
        let floor = self.cfg.living.edge_floor;
        let mut d = self.cfg.scaling.scaled_delta(
            delta,
            (self.g.strength(u), self.layers[u]),
            (self.g.strength(v), self.layers[v]),
            self.decision.cap_scale,
        );
        if force {
            d = d.max(floor * 1.5);
        }
        if d <= 1e-9 {
            return true;
        }
        let old = self.g.weight(u, v);
        let mut new = old + d;
        let mut held = false;
        let nurture =
            self.g.strength(u).min(self.g.strength(v)) < self.cfg.homeostasis.nurture_strength;
        if old < floor && new >= floor && !force && !nurture {
            if *budget == 0 {
                new = new.min(floor * 0.99);
                held = true;
            } else {
                *budget -= 1;
            }
        }
        self.set_w(u, v, new);
        !held
    }

    /// One growth cycle at day `day`.
    pub fn cycle(
        &mut self,
        sessions: &[Vec<usize>],
        new_notes: &[NewNote],
        day: f64,
    ) -> CycleReport {
        self.cycle += 1;
        let cfg = self.cfg.clone();
        let hom = self.decision.active;
        let floor = cfg.living.edge_floor;
        let mut ops = Ops::default();
        let mut sleep = Ops::default();
        let mut budget = if hom {
            self.decision.edge_budget(&cfg.homeostasis)
        } else {
            usize::MAX
        };
        let (mut admitted, mut held) = (0usize, 0usize);
        let mut touched: BTreeSet<usize> = BTreeSet::new();
        let mut new_ids = Vec::new();

        // 1. new notes and the links they declare
        for note in new_notes {
            let u = self.g.add_node();
            self.adj.push(Vec::new());
            self.layers.push(3);
            self.provisional.push(true);
            self.last_touch.push(day);
            self.sessions_used.push(0);
            if let Some(l) = &mut self.living {
                l.add_node();
            }
            new_ids.push(u);
            touched.insert(u);
            let links: Vec<usize> = note.links.iter().copied().filter(|&t| t < u).collect();
            // orphan guard: with the controller on, the declared target with
            // the most room takes a guaranteed first link
            let guard = if hom {
                links.iter().copied().max_by(|&a, &b| {
                    let room = |t: usize| {
                        cfg.scaling.scaled_delta(
                            1.0,
                            (self.g.strength(t), self.layers[t]),
                            (0.0, 3),
                            self.decision.cap_scale,
                        )
                    };
                    room(a).total_cmp(&room(b)).then(b.cmp(&a))
                })
            } else {
                None
            };
            for &t in &links {
                let force = guard == Some(t);
                if self.apply(u, t, 1.0, force, &mut budget, &mut ops) {
                    admitted += 1;
                } else {
                    held += 1;
                }
                touched.insert(t);
            }
        }

        // 2. sessions: usage bookkeeping and reinforcement
        let mut fresh_pairs: BTreeSet<Pair> = BTreeSet::new();
        for s in sessions {
            let mut s = s.clone();
            s.sort_unstable();
            s.dedup();
            for (i, &a) in s.iter().enumerate() {
                self.sessions_used[a] += 1;
                self.last_touch[a] = day;
                touched.insert(a);
                for &b in &s[i + 1..] {
                    fresh_pairs.insert(pair(a, b));
                }
            }
            self.total_sessions += 1;
            self.incidences += s.len();
            ops.add(s.len());
            self.window.push_back(s);
            if self.window.len() > cfg.window {
                self.window.pop_front();
            }
        }
        let delta = cfg.reinforce.delta;
        let fresh: Vec<Pair> = fresh_pairs.into_iter().collect();
        if cfg.reinforce.enabled {
            let mut rc = cfg.reinforce.clone();
            if hom {
                rc.alpha = self.decision.alpha;
            }
            let window: Vec<Vec<usize>> = self.window.iter().cloned().collect();
            let counts = CoCounts::from_sessions(&window);
            ops.add(window.iter().map(Vec::len).sum::<usize>());
            for r in gate_subset(&counts, &fresh, &rc, &mut ops) {
                if r.accepted {
                    let (u, v) = r.pair;
                    if self.apply(u, v, delta, false, &mut budget, &mut ops) {
                        admitted += 1;
                    } else {
                        held += 1;
                    }
                }
            }
        } else {
            for &(u, v) in &fresh {
                if self.apply(u, v, delta, false, &mut budget, &mut ops) {
                    admitted += 1;
                } else {
                    held += 1;
                }
            }
        }

        // 3. placement of the new notes
        let mut placements = Vec::new();
        if let Some(l) = &self.living {
            placements = place_batch(&self.g, &l.labels, &new_ids, &cfg.place, &mut ops);
        }
        if let Some(l) = &mut self.living {
            for p in &placements {
                l.set_label(p.node, p.community, &self.adj);
            }
        }

        // 4. synaptic scaling on what was touched (the cap may have tightened)
        let touched_v: Vec<usize> = touched.iter().copied().collect();
        {
            let adj = &mut self.adj;
            let living = &mut self.living;
            let strong = &mut self.strong_edges;
            cfg.scaling.enforce(
                &mut self.g,
                &self.layers,
                &touched_v,
                self.decision.cap_scale,
                &mut ops,
                &mut |u, v, old, new| sync(adj, living, strong, floor, pair(u, v), old, new),
            );
        }

        // 5. weak-tie pruning while the density brake is on
        let mut pruned = 0;
        if hom && self.decision.violations.contains(&Violation::DensityHigh) {
            pruned = self.prune_local(&touched_v, cfg.homeostasis.prune_budget, &mut ops);
        }

        // 6. living communities: dirty set, warm refresh, periodic full pass
        let sleeping = cfg.sleep_every > 0 && self.cycle.is_multiple_of(cfg.sleep_every);
        if let Some(l) = &mut self.living {
            let mut dirty = touched_v.clone();
            for &u in &touched_v {
                dirty.extend(self.adj[u].iter().copied());
            }
            l.mark_dirty(&dirty);
            let full = sleeping || self.decision.full_pass;
            let target = if full { &mut sleep } else { &mut ops };
            l.refresh(&self.adj, &cfg.living, full, target);
        }

        // 7. proposals
        let mut proposals = Proposals::default();
        let labels: &[usize] = self.living.as_ref().map_or(&[], |l| &l.labels);
        let have_labels = labels.len() == self.g.n();
        if cfg.suggest.enabled {
            let sc = SuggestConfig {
                low_degree_boost: if hom {
                    self.decision.orphan_boost
                } else {
                    cfg.suggest.low_degree_boost
                },
                ..cfg.suggest.clone()
            };
            let lab = have_labels.then_some(labels);
            proposals.links = suggest(&self.adj, &touched_v, lab, &sc, &mut ops);
        }
        if cfg.mature.enabled && have_labels && self.total_sessions > 0 {
            let uses: Vec<NodeUse> = touched_v
                .iter()
                .filter(|&&u| self.provisional[u])
                .map(|&u| NodeUse {
                    node: u,
                    sessions: self.sessions_used[u],
                })
                .collect();
            let rate = self.incidences as f64 / (self.total_sessions * self.g.n()) as f64;
            proposals.maturations = mature::propose(
                &self.adj,
                labels,
                &uses,
                self.total_sessions,
                rate,
                &cfg.mature,
                &mut ops,
            );
        }

        // 8. sleep pass: whole-graph proposals
        if sleeping {
            let size = vec![1.0; self.g.n()];
            let lab = have_labels.then_some(labels);
            proposals.archive = forget::candidates(
                &self.adj,
                lab,
                &self.last_touch,
                day,
                &cfg.forget,
                &mut sleep,
            );
            if let Some(l) = lab {
                proposals.splits =
                    propose_splits(&self.adj, l, &size, &cfg.restructure, &mut sleep);
                proposals.merges =
                    propose_merges(&self.adj, l, &size, &cfg.restructure, &mut sleep);
            }
        }

        // 9. read the metrics, decide for the next cycle
        let metrics = self.measure();
        let decision = self.controller.observe(&metrics);
        self.decision = decision.clone();
        CycleReport {
            cycle: self.cycle,
            ops,
            sleep_ops: sleep,
            metrics,
            decision,
            edges_admitted: admitted,
            edges_held_back: held,
            edges_pruned: pruned,
            placements,
            proposals,
        }
    }

    /// Metrics of the current graph. With the living partition on, Q comes
    /// from its aggregates; otherwise it is measured with a cold Louvain
    /// (a monitor of the uncontrolled baseline, not part of any growth cost).
    pub fn measure(&self) -> Metrics {
        let n = self.adj.len();
        let density = if n < 2 {
            0.0
        } else {
            2.0 * self.strong_edges as f64 / (n as f64 * (n as f64 - 1.0))
        };
        let orphans = self.adj.iter().filter(|l| l.is_empty()).count();
        let q = match &self.living {
            Some(l) => l.q(),
            None => {
                let csr = cortex_stats::csr_of(&self.adj);
                let labels = cortex_stats::community::communities(
                    &csr,
                    &cortex_stats::community::CommunityConfig {
                        seed: self.cfg.seed,
                        ..Default::default()
                    },
                )
                .map_or_else(|| vec![0; n], |c| c.labels);
                cortex_graph::modularity(&csr, &labels)
            }
        };
        Metrics {
            n,
            density,
            gini: self.g.strength_gini(),
            q,
            orphan_fraction: if n == 0 {
                0.0
            } else {
                orphans as f64 / n as f64
            },
        }
    }

    /// Removes up to `budget` of the weakest edges around `nodes`; edges
    /// between communities (weak ties) and edges that would orphan an
    /// endpoint are kept.
    fn prune_local(&mut self, nodes: &[usize], budget: usize, ops: &mut Ops) -> usize {
        let floor = self.cfg.living.edge_floor;
        let labels: Vec<usize> = self.labels().to_vec();
        let mut cand: Vec<(f64, usize, usize)> = Vec::new();
        for &u in nodes {
            for (&v, &w) in self.g.neighbors(u) {
                ops.add(1);
                let same = labels.get(u).is_some_and(|&l| labels.get(v) == Some(&l));
                if u < v && same && w >= floor && self.adj[u].len() > 1 && self.adj[v].len() > 1 {
                    cand.push((w, u, v));
                }
            }
        }
        cand.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        let mut done = 0;
        for (_, u, v) in cand {
            if done >= budget {
                break;
            }
            if self.adj[u].len() > 1 && self.adj[v].len() > 1 {
                self.set_w(u, v, 0.0);
                done += 1;
            }
        }
        done
    }

    /// Applies a link the owner approved (a suggestion turned into an
    /// edit): scaled like any reinforcement but not held by the budget.
    pub fn accept_link(&mut self, u: usize, v: usize) {
        let mut budget = usize::MAX;
        let w = self.cfg.reinforce.delta;
        self.apply(u, v, w, true, &mut budget, &mut Ops::default());
        if let Some(l) = &mut self.living {
            l.mark_dirty(&[u, v]);
        }
    }

    /// Owner promoted `node` to consolidated.
    pub fn consolidate(&mut self, node: usize) {
        self.provisional[node] = false;
    }
}
