//! Force view: Fruchterman-Reingold with grid-limited repulsion, started
//! from one seeded cluster centre per community, then a collision pass so
//! no two nodes overlap. Disconnected components stay visible as islands.
use super::{header, max_weight, Ctx};
use crate::analysis::Analysis;
use crate::layout::{force_layout, resolve_overlaps, Domain};
use crate::model::VizInput;
use crate::organic;
use crate::out::{num, pair};
use crate::sizes::{node_radius, planar_cap};
use crate::Options;
use cortex_stats::rng::Rng;
use serde_json::{json, Value};

/// Positions in the unit box, node radii and the op count of the whole layout.
pub struct Planar {
    pub pos: Vec<[f64; 2]>,
    pub radii: Vec<f64>,
    pub ops: u64,
}

pub fn planar(inp: &VizInput, an: &Analysis, opts: &Options) -> Planar {
    let n = inp.len();
    let cap = planar_cap(n);
    let radii: Vec<f64> = (0..n).map(|i| node_radius(an.pct[i], cap)).collect();
    let (lo, hi) = (cap, 1.0 - cap);
    let mut rng = Rng::new(opts.seed ^ 0xF0_5CE);
    let centres: Vec<[f64; 2]> = (0..an.ncomm)
        .map(|_| {
            [
                lo + (hi - lo) * rng.next_f64(),
                lo + (hi - lo) * rng.next_f64(),
            ]
        })
        .collect();
    let jitter = 0.5 * ((hi - lo).powi(2) / n.max(1) as f64).sqrt();
    let init: Vec<[f64; 2]> = (0..n)
        .map(|i| {
            let c = centres[an.labels[i]];
            [
                c[0] + (rng.next_f64() - 0.5) * jitter,
                c[1] + (rng.next_f64() - 0.5) * jitter,
            ]
        })
        .collect();
    let dom = Domain {
        lo,
        hi,
        sphere: false,
        ball: false,
    };
    let (mut pos, mut ops) = force_layout(
        init,
        &inp.edges,
        &dom,
        opts.iterations,
        ((hi - lo).powi(2) / n.max(1) as f64).sqrt(),
    );
    ops += resolve_overlaps(&mut pos, &radii, 0.0, 1.0, 0.0, 150);
    Planar { pos, radii, ops }
}

/// Force layout in 3D inside a solid unit ball (positions in `[-1, 1]^3`).
pub fn spatial(inp: &VizInput, an: &Analysis, opts: &Options) -> (Vec<[f64; 3]>, u64) {
    let n = inp.len();
    let mut rng = Rng::new(opts.seed ^ 0xF0_5CE3);
    let dir = |rng: &mut Rng| -> [f64; 3] {
        loop {
            let v = [
                rng.next_f64() * 2.0 - 1.0,
                rng.next_f64() * 2.0 - 1.0,
                rng.next_f64() * 2.0 - 1.0,
            ];
            let l = v.iter().map(|x| x * x).sum::<f64>();
            if l > 1e-6 && l <= 1.0 {
                return v;
            }
        }
    };
    let centres: Vec<[f64; 3]> = (0..an.ncomm)
        .map(|_| {
            let d = dir(&mut rng);
            [d[0] * 0.6, d[1] * 0.6, d[2] * 0.6]
        })
        .collect();
    let jitter = 0.25;
    let init: Vec<[f64; 3]> = (0..n)
        .map(|i| {
            let c = centres[an.labels[i]];
            let d = dir(&mut rng);
            [
                c[0] + d[0] * jitter,
                c[1] + d[1] * jitter,
                c[2] + d[2] * jitter,
            ]
        })
        .collect();
    let dom = Domain {
        lo: -1.0,
        hi: 1.0,
        sphere: false,
        ball: true,
    };
    // A short ideal edge length keeps the cloud filling the ball instead of a shell.
    let k = 0.45 * (4.0 / 3.0 * std::f64::consts::PI / n.max(1) as f64).cbrt();
    force_layout(init, &inp.edges, &dom, opts.iterations, k)
}

/// 3D force view: same records as the planar one with a `z` and a ball box.
pub fn view3(inp: &VizInput, an: &Analysis, opts: &Options) -> Value {
    let ctx = Ctx::new(inp, an);
    let (pos, _) = spatial(inp, an, opts);
    let cap = planar_cap(inp.len());
    let wmax = max_weight(&inp.edges);
    let nodes: Vec<Value> = (0..inp.len())
        .map(|i| {
            let mut m = ctx.node(i, node_radius(an.pct[i], cap));
            m.insert("x".into(), num(pos[i][0]));
            m.insert("y".into(), num(pos[i][1]));
            m.insert("z".into(), num(pos[i][2]));
            Value::Object(m)
        })
        .collect();
    let edges: Vec<Value> = inp
        .edges
        .iter()
        .map(|&(s, t, w)| ctx.edge(s, t, w, wmax))
        .collect();
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); an.ncomm];
    for (i, &c) in an.labels.iter().enumerate() {
        members[c].push(i);
    }
    let comms: Vec<Value> = members
        .iter()
        .enumerate()
        .map(|(c, m)| {
            let k = m.len().max(1) as f64;
            let ce = [
                m.iter().map(|&i| pos[i][0]).sum::<f64>() / k,
                m.iter().map(|&i| pos[i][1]).sum::<f64>() / k,
                m.iter().map(|&i| pos[i][2]).sum::<f64>() / k,
            ];
            let radius = m
                .iter()
                .map(|&i| {
                    ((pos[i][0] - ce[0]).powi(2)
                        + (pos[i][1] - ce[1]).powi(2)
                        + (pos[i][2] - ce[2]).powi(2))
                    .sqrt()
                })
                .fold(0.0, f64::max);
            json!({"id": c, "size": m.len(), "centre": [num(ce[0]), num(ce[1]), num(ce[2])], "radius": num(radius)})
        })
        .collect();
    let mut out = header("force", inp, an, opts);
    out.insert("dim".into(), json!(3));
    out.insert("box".into(), json!({"shape": "ball", "radius": 1.0}));
    out.insert("nodes".into(), Value::Array(nodes));
    out.insert("edges".into(), Value::Array(edges));
    out.insert("communities".into(), Value::Array(comms));
    Value::Object(out)
}

