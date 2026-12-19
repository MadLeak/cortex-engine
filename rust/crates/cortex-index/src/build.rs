//! `build` y `precommit` de brain.py: regenera `_brain/generated/*` (índice, grafo, órbita SVG), `Panel.md`,
//! `Panel.html`, `MAP.md` y la memoria caliente (puerto de `cmd_build`, `cmd_precommit` y los `render_*`).
//! `prepush` (la guarda de privacidad del hook) vive aquí también.
use crate::hot;
use crate::maint::audit::{audit, Finding};
use crate::maint::pyjson::{self, J};
use crate::maint::{
    be, now_secs, pair, parse_uri, pyfloat, pyround, Acc, MNote, MVault, COLD_FOLDERS, R, VERSION,
};
use crate::state;
use crate::usage::Event;
use crate::write::age_days;
use chrono::Datelike;
use cortex_core::norm;
use cortex_core::note::Fm;
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::fmt::Write as _;
use std::path::Path;

const PANEL_TEMPLATE: &str = include_str!("../../../../template-vault/_brain/scripts/panel.html");
const NODE_RADIUS: f64 = 5.0;
const SYN_WEAK: [f64; 3] = [138.0, 143.0, 152.0];
const SYN_STRONG: [f64; 3] = [217.0, 142.0, 4.0];

fn layer_color(layer: Option<i64>) -> &'static str {
    match layer {
        Some(0) => "#EF9F27",
        Some(1) => "#2a78d6",
        Some(2) => "#eb6834",
        Some(3) => "#1baf7a",
        Some(4) => "#d1a21c",
        Some(5) => "#d6527e",
        _ => "#888780",
    }
}

fn layer_label(layer: i64) -> &'static str {
    match layer {
        1 => "L1 Domains",
        2 => "L2 Concepts",
        3 => "L3 Details",
        4 => "L4 Refinements",
        _ => "L5 Refinements",
    }
}

/// Los pesos de uso normalizados (`Telemetry.weights`): suma decaída más medio punto por sinapsis entrante.
pub fn weights_of(v: &MVault, acc: &Acc) -> HashMap<String, f64> {
    let mut res: HashMap<String, f64> = HashMap::new();
    for m in &v.net {
        let incoming = v.incoming.get(&m.k()).map_or(0, Vec::len);
        res.insert(
            m.key(),
            acc.w.get(&m.key()).copied().unwrap_or(0.0) + 0.5 * incoming as f64,
        );
    }
    let mx = res.values().copied().fold(0.0f64, f64::max);
    res.into_iter()
        .map(|(k, b)| (k, if mx > 0.0 { b / mx } else { 0.0 }))
        .collect()
}

fn fm_json(v: Option<&Fm>) -> J {
    match v {
        None | Some(Fm::Null) => J::Null,
        Some(Fm::Bool(b)) => J::Bool(*b),
        Some(Fm::Int(i)) => J::Num(i.to_string()),
        Some(Fm::Str(s)) => J::Str(s.clone()),
        Some(Fm::List(l)) => J::Arr(l.iter().map(|x| fm_json(Some(x))).collect()),
    }
}

fn s(x: impl Into<String>) -> J {
    J::Str(x.into())
}

fn num(x: impl ToString) -> J {
    J::Num(x.to_string())
}

