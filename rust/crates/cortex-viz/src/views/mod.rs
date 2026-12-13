//! One module per view plus the pieces they share.
use crate::analysis::Analysis;
use crate::model::VizInput;
use crate::organic;
use crate::out::{num, obj};
use crate::{Options, SCHEMA, SCHEMA_VERSION};
use serde_json::{json, Map, Value};

pub mod aggregate;
pub mod ego;
pub mod force;
pub mod planet;
pub mod rings;
pub mod target;

/// What every node record needs.
pub struct Ctx<'a> {
    pub inp: &'a VizInput,
    pub an: &'a Analysis,
    pub ref_t: Option<f64>,
    /// Notes that keep their label (the most important ones).
    pub labelled: Vec<bool>,
}

impl<'a> Ctx<'a> {
    pub fn new(inp: &'a VizInput, an: &'a Analysis) -> Self {
        let n = inp.len();
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|&a, &b| an.pct[b].total_cmp(&an.pct[a]).then(a.cmp(&b)));
        let keep = ((n as f64 * 0.15).ceil() as usize).clamp(1, 40).min(n);
        let mut labelled = vec![false; n];
        for &i in order.iter().take(keep) {
            labelled[i] = true;
        }
        Ctx {
            inp,
            an,
            ref_t: organic::reference_time(inp),
            labelled,
        }
    }

    /// Fields of node `i` that do not depend on the view.
    pub fn node(&self, i: usize, r: f64) -> Map<String, Value> {
        let (inp, an) = (self.inp, self.an);
        let layer = inp.layers[i];
        let status = inp.status[i];
        let u = &inp.usage[i];
        let mut m = Map::new();
        m.insert("id".into(), json!(i));
        m.insert("title".into(), json!(inp.titles[i]));
        m.insert("layer".into(), json!(layer));
        m.insert("status".into(), json!(status.name()));
        m.insert("community".into(), json!(an.labels[i]));
        m.insert("r".into(), num(r));
        m.insert("importance".into(), num(an.pct[i]));
        m.insert("pagerank".into(), num(an.pagerank[i]));
        m.insert("strength".into(), num(an.strength[i]));
        m.insert("coreness".into(), json!(an.coreness[i]));
        m.insert(
            "shape".into(),
            json!(if (1..=2).contains(&layer) {
                "rect"
            } else {
                "circle"
            }),
        );
        m.insert(
            "fill".into(),
            json!(match status {
                crate::Status::Seed => "hollow",
                crate::Status::Provisional => "dashed",
                _ => "solid",
            }),
        );
        m.insert("label".into(), json!(self.labelled[i]));
        m.insert(
            "organic".into(),
            obj(vec![
                ("stage", json!(organic::stage(status, u, self.ref_t))),
                ("rings", json!(u.sessions.min(organic::MAX_RINGS))),
                (
                    "sprout_from",
                    organic::sprout_from(inp, &an.wadj, i).map_or(Value::Null, Value::from),
                ),
            ]),
        );
        m
    }

    /// Edge record with the kind colour semantics (`intra` / `bridge`).
    pub fn edge(&self, s: usize, t: usize, w: f64, wmax: f64) -> Value {
        let bridge = self.an.labels[s] != self.an.labels[t];
        obj(vec![
            ("s", json!(s)),
            ("t", json!(t)),
            ("w", num(w)),
            ("kind", json!(if bridge { "bridge" } else { "intra" })),
            ("organic", organic::edge_shape(s, t, w, wmax, bridge)),
        ])
    }
}

/// The envelope shared by every view.
pub fn header(view: &str, inp: &VizInput, an: &Analysis, opts: &Options) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("schema".into(), json!(SCHEMA));
    m.insert("version".into(), json!(SCHEMA_VERSION));
    m.insert("view".into(), json!(view));
    m.insert("seed".into(), json!(opts.seed));
    m.insert("box".into(), json!({"min": 0.0, "max": 1.0}));
    m.insert(
        "stats".into(),
        obj(vec![
            ("nodes", json!(inp.len())),
            ("edges", json!(inp.edges.len())),
            ("communities", json!(an.ncomm)),
            ("modularity", num(an.modularity)),
        ]),
    );
    m
}

pub fn max_weight(edges: &[(usize, usize, f64)]) -> f64 {
    edges.iter().map(|e| e.2).fold(1.0, f64::max)
}
