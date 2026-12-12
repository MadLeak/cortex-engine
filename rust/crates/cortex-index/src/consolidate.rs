//! `consolidate` (el ciclo de sueño: propuestas y su aplicación mecánica) y `external add` de brain.py
//! (puerto de `compute_proposals`, `cmd_consolidate` y `cmd_external`).
use crate::build::weights_of;
use crate::curate::{child_section, obsidian_uri, remove_from_section};
use crate::hot::events_of;
use crate::maint::{be, pair, pystr, truthy, Acc, MNote, MVault, R};
use crate::state::{self, Lock};
use crate::write::{age_days, save_node, splitlines, tokens, Ctx};
use cortex_core::norm;
use cortex_core::note::Fm;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

const HEBB_THRESHOLD: f64 = 2.9;
const MAX_L1_CHILDREN: usize = 12;

const KEYS: [&str; 12] = [
    "synapse",
    "prune",
    "archive",
    "atomize",
    "subdomain",
    "promote",
    "demote",
    "merge",
    "synthesis",
    "validate",
    "learned",
    "inbox",
];

fn proposal_title(key: &str) -> &'static str {
    match key {
        "synapse" => "Hebbian synapses (need a reason: brain.py link)",
        "prune" => "Prune synapses (mechanical: --apply)",
        "archive" => "Archive (mechanical: --apply)",
        "atomize" => "Atomize large nodes (/atomize)",
        "subdomain" => "Split domains into subdomains",
        "promote" => "Promote a layer up",
        "demote" => "Demote a layer down",
        "merge" => "Possible duplicates (merge)",
        "synthesis" => "Outdated L1 syntheses (bottom-up)",
        "validate" => "Seeds awaiting your validation (brain.py status … consolidated)",
        "learned" => "Agent learnings (provisional, conflicts, confirmed ones to sample)",
        _ => "Pending inbox",
    }
}

fn max_words(layer: i64) -> usize {
    if layer == 1 {
        250
    } else {
        300
    }
}

fn over_limit(n: &MNote) -> bool {
    if n.role() == Some("leaf")
        && matches!(n.typ(), Some(Fm::Str(t)) if t == "example")
        && matches!(n.n.fm.get("truth"), Some(Fm::Str(t)) if t == "historical")
    {
        return false;
    }
    n.layer().is_some_and(|l| n.n.body.words > max_words(l))
}

fn text_of(v: Option<&Fm>) -> String {
    match v {
        Some(x) if truthy(Some(x)) => pystr(x),
        _ => String::new(),
    }
}

