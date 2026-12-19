//! Weak-tie-aware pruning: low-weight edges are judged against their own
//! community, and edges that bridge communities are never candidates
//! (Granovetter: weak ties between groups carry the novelty).

#[derive(Debug, Clone)]
pub struct PruneConfig {
    pub enabled: bool,
    /// Within a community, edges with weight strictly below this quantile
    /// (0..1) of the community's internal weights are candidates.
    pub quantile: f64,
    /// Communities with fewer internal edges than this are left alone.
    pub min_community_edges: usize,
    /// Never propose a removal that would leave an endpoint below this degree.
    pub min_degree: usize,
}

impl Default for PruneConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            quantile: 0.25,
            min_community_edges: 4,
            min_degree: 1,
        }
    }
}

/// Edges `(u, v, w)` that may be pruned, ascending by weight then pair.
/// `community[i]` is the community of node `i`. Inter-community edges are
/// always kept, whatever their weight. Empty when disabled.
pub fn prune_candidates(
    n: usize,
    edges: &[(usize, usize, f64)],
    community: &[usize],
    cfg: &PruneConfig,
) -> Vec<(usize, usize, f64)> {
    if !cfg.enabled || community.len() != n {
        return Vec::new();
    }
    let mut degree = vec![0usize; n];
    let mut by_comm: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for (i, &(u, v, _)) in edges.iter().enumerate() {
        if u >= n || v >= n || u == v {
            continue;
        }
        degree[u] += 1;
        degree[v] += 1;
        if community[u] == community[v] {
            by_comm.entry(community[u]).or_default().push(i);
        }
    }
    let mut cands: Vec<usize> = Vec::new();
    for ids in by_comm.values() {
        if ids.len() < cfg.min_community_edges {
            continue;
        }
        let mut ws: Vec<f64> = ids.iter().map(|&i| edges[i].2).collect();
        ws.sort_by(f64::total_cmp);
        let pos = ((ws.len() - 1) as f64 * cfg.quantile.clamp(0.0, 1.0)).round() as usize;
        let threshold = ws[pos];
        cands.extend(ids.iter().copied().filter(|&i| edges[i].2 < threshold));
    }
    cands.sort_by(|&a, &b| {
        edges[a]
            .2
            .total_cmp(&edges[b].2)
            .then((edges[a].0, edges[a].1).cmp(&(edges[b].0, edges[b].1)))
    });
    let mut out = Vec::new();
    for i in cands {
        let (u, v, w) = edges[i];
        if degree[u] > cfg.min_degree && degree[v] > cfg.min_degree {
            degree[u] -= 1;
            degree[v] -= 1;
            out.push((u, v, w));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_weak_bridges_and_prunes_weak_internal_edges() {
        // Two communities {0..3} and {4..7}; the 3-4 bridge is the weakest edge.
        let mut e = vec![];
        for a in 0..4 {
            for b in a + 1..4 {
                e.push((a, b, 5.0));
                e.push((a + 4, b + 4, 5.0));
            }
        }
        e.push((3, 4, 0.1));
        e.push((0, 1, 0.5)); // weak but internal
        let e: Vec<_> = {
            // make (0,1) the weak one instead of the strong duplicate
            let mut v: Vec<_> = e
                .into_iter()
                .filter(|&(a, b, w)| !(a == 0 && b == 1 && w == 5.0))
                .collect();
            v.sort_by_key(|x| (x.0, x.1));
            v
        };
        let comm = [0, 0, 0, 0, 1, 1, 1, 1];
        let out = prune_candidates(8, &e, &comm, &PruneConfig::default());
        assert_eq!(out, vec![(0, 1, 0.5)]);
        assert!(!out.iter().any(|&(u, v, _)| (u, v) == (3, 4)));
        // A global-weight rule would have pruned the bridge first.
        let min = e.iter().map(|x| x.2).fold(f64::INFINITY, f64::min);
        assert_eq!(min, 0.1);
    }

    #[test]
    fn respects_min_degree_disabled_and_uniform_weights() {
        let e = [(0, 1, 1.0), (1, 2, 1.0), (2, 3, 1.0), (3, 0, 1.0)];
        let comm = [0; 4];
        assert!(prune_candidates(4, &e, &comm, &PruneConfig::default()).is_empty());
        let w = [
            (0, 1, 0.1),
            (1, 2, 1.0),
            (2, 3, 1.0),
            (3, 0, 1.0),
            (0, 2, 2.0),
        ];
        let cfg = PruneConfig {
            quantile: 0.5,
            ..PruneConfig::default()
        };
        assert_eq!(prune_candidates(4, &w, &comm, &cfg), vec![(0, 1, 0.1)]);
        let strict = PruneConfig {
            min_degree: 3,
            ..cfg.clone()
        };
        assert!(prune_candidates(4, &w, &comm, &strict).is_empty());
        let off = PruneConfig {
            enabled: false,
            ..cfg
        };
        assert!(prune_candidates(4, &w, &comm, &off).is_empty());
    }
}
