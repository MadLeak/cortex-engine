//! CRS-13: vault + CSR graph + BM25 postings as one snapshot file, rkyv 0.8 (mmap, zero-copy) vs bincode 2 (serde).
//!   spike-snapshot build <vault> <outdir>                    writes snap.rkyv and snap.bincode
//!   spike-snapshot load <rkyv-checked|rkyv-unchecked|bincode> <outdir>
//!   spike-snapshot rebuild <vault>                           the baseline a snapshot replaces (scan + parse + index)
//!   spike-snapshot fingerprint <vault>                       cost of the two invalidation candidates
use cortex_core::vault::{self, Vault};
use cortex_core::{norm, term_list};
use cortex_graph::Csr;
use cortex_core::NodeId;
use cortex_index::{bm25, bm25_term};
use rkyv::rancor::Error as RkErr;
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

const NONE: u32 = u32::MAX;

/// Struct-of-arrays: no per-note allocation, so the archived form is a handful of flat vectors.
#[derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize, serde::Serialize, serde::Deserialize)]
struct Snap {
    format: u32,
    fingerprint: u64,
    keys: Vec<String>, // sorted; NodeId = position
    titles: Vec<String>,
    rels: Vec<String>,
    summaries: Vec<String>,
    bodies: Vec<String>,
    status: Vec<String>,
    layers: Vec<i8>,
    tokens: Vec<u32>,
    ups: Vec<u32>,
    csr_offsets: Vec<u32>,
    csr_targets: Vec<u32>,
    terms: Vec<String>, // sorted; term id = position
    post_off: Vec<u32>, // len = terms + 1
    post_doc: Vec<u32>,
    post_tf: Vec<f64>,
    doc_len: Vec<f64>,
    avg: f64,
}

fn build_snap(v: &Vault, fingerprint: u64) -> Snap {
    let keys: Vec<&String> = v.notes.keys().collect();
    let idx: HashMap<&str, u32> = keys.iter().enumerate().map(|(i, k)| (k.as_str(), i as u32)).collect();
    let mut edges = vec![];
    for (i, n) in v.notes.values().enumerate() {
        for t in &n.body.links {
            if let Some(&j) = idx.get(norm(t).as_str()) {
                edges.push((NodeId(i as u32), NodeId(j)));
            }
        }
    }
    let csr = Csr::from_edges(keys.len(), &edges);
    let ix = bm25::build(v, &bm25::own_bodies(v), &bm25::Questions::new());
    let terms: Vec<String> = ix.df.keys().cloned().collect();
    let tid: HashMap<&str, usize> = terms.iter().enumerate().map(|(i, t)| (t.as_str(), i)).collect();
    let mut lists: Vec<Vec<(u32, f64)>> = vec![vec![]; terms.len()];
    let mut doc_len = vec![];
    for (d, (_, st)) in ix.docs.iter().enumerate() {
        doc_len.push(st.len);
        for (t, tf) in &st.tf {
            lists[tid[t.as_str()]].push((d as u32, *tf));
        }
    }
    let (mut post_off, mut post_doc, mut post_tf) = (vec![0u32], vec![], vec![]);
    for l in &lists {
        for (d, tf) in l {
            post_doc.push(*d);
            post_tf.push(*tf);
        }
        post_off.push(post_doc.len() as u32);
    }
    let notes: Vec<_> = v.notes.values().collect();
    Snap {
        format: 1,
        fingerprint,
        keys: keys.iter().map(|k| k.to_string()).collect(),
        titles: notes.iter().map(|n| n.title.clone()).collect(),
        rels: notes.iter().map(|n| n.rel.clone()).collect(),
        summaries: notes.iter().map(|n| n.summary()).collect(),
        bodies: notes.iter().map(|n| n.text.clone()).collect(),
        status: notes.iter().map(|n| n.status()).collect(),
        layers: notes.iter().map(|n| n.layer().map_or(-1, |l| l as i8)).collect(),
        tokens: notes.iter().map(|n| n.tokens as u32).collect(),
        ups: notes
            .iter()
            .map(|n| n.up().and_then(|u| idx.get(norm(&u).as_str()).copied()).unwrap_or(NONE))
            .collect(),
        csr_offsets: csr.offsets.clone(),
        csr_targets: csr.targets.iter().map(|n| n.0).collect(),
        terms,
        post_off,
        post_doc,
        post_tf,
        doc_len,
        avg: ix.avg,
    }
}

