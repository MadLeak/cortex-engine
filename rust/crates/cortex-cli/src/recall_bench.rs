//! `cortex bench-recall`: deterministic link-recovery benchmark for the
//! growth mechanisms of cortex-growth (all default OFF).
//!
//! Ground truth comes from the vault itself, no AI: a seeded fraction of the
//! link graph is held out; queries are the text of one endpoint (its title,
//! or its summary) and the relevant notes are the endpoints it lost. The
//! growth engine only ever sees the training graph plus synthetic sessions
//! (random walks over that training graph). Retrieval is lexical TF-IDF
//! blended with weighted personalized PageRank over the grown graph.
use cortex_core::vault::{self, Vault};
use cortex_growth::engine::Engine;
use cortex_growth::{pair, GrowthConfig, Pair, WeightedGraph};
use cortex_stats::community::{communities, CommunityConfig};
use cortex_stats::rng::Rng;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const KS: [usize; 3] = [5, 10, 20];
const FLOOR: f64 = 0.5;

pub struct Params {
    pub seed: u64,
    pub holdout: f64,
    pub cycles: usize,
    pub sessions: usize,
    pub reads: usize,
    pub lambda: f64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            seed: 1,
            holdout: 0.2,
            cycles: 60,
            sessions: 6,
            reads: 8,
            lambda: 1.0,
        }
    }
}

fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn r6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(cortex_core::stem_en)
        .collect()
}

/// Sparse TF-IDF vectors over a shared vocabulary.
struct Lex {
    vocab: BTreeMap<String, u32>,
    idf: Vec<f64>,
    docs: Vec<BTreeMap<u32, f64>>,
}

impl Lex {
    fn vec_of(&self, text: &str) -> BTreeMap<u32, f64> {
        let mut tf: BTreeMap<u32, f64> = BTreeMap::new();
        for t in tokens(text) {
            if let Some(&id) = self.vocab.get(&t) {
                *tf.entry(id).or_insert(0.0) += 1.0;
            }
        }
        let mut norm = 0.0;
        for (id, v) in tf.iter_mut() {
            *v = (1.0 + v.ln()) * self.idf[*id as usize];
            norm += *v * *v;
        }
        let norm = norm.sqrt();
        if norm > 0.0 {
            for v in tf.values_mut() {
                *v /= norm;
            }
        }
        tf
    }

    fn build(texts: &[String]) -> Self {
        let toks: Vec<Vec<String>> = texts.iter().map(|t| tokens(t)).collect();
        let mut vocab: BTreeMap<String, u32> = BTreeMap::new();
        let mut df: Vec<f64> = Vec::new();
        for d in &toks {
            let uniq: BTreeSet<&String> = d.iter().collect();
            for t in uniq {
                let next = vocab.len() as u32;
                let id = *vocab.entry(t.clone()).or_insert(next);
                if id as usize == df.len() {
                    df.push(0.0);
                }
                df[id as usize] += 1.0;
            }
        }
        let n = texts.len() as f64;
        let idf = df.iter().map(|&d| (1.0 + n / d).ln()).collect();
        let mut lex = Lex {
            vocab,
            idf,
            docs: Vec::new(),
        };
        lex.docs = texts.iter().map(|t| lex.vec_of(t)).collect();
        lex
    }

    fn score(&self, q: &BTreeMap<u32, f64>) -> Vec<f64> {
        self.docs
            .iter()
            .map(|d| {
                q.iter()
                    .map(|(id, w)| w * d.get(id).copied().unwrap_or(0.0))
                    .sum()
            })
            .collect()
    }
}

struct Query {
    kind: &'static str,
    relevant: Vec<usize>,
    excluded: BTreeSet<usize>,
    lex: Vec<f64>,
    seeds: Vec<usize>,
}

