//! Aggregated view: one super-node per community, sized by `sqrt(members)`
//! within a cap, with one edge per pair of communities whose width is
//! `sqrt(total weight)`. Lets a vault of thousands of notes stay legible.
use super::{header, Ctx};
use crate::analysis::Analysis;
use crate::layout::{force_layout, resolve_overlaps, Domain};
use crate::model::VizInput;
use crate::out::num;
use crate::sizes::{community_radius, planar_cap};
use crate::Options;
use cortex_stats::rng::Rng;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub fn view(inp: &VizInput, an: &Analysis, opts: &Options) -> Value {
    let k = an.ncomm;
    let ctx = Ctx::new(inp, an);
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); k];
    for (i, &c) in an.labels.iter().enumerate() {
        members[c].push(i);
    }
    let size_max = members.iter().map(Vec::len).max().unwrap_or(1);
    let cap = planar_cap(k);
    let radii: Vec<f64> = members
        .iter()
        .map(|m| community_radius(m.len(), size_max, cap))
        .collect();
    // weights between communities, and inside them
    let mut between: BTreeMap<(usize, usize), (f64, usize)> = BTreeMap::new();
    let mut inside = vec![(0.0f64, 0usize); k];
    for &(a, b, w) in &inp.edges {
        let (ca, cb) = (an.labels[a], an.labels[b]);
        if ca == cb {
            inside[ca].0 += w;
            inside[ca].1 += 1;
        } else {
            let e = between.entry((ca.min(cb), ca.max(cb))).or_insert((0.0, 0));
            e.0 += w;
            e.1 += 1;
        }
    }
    let sedges: Vec<(usize, usize, f64)> =
        between.iter().map(|(&(a, b), &(w, _))| (a, b, w)).collect();
    let (lo, hi) = (cap, 1.0 - cap);
    let mut rng = Rng::new(opts.seed ^ 0xA66);
    let init: Vec<[f64; 2]> = (0..k)
        .map(|_| {
            [
                lo + (hi - lo) * rng.next_f64(),
                lo + (hi - lo) * rng.next_f64(),
            ]
        })
        .collect();
    let dom = Domain {
        lo,
        hi,
        sphere: false,
        ball: false,
    };
    let (mut pos, _) = force_layout(
        init,
        &sedges,
        &dom,
        opts.iterations,
        ((hi - lo).powi(2) / k.max(1) as f64).sqrt(),
    );
    resolve_overlaps(&mut pos, &radii, 0.0, 1.0, 0.0, 150);
    let wmax = sedges.iter().map(|e| e.2).fold(1.0, f64::max);
    let nodes: Vec<Value> = (0..k)
        .map(|c| {
            let m = &members[c];
            let mut by_rank = m.clone();
            by_rank.sort_by(|&a, &b| an.pct[b].total_cmp(&an.pct[a]).then(a.cmp(&b)));
            let top: Vec<&str> = by_rank
                .iter()
                .take(3)
                .map(|&i| inp.titles[i].as_str())
                .collect();
            let mean = m.iter().map(|&i| an.pct[i]).sum::<f64>() / m.len().max(1) as f64;
            json!({
                "id": c,
                "size": m.len(),
                "label": top.first().copied().unwrap_or(""),
                "top": top,
                "r": num(radii[c]),
                "x": num(pos[c][0]),
                "y": num(pos[c][1]),
                "importance": num(mean),
                "max_coreness": m.iter().map(|&i| an.coreness[i]).max().unwrap_or(0),
                "internal_edges": inside[c].1,
                "internal_weight": num(inside[c].0),
                "members": m,
                "shape": "circle",
                "label_shown": ctx.labelled.iter().zip(&an.labels).any(|(&l, &cc)| l && cc == c),
            })
        })
        .collect();
    let edges: Vec<Value> = between
        .iter()
        .map(|(&(a, b), &(w, count))| {
            json!({
                "s": a, "t": b, "w": num(w), "count": count,
                "width": num(w.sqrt()), "kind": "bridge",
                "organic": crate::organic::edge_shape(a, b, w, wmax, true),
            })
        })
        .collect();
    let mut out = header("aggregate", inp, an, opts);
    out.insert("nodes".into(), Value::Array(nodes));
    out.insert("edges".into(), Value::Array(edges));
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::analyze;
    use crate::layout::max_overlap;

    #[test]
    fn one_node_per_community_and_all_members_covered() {
        let inp = crate::views::force::tests::generated(400);
        let an = analyze(&inp, 3);
        let v = view(&inp, &an, &Options::default());
        let nodes = v["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), an.ncomm);
        assert_eq!(
            v["stats"]["communities"].as_u64().unwrap() as usize,
            an.ncomm
        );
        let total: u64 = nodes.iter().map(|n| n["size"].as_u64().unwrap()).sum();
        assert_eq!(total, 400);
        let pos: Vec<[f64; 2]> = nodes
            .iter()
            .map(|n| [n["x"].as_f64().unwrap(), n["y"].as_f64().unwrap()])
            .collect();
        let r: Vec<f64> = nodes.iter().map(|n| n["r"].as_f64().unwrap()).collect();
        assert!(max_overlap(&pos, &r) < 0.05);
        for p in &pos {
            assert!((0.0..=1.0).contains(&p[0]) && (0.0..=1.0).contains(&p[1]));
        }
    }

    #[test]
    fn edge_weight_is_the_sum_between_two_communities() {
        // two triangles joined by a double bridge
        let inp = VizInput::from_edges(
            6,
            &[
                (0, 1),
                (1, 2),
                (0, 2),
                (3, 4),
                (4, 5),
                (3, 5),
                (2, 3),
                (1, 4),
            ],
        );
        let an = analyze(&inp, 1);
        let v = view(&inp, &an, &Options::default());
        assert_eq!(v["nodes"].as_array().unwrap().len(), an.ncomm);
        if an.ncomm == 2 {
            let e = &v["edges"].as_array().unwrap()[0];
            assert_eq!(e["w"].as_f64().unwrap(), 2.0);
            assert_eq!(e["count"], 2);
            assert!((e["width"].as_f64().unwrap() - 2f64.sqrt()).abs() < 1e-3);
        }
    }

    #[test]
    fn no_edges_means_each_note_is_its_own_community() {
        let inp = VizInput::from_edges(5, &[]);
        let an = analyze(&inp, 1);
        let v = view(&inp, &an, &Options::default());
        assert_eq!(v["nodes"].as_array().unwrap().len(), 5);
        assert_eq!(v["edges"].as_array().unwrap().len(), 0);
    }
}
