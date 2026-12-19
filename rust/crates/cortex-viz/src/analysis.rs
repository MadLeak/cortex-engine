//! Structural statistics every view needs, all deterministic for a seed.
use crate::model::VizInput;
use cortex_stats::betweenness::{betweenness_adj, BetweennessConfig};
use cortex_stats::community::{communities, CommunityConfig};
use cortex_stats::pagerank::{ppr_adj, PprConfig};
use cortex_stats::{adj_from_edges, csr_of};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default)]
pub struct Analysis {
    pub adj: Vec<Vec<usize>>,
    /// Weighted adjacency `(neighbour, weight)`, sorted by neighbour.
    pub wadj: Vec<Vec<(usize, f64)>>,
    pub labels: Vec<usize>,
    pub ncomm: usize,
    pub modularity: f64,
    pub pagerank: Vec<f64>,
    pub strength: Vec<f64>,
    pub coreness: Vec<usize>,
    pub betweenness: Vec<f64>,
    /// Percentile of PageRank in `[0, 1]` (ties share their mean rank).
    pub pct: Vec<f64>,
}

/// Percentile in `[0, 1]` of each value (ties share the mean rank); one value gives 0.5.
pub fn percentiles(v: &[f64]) -> Vec<f64> {
    let n = v.len();
    let mut out = vec![0.5; n];
    if n < 2 {
        return out;
    }
    let mut idx: Vec<usize> = (0..n).collect();
    idx.sort_by(|&a, &b| v[a].total_cmp(&v[b]).then(a.cmp(&b)));
    let mut i = 0;
    while i < n {
        let mut j = i;
        while j + 1 < n && v[idx[j + 1]] == v[idx[i]] {
            j += 1;
        }
        let p = (i + j) as f64 / 2.0 / (n - 1) as f64;
        for &k in &idx[i..=j] {
            out[k] = p;
        }
        i = j + 1;
    }
    out
}

fn core_numbers(adj: &[Vec<usize>]) -> Vec<usize> {
    let n = adj.len();
    let mut deg: Vec<usize> = adj.iter().map(Vec::len).collect();
    let mut heap: BTreeSet<(usize, usize)> = (0..n).map(|i| (deg[i], i)).collect();
    let mut core = vec![0; n];
    let mut high = 0;
    while let Some((d, u)) = heap.pop_first() {
        high = high.max(d);
        core[u] = high;
        for &v in &adj[u] {
            if heap.remove(&(deg[v], v)) {
                deg[v] -= 1;
                heap.insert((deg[v], v));
            }
        }
    }
    core
}

pub fn analyze(inp: &VizInput, seed: u64) -> Analysis {
    let n = inp.len();
    if n == 0 {
        return Analysis::default();
    }
    let pairs: Vec<(usize, usize)> = inp.edges.iter().map(|&(a, b, _)| (a, b)).collect();
    let adj = adj_from_edges(n, &pairs);
    let mut wadj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    let mut strength = vec![0.0; n];
    for &(a, b, w) in &inp.edges {
        if a != b && a < n && b < n && w > 0.0 {
            wadj[a].push((b, w));
            wadj[b].push((a, w));
            strength[a] += w;
            strength[b] += w;
        }
    }
    for l in &mut wadj {
        l.sort_by_key(|&(v, _)| v);
    }
    let g = csr_of(&adj);
    let comm = communities(
        &g,
        &CommunityConfig {
            seed,
            ..CommunityConfig::default()
        },
    );
    let (labels, ncomm, modularity) = match comm {
        Some(c) => (c.labels, c.count, c.modularity),
        None => ((0..n).collect(), n, 0.0),
    };
    let all: Vec<usize> = (0..n).collect();
    let pagerank = ppr_adj(&adj, &all, &PprConfig::default())
        .map(|r| r.p)
        .unwrap_or_else(|| vec![1.0 / n as f64; n]);
    let betweenness = betweenness_adj(
        &adj,
        &BetweennessConfig {
            enabled: true,
            sources: 128,
            seed,
        },
    );
    let coreness = core_numbers(&adj);
    let pct = percentiles(&pagerank);
    Analysis {
        adj,
        wadj,
        labels,
        ncomm,
        modularity,
        pagerank,
        strength,
        coreness,
        betweenness,
        pct,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_share_ties() {
        let p = percentiles(&[1.0, 5.0, 5.0, 9.0]);
        assert_eq!(p, vec![0.0, 0.5, 0.5, 1.0]);
        assert_eq!(percentiles(&[3.0]), vec![0.5]);
    }

    #[test]
    fn coreness_of_triangle_with_tail() {
        let inp = VizInput::from_edges(4, &[(0, 1), (1, 2), (0, 2), (2, 3)]);
        let a = analyze(&inp, 1);
        assert_eq!(a.coreness, vec![2, 2, 2, 1]);
        assert_eq!(a.labels.len(), 4);
    }
}