pub fn view(inp: &VizInput, an: &Analysis, opts: &Options) -> Value {
    let ctx = Ctx::new(inp, an);
    let p = planar(inp, an, opts);
    let wmax = max_weight(&inp.edges);
    let nodes: Vec<Value> = (0..inp.len())
        .map(|i| {
            let mut m = ctx.node(i, p.radii[i]);
            m.insert("x".into(), num(p.pos[i][0]));
            m.insert("y".into(), num(p.pos[i][1]));
            Value::Object(m)
        })
        .collect();
    let edges: Vec<Value> = inp
        .edges
        .iter()
        .map(|&(s, t, w)| ctx.edge(s, t, w, wmax))
        .collect();
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); an.ncomm];
    for (i, &c) in an.labels.iter().enumerate() {
        members[c].push(i);
    }
    let pad = 2.0 * p.radii.iter().cloned().fold(0.0, f64::max);
    let comms: Vec<Value> = members
        .iter()
        .enumerate()
        .map(|(c, m)| {
            json!({
                "id": c,
                "size": m.len(),
                "centre": pair(centre(&p.pos, m)),
                "blob": organic::blob(&p.pos, m, pad),
            })
        })
        .collect();
    let mut out = header("force", inp, an, opts);
    out.insert("nodes".into(), Value::Array(nodes));
    out.insert("edges".into(), Value::Array(edges));
    out.insert("communities".into(), Value::Array(comms));
    Value::Object(out)
}

fn centre(pos: &[[f64; 2]], m: &[usize]) -> [f64; 2] {
    let k = m.len().max(1) as f64;
    [
        m.iter().map(|&i| pos[i][0]).sum::<f64>() / k,
        m.iter().map(|&i| pos[i][1]).sum::<f64>() / k,
    ]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::analysis::analyze;
    use crate::layout::max_overlap;

    /// Ring plus pseudo-random chords: bounded degree, one component.
    pub(crate) fn generated(n: usize) -> VizInput {
        let mut e = Vec::new();
        let mut x = 12345u64;
        for i in 0..n {
            e.push((i, (i + 1) % n));
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            e.push((i, (x >> 33) as usize % n));
        }
        VizInput::from_edges(n, &e)
    }

    fn run(inp: &VizInput, seed: u64) -> (Planar, Value) {
        let opts = Options {
            seed,
            ..Options::default()
        };
        let an = analyze(inp, seed);
        (planar(inp, &an, &opts), view(inp, &an, &opts))
    }

    #[test]
    fn same_seed_same_bytes_other_seed_differs() {
        let inp = generated(120);
        let a = crate::out::render(&run(&inp, 7).1);
        let b = crate::out::render(&run(&inp, 7).1);
        let c = crate::out::render(&run(&inp, 8).1);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn positions_are_finite_inside_the_box_without_overlap() {
        for n in [1usize, 2, 18, 200] {
            let inp = generated(n.max(3));
            let inp = if n < 3 {
                VizInput::from_edges(n, &[])
            } else {
                inp
            };
            let (p, _) = run(&inp, 3);
            for (q, r) in p.pos.iter().zip(&p.radii) {
                assert!(q[0].is_finite() && q[1].is_finite());
                assert!(q[0] - r >= -1e-9 && q[0] + r <= 1.0 + 1e-9, "{q:?} {r}");
                assert!(q[1] - r >= -1e-9 && q[1] + r <= 1.0 + 1e-9);
            }
            assert!(max_overlap(&p.pos, &p.radii) < 0.05, "n={n}");
        }
    }

    #[test]
    fn cost_grows_sub_quadratically() {
        let small = {
            let inp = generated(200);
            run(&inp, 1).0.ops
        };
        let big = {
            let inp = generated(2000);
            run(&inp, 1).0.ops
        };
        let ratio = big as f64 / small as f64;
        // 10x the nodes: linear is ~10, n log n ~13, quadratic 100.
        assert!(ratio < 25.0, "ops {small} -> {big} (x{ratio:.1})");
    }

    #[test]
    fn empty_input_is_valid() {
        let inp = VizInput::default();
        let (_, v) = run(&inp, 1);
        assert_eq!(v["nodes"].as_array().unwrap().len(), 0);
        assert_eq!(v["schema"], "cortex-viz");
    }

    #[test]
    fn edges_between_communities_are_bridges() {
        let inp = generated(60);
        let (_, v) = run(&inp, 1);
        let nodes = v["nodes"].as_array().unwrap();
        for e in v["edges"].as_array().unwrap() {
            let (s, t) = (
                e["s"].as_u64().unwrap() as usize,
                e["t"].as_u64().unwrap() as usize,
            );
            let same = nodes[s]["community"] == nodes[t]["community"];
            assert_eq!(e["kind"] == "intra", same);
        }
    }
}