fn obj(fields: Vec<(&str, J)>) -> J {
    J::Obj(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

/// Las rutas `.md` de cada carpeta fría, en el orden de escaneo.
pub fn cold_files(v: &MVault) -> Vec<(&'static str, Vec<String>)> {
    let mut all: Vec<&String> = v.titles.iter().flat_map(|(_, rels)| rels.iter()).collect();
    all.sort();
    COLD_FOLDERS
        .iter()
        .map(|c| {
            let prefix = format!("{c}/");
            (
                *c,
                all.iter()
                    .filter(|r| r.starts_with(&prefix))
                    .map(|r| (*r).clone())
                    .collect(),
            )
        })
        .collect()
}

fn in_layers(v: &MVault, m: &MNote) -> bool {
    m.layer().is_some_and(|l| v.layer_set.contains(&l))
}

fn role_count(v: &MVault, role: &str) -> usize {
    v.net.iter().filter(|m| m.role() == Some(role)).count()
}

// --------------------------------------------------------------------------- órbita

struct Radii {
    domain: f64,
    sub: f64,
    concept: f64,
    leaf: f64,
    extra: Vec<(i64, f64)>,
    cold: f64,
}

struct Layout {
    pos: HashMap<String, (f64, f64)>,
    radii: Radii,
}

fn leaves_of(v: &MVault, i: usize, path: &mut Vec<String>, memo: &mut HashMap<String, f64>) -> f64 {
    let k = v.net[i].k();
    if let Some(x) = memo.get(&k) {
        return *x;
    }
    if path.contains(&k) {
        return 1.0;
    }
    path.push(k.clone());
    let sum: f64 = v
        .children
        .get(&k)
        .map(|c| c.iter().map(|h| leaves_of(v, *h, path, memo)).sum())
        .unwrap_or(0.0);
    path.pop();
    let x = sum.max(1.0);
    memo.insert(k, x);
    x
}

fn assign(
    v: &MVault,
    group: &[usize],
    a0: f64,
    a1: f64,
    leaves: &HashMap<String, f64>,
    angle: &mut HashMap<String, f64>,
) {
    let total: f64 = group
        .iter()
        .map(|i| leaves.get(&v.net[*i].k()).copied().unwrap_or(1.0))
        .sum();
    let total = if total == 0.0 { 1.0 } else { total };
    let mut a = a0;
    for i in group {
        let k = v.net[*i].k();
        if angle.contains_key(&k) {
            continue;
        }
        let span = (a1 - a0) * leaves.get(&k).copied().unwrap_or(1.0) / total;
        angle.insert(k.clone(), a + span / 2.0);
        let kids = v.children.get(&k).cloned().unwrap_or_default();
        assign(v, &kids, a, a + span, leaves, angle);
        a += span;
    }
}

fn layout(v: &MVault, weights: &HashMap<String, f64>, max_l3: usize) -> Layout {
    let nodes: Vec<usize> = (0..v.net.len())
        .filter(|i| in_layers(v, &v.net[*i]))
        .collect();
    let mut roots: Vec<usize> = nodes
        .iter()
        .copied()
        .filter(|i| {
            !v.net[*i]
                .up()
                .is_some_and(|u| v.idx.contains_key(&norm(&u)))
        })
        .collect();
    roots.sort_by(|a, b| {
        (v.net[*a].layer(), v.net[*a].k()).cmp(&(v.net[*b].layer(), v.net[*b].k()))
    });
    let mut leaves: HashMap<String, f64> = HashMap::new();
    for r in &roots {
        leaves_of(v, *r, &mut Vec::new(), &mut leaves);
    }
    let mut angle: HashMap<String, f64> = HashMap::new();
    assign(v, &roots, -PI / 2.0, 1.5 * PI, &leaves, &mut angle);
    let mut extra = 0usize;
    for i in &nodes {
        let k = v.net[*i].k();
        if let std::collections::hash_map::Entry::Vacant(slot) = angle.entry(k) {
            extra += 1;
            slot.insert(-PI / 2.0 + 0.05 * extra as f64);
        }
    }
    let mut l3: Vec<usize> = nodes
        .iter()
        .copied()
        .filter(|i| v.net[*i].role() == Some("leaf"))
        .collect();
    l3.sort_by(|a, b| {
        let (na, nb) = (&v.net[*a], &v.net[*b]);
        let wa = -weights.get(&na.key()).copied().unwrap_or(0.0);
        let wb = -weights.get(&nb.key()).copied().unwrap_or(0.0);
        wa.total_cmp(&wb).then_with(|| na.k().cmp(&nb.k()))
    });
    let mut visible: HashSet<String> = nodes
        .iter()
        .filter(|i| v.net[**i].role() != Some("leaf"))
        .map(|i| v.net[*i].k())
        .collect();
    visible.extend(l3.iter().take(max_l3).map(|i| v.net[*i].k()));
    let count = |role: &str| {
        nodes
            .iter()
            .filter(|i| v.net[**i].role() == Some(role))
            .count() as f64
    };
    let r1 = f64::max(700.0, count("domain") * 320.0 / (2.0 * PI));
    let r2 = f64::max(r1 + 800.0, count("concept") * 260.0 / (2.0 * PI));
    let r3 = f64::max(
        r2 + 700.0,
        count("leaf").min(max_l3 as f64) * 220.0 / (2.0 * PI),
    );
    let mut last = r3;
    let mut extra_r = Vec::new();
    let mut layers: Vec<i64> = v.layer_set.clone();
    layers.sort_unstable();
    for l in layers {
        if l > 3 {
            last += 600.0;
            extra_r.push((l, last));
        }
    }
    let radii = Radii {
        domain: r1,
        sub: (r1 + r2) / 2.0,
        concept: r2,
        leaf: r3,
        extra: extra_r,
        cold: last + 700.0,
    };
    let radius = |m: &MNote| -> f64 {
        if m.role() == Some("domain") {
            return if m.up().is_some_and(|u| v.idx.contains_key(&norm(&u))) {
                radii.sub
            } else {
                radii.domain
            };
        }
        if let Some(l) = m.layer().filter(|l| *l > 3) {
            return radii
                .extra
                .iter()
                .find(|(x, _)| *x == l)
                .map_or(radii.leaf, |(_, r)| *r);
        }
        if m.role() == Some("concept") {
            radii.concept
        } else {
            radii.leaf
        }
    };
    let mut pos = HashMap::new();
    for i in &nodes {
        let m = &v.net[*i];
        let k = m.k();
        if visible.contains(&k) {
            let (r, a) = (radius(m), angle[&k]);
            pos.insert(k, (r * a.cos(), r * a.sin()));
        }
    }
    Layout { pos, radii }
}

/// Cada peso como su rango percentil en 0..1 (los empates comparten el rango más bajo de su grupo).
fn weight_percentiles(ws: &[f64]) -> Vec<f64> {
    let n = ws.len();
    let (mn, mx) = (
        ws.iter().copied().fold(f64::INFINITY, f64::min),
        ws.iter().copied().fold(f64::NEG_INFINITY, f64::max),
    );
    if n < 2 || mn == mx {
        return vec![0.0; n];
    }
    let mut sorted = ws.to_vec();
    sorted.sort_by(f64::total_cmp);
    ws.iter()
        .map(|w| sorted.iter().position(|x| x == w).unwrap_or(0) as f64 / (n - 1) as f64)
        .collect()
}

fn synapse_color(t: f64) -> String {
    let mut c = String::from("#");
    for (a, b) in SYN_WEAK.iter().zip(SYN_STRONG.iter()) {
        let _ = write!(c, "{:02x}", (a + (b - a) * t).round_ties_even() as i64);
    }
    c
}

type Co = HashMap<(String, String), f64>;

fn synapse_weight(v: &MVault, co: &Co, n: &MNote, target: &str) -> f64 {
    match v.get(&norm(target)) {
        Some(m) => pyround(co.get(&pair(&n.key(), &m.key())).copied().unwrap_or(0.0), 3),
        None => 0.0,
    }
}

pub fn render_panel_svg(v: &MVault, weights: &HashMap<String, f64>, co: &Co) -> String {
    let lay = layout(v, weights, 400);
    let (pos, radii) = (&lay.pos, &lay.radii);
    let scale = 270.0 / radii.cold;
    let (cx, cy) = (300.0f64, 300.0f64);
    let mut p: Vec<String> = vec![
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"640\" viewBox=\"0 0 600 640\" font-family=\"sans-serif\">".into(),
    ];
    let mut rings: Vec<(f64, bool)> = vec![
        (radii.domain, false),
        (radii.concept, false),
        (radii.leaf, false),
    ];
    rings.extend(radii.extra.iter().map(|(_, r)| (*r, false)));
    rings.push((radii.cold, true));
    for (r, cold) in rings {
        let dash = if cold {
            " stroke-dasharray=\"4 6\""
        } else {
            ""
        };
        p.push(format!(
            "<circle cx=\"{}\" cy=\"{}\" r=\"{:.1}\" fill=\"none\" stroke=\"#888780\" stroke-opacity=\"0.5\" stroke-width=\"1\"{dash}/>",
            cx as i64,
            cy as i64,
            r * scale
        ));
    }
    for n in &v.net {
        let k = n.k();
        let Some(&(x, y)) = pos.get(&k) else { continue };
        let parent = v.parent(n).filter(|m| pos.contains_key(&m.k()));
        let (px, py) = match parent {
            Some(m) => pos[&m.k()],
            None if n.role() == Some("domain") => (0.0, 0.0),
            None => continue,
        };
        p.push(format!(
            "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"#888780\" stroke-opacity=\"0.35\" stroke-width=\"0.8\"/>",
            cx + x * scale,
            cy + y * scale,
            cx + px * scale,
            cy + py * scale
        ));
    }
    let mut links: Vec<(&MNote, &str, &MNote)> = Vec::new();
    for n in &v.net {
        if !pos.contains_key(&n.k()) {
            continue;
        }
        for sy in &n.n.body.synapses {
            if let Some(m) = v
                .get(&norm(&sy.target))
                .filter(|m| pos.contains_key(&m.k()))
            {
                links.push((n, sy.kind.as_str(), m));
            }
        }
    }
    let ws: Vec<f64> = links
        .iter()
        .map(|(n, _, m)| synapse_weight(v, co, n, &m.n.title))
        .collect();
    let ranks = weight_percentiles(&ws);
    let mut order: Vec<usize> = (0..links.len()).collect();
    order.sort_by(|a, b| ranks[*a].total_cmp(&ranks[*b]));
    for i in order {
        let (n, kind, m) = links[i];
        let t = ranks[i];
        let ((x1, y1), (x2, y2)) = (pos[&n.k()], pos[&m.k()]);
        let color = if kind == "contradicts" {
            "#d03b3b".to_string()
        } else {
            synapse_color(t)
        };
        let dash = if kind == "contradicts" {
            " stroke-dasharray=\"6 4\""
        } else {
            ""
        };
        p.push(format!(
            "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"{color}\" stroke-opacity=\"{:.2}\" stroke-width=\"{:.2}\"{dash}/>",
            cx + x1 * scale,
            cy + y1 * scale,
            cx + x2 * scale,
            cy + y2 * scale,
            0.2 + 0.8 * t,
            0.5 + 2.5 * t
        ));
    }
    p.push(format!(
        "<circle cx=\"{}\" cy=\"{}\" r=\"12\" fill=\"{}\"/>",
        cx as i64,
        cy as i64,
        layer_color(Some(0))
    ));
    let mut by_layer: Vec<&MNote> = v.net.iter().collect();
    by_layer.sort_by_key(|n| -n.layer().unwrap_or(0));
    for n in by_layer {
        let Some(&(x, y)) = pos.get(&n.k()) else {
            continue;
        };
        let border = if n.status() == "seed" {
            " fill-opacity=\"0.25\" stroke=\"#898781\" stroke-width=\"1.2\""
        } else {
            ""
        };
        p.push(format!(
            "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"{:.1}\" fill=\"{}\"{border}/>",
            cx + x * scale,
            cy + y * scale,
            NODE_RADIUS,
            layer_color(n.layer())
        ));
    }
    let mut layers = v.layer_set.clone();
    layers.sort_unstable();
    let shown: Vec<String> = layers
        .iter()
        .map(|l| {
            format!(
                "L{l} {}",
                v.net.iter().filter(|n| n.layer() == Some(*l)).count()
            )
        })
        .collect();
    let cold: usize = cold_files(v).iter().map(|(_, x)| x.len()).sum();
    p.push(format!(
        "<text x=\"300\" y=\"618\" text-anchor=\"middle\" font-size=\"14\" fill=\"#888780\">{} · cold {cold} · faded with gray ring = seed</text>",
        shown.join(" · ")
    ));
    p.push("</svg>".into());
    p.join("\n") + "\n"
}

// --------------------------------------------------------------------------- índice, grafo y mapa

fn clean_cell(x: &str) -> String {
    static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    crate::maint::rx(&R, r"[\t\r\n]+")
        .replace_all(x, " ")
        .into_owned()
}

fn id_text(n: &MNote) -> String {
    match n.n.fm.get("id") {
        Some(f) if crate::maint::truthy(Some(f)) => crate::maint::pystr(f),
        _ => String::new(),
    }
}

pub fn render_index(v: &MVault, weights: &HashMap<String, f64>) -> String {
    let w = |n: &MNote| weights.get(&n.key()).copied().unwrap_or(0.0);
    let mut rows =
        vec!["layer\ttitle\tsummary\taliases\tup\tstatus\tweight\tpath\tid\ttokens".to_string()];
    let mut nodes: Vec<&MNote> = v.net.iter().collect();
    nodes.sort_by(|a, b| {
        let la = a.layer().filter(|l| *l != 0).unwrap_or(9);
        let lb = b.layer().filter(|l| *l != 0).unwrap_or(9);
        la.cmp(&lb)
            .then_with(|| (-w(a)).total_cmp(&(-w(b))))
            .then_with(|| a.k().cmp(&b.k()))
    });
    for n in nodes {
        let layer = match n.layer() {
            Some(l) => format!("L{l}"),
            None => "LNone".into(),
        };
        let tokens = if n.n.tokens == 0 {
            String::new()
        } else {
            n.n.tokens.to_string()
        };
        let cells = [
            layer,
            n.n.title.clone(),
            n.summary(),
            n.aliases().join(", "),
            n.up().unwrap_or_default(),
            n.status(),
            format!("{:.3}", w(n)),
            n.n.rel.clone(),
            id_text(n),
            tokens,
        ];
        rows.push(
            cells
                .iter()
                .map(|c| clean_cell(c))
                .collect::<Vec<_>>()
                .join("\t"),
        );
    }
    rows.join("\n") + "\n"
}

fn pyround_json(x: f64, n: usize) -> J {
    J::Num(pyfloat(pyround(x, n)))
}

fn cold_counts(v: &MVault) -> Vec<(String, usize)> {
    cold_files(v)
        .into_iter()
        .map(|(k, x)| (k.to_string(), x.len()))
        .collect()
}

pub fn render_graph(v: &MVault, weights: &HashMap<String, f64>) -> String {
    let mut sorted: Vec<&MNote> = v.net.iter().collect();
    sorted.sort_by_key(|n| n.k());
    let nodes: Vec<J> = sorted
        .iter()
        .map(|n| {
            obj(vec![
                ("id", s(n.key())),
                ("title", s(n.n.title.clone())),
                ("layer", n.layer().map_or(J::Null, num)),
                ("type", fm_json(n.typ())),
                ("status", s(n.status())),
                ("up", n.up().map_or(J::Null, s)),
                ("path", s(n.n.rel.clone())),
                (
                    "weight",
                    pyround_json(weights.get(&n.key()).copied().unwrap_or(0.0), 4),
                ),
                ("words", num(n.n.body.words)),
                ("tokens", num(n.n.tokens)),
            ])
        })
        .collect();
    let mut edges = Vec::new();
    for n in &v.net {
        if let Some(up) = n.up() {
            edges.push(obj(vec![
                ("from", s(n.n.title.clone())),
                ("to", s(up)),
                ("type", s("up")),
            ]));
        }
        for sy in &n.n.body.synapses {
            edges.push(obj(vec![
                ("from", s(n.n.title.clone())),
                ("to", s(sy.target.clone())),
                ("type", s(sy.kind.clone())),
                ("reason", s(sy.reason.clone())),
            ]));
        }
    }
    let doc = obj(vec![
        ("version", s(VERSION)),
        ("vault", s(v.name.clone())),
        ("nodes", J::Arr(nodes)),
        ("edges", J::Arr(edges)),
        (
            "cold",
            J::Obj(
                cold_counts(v)
                    .into_iter()
                    .map(|(k, c)| (k, num(c)))
                    .collect(),
            ),
        ),
    ]);
    pyjson::dumps(&doc, false, Some(1), false) + "\n"
}

pub fn render_map(v: &MVault, weights: &HashMap<String, f64>, hot: &[&MNote]) -> String {
    let w = |n: &MNote| weights.get(&n.key()).copied().unwrap_or(0.0);
    let mut l1: Vec<&MNote> = v
        .net
        .iter()
        .filter(|n| n.role() == Some("domain") && n.up().is_none_or(|u| norm(&u) == "map"))
        .collect();
    l1.sort_by(|a, b| (-w(a)).total_cmp(&(-w(b))).then_with(|| a.k().cmp(&b.k())));
    let mut out = vec![
        "# MAP".to_string(),
        String::new(),
        "%% L0 core. Generated by brain.py build — do not edit by hand. %%".into(),
        String::new(),
        format!(
            "Vault **{}** · {} domains · {} concepts · {} details · updated {}",
            v.name,
            role_count(v, "domain"),
            role_count(v, "concept"),
            role_count(v, "leaf"),
            crate::write::today()
        ),
        String::new(),
        "## Domains".into(),
    ];
    let mut lines = 0;
    for (idx, n) in l1.iter().enumerate() {
        if lines >= 32 {
            out.push(format!(
                "- … {} more domains (see _brain/generated/index.tsv)",
                l1.len() - idx
            ));
            break;
        }
        let branches: Vec<&MNote> = v
            .children
            .get(&n.k())
            .map(|c| c.iter().map(|i| &v.net[*i]).collect())
            .unwrap_or_default();
        out.push(format!(
            "- [[{}]] — {} · {} branches",
            n.n.title,
            n.summary(),
            branches.len()
        ));
        lines += 1;
        let subs: Vec<&&MNote> = branches
            .iter()
            .filter(|h| h.role() == Some("domain"))
            .collect();
        for sub in subs.iter().take(3) {
            out.push(format!("    - [[{}]] — {}", sub.n.title, sub.summary()));
            lines += 1;
        }
        if subs.len() > 3 {
            out.push(format!("    - … +{} subdomains", subs.len() - 3));
        }
    }
    if !hot.is_empty() {
        out.push(String::new());
        out.push("## Hot".into());
        out.push(format!("What was needed most lately. {}", hot::HOT_HOW));
        out.extend(
            hot.iter()
                .map(|n| format!("- [[{}]] — {}", n.n.title, n.summary())),
        );
    }
    out.push(String::new());
    out.push("## How to read".into());
    out.push("Use `brain.py recall \"<query>\"`; go down from L1 to L2 to L3 only along the relevant branch.".into());
    out.join("\n") + "\n"
}

// --------------------------------------------------------------------------- historial

pub type Row = Vec<(String, String)>;

pub fn record_history(v: &MVault) -> R<Vec<Row>> {
    const HEAD: [&str; 9] = [
        "date",
        "l1",
        "l2",
        "l3",
        "seeds",
        "consolidated",
        "obsolete",
        "synapses",
        "cold",
    ];
    let path = v.state_dir().join("history.csv");
    let mut rows: Vec<Row> = Vec::new();
    if let Ok(text) = std::fs::read_to_string(&path) {
        let text = text.replace("\r\n", "\n");
        for line in crate::write::splitlines(&text).into_iter().skip(1) {
            let parts: Vec<&str> = line.split(',').collect();
            if parts.len() == HEAD.len() {
                rows.push(
                    HEAD.iter()
                        .zip(parts)
                        .map(|(h, p)| (h.to_string(), p.to_string()))
                        .collect(),
                );
            }
        }
    }
    let net: Vec<&MNote> = v.net.iter().filter(|n| in_layers(v, n)).collect();
    let today = crate::write::today();
    let count_role = |r: &str| net.iter().filter(|n| n.role() == Some(r)).count();
    let count_status = |st: &str| net.iter().filter(|n| n.status() == st).count();
    let cold: usize = cold_files(v).iter().map(|(_, x)| x.len()).sum();
    let current: Vec<String> = vec![
        today.clone(),
        count_role("domain").to_string(),
        count_role("concept").to_string(),
        count_role("leaf").to_string(),
        count_status("seed").to_string(),
        count_status("consolidated").to_string(),
        count_status("obsolete").to_string(),
        net.iter()
            .map(|n| n.n.body.synapses.len())
            .sum::<usize>()
            .to_string(),
        cold.to_string(),
    ];
    rows.retain(|r| r[0].1 != today);
    rows.push(
        HEAD.iter()
            .zip(current)
            .map(|(h, c)| (h.to_string(), c))
            .collect(),
    );
    let mut text = HEAD.join(",") + "\n";
    text += &rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|(_, x)| x.as_str())
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join("\n");
    text.push('\n');
    state::write_atomic(&path, &text).map_err(|e| be(e.to_string()))?;
    Ok(rows)
}

fn field<'a>(r: &'a Row, k: &str) -> &'a str {
    r.iter()
        .find(|(n, _)| n == k)
        .map_or("", |(_, v)| v.as_str())
}

