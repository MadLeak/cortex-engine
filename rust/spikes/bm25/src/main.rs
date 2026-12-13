//! CRS-12: own BM25F (cortex_index) vs tantivy 0.27 on a synthetic vault.
//! Usage: spike-bm25 <vault_dir> perf <own|tv-ours|tv-default>   (one engine per process, so RSS is honest)
//!        spike-bm25 <vault_dir> overlap                          (top-10 overlap of each tantivy variant vs the Rust scorer)
use cortex_core::note::own_text;
use cortex_core::term_list;
use cortex_core::vault::{self, Vault, VaultNote};
use cortex_index::bm25;
use cortex_index::score::Scorer;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;
use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, BoostQuery, Occur, Query, QueryParser, TermQuery};
use tantivy::schema::{
    Field, IndexRecordOption, Schema, TantivyDocument, TextFieldIndexing, TextOptions, Value, STORED, STRING,
};
use tantivy::tokenizer::WhitespaceTokenizer;
use tantivy::{doc, Index, IndexReader, Term};

const FIELDS: [(&str, f32); 6] = [
    ("title", 6.0),
    ("aliases", 4.0),
    ("summary", 3.0),
    ("tags", 0.5),
    ("body", 0.25),
    ("keywords", 0.25),
];

fn rss_mb() -> f64 {
    memory_stats::memory_stats().map(|m| m.physical_mem as f64 / 1e6).unwrap_or(f64::NAN)
}

fn pct(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() as f64 - 1.0) * p).round() as usize]
}