/// Weighted personalized PageRank by power iteration (restart 0.15, 30
/// rounds); mass at a node without edges goes back to the seeds.
fn wppr(nbrs: &[Vec<(usize, f64)>], tot: &[f64], seeds: &[usize]) -> Vec<f64> {
    let n = nbrs.len();
    let alpha = 0.15;
    let s = 1.0 / seeds.len() as f64;
    let mut p = vec![0.0; n];
    for &u in seeds {
        p[u] += s;
    }
    for _ in 0..30 {
        let mut next = vec![0.0; n];
        let mut lost = 0.0;
        for u in 0..n {
            if p[u] == 0.0 {
                continue;
            }
            if tot[u] <= 0.0 {
                lost += p[u];
                continue;
            }
            let share = (1.0 - alpha) * p[u] / tot[u];
            for &(v, w) in &nbrs[u] {
                next[v] += share * w;
            }
        }
        let back = alpha;
        for &u in seeds {
            next[u] += (back * p.iter().sum::<f64>() + (1.0 - alpha) * lost) * s;
        }
        p = next;
    }
    p
}

struct Evaluation {
    /// Per query: (reciprocal rank, recall@KS).
    per_query: Vec<(f64, [f64; 3])>,
}

fn evaluate(queries: &[Query], g: Option<&WeightedGraph>, lambda: f64, seed: u64) -> Evaluation {
    let (nbrs, tot): (Vec<Vec<(usize, f64)>>, Vec<f64>) = match g {
        Some(g) => {
            let nb: Vec<Vec<(usize, f64)>> = (0..g.n())
                .map(|u| g.neighbors(u).iter().map(|(&v, &w)| (v, w)).collect())
                .collect();
            let t = nb.iter().map(|l| l.iter().map(|x| x.1).sum()).collect();
            (nb, t)
        }
        None => (Vec::new(), Vec::new()),
    };
    let mut per_query = Vec::new();
    for (qi, q) in queries.iter().enumerate() {
        let ppr = g.map(|_| wppr(&nbrs, &tot, &q.seeds));
        let cand: Vec<usize> = (0..q.lex.len())
            .filter(|u| !q.excluded.contains(u))
            .collect();
        let max_l = cand.iter().map(|&u| q.lex[u]).fold(0.0, f64::max);
        let max_p = ppr
            .as_ref()
            .map_or(0.0, |p| cand.iter().map(|&u| p[u]).fold(0.0, f64::max));
        let score = |u: usize| {
            let l = if max_l > 0.0 { q.lex[u] / max_l } else { 0.0 };
            let p = match &ppr {
                Some(p) if max_p > 0.0 => lambda * p[u] / max_p,
                _ => 0.0,
            };
            l + p
        };
        let mut order: Vec<(f64, u64, usize)> = cand
            .iter()
            .map(|&u| {
                (
                    score(u),
                    splitmix(seed ^ (qi as u64).wrapping_mul(1_000_003) ^ u as u64),
                    u,
                )
            })
            .collect();
        order.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let rel: BTreeSet<usize> = q.relevant.iter().copied().collect();
        let mut first = None;
        let mut hits = [0usize; 3];
        for (rank, &(_, _, u)) in order.iter().enumerate() {
            if rel.contains(&u) {
                first.get_or_insert(rank + 1);
                for (i, k) in KS.iter().enumerate() {
                    if rank < *k {
                        hits[i] += 1;
                    }
                }
            }
        }
        let rr = first.map_or(0.0, |r| 1.0 / r as f64);
        let m = rel.len() as f64;
        per_query.push((rr, [0, 1, 2].map(|i| hits[i] as f64 / m)));
    }
    Evaluation { per_query }
}

fn mean(v: impl Iterator<Item = f64>) -> f64 {
    let (mut s, mut n) = (0.0, 0.0);
    for x in v {
        s += x;
        n += 1.0;
    }
    if n == 0.0 {
        0.0
    } else {
        s / n
    }
}

