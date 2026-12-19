//! The plain input every view works from: titles, layers, states, weighted
//! undirected edges and a little usage. It can be built by hand (tests,
//! generators) or from a loaded vault.
use cortex_core::norm;
use cortex_core::note::Fm;
use cortex_core::vault::Vault;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Provisional,
    Seed,
    Consolidated,
    Obsolete,
    Unknown,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Provisional => "provisional",
            Status::Seed => "seed",
            Status::Consolidated => "consolidated",
            Status::Obsolete => "obsolete",
            Status::Unknown => "unknown",
        }
    }
    fn parse(s: &str) -> Status {
        match s.trim().to_lowercase().as_str() {
            "provisional" => Status::Provisional,
            "seed" => Status::Seed,
            "consolidated" => Status::Consolidated,
            "obsolete" => Status::Obsolete,
            _ => Status::Unknown,
        }
    }
}

/// Usage of one note, from `_brain/state/usage.jsonl`.
#[derive(Debug, Clone, Copy, Default)]
pub struct NodeUsage {
    /// Distinct sessions that touched the note.
    pub sessions: u32,
    /// Instant of the last event (seconds), if any.
    pub last_t: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct VizInput {
    pub titles: Vec<String>,
    /// Layer 1..5, 0 when unknown.
    pub layers: Vec<u8>,
    pub status: Vec<Status>,
    /// Undirected edges `(u, v, w)` with `u < v`, unique, `w > 0`.
    pub edges: Vec<(usize, usize, f64)>,
    /// Directed resolved links (from, to), one per [[link]] in a note body;
    /// self links and unresolved links are left out.
    pub links: Vec<(usize, usize)>,
    pub usage: Vec<NodeUsage>,
    /// Declared parent of each note (`up`), if it resolves.
    pub parents: Vec<Option<usize>>,
    /// Links that name another cortex (`[[Vault::Title]]`): `(node, vault, title)`.
    pub external: Vec<(usize, String, String)>,
}

impl VizInput {
    pub fn len(&self) -> usize {
        self.titles.len()
    }
    pub fn is_empty(&self) -> bool {
        self.titles.is_empty()
    }

    /// A graph with `n` anonymous seed notes and the given edges (weight 1,
    /// duplicates merged, self-loops dropped). For tests and generators.
    pub fn from_edges(n: usize, edges: &[(usize, usize)]) -> VizInput {
        let mut w: BTreeMap<(usize, usize), f64> = BTreeMap::new();
        for &(a, b) in edges {
            if a != b && a < n && b < n {
                *w.entry((a.min(b), a.max(b))).or_insert(0.0) += 1.0;
            }
        }
        VizInput {
            titles: (0..n).map(|i| format!("n{i}")).collect(),
            layers: vec![3; n],
            status: vec![Status::Seed; n],
            edges: w.into_iter().map(|((a, b), w)| (a, b, w)).collect(),
            links: Vec::new(),
            usage: vec![NodeUsage::default(); n],
            parents: vec![None; n],
            external: Vec::new(),
        }
    }

    /// Reads the note graph of a loaded vault. Nodes are the notes in key
    /// order. Every `[[link]]` adds 1 to the weight of the pair and a typed
    /// synapse adds 1 more; unresolved links are ignored.
    pub fn from_vault(root: &Path, v: &Vault) -> VizInput {
        let index: BTreeMap<&str, usize> = v
            .notes
            .keys()
            .enumerate()
            .map(|(i, k)| (k.as_str(), i))
            .collect();
        let n = index.len();
        let mut inp = VizInput {
            titles: v.notes.values().map(|x| x.title.clone()).collect(),
            layers: vec![0; n],
            status: vec![Status::Unknown; n],
            usage: vec![NodeUsage::default(); n],
            parents: vec![None; n],
            ..VizInput::default()
        };
        let mut w: BTreeMap<(usize, usize), f64> = BTreeMap::new();
        let mut links: Vec<(usize, usize)> = Vec::new();
        for (i, note) in v.notes.values().enumerate() {
            if let Some(l) = note.layer() {
                inp.layers[i] = l.clamp(0, 9) as u8;
            }
            if let Some(Fm::Str(s)) = note.fm.get("status") {
                inp.status[i] = Status::parse(s);
            }
            if let Some(Fm::Str(s)) = note.fm.get("up") {
                let t = s.trim().trim_start_matches("[[").trim_end_matches("]]");
                inp.parents[i] = index.get(norm(t).as_str()).copied().filter(|&j| j != i);
            }
            let mut add = |t: &str, extra: f64, directed: bool| {
                if let Some(&j) = index.get(norm(t).as_str()) {
                    if j != i {
                        *w.entry((i.min(j), i.max(j))).or_insert(0.0) += extra;
                        if directed {
                            links.push((i, j));
                        }
                    }
                }
            };
            for t in &note.body.links {
                if let Some((vault, title)) = t.split_once("::") {
                    inp.external
                        .push((i, vault.trim().to_string(), title.trim().to_string()));
                } else {
                    add(t, 1.0, true);
                }
            }
            for s in &note.body.synapses {
                if !s.target.contains("::") {
                    add(&s.target, 1.0, false);
                }
            }
        }
        inp.edges = w.into_iter().map(|((a, b), w)| (a, b, w)).collect();
        inp.links = links;
        let text = std::fs::read_to_string(root.join("_brain").join("state").join("usage.jsonl"))
            .unwrap_or_default();
        let mut sessions: Vec<BTreeSet<String>> = vec![BTreeSet::new(); n];
        for e in cortex_index::usage::parse_events(&text) {
            if let Some(&i) = index.get(norm(&e.k).as_str()) {
                if let Some(s) = e.s {
                    sessions[i].insert(s);
                }
                let u = &mut inp.usage[i];
                u.last_t = Some(u.last_t.map_or(e.t, |t| t.max(e.t)));
            }
        }
        for (u, s) in inp.usage.iter_mut().zip(&sessions) {
            u.sessions = s.len() as u32;
        }
        inp
    }
}
