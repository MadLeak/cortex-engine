//! Placement of new notes (7.2): label propagation. A new note takes the
//! community with the largest total weight among its strongest labelled
//! neighbours. O(degree) per note.
use crate::wgraph::{Ops, WeightedGraph};
use std::collections::BTreeMap;

/// Label of a node that has no community yet.
pub const UNLABELED: usize = usize::MAX;

#[derive(Debug, Clone)]
pub struct PlaceConfig {
    pub enabled: bool,
    /// How many of the strongest labelled neighbours vote.
    pub top_neighbours: usize,
    /// Propagation rounds over a batch of new notes.
    pub rounds: usize,
}

impl Default for PlaceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            top_neighbours: 3,
            rounds: 5,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub node: usize,
    pub community: usize,
    /// Share of the voting weight that went to the winning community.
    pub support: f64,
    /// The voters, `(neighbour, weight)`, strongest first.
    pub evidence: Vec<(usize, f64)>,
}

/// Community for `node` from its strongest labelled neighbours, or `None`
/// when disabled or when none of its neighbours has a label. `label_of`
/// gives the current label of any node ([`UNLABELED`] for none). Ties go to
/// the smallest community label.
pub fn place_node(
    g: &WeightedGraph,
    label_of: &dyn Fn(usize) -> usize,
    node: usize,
    cfg: &PlaceConfig,
    ops: &mut Ops,
) -> Option<Placement> {
    if !cfg.enabled {
        return None;
    }
    let mut voters: Vec<(usize, f64)> = g
        .neighbors(node)
        .iter()
        .filter(|(&v, _)| label_of(v) != UNLABELED)
        .map(|(&v, &w)| (v, w))
        .collect();
    ops.add(g.degree(node));
    voters.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    voters.truncate(cfg.top_neighbours.max(1));
    if voters.is_empty() {
        return None;
    }
    let mut votes: BTreeMap<usize, f64> = BTreeMap::new();
    for &(v, w) in &voters {
        *votes.entry(label_of(v)).or_insert(0.0) += w;
    }
    let total: f64 = votes.values().sum();
    let (&community, &best) = votes
        .iter()
        .max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(a.0)))?;
    Some(Placement {
        node,
        community,
        support: best / total,
        evidence: voters,
    })
}

/// Places a batch of new notes, repeating up to `rounds` times so that notes
/// whose only neighbours are other new notes are resolved once those are.
/// `labels` is not modified (the caller applies the returned placements);
/// the result does not depend on the order of `new_nodes`.
pub fn place_batch(
    g: &WeightedGraph,
    labels: &[usize],
    new_nodes: &[usize],
    cfg: &PlaceConfig,
    ops: &mut Ops,
) -> Vec<Placement> {
    let mut out: Vec<Placement> = Vec::new();
    if !cfg.enabled {
        return out;
    }
    let mut placed: BTreeMap<usize, usize> = BTreeMap::new();
    let mut pending: Vec<usize> = new_nodes.to_vec();
    pending.sort_unstable();
    for _ in 0..cfg.rounds {
        let mut next = Vec::new();
        let mut round = Vec::new();
        {
            let label_of = |v: usize| placed.get(&v).copied().unwrap_or(labels[v]);
            for &u in &pending {
                match place_node(g, &label_of, u, cfg, ops) {
                    Some(p) => round.push(p),
                    None => next.push(u),
                }
            }
        }
        // apply after the round so the result does not depend on order
        for p in &round {
            placed.insert(p.node, p.community);
        }
        let progressed = !round.is_empty();
        out.extend(round);
        pending = next;
        if pending.is_empty() || !progressed {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> PlaceConfig {
        PlaceConfig {
            enabled: true,
            ..Default::default()
        }
    }

    fn place(
        g: &WeightedGraph,
        labels: &[usize],
        node: usize,
        cfg: &PlaceConfig,
    ) -> Option<Placement> {
        place_node(g, &|v| labels[v], node, cfg, &mut Ops::default())
    }

    #[test]
    fn takes_the_community_of_the_strongest_neighbours() {
        let mut g = WeightedGraph::new(6);
        // 0,1,2 in community 5; 3,4 in community 9; node 5 is new.
        let labels = vec![5, 5, 5, 9, 9, UNLABELED];
        g.set_weight(5, 0, 3.0);
        g.set_weight(5, 1, 2.0);
        g.set_weight(5, 3, 4.0);
        g.set_weight(5, 4, 0.1);
        let p = place(&g, &labels, 5, &on()).unwrap();
        // top 3 are 3 (9), 0 (5), 1 (5): 5 wins with 5.0 vs 4.0
        assert_eq!(p.community, 5);
        assert!((p.support - 5.0 / 9.0).abs() < 1e-12);
        assert_eq!(p.evidence.len(), 3);
        assert_eq!(p.evidence[0].0, 3);
    }

    #[test]
    fn no_labelled_neighbour_or_disabled_gives_none() {
        let mut g = WeightedGraph::new(3);
        g.set_weight(0, 1, 1.0);
        let labels = vec![UNLABELED, UNLABELED, 0];
        assert!(place(&g, &labels, 0, &on()).is_none());
        assert!(place(&g, &labels, 2, &on()).is_none());
        g.set_weight(0, 2, 1.0);
        assert!(place(&g, &labels, 0, &PlaceConfig::default()).is_none());
        assert_eq!(place(&g, &labels, 0, &on()).unwrap().community, 0);
    }

    #[test]
    fn ties_go_to_the_smallest_label() {
        let mut g = WeightedGraph::new(3);
        g.set_weight(0, 1, 1.0);
        g.set_weight(0, 2, 1.0);
        let labels = vec![UNLABELED, 7, 3];
        assert_eq!(place(&g, &labels, 0, &on()).unwrap().community, 3);
    }

    #[test]
    fn batch_chains_through_new_notes_and_is_order_independent() {
        let mut g = WeightedGraph::new(4);
        g.set_weight(0, 1, 2.0); // 0 labelled, 1 new
        g.set_weight(1, 2, 2.0); // 2 new, only linked to new 1
        g.set_weight(2, 3, 1.0); // 3 new, linked to new 2
        let labels = vec![4, UNLABELED, UNLABELED, UNLABELED];
        let a = place_batch(&g, &labels, &[1, 2, 3], &on(), &mut Ops::default());
        let b = place_batch(&g, &labels, &[3, 2, 1], &on(), &mut Ops::default());
        assert_eq!(a, b);
        assert_eq!(a.len(), 3);
        assert!(a.iter().all(|p| p.community == 4));
        assert!(place_batch(
            &g,
            &labels,
            &[1],
            &PlaceConfig::default(),
            &mut Ops::default()
        )
        .is_empty());
    }
}
