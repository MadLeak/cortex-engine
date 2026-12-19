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

fn layer_band(layer: u8) -> (f64, f64, f64) {
    match layer {
        0 => (0.06, 0.0, 0.14),
        1 => (0.34, 0.29, 0.39),
        2 => (0.64, 0.58, 0.70),
        _ => (0.92, 0.85, 0.98),
    }
}

fn norm3(v: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1e-12 {
        [0.0, 0.0, 1.0]
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

fn tangent_basis(dir: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let up = if dir[1].abs() < 0.9 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let u = norm3([
        up[1] * dir[2] - up[2] * dir[1],
        up[2] * dir[0] - up[0] * dir[2],
        up[0] * dir[1] - up[1] * dir[0],
    ]);
    let v = [
        dir[1] * u[2] - dir[2] * u[1],
        dir[2] * u[0] - dir[0] * u[2],
        dir[0] * u[1] - dir[1] * u[0],
    ];
    (u, v)
}

/// Layered-region 3D force view: L1 domains sit on the inner shell (`r≈0.34`),
/// L2 concepts on the middle shell (`r≈0.64`), and L3+ details on the outer
/// shell (`r≈0.92`), each community anchored inside its top domain's sector.
pub fn view3_layered(inp: &VizInput, an: &Analysis, opts: &Options) -> Value {
    let n = inp.len();
    let ctx = Ctx::new(inp, an);
    let cap = planar_cap(n);
    let wmax = max_weight(&inp.edges);
    let shells = json!([
        {"layer": 1, "r": 0.34, "name": "L1 Dominios"},
        {"layer": 2, "r": 0.64, "name": "L2 Conceptos"},
        {"layer": 3, "r": 0.92, "name": "L3 Detalles"}
    ]);
    if n == 0 {
        let mut out = header("force", inp, an, opts);
        out.insert("dim".into(), json!(3));
        out.insert("box".into(), json!({"shape": "ball", "radius": 1.0}));
        out.insert("nodes".into(), json!([]));
        out.insert("edges".into(), json!([]));
        out.insert("communities".into(), json!([]));
        out.insert("shells".into(), shells);
        return Value::Object(out);
    }

    // 1. Resolve top-level region per node (climb `parents` through layers >= 1, cycle-safe).
    let mut region_root = vec![0usize; n];
    for (i, slot) in region_root.iter_mut().enumerate() {
        let mut cur = i;
        for _ in 0..n {
            let Some(p) = inp.parents[cur] else {
                break;
            };
            if inp.layers[p] == 0 || p == cur {
                break;
            }
            cur = p;
        }
        *slot = cur;
    }
    let mut unique_roots = region_root.clone();
    unique_roots.sort_by(|&a, &b| {
        inp.titles[a]
            .to_lowercase()
            .cmp(&inp.titles[b].to_lowercase())
            .then(a.cmp(&b))
    });
    unique_roots.dedup();
    let mut root_to_id = std::collections::HashMap::with_capacity(unique_roots.len());
    for (id, &root) in unique_roots.iter().enumerate() {
        root_to_id.insert(root, id);
    }
    let region_id: Vec<usize> = region_root.iter().map(|r| root_to_id[r]).collect();

    // 2. Balanced spherical directions per region (Fibonacci sphere).
    let m = unique_roots.len().max(1);
    let region_dir: Vec<[f64; 3]> = if m == 1 {
        vec![[0.0, 0.0, 1.0]]
    } else {
        (0..m)
            .map(|idx| {
                let theta = idx as f64 * 2.399_963_229_728_653;
                let y = 1.0 - 2.0 * (idx as f64 + 0.5) / m as f64;
                let rxz = (1.0 - y * y).max(0.0).sqrt();
                [rxz * theta.cos(), y, rxz * theta.sin()]
            })
            .collect()
    };

    // 3. Dominant region per community + seeded tangential offset inside that sector.
    let mut rng = Rng::new(opts.seed ^ 0x4C_4159);
    let mut comm_reg_counts: Vec<std::collections::BTreeMap<usize, usize>> =
        vec![std::collections::BTreeMap::new(); an.ncomm];
    for i in 0..n {
        *comm_reg_counts[an.labels[i]]
            .entry(region_id[i])
            .or_insert(0) += 1;
    }
    let comm_dir: Vec<[f64; 3]> = (0..an.ncomm)
        .map(|c| {
            let dom_reg = comm_reg_counts[c]
                .iter()
                .max_by(|(ra, ca), (rb, cb)| ca.cmp(cb).then(rb.cmp(ra)))
                .map_or(0, |(&r, _)| r);
            let base = region_dir[dom_reg];
            let (u, v) = tangent_basis(base);
            let ang = rng.next_f64() * std::f64::consts::TAU;
            let mag = 0.28 * (0.4 + 0.6 * rng.next_f64());
            norm3([
                base[0] + mag * (ang.cos() * u[0] + ang.sin() * v[0]),
                base[1] + mag * (ang.cos() * u[1] + ang.sin() * v[1]),
                base[2] + mag * (ang.cos() * u[2] + ang.sin() * v[2]),
            ])
        })
        .collect();

    // 4. Initial positions seeded inside each node's region/community cone and layer radius.
    let mut pos: Vec<[f64; 3]> = (0..n)
        .map(|i| {
            let base = if inp.layers[i] == 1 {
                region_dir[region_id[i]]
            } else {
                comm_dir[an.labels[i]]
            };
            let jx = (rng.next_f64() * 2.0 - 1.0) * 0.12;
            let jy = (rng.next_f64() * 2.0 - 1.0) * 0.12;
            let jz = (rng.next_f64() * 2.0 - 1.0) * 0.12;
            let d = norm3([base[0] + jx, base[1] + jy, base[2] + jz]);
            let (target, _, _) = layer_band(inp.layers[i]);
            [d[0] * target, d[1] * target, d[2] * target]
        })
        .collect();

    // 5. Layered force-directed relaxation with O(N) spatial grid repulsion.
    let iters = opts.iterations.clamp(1, 90);
    let k_rep = 0.55 / (n.max(1) as f64).cbrt();
    let k2 = k_rep * k_rep;
    for it in 0..iters {
        let step = 0.12 * (1.0 - it as f64 / iters as f64) + 0.01;
        let mut disp = vec![[0.0f64; 3]; n];
        let grid = crate::layout::Grid::<3>::build(&pos, -1.0, 1.0, 0.35);

        for i in 0..n {
            let li = inp.layers[i];
            grid.neighbours(&pos[i], |j| {
                if j == i {
                    return;
                }
                let mut diff = [
                    pos[i][0] - pos[j][0],
                    pos[i][1] - pos[j][1],
                    pos[i][2] - pos[j][2],
                ];
                let mut d2 = diff[0] * diff[0] + diff[1] * diff[1] + diff[2] * diff[2];
                if d2 >= 0.35 * 0.35 {
                    return;
                }
                if li != inp.layers[j] && d2 >= 0.12 * 0.12 {
                    return;
                }
                if d2 < 1e-12 {
                    let seed_v = ((i.wrapping_mul(31) ^ j.wrapping_mul(17)) & 255) as f64 + 1.0;
                    diff = norm3([seed_v.sin(), (seed_v * 1.7).cos(), (seed_v * 2.3).sin()]);
                    for x in &mut diff {
                        *x *= 1e-3;
                    }
                    d2 = 1e-6;
                }
                let mult = if an.labels[i] != an.labels[j] {
                    1.45
                } else {
                    1.0
                };
                let f = (k2 / d2) * mult;
                disp[i][0] += diff[0] * f;
                disp[i][1] += diff[1] * f;
                disp[i][2] += diff[2] * f;
            });
        }

        for &(a, b, w) in &inp.edges {
            let diff = [
                pos[a][0] - pos[b][0],
                pos[a][1] - pos[b][1],
                pos[a][2] - pos[b][2],
            ];
            let d = (diff[0] * diff[0] + diff[1] * diff[1] + diff[2] * diff[2]).sqrt();
            let is_up = inp.parents[a] == Some(b) || inp.parents[b] == Some(a);
            let same_comm = an.labels[a] == an.labels[b];
            let att = if is_up {
                1.1
            } else if same_comm {
                1.0
            } else {
                0.20
            };
            let wn = 1.0 + 0.3 * w.max(1.0).ln();
            let f = d * att * wn / k_rep;
            for c in 0..3 {
                let delta = diff[c] * f;
                disp[a][c] -= delta;
                disp[b][c] += delta;
            }
        }

        for i in 0..n {
            let (target, r_min, r_max) = layer_band(inp.layers[i]);
            let rd = region_dir[region_id[i]];
            for c in 0..3 {
                let anchor = rd[c] * target;
                disp[i][c] += (anchor - pos[i][c]) * 0.35;
            }
            let len = (disp[i][0] * disp[i][0] + disp[i][1] * disp[i][1] + disp[i][2] * disp[i][2])
                .sqrt();
            if len > 1e-15 {
                let s = len.min(step) / len;
                pos[i][0] += disp[i][0] * s;
                pos[i][1] += disp[i][1] * s;
                pos[i][2] += disp[i][2] * s;
            }
            let r = (pos[i][0] * pos[i][0] + pos[i][1] * pos[i][1] + pos[i][2] * pos[i][2]).sqrt();
            if r < 1e-9 {
                pos[i] = [rd[0] * target, rd[1] * target, rd[2] * target];
            } else {
                let clamped = r.clamp(r_min, r_max);
                let scale = clamped / r;
                pos[i][0] *= scale;
                pos[i][1] *= scale;
                pos[i][2] *= scale;
            }
        }
    }

    let max_sess = inp
        .usage
        .iter()
        .map(|u| u.sessions)
        .max()
        .unwrap_or(0)
        .max(1) as f64;
    let max_t = inp
        .usage
        .iter()
        .filter_map(|u| u.last_t)
        .fold(f64::NEG_INFINITY, f64::max);
    let nodes: Vec<Value> = (0..n)
        .map(|i| {
            let u = &inp.usage[i];
            let s_norm = (1.0 + u.sessions as f64).ln() / (1.0 + max_sess).ln();
            let recency = match u.last_t {
                Some(t) if max_t.is_finite() => (-((max_t - t).max(0.0) / (14.0 * 86_400.0))).exp(),
                _ => 0.0,
            };
            let act = if u.sessions == 0 && u.last_t.is_none() {
                0.0
            } else {
                (0.65 * s_norm + 0.35 * recency).clamp(0.0, 1.0)
            };
            let mut m = ctx.node(i, node_radius(an.pct[i], cap));
            m.insert("x".into(), num(pos[i][0]));
            m.insert("y".into(), num(pos[i][1]));
            m.insert("z".into(), num(pos[i][2]));
            m.insert("pct".into(), num(an.pct[i]));
            m.insert("sessions".into(), json!(u.sessions));
            m.insert("activity".into(), num(act));
            m.insert("region".into(), json!(region_id[i]));
            m.insert("region_title".into(), json!(inp.titles[region_root[i]]));
            m.insert("parent".into(), json!(inp.parents[i]));
            Value::Object(m)
        })
        .collect();
    let edges: Vec<Value> = inp
        .edges
        .iter()
        .map(|&(s, t, w)| {
            let mut ev = ctx.edge(s, t, w, wmax);
            if inp.parents[s] == Some(t) || inp.parents[t] == Some(s) {
                ev["up"] = json!(true);
            }
            ev
        })
        .collect();
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); an.ncomm];
    for (i, &c) in an.labels.iter().enumerate() {
        members[c].push(i);
    }
    let comms: Vec<Value> = members
        .iter()
        .enumerate()
        .map(|(c, mem)| {
            let k = mem.len().max(1) as f64;
            let ce = [
                mem.iter().map(|&i| pos[i][0]).sum::<f64>() / k,
                mem.iter().map(|&i| pos[i][1]).sum::<f64>() / k,
                mem.iter().map(|&i| pos[i][2]).sum::<f64>() / k,
            ];
            let radius = mem
                .iter()
                .map(|&i| {
                    ((pos[i][0] - ce[0]).powi(2)
                        + (pos[i][1] - ce[1]).powi(2)
                        + (pos[i][2] - ce[2]).powi(2))
                    .sqrt()
                })
                .fold(0.0, f64::max);
            json!({"id": c, "size": mem.len(), "centre": [num(ce[0]), num(ce[1]), num(ce[2])], "radius": num(radius)})
        })
        .collect();
    let mut out = header("force", inp, an, opts);
    out.insert("dim".into(), json!(3));
    out.insert("box".into(), json!({"shape": "ball", "radius": 1.0}));
    out.insert("nodes".into(), Value::Array(nodes));
    out.insert("edges".into(), Value::Array(edges));
    out.insert("communities".into(), Value::Array(comms));
    out.insert("shells".into(), shells);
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

    #[test]
    fn view3_layered_keeps_layers_in_bands_and_is_deterministic() {
        let n = 39;
        let mut inp = VizInput::from_edges(
            n,
            &[
                (0, 3),
                (3, 12),
                (12, 13),
                (1, 6),
                (6, 21),
                (21, 22),
                (2, 9),
                (9, 30),
                (13, 22),
            ],
        );
        inp.layers = vec![0; n];
        inp.parents = vec![None; n];
        for i in 0..n {
            if i < 3 {
                inp.layers[i] = 1;
            } else if i < 12 {
                inp.layers[i] = 2;
                inp.parents[i] = Some((i - 3) / 3);
            } else {
                inp.layers[i] = 3;
                inp.parents[i] = Some(3 + ((i - 12) / 3));
            }
        }
        let opts = Options {
            seed: 7,
            iterations: 90,
            ..Options::default()
        };
        let an = analyze(&inp, 7);
        let a = view3_layered(&inp, &an, &opts);
        let b = view3_layered(&inp, &an, &opts);
        assert_eq!(crate::out::render(&a), crate::out::render(&b));
        assert_eq!(a["shells"].as_array().unwrap().len(), 3);
        for nd in a["nodes"].as_array().unwrap() {
            let (x, y, z) = (
                nd["x"].as_f64().unwrap(),
                nd["y"].as_f64().unwrap(),
                nd["z"].as_f64().unwrap(),
            );
            let r = (x * x + y * y + z * z).sqrt();
            let (_, r_min, r_max) = layer_band(nd["layer"].as_u64().unwrap() as u8);
            assert!(
                r >= r_min - 1e-3 && r <= r_max + 1e-3,
                "layer {} radius {r} outside [{r_min}, {r_max}]",
                nd["layer"]
            );
        }
        assert!(a["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["up"] == true));
    }

    #[test]
    fn view3_layered_scales_to_1000_nodes_with_valid_layers_activity_and_regions() {
        let n = 1000usize;
        let mut edges = Vec::new();
        for i in 10..100 {
            edges.push(((i - 10) / 9, i));
        }
        for i in 100..n {
            edges.push((10 + (i - 100) / 10, i));
            if i > 100 && i % 10 != 0 {
                edges.push((i - 1, i));
            }
            if i % 37 == 0 {
                edges.push((i, 100 + ((i + 150) % 900)));
            }
        }
        let mut inp = VizInput::from_edges(n, &edges);
        inp.layers = vec![3; n];
        inp.parents = vec![None; n];
        for i in 0..n {
            if i < 10 {
                inp.layers[i] = 1;
                inp.titles[i] = format!("Domain {i}");
            } else if i < 100 {
                inp.layers[i] = 2;
                inp.parents[i] = Some((i - 10) / 9);
            } else {
                inp.layers[i] = 3;
                inp.parents[i] = Some(10 + (i - 100) / 10);
            }
        }
        for (i, u) in inp.usage.iter_mut().enumerate().take(40) {
            *u = crate::NodeUsage {
                sessions: (i as u32 % 7) + 1,
                last_t: Some(1_790_000_000.0 + i as f64 * 1000.0),
            };
        }
        let opts = Options {
            seed: 7,
            iterations: 90,
            ..Options::default()
        };
        let an = analyze(&inp, 7);
        let out = view3_layered(&inp, &an, &opts);
        let nodes = out["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), n);
        for (i, nd) in nodes.iter().enumerate() {
            let (x, y, z) = (
                nd["x"].as_f64().unwrap(),
                nd["y"].as_f64().unwrap(),
                nd["z"].as_f64().unwrap(),
            );
            assert!(x.is_finite() && y.is_finite() && z.is_finite());
            let r = (x * x + y * y + z * z).sqrt();
            let (_, r_min, r_max) = layer_band(nd["layer"].as_u64().unwrap() as u8);
            assert!(
                r >= r_min - 1e-3 && r <= r_max + 1e-3,
                "node {i} layer {} r={r} outside [{r_min}, {r_max}]",
                nd["layer"]
            );
            assert!(nd["region"].is_u64());
            assert!(!nd["region_title"].as_str().unwrap().is_empty());
            let act = nd["activity"].as_f64().unwrap();
            assert!((0.0..=1.0).contains(&act));
            if i < 40 {
                assert!(act > 0.0, "used node {i} must have activity > 0");
            } else {
                assert_eq!(act, 0.0);
            }
        }
        let out_edges = out["edges"].as_array().unwrap();
        assert!(out_edges.iter().any(|e| e["up"] == true));
        assert!(out_edges.iter().any(|e| e["kind"] == "intra"));
        assert!(out_edges.iter().any(|e| e["kind"] == "bridge"));
    }
}
