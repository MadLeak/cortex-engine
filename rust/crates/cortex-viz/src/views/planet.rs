//! Planet per cortex and constellation per combination (plan 6b).
//!
//! A planet is the unit sphere with its notes on the surface: communities
//! are continents (angular caps), the k-core number is the depth, and node
//! sizes stay under a surface budget (`N pi r^2 <= PHI 4 pi R^2`). The
//! constellation places the planets in the unit box with a force layout and
//! collision (`dist >= R_i + R_j + gap`), draws one aggregated link per pair
//! and lists each planet's strongest cross synapses.
use super::{header, Ctx};
use crate::analysis::{analyze, percentiles, Analysis};
use crate::layout::{force_layout, max_overlap, resolve_overlaps, Domain};
use crate::model::{Status, VizInput};
use crate::out::{num, obj};
use crate::sizes::{node_radius, planet_radius, sphere_cap, MIN_RATIO};
use crate::views::ego;
use crate::Options;
use cortex_core::norm;
use cortex_stats::rng::Rng;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::f64::consts::PI;

/// Notes drawn with their own size on a planet; the rest are fixed tiny dots.
pub const TOP_K: usize = 300;
/// Weight of the cross-cortex percentile in the node importance.
pub const W_GLOBAL: f64 = 0.7;
/// How deep the densest k-core sits, as a fraction of the planet radius.
pub const CORE_DEPTH: f64 = 0.35;
/// Strongest cross synapses listed per planet.
pub const CROSS_TOP: usize = 10;

pub struct Planet<'a> {
    pub name: String,
    pub inp: &'a VizInput,
}

/// A synapse between a note of planet `a` and a note of planet `b`.
#[derive(Debug, Clone, PartialEq)]
pub struct Cross {
    pub a: usize,
    pub na: usize,
    pub b: usize,
    pub nb: usize,
    pub w: f64,
}

/// Cross synapses declared as `[[Cortex name::Title]]` links.
pub fn cross_from_external(planets: &[Planet]) -> Vec<Cross> {
    let mut acc: BTreeMap<(usize, usize, usize, usize), f64> = BTreeMap::new();
    for (a, p) in planets.iter().enumerate() {
        for (na, vault, title) in &p.inp.external {
            let Some(b) = planets.iter().position(|q| norm(&q.name) == norm(vault)) else {
                continue;
            };
            if a == b {
                continue;
            }
            if let Some(nb) = ego::find(planets[b].inp, title) {
                *acc.entry((a, *na, b, nb)).or_insert(0.0) += 1.0;
            }
        }
    }
    acc.into_iter()
        .map(|((a, na, b, nb), w)| Cross { a, na, b, nb, w })
        .collect()
}

fn unit(v: [f64; 3]) -> [f64; 3] {
    let r = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if r < 1e-12 {
        [1.0, 0.0, 0.0]
    } else {
        [v[0] / r, v[1] / r, v[2] / r]
    }
}

/// Everything about one planet that does not depend on where it sits.
pub struct Built {
    pub radius: f64,
    pub dirs: Vec<[f64; 3]>,
    pub depth: Vec<f64>,
    pub node_r: Vec<f64>,
    pub score: Vec<f64>,
    pub tiny: Vec<bool>,
    pub continents: Vec<Value>,
    pub atmosphere: Value,
}

fn sphere_positions(inp: &VizInput, an: &Analysis, opts: &Options, salt: u64) -> Vec<[f64; 3]> {
    let n = inp.len();
    let mut rng = Rng::new(opts.seed ^ 0x5F_E8E ^ salt.wrapping_mul(0x9E37_79B9));
    let rand_unit = |rng: &mut Rng| {
        unit([
            rng.next_f64() * 2.0 - 1.0,
            rng.next_f64() * 2.0 - 1.0,
            rng.next_f64() * 2.0 - 1.0,
        ])
    };
    let centres: Vec<[f64; 3]> = (0..an.ncomm).map(|_| rand_unit(&mut rng)).collect();
    let jitter = 0.5 * (4.0 * PI / n.max(1) as f64).sqrt();
    let init: Vec<[f64; 3]> = (0..n)
        .map(|i| {
            let c = centres[an.labels[i]];
            [
                c[0] + (rng.next_f64() - 0.5) * jitter,
                c[1] + (rng.next_f64() - 0.5) * jitter,
                c[2] + (rng.next_f64() - 0.5) * jitter,
            ]
        })
        .collect();
    let dom = Domain {
        lo: -1.0,
        hi: 1.0,
        sphere: true,
        ball: false,
    };
    let k = (4.0 * PI / n.max(1) as f64).sqrt();
    let (pos, _) = force_layout(init, &inp.edges, &dom, opts.iterations, k);
    pos.into_iter().map(unit).collect()
}

