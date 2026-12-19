//! El minero de ideas (`ideas`): conceptos y enlaces candidatos, por regla y sin modelo (puerto de `mine_ideas`,
//! `idea_note`, `proposed_ideas` y `cmd_ideas` de brain_core.py).
use super::pyjson;
use super::{be, pair, pyfloat, pyround, read_text, rx, sorted_by_key, Acc, MNote, MVault, R};
use cortex_core::{norm, stem_en, term_list, STOPWORDS};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

const IDEAS_CO_MIN: f64 = 1.0;
const HEBB_THRESHOLD: f64 = 2.9;
const IDEAS_SHARED: usize = 3;
const IDEAS_RARE_MAX: usize = 6;

#[derive(Debug, Clone)]
pub enum Idea {
    Concept {
        key: String,
        word: String,
        count: usize,
        members: Vec<String>,
        up: String,
    },
    Link {
        key: String,
        a: String,
        b: String,
        co: f64,
        shared: Vec<String>,
    },
}

impl Idea {
    fn key(&self) -> &str {
        match self {
            Idea::Concept { key, .. } | Idea::Link { key, .. } => key,
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Idea::Concept { .. } => "concept",
            Idea::Link { .. } => "link",
        }
    }
}

fn idea_surface(m: &MNote) -> String {
    format!("{} {} {}", m.n.title, m.aliases().join(" "), m.summary())
}

/// El mínimo de `max(items, key=(count, word))`: la forma escrita más usada, y entre iguales la mayor.
fn best_form(forms: &HashMap<String, usize>) -> String {
    forms
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(b.0)))
        .map(|(w, _)| w.clone())
        .unwrap_or_default()
}

