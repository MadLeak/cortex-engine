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
/// when disabled or when none of its neighbours has a label. Ties go to the
/// smallest community label.
pub fn place_node(
    g: &WeightedGraph,
    labels: &[usize],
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
        .filter(|(&v, _)| labels[v] != UNLABELED)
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
        *votes.entry(labels[v]).or_insert(0.0) += w;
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
/// Writes the labels into `labels` and returns the placements made.
pub fn place_batch(
    g: &WeightedGraph,
    labels: &mut [usize],
    new_nodes: &[usize],
    cfg: &PlaceConfig,
    ops: &mut Ops,
) -> Vec<Placement> {
    let mut out = Vec::new();
    if !cfg.enabled {
        return out;
    }
    let mut pending: Vec<usize> = new_nodes.to_vec();
    for _ in 0..cfg.rounds {
        let mut next = Vec::new();
        let mut round = Vec::new();
        for &u in &pending {
            match place_node(g, labels, u, cfg, ops) {
                Some(p) => round.push(p),
                None => next.push(u),
            }
        }
        // apply after the round so the result does not depend on order
        for p in &round {
            labels[p.node] = p.community;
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

    #[test]
    fn takes_the_community_of_the_strongest_neighbours() {
        let mut g = WeightedGraph::new(6);
        // 0,1,2 in community 5; 3,4 in community 9; node 5 is new.
        let labels = vec![5, 5, 5, 9, 9, UNLABELED];
        g.set_weight(5, 0, 3.0);
        g.set_weight(5, 1, 2.0);
        g.set_weight(5, 3, 4.0);
        g.set_weight(5, 4, 0.1);
        let p = place_node(&g, &labels, 5, &on(), &mut Ops::default()).unwrap();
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
        assert!(place_node(&g, &labels, 0, &on(), &mut Ops::default()).is_none());
        assert!(place_node(&g, &labels, 2, &on(), &mut Ops::default()).is_none());
        g.set_weight(0, 2, 1.0);
        assert!(place_node(&g, &labels, 0, &PlaceConfig::default(), &mut Ops::default()).is_none());
        assert_eq!(
            place_node(&g, &labels, 0, &on(), &mut Ops::default())
                .unwrap()
                .community,
            0
        );
    }

    #[test]
    fn ties_go_to_the_smallest_label() {
        let mut g = WeightedGraph::new(3);
        g.set_weight(0, 1, 1.0);
        g.set_weight(0, 2, 1.0);
        let labels = vec![UNLABELED, 7, 3];
        let p = place_node(&g, &labels, 0, &on(), &mut Ops::default()).unwrap();
        assert_eq!(p.community, 3);
    }

    #[test]
    fn batch_chains_through_new_notes_and_is_order_independent() {
        let mut g = WeightedGraph::new(4);
        g.set_weight(0, 1, 2.0); // 0 labelled, 1 new
        g.set_weight(1, 2, 2.0); // 2 new, only linked to new 1
        g.set_weight(2, 3, 1.0); // 3 new, linked to new 2
        let mut a = vec![4, UNLABELED, UNLABELED, UNLABELED];
        let mut b = a.clone();
        place_batch(&g, &mut a, &[1, 2, 3], &on(), &mut Ops::default());
        place_batch(&g, &mut b, &[3, 2, 1], &on(), &mut Ops::default());
        assert_eq!(a, vec![4, 4, 4, 4]);
        assert_eq!(a, b);
    }
}
