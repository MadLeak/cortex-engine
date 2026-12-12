//! Split and merge proposals (7.2). A community that exceeds its size limit
//! proposes a split along the Fiedler vector (spectral bisection); two
//! communities with a lot of weight between them propose a merge. Only the
//! communities that qualify by size or by cross weight are looked at.
use crate::rng_util::shuffled;
use crate::wgraph::Ops;
use cortex_stats::Adj;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct RestructureConfig {
    pub enabled: bool,
    /// A community whose total node size exceeds this proposes a split.
    pub max_size: f64,
    /// Each side of a split must keep at least this many notes.
    pub min_part: usize,
    /// Merge when cross edges / (smaller community's degree sum) >= this.
    pub merge_ratio: f64,
    /// A merge may not create a community larger than this.
    pub merge_max_size: f64,
    /// Proposals per call (budget).
    pub top_k: usize,
    /// Power-iteration steps for the Fiedler vector.
    pub iterations: usize,
    pub seed: u64,
}

impl Default for RestructureConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_size: 40.0,
            min_part: 3,
            merge_ratio: 0.3,
            merge_max_size: 40.0,
            top_k: 5,
            iterations: 300,
            seed: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SplitProposal {
    pub community: usize,
    pub size: f64,
    pub part_a: Vec<usize>,
    pub part_b: Vec<usize>,
    /// Algebraic connectivity (second-smallest Laplacian eigenvalue) of the
    /// community: small means a clean cut exists.
    pub fiedler_value: f64,
    pub cut_edges: usize,
    /// Modularity change if the split is applied (evidence, can be < 0).
    pub delta_q: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MergeProposal {
    pub a: usize,
    pub b: usize,
    pub cross_edges: usize,
    pub ratio: f64,
    pub size: f64,
    pub delta_q: f64,
}

fn sizes(labels: &[usize], node_size: &[f64]) -> BTreeMap<usize, f64> {
    let mut m = BTreeMap::new();
    for (u, &l) in labels.iter().enumerate() {
        *m.entry(l).or_insert(0.0) += node_size[u];
    }
    m
}

fn q_of(adj: &Adj, labels: &[usize]) -> f64 {
    cortex_graph::modularity(&cortex_stats::csr_of(adj), labels)
}

/// Fiedler vector and value of the subgraph induced by `members` (sorted
/// node ids), by power iteration on `c I - L` with the constant vector
/// projected out. Returns `(vector over members, lambda_2)`.
pub fn fiedler(
    adj: &Adj,
    members: &[usize],
    iterations: usize,
    seed: u64,
    ops: &mut Ops,
) -> (Vec<f64>, f64) {
    let k = members.len();
    let idx: BTreeMap<usize, usize> = members.iter().enumerate().map(|(i, &u)| (u, i)).collect();
    let local: Vec<Vec<usize>> = members
        .iter()
        .map(|&u| adj[u].iter().filter_map(|v| idx.get(v).copied()).collect())
        .collect();
    let dmax = local.iter().map(Vec::len).max().unwrap_or(0) as f64;
    let c = 2.0 * dmax + 1.0;
    let order = shuffled(&(0..k).collect::<Vec<_>>(), seed);
    let mut v: Vec<f64> = vec![0.0; k];
    for (r, &i) in order.iter().enumerate() {
        v[i] = (r as f64 + 1.0) - (k as f64 + 1.0) / 2.0 + 0.001 * i as f64;
    }
    let normalise = |v: &mut Vec<f64>| {
        let mean = v.iter().sum::<f64>() / k as f64;
        v.iter_mut().for_each(|x| *x -= mean);
        let nrm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
        if nrm > 0.0 {
            v.iter_mut().for_each(|x| *x /= nrm);
        }
    };
    normalise(&mut v);
    let edges: usize = local.iter().map(Vec::len).sum();
    for _ in 0..iterations {
        let mut w = vec![0.0; k];
        for i in 0..k {
            // (c I - L) v = (c - d_i) v_i + sum_j v_j
            let mut s = (c - local[i].len() as f64) * v[i];
            for &j in &local[i] {
                s += v[j];
            }
            w[i] = s;
        }
        ops.add(edges + k);
        normalise(&mut w);
        v = w;
    }
    // Rayleigh quotient v' L v
    let mut lv = 0.0;
    for i in 0..k {
        for &j in &local[i] {
            lv += v[i] * (v[i] - v[j]);
        }
    }
    (v, lv.max(0.0))
}

/// Split proposals for communities above `max_size`, largest first, at most
/// `top_k`. Empty when disabled.
pub fn propose_splits(
    adj: &Adj,
    labels: &[usize],
    node_size: &[f64],
    cfg: &RestructureConfig,
    ops: &mut Ops,
) -> Vec<SplitProposal> {
    if !cfg.enabled {
        return Vec::new();
    }
    let sz = sizes(labels, node_size);
    let mut big: Vec<(usize, f64)> = sz.into_iter().filter(|&(_, s)| s > cfg.max_size).collect();
    big.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    big.truncate(cfg.top_k);
    let q0 = q_of(adj, labels);
    let fresh = labels.iter().copied().max().map_or(0, |m| m + 1);
    let mut out = Vec::new();
    for (c, size) in big {
        let members: Vec<usize> = (0..labels.len()).filter(|&u| labels[u] == c).collect();
        if members.len() < 2 * cfg.min_part {
            continue;
        }
        let (v, lambda) = fiedler(adj, &members, cfg.iterations, cfg.seed ^ c as u64, ops);
        let mut side: Vec<bool> = v.iter().map(|&x| x >= 0.0).collect();
        let count = |s: &[bool]| s.iter().filter(|&&b| b).count();
        if count(&side) < cfg.min_part || members.len() - count(&side) < cfg.min_part {
            // fall back to the median split
            let mut sorted = v.clone();
            sorted.sort_by(f64::total_cmp);
            let med = sorted[sorted.len() / 2];
            side = v.iter().map(|&x| x >= med).collect();
            if count(&side) < cfg.min_part || members.len() - count(&side) < cfg.min_part {
                continue;
            }
        }
        let part_a: Vec<usize> = members
            .iter()
            .zip(&side)
            .filter(|(_, &s)| s)
            .map(|(&u, _)| u)
            .collect();
        let part_b: Vec<usize> = members
            .iter()
            .zip(&side)
            .filter(|(_, &s)| !s)
            .map(|(&u, _)| u)
            .collect();
        let in_a: std::collections::BTreeSet<usize> = part_a.iter().copied().collect();
        let cut_edges = part_a
            .iter()
            .map(|&u| {
                adj[u]
                    .iter()
                    .filter(|v| labels[**v] == c && !in_a.contains(v))
                    .count()
            })
            .sum();
        ops.add(members.len());
        let mut after = labels.to_vec();
        for &u in &part_b {
            after[u] = fresh;
        }
        out.push(SplitProposal {
            community: c,
            size,
            part_a,
            part_b,
            fiedler_value: lambda,
            cut_edges,
            delta_q: q_of(adj, &after) - q0,
        });
    }
    out
}

/// Merge proposals: pairs of communities whose cross edges are a large
/// share of the smaller one's degree sum, whose union fits the size limit
/// and whose merge raises Q. Best ratio first, at most `top_k`. Empty when
/// disabled.
pub fn propose_merges(
    adj: &Adj,
    labels: &[usize],
    node_size: &[f64],
    cfg: &RestructureConfig,
    ops: &mut Ops,
) -> Vec<MergeProposal> {
    if !cfg.enabled {
        return Vec::new();
    }
    let sz = sizes(labels, node_size);
    let mut vol: BTreeMap<usize, usize> = BTreeMap::new();
    let mut cross: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for (u, l) in adj.iter().enumerate() {
        *vol.entry(labels[u]).or_insert(0) += l.len();
        for &v in l {
            if u < v && labels[u] != labels[v] {
                let key = (labels[u].min(labels[v]), labels[u].max(labels[v]));
                *cross.entry(key).or_insert(0) += 1;
            }
        }
        ops.add(l.len());
    }
    let mut cand: Vec<MergeProposal> = Vec::new();
    for (&(a, b), &x) in &cross {
        let denom = vol[&a].min(vol[&b]) as f64;
        let ratio = x as f64 / denom;
        let size = sz[&a] + sz[&b];
        if ratio >= cfg.merge_ratio && size <= cfg.merge_max_size {
            cand.push(MergeProposal {
                a,
                b,
                cross_edges: x,
                ratio,
                size,
                delta_q: 0.0,
            });
        }
    }
    cand.sort_by(|p, q| {
        q.ratio
            .total_cmp(&p.ratio)
            .then((p.a, p.b).cmp(&(q.a, q.b)))
    });
    cand.truncate(cfg.top_k);
    let q0 = q_of(adj, labels);
    let mut out = Vec::new();
    for mut p in cand {
        let merged: Vec<usize> = labels
            .iter()
            .map(|&l| if l == p.b { p.a } else { l })
            .collect();
        p.delta_q = q_of(adj, &merged) - q0;
        if p.delta_q > 0.0 {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortex_stats::adj_from_edges;

    fn on() -> RestructureConfig {
        RestructureConfig {
            enabled: true,
            max_size: 10.0,
            ..Default::default()
        }
    }

    fn clique_edges(base: usize, s: usize, out: &mut Vec<(usize, usize)>) {
        for i in 0..s {
            for j in i + 1..s {
                out.push((base + i, base + j));
            }
        }
    }

    /// Two 6-cliques joined by a single edge, all labelled 0.
    fn dumbbell() -> (Adj, Vec<usize>) {
        let mut e = Vec::new();
        clique_edges(0, 6, &mut e);
        clique_edges(6, 6, &mut e);
        e.push((5, 6));
        (adj_from_edges(12, &e), vec![0; 12])
    }

    #[test]
    fn fiedler_value_of_a_path_matches_the_closed_form() {
        // path of 5: lambda_2 = 2 - 2 cos(pi / 5)
        let a = adj_from_edges(5, &[(0, 1), (1, 2), (2, 3), (3, 4)]);
        let (_, l2) = fiedler(&a, &[0, 1, 2, 3, 4], 5000, 1, &mut Ops::default());
        let want = 2.0 - 2.0 * (std::f64::consts::PI / 5.0).cos();
        assert!((l2 - want).abs() < 1e-3, "{l2} vs {want}");
    }

    #[test]
    fn splits_the_dumbbell_at_the_bridge() {
        let (a, l) = dumbbell();
        let p = propose_splits(&a, &l, &[1.0; 12], &on(), &mut Ops::default());
        assert_eq!(p.len(), 1);
        let s = &p[0];
        let (lo, hi) = if s.part_a.contains(&0) {
            (&s.part_a, &s.part_b)
        } else {
            (&s.part_b, &s.part_a)
        };
        assert_eq!(lo, &(0..6).collect::<Vec<_>>());
        assert_eq!(hi, &(6..12).collect::<Vec<_>>());
        assert_eq!(s.cut_edges, 1);
        assert!(s.delta_q > 0.3, "{}", s.delta_q);
        assert!(s.fiedler_value < 0.5);
    }

    #[test]
    fn small_communities_and_disabled_propose_nothing() {
        let (a, l) = dumbbell();
        let big = RestructureConfig {
            max_size: 100.0,
            ..on()
        };
        assert!(propose_splits(&a, &l, &[1.0; 12], &big, &mut Ops::default()).is_empty());
        assert!(propose_splits(
            &a,
            &l,
            &[1.0; 12],
            &RestructureConfig::default(),
            &mut Ops::default()
        )
        .is_empty());
        assert!(propose_merges(
            &a,
            &l,
            &[1.0; 12],
            &RestructureConfig::default(),
            &mut Ops::default()
        )
        .is_empty());
    }

    #[test]
    fn merges_two_communities_that_are_really_one() {
        // one 8-clique split arbitrarily into two labelled halves, plus an
        // unrelated far clique.
        let mut e = Vec::new();
        clique_edges(0, 8, &mut e);
        clique_edges(8, 5, &mut e);
        let a = adj_from_edges(13, &e);
        let labels: Vec<usize> = (0..13)
            .map(|u| {
                if u < 4 {
                    0
                } else if u < 8 {
                    1
                } else {
                    2
                }
            })
            .collect();
        let m = propose_merges(&a, &labels, &[1.0; 13], &on(), &mut Ops::default());
        assert_eq!(m.len(), 1);
        assert_eq!((m[0].a, m[0].b), (0, 1));
        assert!(m[0].delta_q > 0.0);
        assert_eq!(m[0].cross_edges, 16);
    }

    #[test]
    fn merge_respects_the_size_limit() {
        let mut e = Vec::new();
        clique_edges(0, 8, &mut e);
        let a = adj_from_edges(8, &e);
        let labels: Vec<usize> = (0..8).map(|u| u / 4).collect();
        let cfg = RestructureConfig {
            merge_max_size: 6.0,
            ..on()
        };
        assert!(propose_merges(&a, &labels, &[1.0; 8], &cfg, &mut Ops::default()).is_empty());
    }

    #[test]
    fn deterministic() {
        let (a, l) = dumbbell();
        let s = vec![1.0; 12];
        assert_eq!(
            propose_splits(&a, &l, &s, &on(), &mut Ops::default()),
            propose_splits(&a, &l, &s, &on(), &mut Ops::default())
        );
    }
}