/// `compute_proposals`: las propuestas de cada clase, en el orden de Python.
#[allow(clippy::too_many_lines)]
pub fn compute_proposals(v: &MVault) -> Vec<(&'static str, Vec<String>)> {
    let acc = Acc::build(v);
    let weights = weights_of(v, &acc);
    let co = &acc.co;
    let events = events_of(&v.root);
    let mut uses: HashMap<String, usize> = HashMap::new();
    for e in events.iter().filter(|e| e.e == "used") {
        *uses.entry(e.k.clone()).or_default() += 1;
    }
    let keys = v.by_key();
    let mut p: Vec<(&'static str, Vec<String>)> = KEYS.iter().map(|k| (*k, Vec::new())).collect();
    macro_rules! push {
        ($k:expr, $line:expr) => {
            p.iter_mut().find(|(k, _)| *k == $k).unwrap().1.push($line)
        };
    }
    let mut connected: HashSet<(String, String)> = HashSet::new();
    for n in &v.net {
        if let Some(parent) = n.up().and_then(|u| v.get(&norm(&u))) {
            connected.insert(pair(&n.key(), &parent.key()));
        }
        for s in &n.n.body.synapses {
            if let Some(m) = v.get(&norm(&s.target)) {
                connected.insert(pair(&n.key(), &m.key()));
            }
        }
    }
    let mut ranked: Vec<(&(String, String), &f64)> = co.iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(a.1));
    for ((a, b), val) in ranked {
        if *val >= HEBB_THRESHOLD
            && !connected.contains(&(a.clone(), b.clone()))
            && keys.contains_key(a)
            && keys.contains_key(b)
        {
            push!(
                "synapse",
                format!(
                    "- [ ] synapse :: [[{}]] -> [[{}]] — co-activation {val:.1}; write the reason with brain.py link",
                    keys[a].n.title, keys[b].n.title
                )
            );
        }
    }
    let w = |n: &MNote| weights.get(&n.key()).copied().unwrap_or(0.0);
    let mut vals: Vec<f64> = weights.values().copied().collect();
    vals.sort_by(f64::total_cmp);
    let p90 = if vals.is_empty() {
        1.0
    } else {
        vals[(vals.len() as f64 * 0.9) as usize]
    };
    let age = |n: &MNote| age_days(&v.root, &n.n.rel, &n.n.fm);
    let mut sorted: Vec<&MNote> = v.net.iter().collect();
    sorted.sort_by_key(|n| n.k());
    for n in sorted {
        let in_set = n.layer().is_some_and(|l| v.layer_set.contains(&l));
        if !in_set {
            continue;
        }
        let (wn, days) = (w(n), age(n));
        let children: Vec<&MNote> = v
            .children
            .get(&n.k())
            .map(|c| c.iter().map(|i| &v.net[*i]).collect())
            .unwrap_or_default();
        for s in &n.n.body.synapses {
            if let Some(m) = v.get(&norm(&s.target)) {
                if co.get(&pair(&n.key(), &m.key())).copied().unwrap_or(0.0) < 0.05
                    && wn < 0.1
                    && w(m) < 0.1
                    && days > 90
                    && age(m) > 90
                {
                    push!(
                        "prune",
                        format!(
                            "- [ ] prune :: [[{}]] -> [[{}]] — no joint use in 90 days",
                            n.n.title, m.n.title
                        )
                    );
                }
            }
        }
        if n.status() == "seed" && wn < 0.05 && days > 60 && children.is_empty() {
            push!(
                "archive",
                format!(
                    "- [ ] archive :: [[{}]] — seed unused for {days} days",
                    n.n.title
                )
            );
        }
        if over_limit(n) {
            push!(
                "atomize",
                format!(
                    "- [ ] atomize :: [[{}]] — {} words (max {})",
                    n.n.title,
                    n.n.body.words,
                    max_words(n.layer().unwrap_or(3))
                )
            );
        }
        let role = n.role();
        if role == Some("domain")
            && children
                .iter()
                .filter(|h| h.role() == Some("concept"))
                .count()
                > MAX_L1_CHILDREN
        {
            push!(
                "subdomain",
                format!(
                    "- [ ] subdomain :: [[{}]] — {} branches: group them into subdomains",
                    n.n.title,
                    children.len()
                )
            );
        }
        if role == Some("concept") && wn >= p90 && wn > 0.5 && children.len() >= 5 {
            push!(
                "promote",
                format!(
                    "- [ ] promote :: [[{}]] — central L2 with {} details: candidate for an L1 subdomain",
                    n.n.title,
                    children.len()
                )
            );
        }
        if role == Some("leaf")
            && wn >= p90
            && wn > 0.5
            && uses.get(&n.key()).copied().unwrap_or(0) >= 5
        {
            push!(
                "promote",
                format!(
                    "- [ ] promote :: [[{}]] — L3 used {} times: candidate for an L2 concept",
                    n.n.title,
                    uses[&n.key()]
                )
            );
        }
        if role == Some("concept") && children.is_empty() && wn < 0.1 && days > 60 {
            push!(
                "demote",
                format!(
                    "- [ ] demote :: [[{}]] — concept without details and rarely used: is it a detail of another concept?",
                    n.n.title
                )
            );
        }
        if role == Some("domain") {
            let mut desc: Vec<&MNote> = children.clone();
            for h in &children {
                if let Some(g) = v.children.get(&h.k()) {
                    desc.extend(g.iter().map(|i| &v.net[*i]));
                }
            }
            let latest = desc
                .iter()
                .map(|d| text_of(d.n.fm.get("updated")))
                .max()
                .unwrap_or_default();
            if !latest.is_empty() && latest > text_of(n.n.fm.get("updated")) {
                push!(
                    "synthesis",
                    format!(
                        "- [ ] synthesis :: [[{}]] — its branches changed ({latest}): rewrite the synthesis from the summaries",
                        n.n.title
                    )
                );
            }
        }
        if n.status() == "provisional" {
            let by = match n.n.fm.get("learned_by") {
                Some(x) if truthy(Some(x)) => pystr(x),
                _ => "an agent".to_string(),
            };
            let sessions: HashSet<Option<&String>> = events
                .iter()
                .filter(|e| e.e == "used" && e.k == n.key())
                .map(|e| e.s.as_ref())
                .collect();
            let used = sessions.len();
            let contradicts = n.n.body.synapses.iter().any(|s| s.kind == "contradicts")
                || v.incoming
                    .get(&n.k())
                    .is_some_and(|l| l.iter().any(|(t, _)| t == "contradicts"));
            if contradicts {
                push!(
                    "learned",
                    format!(
                        "- [ ] conflict :: [[{}]] — learned by {by}, in a contradiction: decide which node holds",
                        n.n.title
                    )
                );
            } else if used == 0 && days > 30 {
                push!(
                    "archive",
                    format!(
                        "- [ ] archive :: [[{}]] — provisional by {by}, never used in {days} days",
                        n.n.title
                    )
                );
            } else {
                push!(
                    "learned",
                    format!(
                        "- [ ] pending :: [[{}]] — provisional by {by}, helped in {used} sessions",
                        n.n.title
                    )
                );
            }
        }
        if truthy(n.n.fm.get("confirmed")) && !truthy(n.n.fm.get("reviewed")) {
            push!(
                "learned",
                format!(
                    "- [ ] sample :: [[{}]] — confirmed by use on {}: spot-check it",
                    n.n.title,
                    text_of(n.n.fm.get("confirmed"))
                )
            );
        }
        if n.status() == "seed" && !truthy(n.n.fm.get("reviewed")) && days > 30 {
            push!(
                "validate",
                format!(
                    "- [ ] validate :: [[{}]] — seed {days} days old without human review",
                    n.n.title
                )
            );
        }
    }
    let nodes: Vec<&MNote> = v
        .net
        .iter()
        .filter(|n| n.layer().is_some_and(|l| v.layer_set.contains(&l)))
        .collect();
    let sigs: Vec<std::collections::BTreeSet<String>> = nodes
        .iter()
        .map(|n| {
            tokens(&n.n.title)
                .union(&tokens(&n.summary()))
                .cloned()
                .collect()
        })
        .collect();
    for (i, n) in nodes.iter().enumerate() {
        for (j, m) in nodes.iter().enumerate().skip(i + 1) {
            if n.layer() != m.layer() {
                continue;
            }
            let (fa, fb) = (&sigs[i], &sigs[j]);
            if !fa.is_empty()
                && !fb.is_empty()
                && fa.intersection(fb).count() as f64 / fa.union(fb).count() as f64 >= 0.75
            {
                push!(
                    "merge",
                    format!(
                        "- [ ] merge :: [[{}]] -> [[{}]] — nearly identical titles and summaries",
                        n.n.title, m.n.title
                    )
                );
            }
        }
    }
    for (folder, files) in crate::build::cold_files(v) {
        if folder != "_inbox" {
            continue;
        }
        for rel in files {
            let name = rel.rsplit('/').next().unwrap_or(&rel);
            let stem = name.rsplit_once('.').map_or(name, |(a, _)| a);
            push!(
                "inbox",
                format!("- [ ] process :: [[{stem}]] — capture waiting to be atomized")
            );
        }
    }
    p
}