fn list(n: &VaultNote, k: &str) -> String {
    use cortex_core::note::Fm;
    match n.fm.get(k) {
        Some(Fm::List(l)) => l
            .iter()
            .map(|x| match x {
                Fm::Str(s) => s.clone(),
                Fm::Int(i) => i.to_string(),
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Some(Fm::Str(s)) => s.clone(),
        _ => String::new(),
    }
}

/// The same raw text per field that bm25::field_text feeds to term_list.
fn field_text(n: &VaultNote, f: &str) -> String {
    match f {
        "title" => n.title.clone(),
        "aliases" => n.aliases().join(" "),
        "summary" => n.summary(),
        "tags" => list(n, "tags"),
        "keywords" => list(n, "verify_keywords"),
        _ => own_text(&n.text),
    }
}

struct Tv {
    index: Index,
    reader: IndexReader,
    key: Field,
    fields: Vec<(Field, f32)>,
    ours: bool,
}

fn schema(ours: bool) -> (Schema, Field, Vec<(Field, f32)>) {
    let mut sb = Schema::builder();
    let key = sb.add_text_field("key", STRING | STORED);
    let tok = if ours { "ws" } else { "en_stem" };
    let opts = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default().set_tokenizer(tok).set_index_option(IndexRecordOption::WithFreqs),
    );
    let fields = FIELDS.iter().map(|(n, b)| (sb.add_text_field(n, opts.clone()), *b)).collect();
    (sb.build(), key, fields)
}

fn tv_build(v: &Vault, ours: bool, dir: Option<&Path>) -> Tv {
    let (schema, key, fields) = schema(ours);
    let index = match dir {
        Some(d) => Index::create_in_dir(d, schema).unwrap(),
        None => Index::create_in_ram(schema),
    };
    index.tokenizers().register("ws", WhitespaceTokenizer::default());
    let mut w = index.writer(100_000_000).unwrap();
    for (k, n) in &v.notes {
        let mut d = doc!(key => k.as_str());
        for ((name, _), (f, _)) in FIELDS.iter().zip(&fields) {
            let raw = field_text(n, name);
            // "ours": pre-analysed with cortex_core::term_list (norm + stopwords + Snowball stem), tantivy only splits on blanks
            let text = if ours { term_list(&raw).join(" ") } else { raw };
            d.add_text(*f, text);
        }
        w.add_document(d).unwrap();
    }
    w.commit().unwrap();
    let reader = index.reader().unwrap();
    Tv { index, reader, key, fields, ours }
}

impl Tv {
    fn query(&self, q: &str) -> Vec<String> {
        let s = self.reader.searcher();
        let query: Box<dyn Query> = if self.ours {
            let mut seen = std::collections::BTreeSet::new();
            let mut clauses: Vec<(Occur, Box<dyn Query>)> = vec![];
            for t in term_list(q) {
                if !seen.insert(t.clone()) {
                    continue;
                }
                for (f, b) in &self.fields {
                    let tq = TermQuery::new(Term::from_field_text(*f, &t), IndexRecordOption::WithFreqs);
                    clauses.push((Occur::Should, Box::new(BoostQuery::new(Box::new(tq), *b))));
                }
            }
            Box::new(BooleanQuery::new(clauses))
        } else {
            let mut qp = QueryParser::for_index(&self.index, self.fields.iter().map(|(f, _)| *f).collect());
            for (f, b) in &self.fields {
                qp.set_field_boost(*f, *b);
            }
            match qp.parse_query(q) {
                Ok(q) => q,
                Err(_) => return vec![],
            }
        };
        s.search(&*query, &TopDocs::with_limit(10).order_by_score())
            .unwrap()
            .into_iter()
            .map(|(_, a)| {
                let d: TantivyDocument = s.doc(a).unwrap();
                d.get_first(self.key).and_then(|x| x.as_str()).unwrap().to_string()
            })
            .collect()
    }
}

/// 200 deterministic queries: 1-3 words sampled from a random note's body, sometimes swapped for a common word.
fn queries(v: &Vault) -> Vec<String> {
    let mut x = 0x9E3779B97F4A7C15u64;
    let mut rnd = move |m: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % m as u64) as usize
    };
    let common = ["garden", "slug", "water", "soil", "seed", "network", "graph", "recall", "memory", "index"];
    let notes: Vec<&VaultNote> = v.notes.values().filter(|n| n.title != "MAP").collect();
    (0..200)
        .map(|_| {
            let n = notes[rnd(notes.len())];
            let words: Vec<&str> = n.text.split_whitespace().filter(|w| w.starts_with("term")).collect();
            let k = [1, 1, 2, 2, 3][rnd(5)];
            (0..k)
                .map(|_| {
                    if rnd(100) < 15 { common[rnd(common.len())].to_string() } else { words[rnd(words.len())].to_string() }
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

fn latency(name: &str, qs: &[String], mut f: impl FnMut(&str) -> usize) {
    for q in qs.iter().take(20) {
        f(q);
    }
    let mut us = vec![];
    let mut hits = 0;
    for q in qs {
        let t = Instant::now();
        hits += f(q);
        us.push(t.elapsed().as_secs_f64() * 1e6);
    }
    us.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "{name} queries={} p50={:.0}us p95={:.0}us max={:.0}us mean_hits_returned={:.1}",
        qs.len(), pct(&us, 0.5), pct(&us, 0.95), us[us.len() - 1], hits as f64 / qs.len() as f64
    );
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let root = Path::new(&a[1]);
    let t = Instant::now();
    let v = vault::load(root).unwrap();
    let load_ms = t.elapsed().as_secs_f64() * 1e3;
    let qs = queries(&v);
    if a.get(2).map(String::as_str) != Some("dump") {
        println!("vault notes={} load={:.0}ms rss_after_load={:.1}MB", v.notes.len(), load_ms, rss_mb());
    }
    let base = rss_mb();
    match a[2].as_str() {
        "perf" => match a[3].as_str() {
            "own" => {
                let mut times = vec![];
                let sc = Scorer::new(&v, root, "claude", 3);
                for _ in 0..3 {
                    let t = Instant::now();
                    drop(Scorer::new(&v, root, "claude", 3));
                    times.push(t.elapsed().as_secs_f64() * 1e3);
                }
                println!("own Scorer::new (index+postings+typo trigrams) build_ms min={:.0} runs={:?}", times.iter().cloned().fold(f64::MAX, f64::min), times.iter().map(|x| x.round()).collect::<Vec<_>>());
                println!("rss_delta_after_build={:.1}MB", rss_mb() - base);
                let w = BTreeMap::new();
                latency("own score() full stack", &qs, |q| sc.score(q, &w).len());
                println!("rss_delta_after_queries={:.1}MB", rss_mb() - base);
                let mut times = vec![];
                for _ in 0..3 {
                    let t = Instant::now();
                    let ix = bm25::build(&v, &bm25::own_bodies(&v), &bm25::Questions::new());
                    times.push(t.elapsed().as_secs_f64() * 1e3);
                    std::hint::black_box(ix);
                }
                println!("own bm25::build only (like-for-like with tantivy) build_ms min={:.0}", times.iter().cloned().fold(f64::MAX, f64::min));
            }
            e @ ("tv-ours" | "tv-default") => {
                let ours = e == "tv-ours";
                let mut times = vec![];
                let keep = tv_build(&v, ours, None);
                for _ in 0..3 {
                    let t = Instant::now();
                    drop(tv_build(&v, ours, None));
                    times.push(t.elapsed().as_secs_f64() * 1e3);
                }
                println!("{e} RAM build_ms min={:.0} runs={:?}", times.iter().cloned().fold(f64::MAX, f64::min), times.iter().map(|x| x.round()).collect::<Vec<_>>());
                println!("rss_delta_after_build={:.1}MB", rss_mb() - base);
                latency(e, &qs, |q| keep.query(q).len());
                println!("rss_delta_after_queries={:.1}MB", rss_mb() - base);
                let d = std::env::temp_dir().join(format!("spike-tv-{}-{}", std::process::id(), e));
                std::fs::create_dir_all(&d).unwrap();
                let t = Instant::now();
                drop(tv_build(&v, ours, Some(&d)));
                let size: u64 = std::fs::read_dir(&d).unwrap().flatten().map(|f| f.metadata().map(|m| m.len()).unwrap_or(0)).sum();
                println!("{e} on-disk build_ms={:.0} dir_size={:.2}MB", t.elapsed().as_secs_f64() * 1e3, size as f64 / 1e6);
                std::fs::remove_dir_all(&d).ok();
            }
            _ => panic!("engine"),
        },
        "overlap" => {
            let sc = Scorer::new(&v, root, "claude", 3);
            let w = BTreeMap::new();
            let own: Vec<Vec<String>> = qs.iter().map(|q| sc.score(q, &w).into_iter().take(10).map(|x| x.1).collect()).collect();
            for (name, ours) in [("tv-ours", true), ("tv-default", false)] {
                let tv = tv_build(&v, ours, None);
                let (mut ov, mut top1, mut same_order, mut ov3, mut map_in_own) = (0.0, 0, 0, 0.0, 0);
                for (q, o) in qs.iter().zip(&own) {
                    let t = tv.query(q);
                    map_in_own += o.iter().any(|k| k == "map") as usize;
                    let denom = o.len().max(1) as f64;
                    ov += o.iter().filter(|k| t.contains(k)).count() as f64 / denom;
                    let o3: Vec<_> = o.iter().take(3).collect();
                    ov3 += o3.iter().filter(|k| t.iter().take(3).any(|x| &x == *k)).count() as f64 / o3.len().max(1) as f64;
                    top1 += (o.first() == t.first()) as usize;
                    same_order += (o == &t) as usize;
                }
                let n = qs.len() as f64;
                println!("{name} vs own: overlap@10={:.3} overlap@3={:.3} top1_agree={:.3} identical_top10_order={:.3} (own top10 holds the lifted MAP in {:.0}% of queries)", ov / n, ov3 / n, top1 as f64 / n, same_order as f64 / n, 100.0 * map_in_own as f64 / n);
            }
            for q in qs.iter().take(3) {
                println!("e.g. {q:?}: own={:?}", sc.score(q, &w).into_iter().take(5).map(|x| x.1).collect::<Vec<_>>());
            }
        }
        "dump" => {
            let sc = Scorer::new(&v, root, "claude", 3);
            let w = BTreeMap::new();
            let out: Vec<serde_json::Value> = qs
                .iter()
                .map(|q| serde_json::json!({"q": q, "top": sc.score(q, &w).into_iter().take(10).map(|x| x.1).collect::<Vec<_>>()}))
                .collect();
            println!("{}", serde_json::to_string(&out).unwrap());
        }
        _ => panic!("mode"),
    }
}