pub fn mine_ideas(v: &MVault, min_count: i64) -> Vec<Idea> {
    static WORD: OnceLock<regex::Regex> = OnceLock::new();
    let mut nodes: Vec<&MNote> = sorted_by_key(v)
        .into_iter()
        .filter(|m| m.layer().is_some_and(|l| v.layer_set.contains(&l)) && m.status() != "obsolete")
        .collect();
    nodes.sort_by_key(|m| m.k());
    let mut covered: HashSet<String> = HashSet::new();
    let mut stems: indexmap::IndexMap<String, HashSet<String>> = indexmap::IndexMap::new();
    let mut surface: HashMap<String, HashMap<String, usize>> = HashMap::new();
    for m in &nodes {
        if matches!(m.role(), Some("domain" | "concept")) {
            covered.extend(term_list(&format!(
                "{} {}",
                m.n.title,
                m.aliases().join(" ")
            )));
        }
        let mut mine = HashSet::new();
        for w in rx(&WORD, r"[a-z0-9]+").find_iter(&norm(&idea_surface(m))) {
            let w = w.as_str();
            if STOPWORDS.binary_search(&w).is_ok() || w.len() <= 1 {
                continue;
            }
            let t = stem_en(w);
            mine.insert(t.clone());
            *surface
                .entry(t)
                .or_default()
                .entry(w.to_string())
                .or_insert(0) += 1;
        }
        stems.insert(m.key(), mine);
    }
    let mut df: HashMap<String, Vec<&MNote>> = HashMap::new();
    for m in &nodes {
        if matches!(m.role(), Some("concept" | "leaf")) {
            for t in &stems[&m.key()] {
                df.entry(t.clone()).or_default().push(m);
            }
        }
    }
    let mut out: Vec<Idea> = Vec::new();
    let mut seen_sets: HashSet<Vec<String>> = HashSet::new();
    let ceiling = (min_count.max(0) as usize).max(nodes.len() / 4);
    let mut items: Vec<(&String, &Vec<&MNote>)> = df.iter().collect();
    items.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(b.0)));
    for (t, members) in items {
        if t.chars().count() < 4
            || covered.contains(t)
            || !((min_count as i128) <= members.len() as i128 && members.len() <= ceiling)
        {
            continue;
        }
        let parents: HashSet<Option<String>> =
            members.iter().map(|m| m.up().map(|u| norm(&u))).collect();
        if parents.len() < 2 {
            continue;
        }
        let mut ids: Vec<String> = members.iter().map(|m| m.key()).collect();
        ids.sort();
        if !seen_sets.insert(ids) {
            continue;
        }
        let word = best_form(&surface[t]);
        let mut roots: HashMap<String, usize> = HashMap::new();
        for m in members {
            if let Some(top) = v.chain(m).last() {
                *roots.entry(top.n.title.clone()).or_insert(0) += 1;
            }
        }
        let up = roots
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(b.0)))
            .map(|(t, _)| t.clone())
            .unwrap_or_default();
        out.push(Idea::Concept {
            key: format!("concept:{t}"),
            word,
            count: members.len(),
            members: members.iter().map(|m| m.n.title.clone()).collect(),
            up,
        });
    }
    let acc = Acc::build(v);
    let keys = v.by_key();
    let mut connected: HashSet<(String, String)> = HashSet::new();
    for m in &v.net {
        if let Some(p) = m.up().and_then(|u| v.get(&norm(&u))) {
            connected.insert(pair(&m.key(), &p.key()));
        }
        for s in &m.n.body.synapses {
            if let Some(p) = v.get(&norm(&s.target)) {
                connected.insert(pair(&m.key(), &p.key()));
            }
        }
        for t in &m.n.body.links {
            if let Some(p) = v.get(&norm(t)) {
                connected.insert(pair(&m.key(), &p.key()));
            }
        }
    }
    let mut links: HashMap<(String, String), (f64, Vec<String>)> = HashMap::new();
    for ((a, b), val) in &acc.co {
        if IDEAS_CO_MIN <= *val
            && *val < HEBB_THRESHOLD
            && !connected.contains(&(a.clone(), b.clone()))
            && keys.contains_key(a)
            && keys.contains_key(b)
        {
            links.insert((a.clone(), b.clone()), (pyround(*val, 1), Vec::new()));
        }
    }
    let mut freq: HashMap<String, Vec<String>> = HashMap::new();
    for (k, mine) in &stems {
        for t in mine {
            freq.entry(t.clone()).or_default().push(k.clone());
        }
    }
    let mut shared: HashMap<(String, String), Vec<String>> = HashMap::new();
    for (t, ks) in &freq {
        if (2..=IDEAS_RARE_MAX).contains(&ks.len()) && t.chars().count() >= 4 {
            for i in 0..ks.len() {
                for j in i + 1..ks.len() {
                    shared
                        .entry(pair(&ks[i], &ks[j]))
                        .or_default()
                        .push(t.clone());
                }
            }
        }
    }
    for (pr, mut ts) in shared {
        if ts.len() >= IDEAS_SHARED && !connected.contains(&pr) {
            ts.sort();
            links.entry(pr).or_insert((0.0, Vec::new())).1 = ts;
        }
    }
    let mut ordered: Vec<_> = links.into_iter().collect();
    ordered.sort_by(|x, y| {
        y.1 .0
            .partial_cmp(&x.1 .0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| y.1 .1.len().cmp(&x.1 .1.len()))
            .then_with(|| x.0.cmp(&y.0))
    });
    for ((a, b), (co, shared)) in ordered {
        out.push(Idea::Link {
            key: format!("link:{a}:{b}"),
            a: keys[&a].n.title.clone(),
            b: keys[&b].n.title.clone(),
            co,
            shared: shared
                .iter()
                .map(|t| match surface.get(t) {
                    Some(f) => best_form(f),
                    None => t.clone(),
                })
                .collect(),
        });
    }
    out
}