pub type Commit = (String, String, String);

pub fn recent_commits(root: &Path) -> Vec<Commit> {
    let Ok(out) = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["log", "-10", "--date=short", "--pretty=format:%h\t%ad\t%s"])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.matches('\t').count() == 2)
        .map(|l| {
            let mut p = l.splitn(3, '\t');
            (
                p.next().unwrap_or("").to_string(),
                p.next().unwrap_or("").to_string(),
                p.next().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn parse_date(value: &str) -> Option<chrono::NaiveDate> {
    let head: String = value.chars().take(10).collect();
    chrono::NaiveDate::parse_from_str(&head, "%Y-%m-%d")
        .ok()
        .or_else(|| chrono::NaiveDate::parse_from_str(&head, "%Y%m%d").ok())
}

fn stale_seeds(v: &MVault, net: &[&MNote]) -> usize {
    net.iter()
        .filter(|n| {
            n.status() == "seed"
                && !crate::maint::truthy(n.n.fm.get("reviewed"))
                && age_days(&v.root, &n.n.rel, &n.n.fm) > 30
        })
        .count()
}

type Strong = Vec<(f64, String, String)>;

fn strongest(co: &Co, keys: &HashMap<String, &MNote>) -> Strong {
    let mut all: Strong = co
        .iter()
        .filter(|((a, b), _)| keys.contains_key(a) && keys.contains_key(b))
        .map(|((a, b), val)| (*val, a.clone(), b.clone()))
        .collect();
    all.sort_by(|x, y| {
        y.0.total_cmp(&x.0)
            .then_with(|| y.1.cmp(&x.1))
            .then_with(|| y.2.cmp(&x.2))
    });
    all.truncate(5);
    all
}

fn warn_count(findings: &[Finding], text: &str) -> usize {
    findings
        .iter()
        .filter(|h| h.0 == "WARN" && h.2.contains(text))
        .count()
}

fn now_space() -> String {
    state::now_iso().replacen('T', " ", 1)
}

#[allow(clippy::too_many_lines)]
pub fn render_panel(
    v: &MVault,
    weights: &HashMap<String, f64>,
    history: &[Row],
    findings: &[Finding],
    co: &Co,
    commits: &[Commit],
) -> String {
    let keys = v.by_key();
    let net: Vec<&MNote> = v.net.iter().filter(|n| in_layers(v, n)).collect();
    let mut out: Vec<String> = vec![
        format!("# {} panel", v.name),
        String::new(),
        format!(
            "%% Generated by brain.py build on {} — do not edit. %%",
            now_space()
        ),
        String::new(),
        format!(
            "Vault **{}** · engine v{VERSION} · interactive panel with 2D orbit and 3D sphere views: [[_brain/Panel.html|Panel.html]] (open it in a browser, or inside Obsidian with an HTML viewer plugin)",
            v.name
        ),
        String::new(),
        "![[_brain/generated/orbit.svg]]".into(),
        String::new(),
        "## Layers".into(),
        String::new(),
        "| Layer | Nodes | Seeds | Consolidated | Obsolete |".into(),
        "|---|---|---|---|---|".into(),
    ];
    let mut layers = v.layer_set.clone();
    layers.sort_unstable();
    for c in &layers {
        let g: Vec<&&MNote> = net.iter().filter(|n| n.layer() == Some(*c)).collect();
        let st = |x: &str| g.iter().filter(|n| n.status() == x).count();
        out.push(format!(
            "| {} | {} | {} | {} | {} |",
            layer_label(*c),
            g.len(),
            st("seed"),
            st("consolidated"),
            st("obsolete")
        ));
    }
    let cold = cold_counts(v);
    let cold_total: usize = cold.iter().map(|(_, x)| *x).sum();
    out.push(format!("| Cold ring | {cold_total} | — | — | — |"));
    let data: Vec<(&str, usize)> = layers
        .iter()
        .map(|c| {
            (
                layer_label(*c),
                net.iter().filter(|n| n.layer() == Some(*c)).count(),
            )
        })
        .collect();
    if data.iter().any(|(_, x)| *x > 0) {
        out.extend([
            String::new(),
            "```mermaid".into(),
            "pie showData".into(),
            "    title Nodes by layer".into(),
        ]);
        out.extend(
            data.iter()
                .filter(|(_, x)| *x > 0)
                .map(|(e, x)| format!("    \"{e}\" : {x}")),
        );
        out.push("```".into());
    }
    out.extend([
        String::new(),
        "## Growth (last 8 weeks)".into(),
        String::new(),
        "| Week | L1 | L2 | L3 | Total | Δ |".into(),
        "|---|---|---|---|---|---|".into(),
    ]);
    let mut weeks: Vec<(String, &Row)> = Vec::new();
    for f in history {
        if let Some(d) = parse_date(field(f, "date")) {
            let iso = d.iso_week();
            let wk = format!("{}-W{:02}", iso.year(), iso.week());
            match weeks.iter_mut().find(|(k, _)| *k == wk) {
                Some(slot) => slot.1 = f,
                None => weeks.push((wk, f)),
            }
        }
    }
    weeks.sort_by(|a, b| a.0.cmp(&b.0));
    let int = |f: &Row, k: &str| field(f, k).trim().parse::<i64>().unwrap_or(0);
    let mut prev: Option<i64> = None;
    let mut rows: Vec<String> = Vec::new();
    let skip = weeks.len().saturating_sub(9);
    for (wk, f) in &weeks[skip..] {
        let total = int(f, "l1") + int(f, "l2") + int(f, "l3");
        if let Some(p) = prev {
            rows.push(format!(
                "| {wk} | {} | {} | {} | {total} | {:+} |",
                field(f, "l1"),
                field(f, "l2"),
                field(f, "l3"),
                total - p
            ));
        } else if weeks.len() == 1 {
            rows.push(format!(
                "| {wk} | {} | {} | {} | {total} | — |",
                field(f, "l1"),
                field(f, "l2"),
                field(f, "l3")
            ));
        }
        prev = Some(total);
    }
    let from = rows.len().saturating_sub(8);
    out.extend(rows[from..].iter().cloned());
    let errors: Vec<&Finding> = findings.iter().filter(|h| h.0 == "ERROR").collect();
    let warns = findings.iter().filter(|h| h.0 == "WARN").count();
    out.extend([
        String::new(),
        "## Health".into(),
        String::new(),
        format!("- Lint errors: **{}** · warnings: {warns}", errors.len()),
        format!(
            "- Orphans: {} · links without target: {} · misplaced: {}",
            warn_count(findings, "orphan"),
            warn_count(findings, "link without target"),
            warn_count(findings, "expected location")
        ),
        format!(
            "- Oversized nodes: {} · not in English: {}",
            warn_count(findings, "words (max"),
            warn_count(findings, "not_english")
        ),
        format!("- Seeds > 30 days without review: {}", stale_seeds(v, &net)),
        format!(
            "- Most synapses on one node: {}",
            net.iter()
                .map(|n| n.n.body.synapses.len())
                .max()
                .unwrap_or(0)
        ),
        format!(
            "- Pending inbox: {}",
            cold.iter()
                .find(|(k, _)| k == "_inbox")
                .map_or(0, |(_, x)| *x)
        ),
    ]);
    for (_, path, msg) in errors.iter().take(10) {
        out.push(format!("    - ERROR `{path}`: {msg}"));
    }
    out.extend([
        String::new(),
        "## Top 10 by weight".into(),
        String::new(),
        "| # | Node | Layer | Weight |".into(),
        "|---|---|---|---|".into(),
    ]);
    let w = |n: &MNote| weights.get(&n.key()).copied().unwrap_or(0.0);
    let mut top: Vec<&&MNote> = net.iter().collect();
    top.sort_by(|a, b| (-w(a)).total_cmp(&(-w(b))).then_with(|| a.k().cmp(&b.k())));
    for (i, n) in top.iter().take(10).enumerate() {
        out.push(format!(
            "| {} | [[{}]] | L{} | {:.2} |",
            i + 1,
            n.n.title,
            n.layer().unwrap_or(0),
            w(n)
        ));
    }
    out.extend([
        String::new(),
        "## Strongest co-activations".into(),
        String::new(),
    ]);
    let best = strongest(co, &keys);
    if best.is_empty() {
        out.push("- (no usage data yet)".into());
    }
    out.extend(best.iter().map(|(val, a, b)| {
        format!(
            "- [[{}]] ↔ [[{}]] · {val:.1}",
            keys[a].n.title, keys[b].n.title
        )
    }));
    out.extend([String::new(), "## Latest learnings".into(), String::new()]);
    if commits.is_empty() {
        out.push("- (no commits yet)".into());
    }
    out.extend(
        commits
            .iter()
            .map(|(h, d, sub)| format!("- `{h}` {d} · {sub}")),
    );
    out.extend([
        String::new(),
        "## External references".into(),
        String::new(),
    ]);
    let mut ext = 0;
    for n in &net {
        for u in n.external() {
            if let Some((vault, note)) = parse_uri(&u) {
                out.push(format!("- [[{}]] → {vault}::{note}", n.n.title));
                ext += 1;
            }
        }
    }
    if ext == 0 {
        out.push("- (none)".into());
    }
    out.extend([
        String::new(),
        "## Cold ring".into(),
        String::new(),
        "| Folder | Files |".into(),
        "|---|---|".into(),
    ]);
    out.extend(cold.iter().map(|(k, x)| format!("| {k} | {x} |")));
    out.join("\n") + "\n"
}

fn planted_times(events_text: &str, v: &MVault) -> HashMap<String, String> {
    let by_key = v.by_key();
    let mut born: HashMap<String, (String, Option<String>)> = HashMap::new();
    for line in events_text.lines() {
        let Ok(serde_json::Value::Object(d)) = serde_json::from_str::<serde_json::Value>(line)
        else {
            continue;
        };
        let t = d.get("t").and_then(|x| x.as_str()).unwrap_or("");
        let k = d.get("k").and_then(|x| x.as_str()).unwrap_or("");
        if crate::usage::parse_instant(t).is_none() || k.is_empty() {
            continue;
        }
        if d.get("e").and_then(|x| x.as_str()) == Some("planted") {
            born.insert(
                k.to_string(),
                (
                    t.to_string(),
                    d.get("st").and_then(|x| x.as_str()).map(String::from),
                ),
            );
        }
    }
    born.into_iter()
        .filter(|(k, (_, st))| by_key.get(k).is_some_and(|n| Some(n.status()) == *st))
        .map(|(k, (t, _))| (k, t.chars().take(19).collect()))
        .collect()
}

#[allow(clippy::too_many_lines)]
pub fn render_panel_html(
    v: &MVault,
    weights: &HashMap<String, f64>,
    history: &[Row],
    findings: &[Finding],
    co: &Co,
    commits: &[Commit],
) -> String {
    let mut net: Vec<&MNote> = v.net.iter().filter(|n| in_layers(v, n)).collect();
    net.sort_by_key(|n| n.k());
    let keys = v.by_key();
    let cold: Vec<(String, usize)> = cold_counts(v);
    let usage_text = crate::state::read_state_text(&v.state_dir().join("usage.jsonl"));
    let planted = planted_times(&usage_text, v);
    let w = |n: &MNote| weights.get(&n.key()).copied().unwrap_or(0.0);
    let mut siblings: Vec<String> = match v.cfg.get("siblings") {
        Some(serde_json::Value::Object(o)) => o.keys().cloned().collect(),
        _ => Vec::new(),
    };
    siblings.sort();
    let mut data: Vec<(&str, J)> = vec![
        ("vault", s(v.name.clone())),
        ("version", s(VERSION)),
        ("generated", s(now_space())),
    ];
    if v.layer_set.len() != 3 {
        data.push(("layers", num(v.layer_set.len())));
    }
    data.push((
        "siblings",
        J::Arr(siblings.into_iter().map(J::Str).collect()),
    ));
    data.push((
        "nodes",
        J::Arr(
            net.iter()
                .map(|n| {
                    let mut f = vec![
                        ("id", fm_json(n.n.fm.get("id"))),
                        ("title", s(n.n.title.clone())),
                        ("layer", n.layer().map_or(J::Null, num)),
                        ("type", fm_json(n.typ())),
                        ("status", s(n.status())),
                        ("weight", pyround_json(w(n), 3)),
                        ("summary", s(n.summary())),
                        ("up", n.up().map_or(J::Null, s)),
                        ("path", s(n.n.rel.strip_suffix(".md").unwrap_or(&n.n.rel))),
                        (
                            "updated",
                            s(match n.n.fm.get("updated") {
                                Some(x) if crate::maint::truthy(Some(x)) => crate::maint::pystr(x),
                                _ => String::new(),
                            }),
                        ),
                        ("tokens", num(n.n.tokens)),
                        (
                            "aliases",
                            J::Arr(n.aliases().into_iter().map(J::Str).collect()),
                        ),
                        (
                            "external",
                            J::Arr(n.external().into_iter().map(J::Str).collect()),
                        ),
                    ];
                    if let Some(t) = planted.get(&n.key()) {
                        f.push(("planted", s(t.clone())));
                    }
                    obj(f)
                })
                .collect(),
        ),
    ));
    let mut synapses = Vec::new();
    for n in &net {
        for sy in &n.n.body.synapses {
            synapses.push(obj(vec![
                ("source", s(n.n.title.clone())),
                ("target", s(sy.target.clone())),
                ("type", s(sy.kind.clone())),
                ("reason", s(sy.reason.clone())),
                (
                    "weight",
                    J::Num(pyfloat(synapse_weight(v, co, n, &sy.target))),
                ),
            ]));
        }
    }
    data.push(("synapses", J::Arr(synapses)));
    let from = history.len().saturating_sub(180);
    data.push((
        "history",
        J::Arr(
            history[from..]
                .iter()
                .map(|f| {
                    J::Obj(
                        f.iter()
                            .map(|(k, x)| {
                                (
                                    k.clone(),
                                    if k == "date" {
                                        s(x.clone())
                                    } else {
                                        num(x.trim().parse::<i64>().unwrap_or(0))
                                    },
                                )
                            })
                            .collect(),
                    )
                })
                .collect(),
        ),
    ));
    let inbox = cold
        .iter()
        .find(|(k, _)| k == "_inbox")
        .map_or(0, |(_, x)| *x);
    data.push((
        "health",
        obj(vec![
            (
                "errors",
                num(findings.iter().filter(|h| h.0 == "ERROR").count()),
            ),
            (
                "warnings",
                num(findings.iter().filter(|h| h.0 == "WARN").count()),
            ),
            ("orphans", num(warn_count(findings, "orphan"))),
            ("broken", num(warn_count(findings, "link without target"))),
            ("misplaced", num(warn_count(findings, "expected location"))),
            ("oversized", num(warn_count(findings, "words (max"))),
            ("not_english", num(warn_count(findings, "not_english"))),
            ("stale_seeds", num(stale_seeds(v, &net))),
            (
                "max_synapses",
                num(net
                    .iter()
                    .map(|n| n.n.body.synapses.len())
                    .max()
                    .unwrap_or(0)),
            ),
            ("inbox", num(inbox)),
        ]),
    ));
    data.push((
        "findings",
        J::Arr(
            findings
                .iter()
                .take(40)
                .map(|(level, path, msg)| {
                    obj(vec![
                        (
                            "level",
                            s(if level == "ERROR" { "error" } else { "warning" }),
                        ),
                        ("node", s(path.clone())),
                        ("message", s(msg.clone())),
                    ])
                })
                .collect(),
        ),
    ));
    data.push((
        "coactivations",
        J::Arr(
            strongest(co, &keys)
                .iter()
                .map(|(val, a, b)| {
                    obj(vec![
                        ("a", s(keys[a].n.title.clone())),
                        ("b", s(keys[b].n.title.clone())),
                        ("score", pyround_json(*val, 2)),
                    ])
                })
                .collect(),
        ),
    ));
    data.push((
        "commits",
        J::Arr(
            commits
                .iter()
                .map(|(h, d, sub)| {
                    obj(vec![
                        ("hash", s(h.clone())),
                        ("date", s(d.clone())),
                        ("subject", s(sub.clone())),
                    ])
                })
                .collect(),
        ),
    ));
    data.push((
        "cold",
        J::Obj(cold.into_iter().map(|(k, x)| (k, num(x))).collect()),
    ));
    let payload = pyjson::dumps(&obj(data), false, None, true).replace("</", "<\\/");
    PANEL_TEMPLATE
        .replace("\r\n", "\n")
        .replacen("__BRAIN_DATA__", &payload, 1)
}

// --------------------------------------------------------------------------- comandos

pub struct BuildArgs {
    pub quiet: bool,
}

/// `cmd_build` sobre una bóveda ya cargada (y, si se tiene, su auditoría).
pub fn build_in(
    v: &MVault,
    a: &BuildArgs,
    findings: Option<Vec<Finding>>,
    out: &mut Vec<String>,
) -> R<u8> {
    let acc = Acc::build(v);
    let weights = weights_of(v, &acc);
    let findings = findings.unwrap_or_else(|| audit(v, true));
    let events: Vec<Event> = hot::events_of(&v.root);
    {
        let _lock = v.lock()?;
        let history = record_history(v)?;
        let co: Co = acc.co.iter().map(|(k, x)| (k.clone(), *x)).collect();
        let commits = recent_commits(&v.root);
        let gen = v.root.join("_brain").join("generated");
        let put =
            |p: &Path, text: &str| state::write_atomic(p, text).map_err(|e| be(e.to_string()));
        put(&gen.join("index.tsv"), &render_index(v, &weights))?;
        put(&gen.join("graph.json"), &render_graph(v, &weights))?;
        put(&gen.join("orbit.svg"), &render_panel_svg(v, &weights, &co))?;
        put(
            &v.root.join("_brain").join("Panel.md"),
            &render_panel(v, &weights, &history, &findings, &co, &commits),
        )?;
        put(
            &v.root.join("_brain").join("Panel.html"),
            &render_panel_html(v, &weights, &history, &findings, &co, &commits),
        )?;
        let hot_set = hot::write_hot_in(v, &events, now_secs())?;
        put(&v.root.join("MAP.md"), &render_map(v, &weights, &hot_set))?;
    }
    state::Sessions::new(&v.root).clean(3);
    if !a.quiet {
        let errors = findings.iter().filter(|h| h.0 == "ERROR").count();
        out.push(format!(
            "build ok · {} nodes · {errors} lint errors · MAP, Panel.md, Panel.html, index and graph regenerated",
            v.net.len()
        ));
    }
    Ok(0)
}

pub fn cmd_build(root: &Path, a: &BuildArgs, out: &mut Vec<String>) -> R<u8> {
    let v = MVault::load(root)?;
    build_in(&v, a, None, out)
}

/// `tracked_tokens`: los `_brain/state/*.token` que git sigue o tiene preparados (un token nunca llega a un commit).
fn tracked_tokens(root: &Path) -> Vec<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "--cached", "-z", "--", "_brain/state/*.token"])
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .split('\0')
            .filter(|x| !x.is_empty())
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    }
}