/// Builds a planet. `p_global` is the percentile of each note across the
/// whole constellation, `n_min`/`n_max` the smallest and largest cortex.
pub fn build(
    inp: &VizInput,
    an: &Analysis,
    opts: &Options,
    index: usize,
    n_min: usize,
    n_max: usize,
    p_global: &[f64],
) -> Built {
    let n = inp.len();
    let radius = planet_radius(n, n_min, n_max);
    let cap = sphere_cap(radius, n);
    let dirs = sphere_positions(inp, an, opts, index as u64 + 1);
    let max_core = an.coreness.iter().copied().max().unwrap_or(0).max(1) as f64;
    let depth: Vec<f64> = an.coreness.iter().map(|&c| c as f64 / max_core).collect();
    let score: Vec<f64> = (0..n)
        .map(|i| W_GLOBAL * p_global[i] + (1.0 - W_GLOBAL) * an.pct[i])
        .collect();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| score[b].total_cmp(&score[a]).then(a.cmp(&b)));
    let mut tiny = vec![false; n];
    for &i in order.iter().skip(TOP_K) {
        tiny[i] = true;
    }
    let node_r: Vec<f64> = (0..n)
        .map(|i| {
            if tiny[i] {
                MIN_RATIO * cap * 0.5
            } else {
                node_radius(score[i], cap)
            }
        })
        .collect();
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); an.ncomm];
    for (i, &c) in an.labels.iter().enumerate() {
        members[c].push(i);
    }
    let hue = (index as f64 * 137.5) % 360.0;
    let continents: Vec<Value> = members
        .iter()
        .enumerate()
        .map(|(c, m)| {
            let sum = m.iter().fold([0.0; 3], |a, &i| {
                [a[0] + dirs[i][0], a[1] + dirs[i][1], a[2] + dirs[i][2]]
            });
            let centre = unit(if m.is_empty() { [1.0, 0.0, 0.0] } else { sum });
            let ang = m
                .iter()
                .map(|&i| {
                    let d =
                        dirs[i][0] * centre[0] + dirs[i][1] * centre[1] + dirs[i][2] * centre[2];
                    d.clamp(-1.0, 1.0).acos()
                })
                .fold(0.05, f64::max);
            json!({
                "id": c,
                "size": m.len(),
                "centre": [num(centre[0]), num(centre[1]), num(centre[2])],
                "angular_radius": num(ang),
                "color": {"hue": num(hue), "sat": 55 + (c * 7) % 30, "light": 35 + (c * 13) % 35},
                "pattern": c % 6,
            })
        })
        .collect();
    let frac = |s: Status| inp.status.iter().filter(|&&x| x == s).count() as f64 / n.max(1) as f64;
    let atmosphere = obj(vec![
        ("consolidated", num(frac(Status::Consolidated))),
        ("seed", num(frac(Status::Seed))),
        ("provisional", num(frac(Status::Provisional))),
        ("obsolete", num(frac(Status::Obsolete))),
    ]);
    Built {
        radius,
        dirs,
        depth,
        node_r,
        score,
        tiny,
        continents,
        atmosphere,
    }
}

/// Importance of every note comparable across cortex: PageRank times the
/// cortex size (so the mean is 1 whatever the size), as a percentile over all notes.
pub fn global_percentiles(ans: &[&Analysis]) -> Vec<Vec<f64>> {
    let all: Vec<f64> = ans
        .iter()
        .flat_map(|a| a.pagerank.iter().map(move |p| p * a.pagerank.len() as f64))
        .collect();
    let pct = percentiles(&all);
    let mut at = 0;
    ans.iter()
        .map(|a| {
            let v = pct[at..at + a.pagerank.len()].to_vec();
            at += a.pagerank.len();
            v
        })
        .collect()
}

