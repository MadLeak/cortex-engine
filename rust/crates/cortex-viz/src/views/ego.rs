//! Ego view: the k-hop neighbourhood of one note, cut to a budget. Nodes are
//! taken hop by hop (nearest first) and, inside a hop, most important first,
//! so the cut always keeps the closest and strongest notes. The focus sits in
//! the middle and each hop is a ring.
use super::{header, rings, Ctx};
use crate::analysis::Analysis;
use crate::model::VizInput;
use crate::out::num;
use crate::sizes::{node_radius, planar_cap};
use crate::Options;
use cortex_core::norm;
use serde_json::{json, Value};
use std::collections::VecDeque;

/// Index of the note named `title` (exact title first, then normalised).
pub fn find(inp: &VizInput, title: &str) -> Option<usize> {
    inp.titles
        .iter()
        .position(|t| t == title)
        .or_else(|| inp.titles.iter().position(|t| norm(t) == norm(title)))
}

pub fn view(inp: &VizInput, an: &Analysis, opts: &Options) -> Result<Value, String> {
    let title = opts
        .node
        .as_deref()
        .ok_or("la vista ego necesita --node TÍTULO")?;
    let focus = find(inp, title).ok_or(format!("no hay ninguna nota llamada {title}"))?;
    let n = inp.len();
    let mut hop = vec![usize::MAX; n];
    hop[focus] = 0;
    let mut queue = VecDeque::from([focus]);
    let mut reached: Vec<usize> = vec![focus];
    while let Some(u) = queue.pop_front() {
        if hop[u] >= opts.hops {
            continue;
        }
        for &v in &an.adj[u] {
            if hop[v] == usize::MAX {
                hop[v] = hop[u] + 1;
                reached.push(v);
                queue.push_back(v);
            }
        }
    }
    let within = reached.len();
    let mut rest: Vec<usize> = reached.iter().copied().filter(|&i| i != focus).collect();
    rest.sort_by(|&a, &b| {
        hop[a]
            .cmp(&hop[b])
            .then(an.pct[b].total_cmp(&an.pct[a]))
            .then(a.cmp(&b))
    });
    let budget = opts.budget.max(1);
    rest.truncate(budget - 1);
    let mut chosen = vec![focus];
    chosen.extend(rest);
    let max_hop = chosen.iter().map(|&i| hop[i]).max().unwrap_or(0);
    // rings
    let mut by_hop: Vec<Vec<usize>> = vec![Vec::new(); max_hop + 1];
    for &i in &chosen {
        by_hop[hop[i]].push(i);
    }
    let mut rho_of = vec![0.0; max_hop + 1];
    for h in 1..=max_hop {
        let m = by_hop[h].len();
        rho_of[h] = (rho_of[h - 1] + rings::SPACING).max(rings::radius_for(m));
    }
    let s = 0.49 / (rho_of[max_hop] + 1.0);
    let r_cap = planar_cap(chosen.len()).min(s);
    let ctx = Ctx::new(inp, an);
    let mut slot = vec![None; n];
    for (h, members) in by_hop.iter_mut().enumerate() {
        members.sort_by_key(|&i| (an.labels[i], i));
        let m = members.len();
        for (k, &i) in members.iter().enumerate() {
            slot[i] = Some(rings::to_box(
                rho_of[h],
                rings::angle(k, m, 0.6 * h as f64),
                s,
            ));
        }
    }
    let nodes: Vec<Value> = chosen
        .iter()
        .map(|&i| {
            let p = slot[i].unwrap_or([0.5, 0.5]);
            let mut m = ctx.node(i, node_radius(an.pct[i], r_cap));
            m.insert("x".into(), num(p[0]));
            m.insert("y".into(), num(p[1]));
            m.insert("hop".into(), json!(hop[i]));
            let role = match hop[i] {
                0 => "ego",
                1 => "near",
                _ => "far",
            };
            m.insert("role".into(), json!(role));
            m.insert("dim".into(), json!(hop[i] > 1));
            Value::Object(m)
        })
        .collect();
    let inc: Vec<bool> = (0..n).map(|i| slot[i].is_some()).collect();
    let wmax = inp.edges.iter().map(|e| e.2).fold(1.0, f64::max);
    let edges: Vec<Value> = inp
        .edges
        .iter()
        .filter(|&&(a, b, _)| inc[a] && inc[b])
        .map(|&(a, b, w)| ctx.edge(a, b, w, wmax))
        .collect();
    let mut out = header("ego", inp, an, opts);
    out.insert("focus".into(), json!(focus));
    out.insert("hops".into(), json!(opts.hops));
    out.insert("budget".into(), json!(budget));
    out.insert("within_hops".into(), json!(within));
    out.insert("truncated".into(), json!(within > chosen.len()));
    out.insert("nodes".into(), Value::Array(nodes));
    out.insert("edges".into(), Value::Array(edges));
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::analyze;
    use crate::layout::max_overlap;

    fn run(inp: &VizInput, node: &str, hops: usize, budget: usize) -> Value {
        let an = analyze(inp, 1);
        let opts = Options {
            node: Some(node.into()),
            hops,
            budget,
            ..Options::default()
        };
        view(inp, &an, &opts).unwrap()
    }

    #[test]
    fn respects_the_budget_and_keeps_the_focus() {
        let inp = crate::views::force::tests::generated(300);
        for budget in [1usize, 5, 25, 1000] {
            let v = run(&inp, "n7", 3, budget);
            let nodes = v["nodes"].as_array().unwrap();
            assert!(nodes.len() <= budget.max(1), "{} > {budget}", nodes.len());
            assert_eq!(nodes[0]["title"], "n7");
            assert_eq!(nodes[0]["hop"], 0);
            let x = nodes[0]["x"].as_f64().unwrap();
            assert!((x - 0.5).abs() < 1e-3);
        }
    }

    #[test]
    fn hops_limit_and_nearest_first() {
        // path 0-1-2-3-4-5
        let inp = VizInput::from_edges(6, &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)]);
        let v = run(&inp, "n2", 2, 100);
        let titles: Vec<&str> = v["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["title"].as_str().unwrap())
            .collect();
        assert_eq!(titles.len(), 5);
        assert!(!titles.contains(&"n5"));
        assert_eq!(v["truncated"], false);
        let cut = run(&inp, "n2", 2, 3);
        let kept: Vec<u64> = cut["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["hop"].as_u64().unwrap())
            .collect();
        assert_eq!(kept, vec![0, 1, 1], "hop 1 comes before hop 2");
        assert_eq!(cut["truncated"], true);
    }

    #[test]
    fn layout_is_inside_the_box_without_overlap() {
        let inp = crate::views::force::tests::generated(200);
        let v = run(&inp, "n3", 3, 80);
        let nodes = v["nodes"].as_array().unwrap();
        let pos: Vec<[f64; 2]> = nodes
            .iter()
            .map(|n| [n["x"].as_f64().unwrap(), n["y"].as_f64().unwrap()])
            .collect();
        let r: Vec<f64> = nodes.iter().map(|n| n["r"].as_f64().unwrap()).collect();
        assert!(max_overlap(&pos, &r) <= 0.0);
        for (p, r) in pos.iter().zip(&r) {
            assert!(p[0] - r >= 0.0 && p[0] + r <= 1.0 && p[1] - r >= 0.0 && p[1] + r <= 1.0);
        }
    }

    #[test]
    fn edges_only_join_shown_nodes_and_unknown_titles_fail() {
        let inp = crate::views::force::tests::generated(100);
        let v = run(&inp, "n1", 2, 10);
        let ids: Vec<u64> = v["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["id"].as_u64().unwrap())
            .collect();
        for e in v["edges"].as_array().unwrap() {
            assert!(ids.contains(&e["s"].as_u64().unwrap()));
            assert!(ids.contains(&e["t"].as_u64().unwrap()));
        }
        let an = analyze(&inp, 1);
        let opts = Options {
            node: Some("nope".into()),
            ..Options::default()
        };
        assert!(view(&inp, &an, &opts).is_err());
        assert!(view(&inp, &an, &Options::default()).is_err());
    }
}
