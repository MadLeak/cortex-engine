//! Target (Diana) view: the more central a note, the closer to the middle.
//! Notes are ranked by the chosen centrality and poured into rings from the
//! centre out; within a ring they are ordered by community so each community
//! keeps one angular sector. Ring records carry the centrality value at the
//! ring boundary so the client can print the scale.
use super::{header, max_weight, rings, Ctx};
use crate::analysis::Analysis;
use crate::model::VizInput;
use crate::out::{num, pair};
use crate::sizes::{node_radius, planar_cap};
use crate::Options;
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Centrality {
    Degree,
    Strength,
    Pagerank,
    Betweenness,
    /// k-core number: the "onion" variant.
    Coreness,
}

impl Centrality {
    pub fn parse(s: &str) -> Option<Centrality> {
        match s {
            "degree" => Some(Centrality::Degree),
            "strength" => Some(Centrality::Strength),
            "pagerank" => Some(Centrality::Pagerank),
            "betweenness" => Some(Centrality::Betweenness),
            "coreness" => Some(Centrality::Coreness),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Centrality::Degree => "degree",
            Centrality::Strength => "strength",
            Centrality::Pagerank => "pagerank",
            Centrality::Betweenness => "betweenness",
            Centrality::Coreness => "coreness",
        }
    }
    pub fn scores(self, an: &Analysis) -> Vec<f64> {
        match self {
            Centrality::Degree => an.adj.iter().map(|l| l.len() as f64).collect(),
            Centrality::Strength => an.strength.clone(),
            Centrality::Pagerank => an.pagerank.clone(),
            Centrality::Betweenness => an.betweenness.clone(),
            Centrality::Coreness => an.coreness.iter().map(|&c| c as f64).collect(),
        }
    }
}