/// `planet` view: one cortex as a sphere, with every note.
pub fn planet_view(inp: &VizInput, an: &Analysis, opts: &Options) -> Value {
    let n = inp.len();
    let pg = global_percentiles(&[an]).remove(0);
    let b = build(inp, an, opts, 0, n, n, &pg);
    let ctx = Ctx::new(inp, an);
    let nodes: Vec<Value> = (0..n)
        .map(|i| {
            let mut m = ctx.node(i, b.node_r[i]);
            let d = b.dirs[i];
            let rad = b.radius * (1.0 - CORE_DEPTH * b.depth[i]);
            m.insert("dir".into(), json!([num(d[0]), num(d[1]), num(d[2])]));
            m.insert("depth".into(), num(b.depth[i]));
            m.insert(
                "pos".into(),
                json!([num(d[0] * rad), num(d[1] * rad), num(d[2] * rad)]),
            );
            m.insert("tiny".into(), json!(b.tiny[i]));
            m.insert("score".into(), num(b.score[i]));
            Value::Object(m)
        })
        .collect();
    let wmax = inp.edges.iter().map(|e| e.2).fold(1.0, f64::max);
    let edges: Vec<Value> = inp
        .edges
        .iter()
        .map(|&(s, t, w)| ctx.edge(s, t, w, wmax))
        .collect();
    let mut out = header("planet", inp, an, opts);
    out.insert("radius".into(), num(b.radius));
    out.insert("top_k".into(), json!(TOP_K));
    out.insert("atmosphere".into(), b.atmosphere);
    out.insert("continents".into(), Value::Array(b.continents));
    out.insert("nodes".into(), Value::Array(nodes));
    out.insert("edges".into(), Value::Array(edges));
    Value::Object(out)
}

/// Where the planets sit in the unit box: `(centres, radii in box units, gap)`.
pub fn place(
    radii_units: &[f64],
    pair_w: &[(usize, usize, f64)],
    seed: u64,
) -> (Vec<[f64; 2]>, Vec<f64>, f64) {
    let p = radii_units.len();
    let area: f64 = radii_units.iter().map(|r| PI * r * r).sum();
    let sc = if area > 0.0 {
        (0.25 / area).sqrt()
    } else {
        1.0
    };
    let r: Vec<f64> = radii_units.iter().map(|x| x * sc).collect();
    let rmin = r.iter().cloned().fold(f64::INFINITY, f64::min);
    let gap = if rmin.is_finite() { 0.3 * rmin } else { 0.0 };
    let rmax = r.iter().cloned().fold(0.0, f64::max);
    let (lo, hi) = (rmax, 1.0 - rmax);
    if p == 1 {
        return (vec![[0.5, 0.5]], r, gap);
    }
    let mut rng = Rng::new(seed ^ 0xC0_575);
    let init: Vec<[f64; 2]> = (0..p)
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
    let k = ((hi - lo).powi(2) / p as f64).sqrt();
    let (mut pos, _) = force_layout(init, pair_w, &dom, 120, k);
    resolve_overlaps(&mut pos, &r, 0.0, 1.0, gap, 300);
    (pos, r, gap)
}