/// `idea_note`: nombre de archivo y texto de una idea para el curador.
pub fn idea_note(it: &Idea) -> (String, String) {
    static BAD: OnceLock<regex::Regex> = OnceLock::new();
    let (title, why) = match it {
        Idea::Concept {
            word,
            count,
            members,
            up,
            ..
        } => {
            let mut why = vec![
                format!("The word \"{word}\" recurs in {count} nodes under different parents, and no domain or concept is named for it."),
                String::new(),
                "## Nodes that carry it".to_string(),
            ];
            why.extend(members.iter().take(12).map(|t| format!("- [[{t}]]")));
            if *count > 12 {
                why.push(format!("- … and {} more", count - 12));
            }
            why.push(String::new());
            why.push("## What the curator can do".into());
            why.push(format!(
                "If the word is a real topic, create the L2 concept under {} (`new --layer 2`) and `move --up` the nodes that belong to it; if not, delete this note.",
                if up.is_empty() { "the right domain".to_string() } else { format!("[[{up}]]") }
            ));
            (format!("Idea: a concept for \"{word}\""), why)
        }
        Idea::Link {
            a, b, co, shared, ..
        } => {
            let mut why = vec![
                format!("[[{a}]] and [[{b}]] have no link between them."),
                String::new(),
            ];
            if *co != 0.0 {
                why.push(format!(
                    "- credited together in recent sessions (decayed co-activation {})",
                    pyfloat(*co)
                ));
            }
            if !shared.is_empty() {
                why.push(format!("- they share rare words: {}", shared.join(", ")));
            }
            why.push(String::new());
            why.push("## What the curator can do".into());
            why.push("If they are really related, `link` them with a type and a written reason; if not, delete this note.".into());
            (format!("Idea: link {a} and {b}"), why)
        }
    };
    let title: String = rx(&BAD, r#"[:?/\\#^\[\]|*"<>]"#)
        .replace_all(&title, "-")
        .chars()
        .take(120)
        .collect();
    let today = crate::write::today();
    let mut lines = vec![
        "---".to_string(),
        format!("captured: {today}"),
        "source: ideas miner (deterministic, no model)".into(),
        "learned_by: ideas-miner".into(),
        format!("idea: {}", pyjson::quote(it.key(), true)),
        format!("kind: {}", it.kind()),
        "---".into(),
        String::new(),
        format!("# {title}"),
        String::new(),
    ];
    lines.extend(why);
    lines.push(String::new());
    (format!("{today} {title}.md"), lines.join("\n"))
}

/// `proposed_ideas`: claves de las ideas ya escritas en `_inbox` o en el registro.
fn proposed_ideas(v: &MVault) -> HashSet<String> {
    static IDEA: OnceLock<regex::Regex> = OnceLock::new();
    let mut done = HashSet::new();
    let ledger = v.root.join("_log").join("ideas.jsonl");
    if ledger.exists() {
        for line in read_text(&ledger).lines() {
            if let Some(j) = pyjson::parse(line) {
                if let Some(k) = j.get("key").and_then(pyjson::J::as_str) {
                    done.insert(k.to_string());
                }
            }
        }
    }
    let inbox = v.root.join("_inbox");
    if let Ok(rd) = std::fs::read_dir(&inbox) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "md") && p.is_file() {
                let text = read_text(&p);
                if let Some(c) = rx(&IDEA, r#"(?m)^idea: "([^"\n]+)""#).captures(&text) {
                    done.insert(c[1].to_string());
                }
            }
        }
    }
    done
}

pub struct IdeasArgs {
    pub min_count: i64,
    pub limit: i64,
    pub dry_run: bool,
}

fn head(n: usize, limit: i64) -> usize {
    if limit >= 0 {
        n.min(limit as usize)
    } else {
        n.saturating_sub(limit.unsigned_abs() as usize)
    }
}

pub fn cmd_ideas(root: &Path, a: &IdeasArgs, out: &mut Vec<String>) -> R<u8> {
    let v = MVault::load(root)?;
    let found = mine_ideas(&v, a.min_count);
    let done = proposed_ideas(&v);
    let new: Vec<&Idea> = found.iter().filter(|i| !done.contains(i.key())).collect();
    let concepts: Vec<&Idea> = new
        .iter()
        .copied()
        .filter(|i| i.kind() == "concept")
        .collect();
    let links: Vec<&Idea> = new.iter().copied().filter(|i| i.kind() == "link").collect();
    let mut pick: Vec<&Idea> = concepts[..head(concepts.len(), a.limit)].to_vec();
    pick.extend_from_slice(&links[..head(links.len(), a.limit)]);
    out.push(format!(
        "ideas: {} candidates ({} concepts, {} links) · {} already proposed · {} {} to _inbox",
        found.len(),
        found.iter().filter(|i| i.kind() == "concept").count(),
        found.iter().filter(|i| i.kind() == "link").count(),
        found.len() - new.len(),
        pick.len(),
        if a.dry_run {
            "would be written"
        } else {
            "written"
        }
    ));
    if pick.is_empty() {
        return Ok(0);
    }
    let _lock = v.lock()?;
    for it in pick {
        let (name, text) = idea_note(it);
        out.push(format!("  {}: {}", it.kind(), &name[..name.len() - 3]));
        if a.dry_run {
            continue;
        }
        let dest = v.root.join("_inbox").join(&name);
        std::fs::create_dir_all(v.root.join("_inbox")).map_err(|e| be(e.to_string()))?;
        if dest.exists() {
            continue;
        }
        std::fs::write(&dest, crate::state::platform_newlines(&text))
            .map_err(|e| be(e.to_string()))?;
        let ledger = v.root.join("_log").join("ideas.jsonl");
        std::fs::create_dir_all(v.root.join("_log")).map_err(|e| be(e.to_string()))?;
        let entry = format!(
            "{{\"key\": {}, \"date\": {}, \"kind\": {}}}\n",
            pyjson::quote(it.key(), true),
            pyjson::quote(&crate::write::today(), false),
            pyjson::quote(it.kind(), false)
        );
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&ledger)
            .map_err(|e| be(e.to_string()))?;
        std::io::Write::write_all(&mut f, entry.as_bytes()).map_err(|e| be(e.to_string()))?;
    }
    Ok(0)
}