/// What a query needs from a snapshot, implemented for the owned and the archived form.
trait View {
    fn n_docs(&self) -> usize;
    fn find_term(&self, t: &str) -> Option<usize>;
    fn post_range(&self, t: usize) -> (usize, usize);
    fn post(&self, i: usize) -> (u32, f64);
    fn doc_len(&self, d: u32) -> f64;
    fn avg(&self) -> f64;
    fn title(&self, d: u32) -> String;
    fn degree(&self, d: u32) -> usize;
}

impl View for Snap {
    fn n_docs(&self) -> usize { self.keys.len() }
    fn find_term(&self, t: &str) -> Option<usize> { self.terms.binary_search_by(|x| x.as_str().cmp(t)).ok() }
    fn post_range(&self, t: usize) -> (usize, usize) { (self.post_off[t] as usize, self.post_off[t + 1] as usize) }
    fn post(&self, i: usize) -> (u32, f64) { (self.post_doc[i], self.post_tf[i]) }
    fn doc_len(&self, d: u32) -> f64 { self.doc_len[d as usize] }
    fn avg(&self) -> f64 { self.avg }
    fn title(&self, d: u32) -> String { self.titles[d as usize].clone() }
    fn degree(&self, d: u32) -> usize { (self.csr_offsets[d as usize + 1] - self.csr_offsets[d as usize]) as usize }
}

impl View for ArchivedSnap {
    fn n_docs(&self) -> usize { self.keys.len() }
    fn find_term(&self, t: &str) -> Option<usize> { self.terms.binary_search_by(|x| x.as_str().cmp(t)).ok() }
    fn post_range(&self, t: usize) -> (usize, usize) { (self.post_off[t].to_native() as usize, self.post_off[t + 1].to_native() as usize) }
    fn post(&self, i: usize) -> (u32, f64) { (self.post_doc[i].to_native(), self.post_tf[i].to_native()) }
    fn doc_len(&self, d: u32) -> f64 { self.doc_len[d as usize].to_native() }
    fn avg(&self) -> f64 { self.avg.to_native() }
    fn title(&self, d: u32) -> String { self.titles[d as usize].as_str().to_string() }
    fn degree(&self, d: u32) -> usize { (self.csr_offsets[d as usize + 1].to_native() - self.csr_offsets[d as usize].to_native()) as usize }
}

/// One BM25 lookup: best note for a query, plus its out-degree in the CSR graph.
fn lookup<V: View>(v: &V, q: &str) -> (String, f64, usize) {
    let mut acc: HashMap<u32, f64> = HashMap::new();
    let mut seen = std::collections::BTreeSet::new();
    for t in term_list(q) {
        if !seen.insert(t.clone()) { continue; }
        if let Some(ti) = v.find_term(&t) {
            let (a, b) = v.post_range(ti);
            for i in a..b {
                let (d, tf) = v.post(i);
                *acc.entry(d).or_insert(0.0) += bm25_term(tf, (b - a) as f64, v.n_docs() as f64, v.doc_len(d), v.avg());
            }
        }
    }
    let (d, s) = acc.into_iter().fold((0u32, f64::MIN), |m, x| if x.1 > m.1 || (x.1 == m.1 && x.0 < m.0) { x } else { m });
    (v.title(d), s, v.degree(d))
}

const Q: &str = "term12 term99 garden";

fn rss_mb() -> f64 { memory_stats::memory_stats().map(|m| m.physical_mem as f64 / 1e6).unwrap_or(f64::NAN) }

