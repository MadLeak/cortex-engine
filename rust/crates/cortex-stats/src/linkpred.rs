//! Link prediction from shared neighbourhoods.
use crate::Adj;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkScore {
    CommonNeighbours,
    AdamicAdar,
}

#[derive(Debug, Clone)]
pub struct LinkPredConfig {
    pub enabled: bool,
    pub score: LinkScore,
    pub top_k: usize,
}

impl Default for LinkPredConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            score: LinkScore::AdamicAdar,
            top_k: 20,
        }
    }
}

/// Number of common neighbours of `u` and `v`.
pub fn common_neighbours(adj: &Adj, u: usize, v: usize) -> usize {
    common(adj, u, v).count()
}

fn common<'a>(adj: &'a Adj, u: usize, v: usize) -> impl Iterator<Item = usize> + 'a {
    adj[u]
        .iter()
        .copied()
        .filter(move |w| adj[v].binary_search(w).is_ok())
}

/// Adamic-Adar index: sum over common neighbours `z` of `1 / ln(degree(z))`.
pub fn adamic_adar(adj: &Adj, u: usize, v: usize) -> f64 {
    common(adj, u, v)
        .map(|z| 1.0 / (adj[z].len() as f64).ln())
        .sum()
}

/// Best non-adjacent pairs `(u, v, score)` with `u < v` that share at least
/// one neighbour, by descending score then ascending pair. `adj` must have
/// sorted neighbour lists (as built by [`crate::adj_from_edges`]). Empty
/// when disabled.
pub fn predict_links(adj: &Adj, cfg: &LinkPredConfig) -> Vec<(usize, usize, f64)> {
    if !cfg.enabled {
        return Vec::new();
    }
    let mut scores: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for z in 0..adj.len() {
        let w = match cfg.score {
            LinkScore::CommonNeighbours => 1.0,
            LinkScore::AdamicAdar => 1.0 / (adj[z].len() as f64).ln(),
        };
        for (i, &a) in adj[z].iter().enumerate() {
            for &b in &adj[z][i + 1..] {
                if adj[a].binary_search(&b).is_err() {
                    *scores.entry((a.min(b), a.max(b))).or_insert(0.0) += w;
                }
            }
        }
    }
    let mut out: Vec<(usize, usize, f64)> =
        scores.into_iter().map(|((a, b), s)| (a, b, s)).collect();
    out.sort_by(|x, y| y.2.total_cmp(&x.2).then((x.0, x.1).cmp(&(y.0, y.1))));
    out.truncate(cfg.top_k);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adj_from_edges;

    fn g() -> Adj {
        // 0-1, 0-2, 1-3, 2-3, 2-4: deg 0:2 1:2 2:3 3:2 4:1
        adj_from_edges(5, &[(0, 1), (0, 2), (1, 3), (2, 3), (2, 4)])
    }

    #[test]
    fn known_scores() {
        let a = g();
        assert_eq!(common_neighbours(&a, 0, 3), 2);
        let want = 1.0 / 2f64.ln() + 1.0 / 3f64.ln();
        assert!((adamic_adar(&a, 0, 3) - want).abs() < 1e-12);
        assert_eq!(common_neighbours(&a, 3, 4), 1);
        assert!((adamic_adar(&a, 3, 4) - 1.0 / 3f64.ln()).abs() < 1e-12);
    }

    #[test]
    fn prediction_ranks_and_skips_existing_edges() {
        let a = g();
        let cn = LinkPredConfig {
            score: LinkScore::CommonNeighbours,
            ..LinkPredConfig::default()
        };
        let p = predict_links(&a, &cn);
        assert_eq!(p[0], (0, 3, 2.0));
        assert!(p.iter().all(|&(u, v, _)| a[u].binary_search(&v).is_err()));
        let pairs: Vec<_> = p.iter().map(|&(u, v, _)| (u, v)).collect();
        assert_eq!(pairs, vec![(0, 3), (1, 2), (0, 4), (3, 4)]);
        let aa = predict_links(&a, &LinkPredConfig::default());
        assert_eq!((aa[0].0, aa[0].1), (1, 2));
        assert!((aa[0].2 - 2.0 / 2f64.ln()).abs() < 1e-12);
        let top1 = LinkPredConfig {
            top_k: 1,
            ..LinkPredConfig::default()
        };
        assert_eq!(predict_links(&a, &top1).len(), 1);
        let off = LinkPredConfig {
            enabled: false,
            ..LinkPredConfig::default()
        };
        assert!(predict_links(&a, &off).is_empty());
    }
}