pub fn view(inp: &VizInput, an: &Analysis, opts: &Options) -> Value {
    let n = inp.len();
    let ctx = Ctx::new(inp, an);
    let score = opts.centrality.scores(an);
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        score[b]
            .total_cmp(&score[a])
            .then(an.pct[b].total_cmp(&an.pct[a]))
            .then(a.cmp(&b))
    });
    // ring contents, centre first
    let mut ring_nodes: Vec<Vec<usize>> = Vec::new();
    let mut at = 0;
    let mut j = 0;
    while at < n {
        let cap = rings::capacity(j as f64 * rings::SPACING);
        let take = cap.min(n - at);
        ring_nodes.push(order[at..at + take].to_vec());
        at += take;
        j += 1;
    }
    let rho_max = (ring_nodes.len().max(1) - 1) as f64 * rings::SPACING;
    let s = 0.49 / (rho_max + 1.0);
    let r_cap = planar_cap(n).min(s);
    let mut x = vec![0.5; n];
    let mut y = vec![0.5; n];
    let mut ring_of = vec![0usize; n];
    let mut ring_rec: Vec<Value> = Vec::new();
    for (j, members) in ring_nodes.iter_mut().enumerate() {
        members.sort_by_key(|&i| (an.labels[i], inp.layers[i], i));
        let rho = j as f64 * rings::SPACING;
        let m = members.len();
        for (k, &i) in members.iter().enumerate() {
            let p = rings::to_box(rho, rings::angle(k, m, 0.0), s);
            x[i] = p[0];
            y[i] = p[1];
            ring_of[i] = j;
        }
        let value = members
            .iter()
            .map(|&i| score[i])
            .fold(f64::INFINITY, f64::min);
        ring_rec.push(json!({"index": j, "radius": num(s * rho), "value": num(value), "count": m}));
    }
    let wmax = max_weight(&inp.edges);
    let nodes: Vec<Value> = (0..n)
        .map(|i| {
            let mut m = ctx.node(i, node_radius(an.pct[i], r_cap));
            m.insert("x".into(), num(x[i]));
            m.insert("y".into(), num(y[i]));
            m.insert("ring".into(), json!(ring_of[i]));
            m.insert("centrality".into(), num(score[i]));
            Value::Object(m)
        })
        .collect();
    let edges: Vec<Value> = inp
        .edges
        .iter()
        .map(|&(a, b, w)| ctx.edge(a, b, w, wmax))
        .collect();
    let mut out = header("target", inp, an, opts);
    out.insert("centrality".into(), json!(opts.centrality.name()));
    out.insert("centre".into(), pair([0.5, 0.5]));
    out.insert("rings".into(), Value::Array(ring_rec));
    out.insert("nodes".into(), Value::Array(nodes));
    out.insert("edges".into(), Value::Array(edges));
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::analyze;
    use crate::layout::max_overlap;

    fn star_plus_path() -> VizInput {
        // hub 0 with 6 leaves, a tail 6-7-8
        VizInput::from_edges(
            9,
            &[
                (0, 1),
                (0, 2),
                (0, 3),
                (0, 4),
                (0, 5),
                (0, 6),
                (6, 7),
                (7, 8),
            ],
        )
    }

    fn xy(v: &Value) -> (Vec<[f64; 2]>, Vec<f64>) {
        let nodes = v["nodes"].as_array().unwrap();
        (
            nodes
                .iter()
                .map(|n| [n["x"].as_f64().unwrap(), n["y"].as_f64().unwrap()])
                .collect(),
            nodes.iter().map(|n| n["r"].as_f64().unwrap()).collect(),
        )
    }

    #[test]
    fn hub_sits_at_the_centre_and_distance_follows_rank() {
        let inp = star_plus_path();
        let an = analyze(&inp, 1);
        let v = view(&inp, &an, &Options::default());
        let (pos, _) = xy(&v);
        let dist = |i: usize| ((pos[i][0] - 0.5).powi(2) + (pos[i][1] - 0.5).powi(2)).sqrt();
        assert!(dist(0) < 1e-3, "the hub is central");
        let nodes = v["nodes"].as_array().unwrap();
        let rank: Vec<f64> = nodes
            .iter()
            .map(|n| n["centrality"].as_f64().unwrap())
            .collect();
        for a in 0..9 {
            for b in 0..9 {
                if rank[a] > rank[b] + 1e-9 {
                    assert!(dist(a) <= dist(b) + 1e-3, "{a} vs {b}");
                }
            }
        }
    }

    #[test]
    fn nothing_overlaps_and_everything_is_in_the_box() {
        let inp = crate::views::force::tests::generated(300);
        let an = analyze(&inp, 2);
        for c in ["degree", "pagerank", "betweenness", "strength", "coreness"] {
            let opts = Options {
                centrality: Centrality::parse(c).unwrap(),
                ..Options::default()
            };
            let v = view(&inp, &an, &opts);
            let (pos, r) = xy(&v);
            assert_eq!(pos.len(), 300);
            assert!(max_overlap(&pos, &r) <= 0.0, "{c}");
            for (p, r) in pos.iter().zip(&r) {
                assert!(p[0] - r >= 0.0 && p[0] + r <= 1.0 && p[1] - r >= 0.0 && p[1] + r <= 1.0);
            }
            let rec = v["rings"].as_array().unwrap();
            let total: u64 = rec.iter().map(|x| x["count"].as_u64().unwrap()).sum();
            assert_eq!(total, 300);
        }
    }

    #[test]
    fn ring_values_do_not_increase_outwards() {
        let inp = crate::views::force::tests::generated(120);
        let an = analyze(&inp, 1);
        let v = view(&inp, &an, &Options::default());
        let vals: Vec<f64> = v["rings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["value"].as_f64().unwrap())
            .collect();
        for w in vals.windows(2) {
            assert!(w[1] <= w[0] + 1e-9);
        }
    }

    #[test]
    fn empty_input() {
        let inp = VizInput::default();
        let an = analyze(&inp, 1);
        let v = view(&inp, &an, &Options::default());
        assert_eq!(v["nodes"].as_array().unwrap().len(), 0);
    }
}
