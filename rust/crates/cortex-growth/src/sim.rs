//! Growth simulator: replays synthetic usage on a generated graph (or on the
//! link graph of a vault) and records, per step, the metrics the controller
//! watches and the operations the growth loop touched.
//!
//! Usage model: sessions have a topic (a planted community) and read mostly
//! inside it, picking notes with preferential attachment (probability
//! proportional to `(degree + 1)^pa`); new notes arrive with declared links
//! picked by preferential attachment too. That rich-get-richer feedback is
//! the stress the controller has to hold; with the controller off the same
//! stream is applied with no gate, no cap and no budget.
use crate::config::GrowthConfig;
use crate::engine::{Engine, NewNote};
use crate::homeostasis::Bands;
use crate::wgraph::WeightedGraph;
use cortex_stats::rng::Rng;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub struct SimParams {
    pub seed: u64,
    pub steps: usize,
    /// Growth machinery on (all mechanisms and the controller) or off.
    pub controller: bool,
    /// Preferential-attachment exponent.
    pub pa: f64,
    /// Generated graph: nodes, planted communities.
    pub n0: usize,
    pub communities: usize,
    pub sessions_per_step: usize,
    pub reads_per_session: usize,
    pub new_notes_per_step: usize,
    /// Initial graph taken from a vault instead of the generator:
    /// `(node count, undirected edges)`.
    pub initial: Option<(usize, Vec<(usize, usize)>)>,
    /// Community label of each node of `initial`; when absent they are detected.
    pub initial_labels: Option<Vec<usize>>,
}