pub fn constellation_view(planets: &[Planet], cross: &[Cross], opts: &Options) -> Value {
    let ans: Vec<Analysis> = planets.iter().map(|p| analyze(p.inp, opts.seed)).collect();
    let refs: Vec<&Analysis> = ans.iter().collect();
    let pg = global_percentiles(&refs);
    let sizes: Vec<usize> = planets.iter().map(|p| p.inp.len()).collect();
    let (n_min, n_max) = (
        sizes.iter().copied().min().unwrap_or(0),
        sizes.iter().copied().max().unwrap_or(0),
    );
    let built: Vec<Built> = planets
        .iter()
        .enumerate()
        .map(|(i, p)| build(p.inp, &ans[i], opts, i, n_min, n_max, &pg[i]))
        .collect();
    // aggregated links: one per pair, width = sum of weights, opacity = count
    let mut pairs: BTreeMap<(usize, usize), (f64, usize)> = BTreeMap::new();
    for c in cross {
        let e = pairs
            .entry((c.a.min(c.b), c.a.max(c.b)))
            .or_insert((0.0, 0));
        e.0 += c.w;
        e.1 += 1;
    }
    let pair_w: Vec<(usize, usize, f64)> =
        pairs.iter().map(|(&(a, b), &(w, _))| (a, b, w)).collect();
    let radii: Vec<f64> = built.iter().map(|b| b.radius).collect();
    let (pos, r, gap) = place(&radii, &pair_w, opts.seed);
    let cmax = pairs.values().map(|v| v.1).max().unwrap_or(1).max(1);
    let planets_json: Vec<Value> = planets
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut mine: Vec<&Cross> = cross.iter().filter(|c| c.a == i || c.b == i).collect();
            mine.sort_by(|x, y| {
                y.w.total_cmp(&x.w)
                    .then((x.a, x.na, x.b, x.nb).cmp(&(y.a, y.na, y.b, y.nb)))
            });
            let top: Vec<Value> = mine
                .iter()
                .take(CROSS_TOP)
                .map(|c| {
                    json!({
                        "a": c.a, "a_title": planets[c.a].inp.titles[c.na],
                        "b": c.b, "b_title": planets[c.b].inp.titles[c.nb],
                        "w": num(c.w),
                    })
                })
                .collect();
            json!({
                "id": i,
                "name": p.name,
                "notes": p.inp.len(),
                "radius_units": num(built[i].radius),
                "x": num(pos[i][0]),
                "y": num(pos[i][1]),
                "r": num(r[i]),
                "hue": num((i as f64 * 137.5) % 360.0),
                "communities": ans[i].ncomm,
                "modularity": num(ans[i].modularity),
                "atmosphere": built[i].atmosphere,
                "continents": built[i].continents,
                "cross_top": top,
            })
        })
        .collect();
    let links: Vec<Value> = pairs
        .iter()
        .map(|(&(a, b), &(w, count))| {
            json!({"a": a, "b": b, "width": num(w), "count": count,
                   "opacity": num(count as f64 / cmax as f64), "kind": "cross"})
        })
        .collect();
    let mut out = Value::Object(Default::default());
    if let Value::Object(m) = &mut out {
        m.insert("schema".into(), json!(crate::SCHEMA));
        m.insert("version".into(), json!(crate::SCHEMA_VERSION));
        m.insert("view".into(), json!("constellation"));
        m.insert("seed".into(), json!(opts.seed));
        m.insert("box".into(), json!({"min": 0.0, "max": 1.0}));
        m.insert("gap".into(), num(gap));
        m.insert("planets".into(), Value::Array(planets_json));
        m.insert("links".into(), Value::Array(links));
    }
    out
}

