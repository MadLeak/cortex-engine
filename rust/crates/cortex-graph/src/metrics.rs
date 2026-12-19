//! Degree-based structural metrics over the undirected view of a graph.

/// Newman's degree assortativity of the undirected view of `g`.
///
/// For every undirected edge `(u, v)` with `u < v`, let `j` and `k` be the
/// undirected degrees of `u` and `v`, and let `M` be the number of undirected
/// edges. The coefficient is
/// `r = (sum(j*k)/M - (sum(j+k)/(2M))^2) / (sum(j^2 + k^2)/(2M) - (sum(j+k)/(2M))^2)`.
/// Returns 0.0 when `M` is 0 or when the denominator is 0.
pub fn degree_assortativity<G: crate::Graph>(g: &G) -> f64 {
    let adj = crate::undirected_adjacency(g);
    let degree: Vec<usize> = adj.iter().map(|nbrs| nbrs.len()).collect();
    let mut m = 0usize;
    let mut sum_jk = 0f64;
    let mut sum_j_plus_k = 0f64;
    let mut sum_squares = 0f64;
    for (u, nbrs) in adj.iter().enumerate() {
        for &v in nbrs {
            if u < v {
                let j = degree[u] as f64;
                let k = degree[v] as f64;
                sum_jk += j * k;
                sum_j_plus_k += j + k;
                sum_squares += j * j + k * k;
                m += 1;
            }
        }
    }
    if m == 0 {
        return 0.0;
    }
    let m_f = m as f64;
    let mean = sum_j_plus_k / (2.0 * m_f);
    let denominator = sum_squares / (2.0 * m_f) - mean * mean;
    if denominator == 0.0 {
        return 0.0;
    }
    (sum_jk / m_f - mean * mean) / denominator
}

/// Density of the undirected view of `g`: `2m / (n * (n - 1))`, with `m` the
/// number of undirected edges and `n` the number of nodes. Returns 0.0 when
/// `n` is less than 2.
pub fn density<G: crate::Graph>(g: &G) -> f64 {
    let adj = crate::undirected_adjacency(g);
    let n = adj.len();
    if n < 2 {
        return 0.0;
    }
    let m = adj.iter().map(|nbrs| nbrs.len()).sum::<usize>() / 2;
    let m_f = m as f64;
    let n_f = n as f64;
    (2.0 * m_f) / (n_f * (n_f - 1.0))
}

/// Jaccard similarity of the undirected neighbourhoods of `u` and `v` in `g`:
/// `|N(u) ∩ N(v)| / |N(u) ∪ N(v)|`, over the undirected views without
/// counting `u` or `v` as their own neighbours. Returns 0.0 when the union
/// is empty. Panics when `u` or `v` is not a node of `g`.
pub fn neighbor_jaccard<G: crate::Graph>(g: &G, u: usize, v: usize) -> f64 {
    let adj = crate::undirected_adjacency(g);
    if u >= adj.len() || v >= adj.len() {
        panic!(
            "neighbor_jaccard: u = {} or v = {} is not a node of the graph, which has {} nodes",
            u,
            v,
            adj.len()
        );
    }
    let set_u: std::collections::HashSet<usize> = adj[u].iter().copied().collect();
    let set_v: std::collections::HashSet<usize> = adj[v].iter().copied().collect();
    let union = set_u.union(&set_v).count();
    if union == 0 {
        return 0.0;
    }
    set_u.intersection(&set_v).count() as f64 / union as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortex_core::NodeId;

    #[test]
    fn star_of_five_nodes_is_minus_one() {
        let g = crate::Csr::from_edges(
            5,
            &[
                (NodeId(0), NodeId(1)),
                (NodeId(0), NodeId(2)),
                (NodeId(0), NodeId(3)),
                (NodeId(0), NodeId(4)),
            ],
        );
        assert!((degree_assortativity(&g) - (-1.0)).abs() < 1e-12);
    }

    #[test]
    fn path_of_four_nodes_is_minus_half() {
        let g = crate::Csr::from_edges(
            4,
            &[
                (NodeId(0), NodeId(1)),
                (NodeId(1), NodeId(2)),
                (NodeId(2), NodeId(3)),
            ],
        );
        assert!((degree_assortativity(&g) - (-0.5)).abs() < 1e-12);
    }

    #[test]
    fn cycle_of_four_nodes_has_zero_denominator() {
        let g = crate::Csr::from_edges(
            4,
            &[
                (NodeId(0), NodeId(1)),
                (NodeId(1), NodeId(2)),
                (NodeId(2), NodeId(3)),
                (NodeId(3), NodeId(0)),
            ],
        );
        assert_eq!(degree_assortativity(&g), 0.0);
    }

    #[test]
    fn density_of_triangle_is_one() {
        let g = crate::Csr::from_edges(
            3,
            &[
                (NodeId(0), NodeId(1)),
                (NodeId(1), NodeId(2)),
                (NodeId(2), NodeId(0)),
            ],
        );
        assert_eq!(density(&g), 1.0);
    }

    #[test]
    fn density_of_path_of_four_nodes_is_half() {
        let g = crate::Csr::from_edges(
            4,
            &[
                (NodeId(0), NodeId(1)),
                (NodeId(1), NodeId(2)),
                (NodeId(2), NodeId(3)),
            ],
        );
        assert_eq!(density(&g), 0.5);
    }

    #[test]
    fn density_of_single_node_is_zero() {
        let g = crate::Csr::from_edges(1, &[]);
        assert_eq!(density(&g), 0.0);
    }

    #[test]
    fn neighbor_jaccard_of_path_of_four_nodes() {
        let g = crate::Csr::from_edges(
            4,
            &[
                (NodeId(0), NodeId(1)),
                (NodeId(1), NodeId(2)),
                (NodeId(2), NodeId(3)),
            ],
        );
        assert_eq!(neighbor_jaccard(&g, 0, 2), 0.5);
        assert_eq!(neighbor_jaccard(&g, 1, 3), 0.5);
    }
}