/// One directory walk: (relative path, size, mtime) from `DirEntry::metadata`, which on Windows comes free with
/// the listing (no extra stat per file) and on Linux costs one statx.
fn walk(root: &Path) -> Vec<(std::path::PathBuf, u64, std::time::SystemTime)> {
    let mut out = vec![];
    let mut st = vec![root.to_path_buf()];
    while let Some(d) = st.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let ft = e.file_type().unwrap();
            if ft.is_dir() {
                st.push(e.path());
            } else if e.file_name().to_string_lossy().ends_with(".md") {
                let m = e.metadata().unwrap();
                out.push((e.path(), m.len(), m.modified().unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// Invalidation candidate A: path + size + mtime of every .md.
fn fp_stat(root: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (p, len, mt) in walk(root) {
        (p.strip_prefix(root).unwrap().to_string_lossy().into_owned(), len, mt).hash(&mut h);
    }
    h.finish()
}

/// Invalidation candidate B: blake3 over every file's path and bytes.
fn fp_content(root: &Path) -> u64 {
    let mut h = blake3::Hasher::new();
    for (p, _, _) in walk(root) {
        h.update(p.strip_prefix(root).unwrap().to_string_lossy().as_bytes());
        h.update(&std::fs::read(&p).unwrap());
    }
    u64::from_le_bytes(h.finalize().as_bytes()[..8].try_into().unwrap())
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let t0 = Instant::now();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    match a[1].as_str() {
        "build" => {
            let (root, out) = (Path::new(&a[2]), Path::new(&a[3]));
            std::fs::create_dir_all(out).unwrap();
            let v = vault::load(root).unwrap();
            let snap = build_snap(&v, fp_stat(root));
            let t = Instant::now();
            let r = rkyv::to_bytes::<RkErr>(&snap).unwrap();
            std::fs::write(out.join("snap.rkyv"), &r).unwrap();
            println!("rkyv serialize {:.1}ms size={} bytes", ms(t), r.len());
            let t = Instant::now();
            let b = bincode::serde::encode_to_vec(&snap, bincode::config::standard()).unwrap();
            std::fs::write(out.join("snap.bincode"), &b).unwrap();
            println!("bincode serialize {:.1}ms size={} bytes", ms(t), b.len());
            let text: usize = v.notes.values().map(|n| n.text.len()).sum();
            println!("notes={} body_text_bytes={} terms={} postings={} edges={}", snap.keys.len(), text, snap.terms.len(), snap.post_doc.len(), snap.csr_targets.len());
        }
        "load" => {
            let dir = Path::new(&a[3]);
            let (top, open_ms, total);
            match a[2].as_str() {
                m @ ("rkyv-checked" | "rkyv-unchecked") => {
                    let f = std::fs::File::open(dir.join("snap.rkyv")).unwrap();
                    let map = unsafe { memmap2::Mmap::map(&f).unwrap() };
                    let s: &ArchivedSnap = if m == "rkyv-checked" {
                        rkyv::access::<ArchivedSnap, RkErr>(&map).unwrap()
                    } else {
                        unsafe { rkyv::access_unchecked::<ArchivedSnap>(&map) }
                    };
                    open_ms = ms(t0);
                    top = lookup(s, Q);
                    total = ms(t0);
                }
                "bincode" => {
                    let bytes = std::fs::read(dir.join("snap.bincode")).unwrap();
                    let (s, _): (Snap, usize) = bincode::serde::decode_from_slice(&bytes, bincode::config::standard()).unwrap();
                    open_ms = ms(t0);
                    top = lookup(&s, Q);
                    total = ms(t0);
                }
                _ => panic!("mode"),
            }
            println!("{} open={:.2}ms first_lookup_total={:.2}ms rss={:.1}MB top={:?}", a[2], open_ms, total, rss_mb(), top);
            if std::env::var("HOLD").is_ok() {
                std::thread::sleep(std::time::Duration::from_millis(3000)); // lets an outside sampler read the working set
            }
        }
        "rebuild" => {
            let v = vault::load(Path::new(&a[2])).unwrap();
            let s = build_snap(&v, 0);
            let open_ms = ms(t0);
            let top = lookup(&s, Q);
            println!("rebuild open={:.2}ms first_lookup_total={:.2}ms rss={:.1}MB top={:?}", open_ms, ms(t0), rss_mb(), top);
        }
        "fingerprint" => {
            let root = Path::new(&a[2]);
            let _ = fp_stat(root);
            let t = Instant::now(); let w = walk(root).len(); println!("walk only ({w} files) {:.1}ms", ms(t));
            let t = Instant::now(); let x = fp_stat(root); println!("stat fingerprint (path+size+mtime) {:.1}ms ({x:x})", ms(t));
            let t = Instant::now(); let y = fp_content(root); println!("content (blake3 of every file) fingerprint {:.1}ms ({y:x})", ms(t));
        }
        _ => panic!("mode"),
    }
}