/// Mean and 95% half-width of the paired difference `a - b`.
fn paired(a: &[f64], b: &[f64]) -> (f64, f64) {
    let d: Vec<f64> = a.iter().zip(b).map(|(x, y)| x - y).collect();
    let n = d.len() as f64;
    if d.len() < 2 {
        return (0.0, 0.0);
    }
    let m = d.iter().sum::<f64>() / n;
    let var = d.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (n - 1.0);
    (m, 1.96 * (var / n).sqrt())
}

fn metric_cols(e: &Evaluation) -> [Vec<f64>; 4] {
    [
        e.per_query.iter().map(|x| x.0).collect(),
        e.per_query.iter().map(|x| x.1[0]).collect(),
        e.per_query.iter().map(|x| x.1[1]).collect(),
        e.per_query.iter().map(|x| x.1[2]).collect(),
    ]
}

const METRIC_NAMES: [&str; 4] = ["mrr", "recall@5", "recall@10", "recall@20"];

struct Health {
    edges: usize,
    density: f64,
    gini: f64,
    q: f64,
    communities: usize,
    orphans: f64,
}

fn health_of(g: &WeightedGraph, seed: u64) -> Health {
    let adj = g.adj(FLOOR);
    let n = adj.len();
    let edges = adj.iter().map(Vec::len).sum::<usize>() / 2;
    let csr = cortex_stats::csr_of(&adj);
    let (q, count) = communities(
        &csr,
        &CommunityConfig {
            seed,
            ..Default::default()
        },
    )
    .map_or((0.0, 0), |c| (c.modularity, c.count));
    Health {
        edges,
        density: if n < 2 {
            0.0
        } else {
            2.0 * edges as f64 / (n as f64 * (n as f64 - 1.0))
        },
        gini: g.strength_gini(),
        q,
        communities: count,
        orphans: adj.iter().filter(|l| l.is_empty()).count() as f64 / n.max(1) as f64,
    }
}

fn health_json(h: &Health) -> Value {
    json!({
        "strong_edges": h.edges,
        "density": r6(h.density),
        "gini": r6(h.gini),
        "modularity": r6(h.q),
        "communities": h.communities,
        "orphans": r6(h.orphans),
    })
}

/// A named configuration: which mechanisms are on, and whether suggestions
/// are auto-accepted (the three best of each cycle, no owner model).
struct Variant {
    name: String,
    on: Vec<&'static str>,
    accept_suggestions: bool,
}

fn enable(c: &mut GrowthConfig, m: &str, seed: u64) {
    match m {
        "reinforce" => {
            c.reinforce.enabled = true;
            c.reinforce.seed = seed;
        }
        "scaling" => c.scaling.enabled = true,
        "forget" => {
            c.forget.enabled = true;
            c.forget.seed = seed;
        }
        "place" => c.place.enabled = true,
        "living" => {
            c.living.enabled = true;
            c.living.seed = seed;
        }
        "restructure" => {
            c.restructure.enabled = true;
            c.restructure.seed = seed;
        }
        "suggest" => c.suggest.enabled = true,
        "homeostasis" => c.homeostasis.enabled = true,
        "mature" => {
            c.mature.enabled = true;
            c.mature.seed = seed;
        }
        _ => {}
    }
}

const MECHS: [&str; 9] = [
    "reinforce",
    "scaling",
    "forget",
    "place",
    "living",
    "restructure",
    "suggest",
    "homeostasis",
    "mature",
];

fn variants() -> Vec<Variant> {
    let v = |name: &str, on: &[&'static str], acc: bool| Variant {
        name: name.to_string(),
        on: on.to_vec(),
        accept_suggestions: acc,
    };
    let mut out = vec![v("baseline (all off)", &[], false)];
    for m in MECHS {
        out.push(v(m, &[m], false));
    }
    out.push(v("living+place", &["living", "place"], false));
    out.push(v("living+mature", &["living", "mature"], false));
    out.push(v("living+restructure", &["living", "restructure"], false));
    out.push(v("suggest, auto-accept top 3/cycle", &["suggest"], true));
    out.push(v("all on", &MECHS, false));
    out
}