pub struct ConsolidateArgs {
    pub apply: bool,
}

fn apply_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"^- \[[xX]\] (archive|prune) :: \[\[(.+?)\]\](?: -> \[\[(.+?)\]\])?")
            .expect("valid regex")
    })
}

fn lock(root: &Path) -> R<Lock> {
    Lock::vault(root).map_err(be)
}

fn read_text(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap_or_default();
    String::from_utf8_lossy(&bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

/// `--apply`: las propuestas mecánicas marcadas con `[x]` (archivar y podar).
fn apply_marked(root: &Path, path: &Path, out: &mut Vec<String>) -> R<()> {
    if !path.exists() {
        return Err(be("there are no proposals: run brain.py consolidate first"));
    }
    let text = read_text(path);
    let mut applied = 0;
    for line in splitlines(&text) {
        let Some(m) = apply_re().captures(line) else {
            continue;
        };
        let ctx = Ctx::load(root)?;
        let (action, t1) = (&m[1], m[2].to_string());
        let t2 = m.get(3).map(|x| x.as_str().to_string());
        let mut n = ctx.node(&t1)?.clone();
        if action == "prune" {
            n.text = remove_from_section(&n.text, "Connections", t2.as_deref().unwrap_or(""));
            let _lock = lock(root)?;
            save_node(root, &n.rel.clone(), &mut n.fm, &n.text.clone(), true).map_err(be)?;
            out.push(format!("pruned {t1} → {}", t2.unwrap_or_default()));
        } else {
            let k = n.key();
            let has_children = ctx
                .v
                .notes
                .values()
                .any(|c| c.up().is_some_and(|u| norm(&u) == k));
            if has_children {
                out.push(format!("skipped {t1}: it has children"));
                continue;
            }
            let parent = n.up().and_then(|u| ctx.v.notes.get(&norm(&u))).cloned();
            {
                let _lock = lock(root)?;
                if let Some(mut parent) = parent {
                    parent.text =
                        remove_from_section(&parent.text, child_section(parent.layer()), &n.title);
                    save_node(
                        root,
                        &parent.rel.clone(),
                        &mut parent.fm,
                        &parent.text.clone(),
                        true,
                    )
                    .map_err(be)?;
                }
                n.fm.insert("archived".to_string(), Fm::Str(crate::write::today()));
                save_node(root, &n.rel.clone(), &mut n.fm, &n.text.clone(), true).map_err(be)?;
                let name = n.rel.rsplit('/').next().unwrap_or(&n.rel);
                let target = root.join("_archive").join(name);
                std::fs::create_dir_all(root.join("_archive")).map_err(|e| be(e.to_string()))?;
                std::fs::rename(root.join(&n.rel), target).map_err(|e| be(e.to_string()))?;
            }
            out.push(format!("archived {t1}"));
        }
        applied += 1;
    }
    out.push(format!("— {applied} proposals applied"));
    Ok(())
}

pub fn cmd_consolidate(root: &Path, a: &ConsolidateArgs, out: &mut Vec<String>) -> R<u8> {
    let path = root.join("_brain").join("proposals.md");
    if a.apply {
        apply_marked(root, &path, out)?;
    }
    let v = MVault::load(root)?;
    let p = compute_proposals(&v);
    let total: usize = p.iter().map(|(_, x)| x.len()).sum();
    let mut parts: Vec<String> = vec![
        "# Consolidation proposals".into(),
        String::new(),
        format!(
            "%% Generated by brain.py consolidate on {}. Mark [x] what you approve. `brain.py consolidate --apply` runs the mechanical ones (archive, prune); the agent does the rest with /consolidate. %%",
            state::now_iso().replacen('T', " ", 1)
        ),
        String::new(),
        format!("{total} proposals · vault {}", v.name),
        String::new(),
    ];
    for (key, lines) in &p {
        if !lines.is_empty() {
            parts.push(format!("## {}", proposal_title(key)));
            parts.extend(lines.iter().take(40).cloned());
            parts.push(String::new());
        }
    }
    state::write_atomic(&path, &parts.join("\n")).map_err(|e| be(e.to_string()))?;
    let summary: Vec<String> = p
        .iter()
        .filter(|(_, x)| !x.is_empty())
        .map(|(k, x)| format!("{k} {}", x.len()))
        .collect();
    out.push(format!(
        "{total} proposals in _brain/proposals.md · {}",
        summary.join(" · ")
    ));
    Ok(0)
}

pub struct ExternalAddArgs {
    pub title: String,
    pub in_vault: String,
    pub note: String,
}

/// `external add`: una referencia a una nota de una bóveda hermana.
pub fn cmd_external_add(root: &Path, a: &ExternalAddArgs, out: &mut Vec<String>) -> R<u8> {
    let ctx = Ctx::load(root)?;
    let mut n = ctx.node(&a.title)?.clone();
    let mv = MVault::load(root)?;
    let h = mv.sibling(&a.in_vault)?;
    let hctx = Ctx::load(&h.root)?;
    let target = hctx.node(&a.note)?;
    let uri = obsidian_uri(&h.name, &target.title);
    let mut refs: Vec<Fm> = match n.fm.get("external") {
        Some(Fm::List(l)) => l.iter().map(|x| Fm::Str(pystr(x))).collect(),
        Some(x) if truthy(Some(x)) => vec![Fm::Str(pystr(x))],
        _ => Vec::new(),
    };
    if refs.iter().any(|r| matches!(r, Fm::Str(s) if *s == uri)) {
        return Err(be("that external reference already exists"));
    }
    refs.push(Fm::Str(uri));
    n.fm.insert("external".to_string(), Fm::List(refs));
    {
        let _lock = lock(root)?;
        save_node(root, &n.rel.clone(), &mut n.fm, &n.text.clone(), true).map_err(be)?;
    }
    out.push(format!(
        "external reference added: {} → {}::{}",
        n.title, h.name, target.title
    ));
    Ok(0)
}