/// Lint bloqueante + build con una sola carga de la bóveda: lo que corre el hook de Git.
pub fn cmd_precommit(root: &Path, out: &mut Vec<String>) -> R<u8> {
    let v = MVault::load(root)?;
    let findings = audit(&v, true);
    let mut errors: Vec<Finding> = findings
        .iter()
        .filter(|h| h.0 == "ERROR")
        .cloned()
        .collect();
    errors.extend(tracked_tokens(root).into_iter().map(|t| {
        let why = "a token is tracked by git: run `git rm --cached` on it and add it to .gitignore (it is a secret; rotate it if it was ever pushed)";
        ("ERROR".into(), t, why.into())
    }));
    if !errors.is_empty() {
        for (level, path, msg) in errors.iter().take(50) {
            out.push(format!("{level:<5}  {path}: {msg}"));
        }
        out.push(format!(
            "— {} errors: commit blocked (fix them and try again)",
            errors.len()
        ));
        return Ok(1);
    }
    build_in(&v, &BuildArgs { quiet: true }, Some(findings), out)
}

// --------------------------------------------------------------------------- privacidad

const FORGES: [(&str, &str); 4] = [
    ("github.com", "https://api.github.com/repos/{path}"),
    ("gitlab.com", "https://gitlab.com/api/v4/projects/{quoted}"),
    ("codeberg.org", "https://codeberg.org/api/v1/repos/{path}"),
    (
        "bitbucket.org",
        "https://api.bitbucket.org/2.0/repositories/{path}",
    ),
];