/// Worst relative overlap between planets (with the gap counted as part of the radius); for tests.
pub fn planet_overlap(v: &Value) -> f64 {
    let ps = v["planets"].as_array().cloned().unwrap_or_default();
    let pos: Vec<[f64; 2]> = ps
        .iter()
        .map(|p| {
            [
                p["x"].as_f64().unwrap_or(0.0),
                p["y"].as_f64().unwrap_or(0.0),
            ]
        })
        .collect();
    let r: Vec<f64> = ps.iter().map(|p| p["r"].as_f64().unwrap_or(0.0)).collect();
    max_overlap(&pos, &r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::force::tests::generated;

    fn opts() -> Options {
        Options::default()
    }

    #[test]
    fn nodes_sit_on_the_sphere_inside_the_surface_budget() {
        let inp = generated(400);
        let an = analyze(&inp, 1);
        let v = planet_view(&inp, &an, &opts());
        let radius = v["radius"].as_f64().unwrap();
        let nodes = v["nodes"].as_array().unwrap();
        let mut area = 0.0;
        for n in nodes {
            let d: Vec<f64> = n["dir"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_f64().unwrap())
                .collect();
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-3, "{len}");
            let depth = n["depth"].as_f64().unwrap();
            assert!((0.0..=1.0).contains(&depth));
            area += PI * n["r"].as_f64().unwrap().powi(2);
        }
        assert!(
            area <= crate::sizes::PHI * 4.0 * PI * radius * radius * 1.001,
            "{area}"
        );
        let tiny = nodes.iter().filter(|n| n["tiny"] == true).count();
        assert_eq!(tiny, 400 - TOP_K);
        let sizes: Vec<f64> = nodes
            .iter()
            .filter(|n| n["tiny"] == false)
            .map(|n| n["r"].as_f64().unwrap())
            .collect();
        let (lo, hi) = sizes
            .iter()
            .fold((f64::MAX, 0.0f64), |(l, h), &x| (l.min(x), h.max(x)));
        assert!(
            hi / lo <= 1.0 / MIN_RATIO + 1e-3,
            "no node dwarfs another: {lo} {hi}"
        );
    }

    #[test]
    fn continents_cover_every_community() {
        let inp = generated(150);
        let an = analyze(&inp, 1);
        let v = planet_view(&inp, &an, &opts());
        let cont = v["continents"].as_array().unwrap();
        assert_eq!(cont.len(), an.ncomm);
        let total: u64 = cont.iter().map(|c| c["size"].as_u64().unwrap()).sum();
        assert_eq!(total, 150);
    }

    fn three() -> (Vec<VizInput>, Vec<String>) {
        (
            vec![generated(30), generated(300), generated(90)],
            vec!["Small".into(), "Big Cortex".into(), "Mid".into()],
        )
    }

    #[test]
    fn constellation_planets_do_not_overlap_and_stay_proportionate() {
        let (inps, names) = three();
        let planets: Vec<Planet> = inps
            .iter()
            .zip(&names)
            .map(|(i, n)| Planet {
                name: n.clone(),
                inp: i,
            })
            .collect();
        let cross = vec![
            Cross {
                a: 0,
                na: 1,
                b: 1,
                nb: 2,
                w: 2.0,
            },
            Cross {
                a: 1,
                na: 5,
                b: 2,
                nb: 3,
                w: 1.0,
            },
            Cross {
                a: 0,
                na: 2,
                b: 1,
                nb: 9,
                w: 1.0,
            },
        ];
        let v = constellation_view(&planets, &cross, &opts());
        assert!(planet_overlap(&v) <= 0.0, "{}", planet_overlap(&v));
        let ps = v["planets"].as_array().unwrap();
        let rs: Vec<f64> = ps
            .iter()
            .map(|p| p["radius_units"].as_f64().unwrap())
            .collect();
        let (lo, hi) = rs
            .iter()
            .fold((f64::MAX, 0.0f64), |(l, h), &x| (l.min(x), h.max(x)));
        assert!(hi / lo <= 1.8 + 1e-3);
        for p in ps {
            let (x, y, r) = (
                p["x"].as_f64().unwrap(),
                p["y"].as_f64().unwrap(),
                p["r"].as_f64().unwrap(),
            );
            assert!(x - r >= 0.0 && x + r <= 1.0 && y - r >= 0.0 && y + r <= 1.0);
        }
        // one aggregated link per pair of planets
        let links = v["links"].as_array().unwrap();
        assert_eq!(links.len(), 2);
        let l01 = links.iter().find(|l| l["a"] == 0 && l["b"] == 1).unwrap();
        assert_eq!(l01["width"].as_f64().unwrap(), 3.0);
        assert_eq!(l01["count"], 2);
        assert_eq!(ps[1]["cross_top"].as_array().unwrap().len(), 3);
        assert_eq!(ps[0]["cross_top"][0]["w"].as_f64().unwrap(), 2.0);
    }

    #[test]
    fn constellation_is_deterministic() {
        let (inps, names) = three();
        let mk = || {
            let planets: Vec<Planet> = inps
                .iter()
                .zip(&names)
                .map(|(i, n)| Planet {
                    name: n.clone(),
                    inp: i,
                })
                .collect();
            crate::out::render(&constellation_view(
                &planets,
                &[],
                &Options { seed: 9, ..opts() },
            ))
        };
        assert_eq!(mk(), mk());
    }

    #[test]
    fn global_importance_is_comparable_across_sizes() {
        let a = analyze(&generated(20), 1);
        let b = analyze(&generated(400), 1);
        let pg = global_percentiles(&[&a, &b]);
        assert_eq!(pg[0].len(), 20);
        assert_eq!(pg[1].len(), 400);
        assert!(pg.iter().flatten().all(|p| (0.0..=1.0).contains(p)));
    }

    #[test]
    fn cross_links_resolve_by_cortex_name() {
        let mut a = VizInput::from_edges(2, &[(0, 1)]);
        let b = VizInput::from_edges(2, &[(0, 1)]);
        a.external.push((0, "other cortex".into(), "n1".into()));
        a.external.push((1, "nowhere".into(), "n0".into()));
        let planets = [
            Planet {
                name: "Mine".into(),
                inp: &a,
            },
            Planet {
                name: "Other Cortex".into(),
                inp: &b,
            },
        ];
        let c = cross_from_external(&planets);
        assert_eq!(
            c,
            vec![Cross {
                a: 0,
                na: 0,
                b: 1,
                nb: 1,
                w: 1.0
            }]
        );
    }
}