impl SimParams {
    pub fn new(seed: u64, steps: usize) -> Self {
        Self {
            seed,
            steps,
            controller: true,
            pa: 1.0,
            n0: 120,
            communities: 6,
            sessions_per_step: 6,
            reads_per_session: 8,
            new_notes_per_step: 2,
            initial: None,
            initial_labels: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StepRecord {
    pub step: usize,
    pub n: usize,
    pub edges: usize,
    pub density: f64,
    pub gini: f64,
    pub q: f64,
    pub orphans: f64,
    pub rate: f64,
    pub ops: u64,
    pub sleep_ops: u64,
    pub admitted: usize,
    pub held: usize,
}

#[derive(Debug, Clone)]
pub struct SimResult {
    pub params: SimParams,
    pub bands: Bands,
    pub steps: Vec<StepRecord>,
}

impl SimResult {
    /// Steps (1-based) at which any band of `bands` is exceeded, counted
    /// only once the graph is large enough for the controller to act.
    pub fn band_violations(&self, min_nodes: usize) -> Vec<(usize, &'static str)> {
        let b = &self.bands;
        let mut v = Vec::new();
        for s in self.steps.iter().filter(|s| s.n >= min_nodes) {
            if s.density > b.density_max {
                v.push((s.step, "density"));
            }
            if s.gini > b.gini_max {
                v.push((s.step, "gini"));
            }
            if s.q < b.q_min {
                v.push((s.step, "q"));
            }
            if s.orphans > b.orphan_max {
                v.push((s.step, "orphans"));
            }
        }
        v
    }

    /// Text report: header, one line per step, summary. Byte-identical for
    /// identical parameters.
    pub fn render(&self) -> String {
        let p = &self.params;
        let mut out = String::new();
        out.push_str(&format!(
            "growth-sim seed={} steps={} controller={} pa={:.2} n0={}\n",
            p.seed,
            p.steps,
            if p.controller { "on" } else { "off" },
            p.pa,
            self.steps.first().map_or(0, |s| s.n)
        ));
        out.push_str(&format!(
            "bands density<={:.3} gini<={:.3} q>={:.3} orphans<={:.3}\n",
            self.bands.density_max, self.bands.gini_max, self.bands.q_min, self.bands.orphan_max
        ));
        for s in &self.steps {
            out.push_str(&format!(
                "step={} n={} edges={} density={:.4} gini={:.4} q={:.4} orphans={:.4} rate={:.2} ops={} sleep_ops={} admitted={} held={}\n",
                s.step, s.n, s.edges, s.density, s.gini, s.q, s.orphans, s.rate, s.ops, s.sleep_ops, s.admitted, s.held
            ));
        }
        let max = |f: fn(&StepRecord) -> f64| self.steps.iter().map(f).fold(f64::MIN, f64::max);
        let min_q = self.steps.iter().map(|s| s.q).fold(f64::MAX, f64::min);
        let viol = self.band_violations(30);
        out.push_str(&format!(
            "summary max_density={:.4} max_gini={:.4} min_q={:.4} max_orphans={:.4} max_ops={} out_of_band_steps={}\n",
            max(|s| s.density),
            max(|s| s.gini),
            min_q,
            max(|s| s.orphans),
            self.steps.iter().map(|s| s.ops).max().unwrap_or(0),
            viol.iter().map(|v| v.0).collect::<std::collections::BTreeSet<_>>().len()
        ));
        out
    }
}

/// Picks an index from `pool` with probability proportional to `weight`.
fn pick(rng: &mut Rng, pool: &[usize], weight: impl Fn(usize) -> f64) -> usize {
    let total: f64 = pool.iter().map(|&u| weight(u)).sum();
    let mut x = rng.next_f64() * total;
    for &u in pool {
        x -= weight(u);
        if x < 0.0 {
            return u;
        }
    }
    pool[pool.len() - 1]
}

fn initial_graph(p: &SimParams, rng: &mut Rng) -> (WeightedGraph, Vec<usize>) {
    if let Some((n, edges)) = &p.initial {
        let mut g = WeightedGraph::new(*n);
        for &(u, v) in edges {
            g.set_weight(u, v, 1.0);
        }
        if let Some(l) = p.initial_labels.as_ref().filter(|l| l.len() == *n) {
            return (g, l.clone());
        }
        let csr = cortex_stats::csr_of(&g.adj(0.5));
        let comm = cortex_stats::community::communities(
            &csr,
            &cortex_stats::community::CommunityConfig {
                seed: p.seed,
                ..Default::default()
            },
        )
        .map_or_else(|| vec![0; *n], |c| c.labels);
        return (g, comm);
    }
    let n = p.n0;
    let mut g = WeightedGraph::new(n);
    let comm: Vec<usize> = (0..n).map(|i| i * p.communities / n).collect();
    // mean degree stays about 5 whatever the size: 20-note communities are
    // dense (0.25), larger ones proportionally sparser
    let size = (n as f64 / p.communities as f64).max(1.0);
    let p_in = (5.0 / size).min(0.25);
    let p_out = 0.48 / n as f64;
    for u in 0..n {
        for v in u + 1..n {
            let pr = if comm[u] == comm[v] { p_in } else { p_out };
            if rng.next_f64() < pr {
                g.set_weight(u, v, 1.0);
            }
        }
    }
    (g, comm)
}

/// What one step changed in the weighted graph (recorded by `run_traced`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StepDelta {
    /// New notes: `(id, community)`.
    pub new_nodes: Vec<(usize, usize)>,
    /// Edges that did not exist before the step: `(u, v, weight)`, `u < v`.
    pub added: Vec<(usize, usize, f64)>,
    /// Existing edges a session co-read this step, or whose weight grew: `(u, v, new weight)`.
    pub reinforced: Vec<(usize, usize, f64)>,
    /// Edges that disappeared during the step.
    pub pruned: Vec<(usize, usize)>,
}

/// Per-step deltas of a traced run; `truncated` when the time limit stopped it early.
#[derive(Debug, Clone, Default)]
pub struct Trace {
    pub deltas: Vec<StepDelta>,
    pub truncated: bool,
}

pub fn run(p: &SimParams) -> SimResult {
    run_impl(p, false, None).0
}

/// Like `run`, also recording what each step added, reinforced and pruned.
/// `limit` stops the run early (between steps) once that much wall time passed.
pub fn run_traced(p: &SimParams, limit: Option<std::time::Duration>) -> (SimResult, Trace) {
    run_impl(p, true, limit)
}

fn run_impl(p: &SimParams, trace: bool, limit: Option<std::time::Duration>) -> (SimResult, Trace) {
    let started = std::time::Instant::now();
    let mut tr = Trace::default();
    let mut rng = Rng::new(p.seed ^ 0x005e_ed0f_9a0b);
    let (g, mut comm) = initial_graph(p, &mut rng);
    let n0 = g.n();
    let layers: Vec<u8> = (0..n0)
        .map(|i| {
            if i % 50 == 0 {
                1
            } else if i % 10 == 0 {
                2
            } else {
                3
            }
        })
        .collect();
    let cfg = if p.controller {
        GrowthConfig::all_on(p.seed)
    } else {
        GrowthConfig {
            seed: p.seed,
            ..Default::default()
        }
    };
    let bands = cfg.homeostasis.bands.clone();
    let mut e = Engine::new(cfg, g, layers);
    let mut out = Vec::new();
    let k = comm.iter().copied().max().map_or(1, |m| m + 1);
    for step in 1..=p.steps {
        if limit.is_some_and(|l| started.elapsed() > l) {
            tr.truncated = true;
            break;
        }
        let before: BTreeMap<(usize, usize), f64> = if trace {
            e.g.edges()
                .into_iter()
                .map(|(u, v, w)| ((u, v), w))
                .collect()
        } else {
            BTreeMap::new()
        };
        let n_before = e.g.n();
        let n = e.g.n();
        let degw = |g: &WeightedGraph| {
            let pa = p.pa;
            let degs: Vec<f64> = (0..g.n())
                .map(|u| (g.degree(u) as f64 + 1.0).powf(pa))
                .collect();
            degs
        };
        let w = degw(&e.g);
        let pools: Vec<Vec<usize>> = (0..k)
            .map(|c| (0..n).filter(|&u| comm[u] == c).collect())
            .collect();
        let all: Vec<usize> = (0..n).collect();
        // sessions
        let mut sessions = Vec::new();
        for _ in 0..p.sessions_per_step {
            let topic = comm[rng.below(n)];
            let mut s = Vec::new();
            for _ in 0..p.reads_per_session {
                let pool = if rng.next_f64() < 0.85 || pools[topic].is_empty() {
                    &pools[topic]
                } else {
                    &all
                };
                if pool.is_empty() {
                    continue;
                }
                s.push(pick(&mut rng, pool, |u| w[u]));
            }
            sessions.push(s);
        }
        // new notes
        let mut notes = Vec::new();
        for _ in 0..p.new_notes_per_step {
            let c = comm[rng.below(n)];
            let mut links = Vec::new();
            if !pools[c].is_empty() {
                links.push(pick(&mut rng, &pools[c], |u| w[u]));
            }
            for _ in 0..2 {
                links.push(pick(&mut rng, &all, |u| w[u]));
            }
            links.dedup();
            comm.push(c);
            notes.push(NewNote { links });
        }
        let co_read: BTreeSet<(usize, usize)> = if trace {
            sessions
                .iter()
                .flat_map(|s| {
                    s.iter()
                        .flat_map(|&a| s.iter().filter(move |&&b| a < b).map(move |&b| (a, b)))
                })
                .collect()
        } else {
            BTreeSet::new()
        };
        let r = e.cycle(&sessions, &notes, step as f64);
        // simulated owner
        let mut orng = Rng::new(p.seed ^ (step as u64).wrapping_mul(0x9E37_79B9));
        for s in r.proposals.links.iter().take(3) {
            let (a, b) = s.pair;
            let same = comm[a] == comm[b];
            let ok = orng.next_f64() < if same { 0.6 } else { 0.1 };
            e.feedback(ok);
            if ok {
                e.accept_link(a, b);
            }
        }
        for m in &r.proposals.maturations {
            let ok = orng.next_f64() < 0.7;
            e.feedback(ok);
            if ok {
                e.consolidate(m.node);
            }
        }
        if trace {
            let mut d = StepDelta {
                new_nodes: (n_before..e.g.n()).map(|i| (i, comm[i])).collect(),
                ..StepDelta::default()
            };
            let mut seen = BTreeSet::new();
            for (u, v, w) in e.g.edges() {
                seen.insert((u, v));
                match before.get(&(u, v)) {
                    None => d.added.push((u, v, w)),
                    Some(&b) if w > b + 1e-9 || co_read.contains(&(u, v)) => {
                        d.reinforced.push((u, v, w))
                    }
                    _ => {}
                }
            }
            d.pruned = before
                .keys()
                .filter(|k| !seen.contains(k))
                .copied()
                .collect();
            tr.deltas.push(d);
        }
        let nn = r.metrics.n as f64;
        out.push(StepRecord {
            step,
            n: r.metrics.n,
            edges: (r.metrics.density * nn * (nn - 1.0) / 2.0).round() as usize,
            density: r.metrics.density,
            gini: r.metrics.gini,
            q: r.metrics.q,
            orphans: r.metrics.orphan_fraction,
            rate: r.decision.rate,
            ops: r.ops.0,
            sleep_ops: r.sleep_ops.0,
            admitted: r.edges_admitted,
            held: r.edges_held_back,
        });
    }
    (
        SimResult {
            params: p.clone(),
            bands,
            steps: out,
        },
        tr,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_with(seed: u64, steps: usize, controller: bool, pa: f64, n0: usize) -> SimResult {
        let mut p = SimParams::new(seed, steps);
        p.controller = controller;
        p.pa = pa;
        p.n0 = n0;
        run(&p)
    }

    fn mean(v: &[u64]) -> f64 {
        v.iter().sum::<u64>() as f64 / v.len() as f64
    }

    #[test]
    fn controller_on_keeps_every_metric_inside_its_bands() {
        for pa in [1.0, 1.25] {
            let r = run_with(11, 200, true, pa, 120);
            let v = r.band_violations(0);
            assert!(v.is_empty(), "pa={pa}: {v:?}");
            // and the controller really acted: the rate moved
            let rates: Vec<f64> = r.steps.iter().map(|s| s.rate).collect();
            let (lo, hi) = rates
                .iter()
                .fold((f64::MAX, f64::MIN), |(a, b), &x| (a.min(x), b.max(x)));
            assert!(hi - lo > 0.2, "rate never moved: {lo}..{hi}");
        }
    }

    #[test]
    fn controller_off_preferential_attachment_stress_leaves_the_bands() {
        let r = run_with(11, 200, false, 1.5, 120);
        let kinds: std::collections::BTreeSet<&str> =
            r.band_violations(0).iter().map(|v| v.1).collect();
        assert!(kinds.contains("density"), "{kinds:?}");
        assert!(kinds.contains("gini"), "{kinds:?}");
        assert!(kinds.contains("q"), "{kinds:?}");
    }

    #[test]
    fn per_step_cost_is_bounded_and_independent_of_graph_size() {
        let small = run_with(5, 120, true, 1.0, 120);
        let big = run_with(5, 120, true, 1.0, 480);
        let ops = |r: &SimResult| r.steps.iter().map(|s| s.ops).collect::<Vec<_>>();
        let (a, b) = (ops(&small), ops(&big));
        // absolute bound on the hot path of every step
        assert!(
            a.iter().chain(&b).all(|&o| o <= 200_000),
            "{:?}",
            a.iter().max()
        );
        // once the session window is full, cost does not grow with the graph
        let (late_a, mid_a) = (mean(&a[80..]), mean(&a[60..80]));
        assert!(late_a <= 1.5 * mid_a, "{late_a} vs {mid_a}");
        // a 4x larger graph does not cost 4x per step
        assert!(
            mean(&b[60..]) <= 2.0 * mean(&a[60..]),
            "{} vs {}",
            mean(&b[60..]),
            mean(&a[60..])
        );
        // whole-graph (sleep) passes are linear in the graph, and rare
        for r in [&small, &big] {
            let sleeps = r.steps.iter().filter(|s| s.sleep_ops > 0).count();
            assert!(sleeps <= r.steps.len() / 20 + 1 + 2, "{sleeps}");
            for s in &r.steps {
                assert!(s.sleep_ops <= 1000 * (s.n + s.edges) as u64, "{s:?}");
            }
        }
        // the unmanaged baseline is cheap but unbounded in its effects
        let off = run_with(5, 120, false, 1.0, 120);
        assert!(off.steps.iter().all(|s| s.sleep_ops == 0));
    }

    #[test]
    fn same_seed_gives_byte_identical_output_and_other_seeds_differ() {
        let a = run_with(3, 60, true, 1.0, 120).render();
        let b = run_with(3, 60, true, 1.0, 120).render();
        assert_eq!(a, b);
        assert_ne!(a, run_with(4, 60, true, 1.0, 120).render());
        let c = run_with(3, 40, false, 1.0, 120).render();
        assert_eq!(c, run_with(3, 40, false, 1.0, 120).render());
    }

    #[test]
    fn traced_run_matches_plain_run_and_records_every_change() {
        let mut p = SimParams::new(3, 25);
        p.n0 = 60;
        let plain = run(&p);
        let (r, tr) = run_traced(&p, None);
        assert_eq!(plain.render(), r.render());
        assert_eq!(tr.deltas.len(), 25);
        assert!(!tr.truncated);
        // replaying the deltas on the initial graph reproduces the final edge count
        let mut rng = Rng::new(p.seed ^ 0x005e_ed0f_9a0b);
        let (g, _) = initial_graph(&p, &mut rng);
        let mut edges: BTreeSet<(usize, usize)> =
            g.edges().into_iter().map(|(u, v, _)| (u, v)).collect();
        let mut nodes = g.n();
        for d in &tr.deltas {
            nodes += d.new_nodes.len();
            for a in &d.added {
                assert!(edges.insert((a.0, a.1)));
            }
            for x in &d.pruned {
                assert!(edges.remove(x));
            }
        }
        assert_eq!(nodes, r.steps.last().unwrap().n);
        assert!(tr.deltas.iter().any(|d| !d.reinforced.is_empty()));
        let (_, cut) = run_traced(&p, Some(std::time::Duration::ZERO));
        assert!(cut.truncated && cut.deltas.len() < 25);
    }

    #[test]
    fn living_partition_matches_a_fresh_modularity_computation() {
        let p = SimParams::new(9, 80);
        // re-run through the engine to inspect its state
        let mut rng = Rng::new(p.seed ^ 0x005e_ed0f_9a0b);
        let (g, comm) = initial_graph(&p, &mut rng);
        let n0 = g.n();
        let layers = vec![3u8; n0];
        let mut e = Engine::new(GrowthConfig::all_on(p.seed), g, layers);
        let mut c = comm;
        let mut rng = Rng::new(1);
        for step in 1..=60 {
            let n = e.g.n();
            let sessions: Vec<Vec<usize>> = (0..4)
                .map(|_| {
                    let t = c[rng.below(n)];
                    (0..6)
                        .map(|_| loop {
                            let u = rng.below(n);
                            if c[u] == t {
                                break u;
                            }
                        })
                        .collect()
                })
                .collect();
            let notes: Vec<NewNote> = (0..2)
                .map(|_| {
                    let t = rng.below(n);
                    c.push(c[t]);
                    NewNote { links: vec![t] }
                })
                .collect();
            e.cycle(&sessions, &notes, step as f64);
        }
        let l = e.living.as_ref().unwrap();
        let fresh = cortex_graph::modularity(&cortex_stats::csr_of(&e.adj), &l.labels);
        assert!((l.q() - fresh).abs() < 1e-9, "{} vs {}", l.q(), fresh);
        assert_eq!(e.adj, e.g.adj(e.cfg.living.edge_floor));
    }

    #[test]
    fn proposals_are_data_only_and_default_config_changes_nothing() {
        // all mechanisms off: the engine reinforces plainly and proposes nothing
        let mut rng = Rng::new(2);
        let (g, _) = initial_graph(&SimParams::new(2, 1), &mut rng);
        let n = g.n();
        let mut e = Engine::new(GrowthConfig::default(), g, vec![3; n]);
        let r = e.cycle(&[vec![0, 1, 2]], &[NewNote { links: vec![0] }], 1.0);
        assert!(r.proposals.links.is_empty() && r.proposals.maturations.is_empty());
        assert!(r.proposals.archive.is_empty() && r.proposals.splits.is_empty());
        assert!(!r.decision.active);
        assert!(e.living.is_none());
    }
}