struct Run {
    g: WeightedGraph,
    suggested: BTreeSet<Pair>,
}

fn run_variant(
    var: &Variant,
    seed: u64,
    train: &WeightedGraph,
    layers: &[u8],
    cycles: &[Vec<Vec<usize>>],
) -> Run {
    let mut cfg = GrowthConfig {
        seed,
        ..Default::default()
    };
    for m in &var.on {
        enable(&mut cfg, m, seed);
    }
    let mut e = Engine::new(cfg, train.clone(), layers.to_vec());
    let mut suggested = BTreeSet::new();
    for (i, sessions) in cycles.iter().enumerate() {
        let r = e.cycle(sessions, &[], (i + 1) as f64);
        for s in &r.proposals.links {
            suggested.insert(s.pair);
        }
        if var.accept_suggestions {
            for s in r.proposals.links.iter().take(3) {
                e.accept_link(s.pair.0, s.pair.1);
            }
        }
    }
    Run { g: e.g, suggested }
}

pub fn run(
    root: &str,
    out_json: Option<&str>,
    out_md: Option<&str>,
    p: &Params,
) -> Result<(), String> {
    let v: Vault =
        vault::load(Path::new(root)).map_err(|e| format!("no se pudo leer {root}: {e}"))?;
    let (titles, g) = cortex_graph::vault_graph(&v);
    let n = titles.len();
    if n < 10 {
        return Err(format!("la bóveda {root} tiene muy pocas notas ({n})"));
    }
    let mut edges = Vec::new();
    for u in 0..n {
        for &t in cortex_graph::Graph::neighbors(&g, cortex_core::NodeId(u as u32)) {
            let w = t.0 as usize;
            if u != w {
                edges.push(pair(u, w));
            }
        }
    }
    edges.sort_unstable();
    edges.dedup();

    // hold out a seeded fraction of edges, never orphaning an endpoint
    let mut rng = Rng::new(p.seed ^ 0x0b3c_a11e);
    let mut order = edges.clone();
    rng.shuffle(&mut order);
    let mut deg = vec![0usize; n];
    for &(a, b) in &edges {
        deg[a] += 1;
        deg[b] += 1;
    }
    let want = (edges.len() as f64 * p.holdout).round() as usize;
    let mut test: BTreeSet<Pair> = BTreeSet::new();
    for &(a, b) in &order {
        if test.len() >= want {
            break;
        }
        if deg[a] > 1 && deg[b] > 1 {
            deg[a] -= 1;
            deg[b] -= 1;
            test.insert((a, b));
        }
    }
    let mut train = WeightedGraph::new(n);
    let mut train_nbrs: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
    for &(a, b) in &edges {
        if !test.contains(&(a, b)) {
            train.set_weight(a, b, 1.0);
            train_nbrs[a].insert(b);
            train_nbrs[b].insert(a);
        }
    }
    let mut lost: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(a, b) in &test {
        lost[a].push(b);
        lost[b].push(a);
    }

    // lexical index over title + aliases + summary
    let notes: Vec<&vault::VaultNote> = v.notes.values().collect();
    let texts: Vec<String> = notes
        .iter()
        .map(|nt| format!("{} {} {}", nt.title, nt.aliases().join(" "), nt.summary()))
        .collect();
    let lex = Lex::build(&texts);

    let mut queries = Vec::new();
    for a in 0..n {
        if lost[a].is_empty() {
            continue;
        }
        lost[a].sort_unstable();
        let mut excluded = train_nbrs[a].clone();
        excluded.insert(a);
        for (kind, text) in [
            ("title", notes[a].title.clone()),
            ("summary", notes[a].summary()),
        ] {
            if tokens(&text).is_empty() {
                continue;
            }
            let qv = lex.vec_of(&text);
            let ls = lex.score(&qv);
            let mut idx: Vec<usize> = (0..n).collect();
            idx.sort_by(|&x, &y| ls[y].total_cmp(&ls[x]).then(x.cmp(&y)));
            let seeds: Vec<usize> = idx.into_iter().take(3).filter(|&u| ls[u] > 0.0).collect();
            if seeds.is_empty() {
                continue;
            }
            queries.push(Query {
                kind,
                relevant: lost[a].clone(),
                excluded: excluded.clone(),
                lex: ls,
                seeds,
            });
        }
    }
    if queries.is_empty() {
        return Err("sin consultas: la bóveda no tiene enlaces que retener".into());
    }

    // synthetic sessions: random walks over the training graph only
    let tadj = train.adj(0.0);
    let mut wr = Rng::new(p.seed ^ 0x5e55_1015);
    let cycles: Vec<Vec<Vec<usize>>> = (0..p.cycles)
        .map(|_| {
            (0..p.sessions)
                .map(|_| {
                    let mut u = wr.below(n);
                    let mut s = vec![u];
                    for _ in 1..p.reads {
                        if tadj[u].is_empty() {
                            break;
                        }
                        u = tadj[u][wr.below(tadj[u].len())];
                        s.push(u);
                    }
                    s
                })
                .collect()
        })
        .collect();
    let layers: Vec<u8> = notes
        .iter()
        .map(|nt| nt.layer().map_or(3, |l| l.clamp(1, 3) as u8))
        .collect();

    // full graph for context
    let mut full = WeightedGraph::new(n);
    for &(a, b) in &edges {
        full.set_weight(a, b, 1.0);
    }

    let kinds = ["title", "summary"];
    let idx_of = |k: &str| -> Vec<usize> {
        queries
            .iter()
            .enumerate()
            .filter(|(_, q)| q.kind == k)
            .map(|(i, _)| i)
            .collect()
    };
    let by_kind: Vec<(&str, Vec<usize>)> = kinds.iter().map(|k| (*k, idx_of(k))).collect();

    // rows: (name, on, evaluation, health, suggestion stats)
    struct Row {
        name: String,
        on: Vec<&'static str>,
        eval: Evaluation,
        health: Health,
        suggested: Option<(usize, usize)>,
    }
    let lexical = evaluate(&queries, None, p.lambda, p.seed);
    let stat = evaluate(&queries, Some(&train), p.lambda, p.seed);
    let mut rows: Vec<Row> = vec![
        Row {
            name: "lexical only (no graph)".into(),
            on: vec![],
            eval: lexical,
            health: health_of(&train, p.seed),
            suggested: None,
        },
        Row {
            name: "static train graph (no growth cycles)".into(),
            on: vec![],
            eval: stat,
            health: health_of(&train, p.seed),
            suggested: None,
        },
    ];
    for var in variants() {
        let r = run_variant(&var, p.seed, &train, &layers, &cycles);
        let hits = r.suggested.iter().filter(|x| test.contains(x)).count();
        let sug = (var.on.contains(&"suggest")).then_some((r.suggested.len(), hits));
        rows.push(Row {
            name: var.name.clone(),
            on: var.on.clone(),
            eval: evaluate(&queries, Some(&r.g), p.lambda, p.seed),
            health: health_of(&r.g, p.seed),
            suggested: sug,
        });
    }
    let base_i = rows
        .iter()
        .position(|r| r.name.starts_with("baseline"))
        .unwrap_or(0);

    // JSON
    let mut jrows = Vec::new();
    for r in &rows {
        let cols = metric_cols(&r.eval);
        let bcols = metric_cols(&rows[base_i].eval);
        let mut jk = Map::new();
        for (k, ix) in &by_kind {
            let mut m = Map::new();
            for (mi, name) in METRIC_NAMES.iter().enumerate() {
                let a: Vec<f64> = ix.iter().map(|&i| cols[mi][i]).collect();
                let b: Vec<f64> = ix.iter().map(|&i| bcols[mi][i]).collect();
                let (d, h) = paired(&a, &b);
                m.insert(
                    (*name).to_string(),
                    json!({"value": r6(mean(a.iter().copied())), "delta_vs_baseline": r6(d), "ci95": r6(h)}),
                );
            }
            jk.insert((*k).to_string(), Value::Object(m));
        }
        let mut row = json!({
            "name": r.name,
            "mechanisms_on": r.on,
            "queries": Value::Object(jk),
            "health": health_json(&r.health),
        });
        if let Some((s, h)) = r.suggested {
            let non_train = (n * (n - 1) / 2).saturating_sub(edges.len() - test.len());
            row["suggestions"] = json!({
                "distinct_pairs": s,
                "held_out_hits": h,
                "precision": r6(if s == 0 { 0.0 } else { h as f64 / s as f64 }),
                "chance_precision": r6(test.len() as f64 / non_train.max(1) as f64),
            });
        }
        jrows.push(row);
    }
    let result = json!({
        "benchmark": "cortex bench-recall",
        "vault": {"notes": n, "links": edges.len(), "held_out": test.len(), "train_links": edges.len() - test.len(),
                   "queries": {"title": by_kind[0].1.len(), "summary": by_kind[1].1.len()}},
        "params": {"seed": p.seed, "holdout": p.holdout, "cycles": p.cycles, "sessions_per_cycle": p.sessions,
                    "reads_per_session": p.reads, "lambda": p.lambda, "edge_floor": FLOOR, "ks": KS},
        "graph_health_reference": {"full": health_json(&health_of(&full, p.seed)), "train": health_json(&health_of(&train, p.seed))},
        "configs": jrows,
    });
    let text = serde_json::to_string_pretty(&result).map_err(|e| e.to_string())? + "\n";
    match out_json {
        Some(path) => std::fs::write(path, &text).map_err(|e| format!("{path}: {e}"))?,
        None => print!("{text}"),
    }
    let md = markdown(&result);
    if let Some(path) = out_md {
        std::fs::write(path, md).map_err(|e| format!("{path}: {e}"))?;
    } else if out_json.is_some() {
        print!("{md}");
    }
    Ok(())
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

fn markdown(r: &Value) -> String {
    let mut s = String::new();
    let vlt = &r["vault"];
    s.push_str(&format!(
        "{} notes, {} links, {} held out, {} title queries, {} summary queries; seed {}.\n\n",
        vlt["notes"],
        vlt["links"],
        vlt["held_out"],
        vlt["queries"]["title"],
        vlt["queries"]["summary"],
        r["params"]["seed"]
    ));
    for kind in ["title", "summary"] {
        s.push_str(&format!(
            "### Retrieval, `{kind}` queries (delta vs baseline, +/- 95% CI of the paired difference)\n\n| config | MRR | d | R@5 | R@10 | d R@10 | R@20 |\n|---|---|---|---|---|---|---|\n"
        ));
        for c in r["configs"].as_array().into_iter().flatten() {
            let q = &c["queries"][kind];
            let cell = |m: &str| f(&q[m]["value"]);
            let d = |m: &str| {
                format!(
                    "{:+.4} ±{:.4}",
                    f(&q[m]["delta_vs_baseline"]),
                    f(&q[m]["ci95"])
                )
            };
            s.push_str(&format!(
                "| {} | {:.4} | {} | {:.4} | {:.4} | {} | {:.4} |\n",
                c["name"].as_str().unwrap_or(""),
                cell("mrr"),
                d("mrr"),
                cell("recall@5"),
                cell("recall@10"),
                d("recall@10"),
                cell("recall@20"),
            ));
        }
        s.push('\n');
    }
    s.push_str("### Graph health after the same session stream (strong edges, weight >= 0.5)\n\n| config | strong edges | density | Gini | modularity Q | communities | orphans |\n|---|---|---|---|---|---|---|\n");
    let hrow = |name: &str, h: &Value| {
        format!(
            "| {} | {} | {:.5} | {:.4} | {:.4} | {} | {:.4} |\n",
            name,
            h["strong_edges"],
            f(&h["density"]),
            f(&h["gini"]),
            f(&h["modularity"]),
            h["communities"],
            f(&h["orphans"])
        )
    };
    s.push_str(&hrow(
        "(reference) full vault graph",
        &r["graph_health_reference"]["full"],
    ));
    s.push_str(&hrow(
        "(reference) train graph",
        &r["graph_health_reference"]["train"],
    ));
    for c in r["configs"].as_array().into_iter().flatten().skip(2) {
        s.push_str(&hrow(c["name"].as_str().unwrap_or(""), &c["health"]));
    }
    s.push_str("\n### Link suggestions against held-out links\n\n| config | distinct pairs proposed | held-out hits | precision | chance |\n|---|---|---|---|---|\n");
    for c in r["configs"].as_array().into_iter().flatten() {
        if let Some(x) = c.get("suggestions") {
            s.push_str(&format!(
                "| {} | {} | {} | {:.4} | {:.5} |\n",
                c["name"].as_str().unwrap_or(""),
                x["distinct_pairs"],
                x["held_out_hits"],
                f(&x["precision"]),
                f(&x["chance_precision"])
            ));
        }
    }
    s
}

pub fn cli(args: &[String], usage: &str) -> Result<(), String> {
    let mut p = Params::default();
    let (mut root, mut json_out, mut md_out) = (None, None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| {
            it.next()
                .cloned()
                .ok_or(format!("falta el valor de {name}"))
        };
        let num = |name: &str, v: String| {
            v.parse::<usize>()
                .map_err(|_| format!("{name} no es un entero"))
        };
        match a.as_str() {
            "--seed" => {
                p.seed = val("--seed")?
                    .parse()
                    .map_err(|_| "--seed no es un entero".to_string())?
            }
            "--holdout" => {
                p.holdout = val("--holdout")?
                    .parse()
                    .map_err(|_| "--holdout no es un número".to_string())?;
                if !(0.0..0.9).contains(&p.holdout) || p.holdout == 0.0 {
                    return Err("--holdout: entre 0 y 0.9".into());
                }
            }
            "--cycles" => p.cycles = num("--cycles", val("--cycles")?)?,
            "--sessions" => p.sessions = num("--sessions", val("--sessions")?)?,
            "--reads" => p.reads = num("--reads", val("--reads")?)?,
            "--lambda" => {
                p.lambda = val("--lambda")?
                    .parse()
                    .map_err(|_| "--lambda no es un número".to_string())?
            }
            "--json" => json_out = Some(val("--json")?),
            "--md" => md_out = Some(val("--md")?),
            o if o.starts_with("--") => return Err(format!("argumento desconocido: {o}\n{usage}")),
            _ => root = Some(a.clone()),
        }
    }
    let root = root.ok_or(usage.to_string())?;
    run(&root, json_out.as_deref(), md_out.as_deref(), &p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tie_break_is_a_pure_function_of_its_inputs() {
        assert_eq!(splitmix(7), splitmix(7));
        assert_ne!(splitmix(7), splitmix(8));
    }

    #[test]
    fn paired_difference_of_equal_series_is_zero() {
        let a = [0.1, 0.5, 0.9];
        assert_eq!(paired(&a, &a), (0.0, 0.0));
    }

    #[test]
    fn ppr_mass_stays_near_one_and_favours_seed_neighbours() {
        let nb = vec![
            vec![(1, 1.0)],
            vec![(0, 1.0), (2, 1.0)],
            vec![(1, 1.0), (3, 1.0)],
            vec![(2, 1.0)],
        ];
        let tot: Vec<f64> = nb.iter().map(|l| l.iter().map(|x| x.1).sum()).collect();
        let p = wppr(&nb, &tot, &[0]);
        assert!((p.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        assert!(p[1] > p[3]);
    }
}