/// `(host, propietario/nombre)` de la URL de un remoto, o `None` si es una ruta local.
pub fn parse_remote(url: &str) -> Option<(String, String)> {
    static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static DRIVE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let url = url.trim();
    let re = crate::maint::rx(
        &R,
        r"(?i)^(?:[a-z+]+://)?(?:[^@/]+@)?([^/:]+)(?::\d+)?[:/](.+?)(?:\.git)?/?$",
    );
    let drive = crate::maint::rx(&DRIVE, r"^[A-Za-z]:[\\/]");
    let m = re.captures(url)?;
    if url.starts_with(['/', '.']) || url.starts_with("file:") || drive.is_match(url) {
        return None;
    }
    Some((m[1].to_lowercase(), m[2].trim_matches('/').to_string()))
}

fn quote_all(x: &str) -> String {
    let mut out = String::new();
    for b in x.bytes() {
        if b.is_ascii_alphanumeric() || b"_.-~".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Pregunta a la forja sin credenciales (con `curl`): el código HTTP, o `None` si no hubo respuesta.
fn fetch_status(url: &str) -> Option<u16> {
    let sink = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = std::process::Command::new("curl")
        .args([
            "-s",
            "-L",
            "-o",
            sink,
            "-w",
            "%{http_code}",
            "--max-time",
            "8",
            "-A",
            "cortex-privacy-guard",
            url,
        ])
        .output()
        .ok()?;
    let code: u16 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
    (code != 0).then_some(code)
}

/// `remote_visibility`: `public`, `private`, `unknown` (una forja que no respondió) o `self-hosted`.
pub fn remote_visibility_with(url: &str, fetch: &dyn Fn(&str) -> Option<u16>) -> &'static str {
    let Some((host, path)) = parse_remote(url) else {
        return "self-hosted";
    };
    let Some((_, tpl)) = FORGES.iter().find(|(h, _)| *h == host) else {
        return "self-hosted";
    };
    let api = tpl
        .replace("{path}", &path)
        .replace("{quoted}", &quote_all(&path));
    match fetch(&api) {
        None => "unknown",
        Some(200) => "public",
        Some(401 | 404) => "private",
        Some(_) => "unknown",
    }
}

pub struct PrepushArgs {
    pub remote: String,
    pub url: String,
}

/// Lo que corre el hook pre-push: se niega a empujar la bóveda a un repositorio público.
pub fn cmd_prepush(a: &PrepushArgs, out: &mut Vec<String>) -> R<u8> {
    let unverified_ok = std::env::var("CORTEX_ALLOW_UNVERIFIED_PUSH").as_deref() == Ok("1");
    let seen = remote_visibility_with(&a.url, &fetch_status);
    if seen == "public" {
        return Err(be(format!(
            "push refused: {} is public. A cortex is never published: its graph exposes personal information its agents learned. Make the repository private, then push.",
            a.url
        )));
    }
    if seen == "unknown" && !unverified_ok {
        return Err(be(format!(
            "push refused: could not confirm that {} is private (no answer from the forge). Try again online, or set CORTEX_ALLOW_UNVERIFIED_PUSH=1 for this push once you have checked it yourself.",
            a.url
        )));
    }
    if seen == "self-hosted" {
        out.push(format!(
            "privacy: {} is not on a public forge; keep it private (a cortex is never published)",
            a.url
        ));
    }
    Ok(0)
}
