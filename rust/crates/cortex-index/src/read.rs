//! `brain.py read` (`cmd_read`): one node's body within the session's budget, with the same stdout, error text, exit
//! code and side effects (session file, `tokens_read.json`, the `read` usage event) as the Python engine.
use crate::state::{self, Sessions};
use cortex_core::vault::{self, Vault, VaultNote};
use cortex_core::{count_tokens, norm};
use serde_json::{Map, Value};
use std::path::Path;

const COLD_FOLDERS: [&str; 4] = ["_inbox", "_sources", "_log", "_archive"];

/// What the command printed (stdout lines, in order) and how it ended: `Some((message, exit code))` is a
/// `BrainError`, which `brain.py` prints as `✖ message` on stderr after whatever it already printed.
pub struct Outcome {
    pub out: Vec<String>,
    pub err: Option<(String, i32)>,
}

fn json_u64(d: &state::Data, key: &str) -> u64 {
    d.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn str_list(d: &state::Data, key: &str) -> Vec<String> {
    d.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// `add_tokens_read`: adds `amount` tokens to the note's total in `state/tokens_read.json`.
fn add_tokens_read(root: &Path, key: &str, amount: usize) -> Result<(), String> {
    let path = state::state_dir(root).join("tokens_read.json");
    let mut totals: Map<String, Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let cur = totals.get(key).and_then(Value::as_i64).unwrap_or(0);
    totals.insert(key.to_string(), Value::from(cur + amount as i64));
    let sorted: std::collections::BTreeMap<_, _> = totals.into_iter().collect();
    let text = state::dumps(&Value::Object(sorted.into_iter().collect()));
    state::write_atomic(&path, &text).map_err(|e| e.to_string())
}

fn budget_line(d: &state::Data, m: &state::Mode) -> String {
    format!(
        "# budget: {}/{} query · {}/{} session · {} tok read",
        json_u64(d, "query_bodies"),
        m.bodies,
        json_u64(d, "total_bodies"),
        m.session_bodies,
        json_u64(d, "tokens_read")
    )
}

enum Found<'a> {
    Net(&'a VaultNote),
    Cold(Box<VaultNote>),
}

fn lookup<'a>(
    v: &'a Vault,
    root: &Path,
    title: &str,
    cold: Option<&str>,
) -> Result<Found<'a>, String> {
    let k = norm(title);
    if let Some(n) = v.notes.get(&k) {
        return Ok(Found::Net(n));
    }
    if let Some(n) = v
        .notes
        .values()
        .find(|m| m.aliases().iter().any(|a| norm(a) == k))
    {
        return Ok(Found::Net(n));
    }
    if let Ok(files) = vault::scan(root) {
        let hit = files.into_iter().find(|rel| {
            let top = rel.split_once('/').map_or("", |(t, _)| t);
            !matches!(top, "_templates" | "_brain")
                && norm(
                    rel.rsplit('/')
                        .next()
                        .unwrap_or(rel)
                        .trim_end_matches(".md"),
                ) == k
        });
        if let Some(rel) = hit {
            let top = rel.split('/').next().unwrap_or("");
            if COLD_FOLDERS.contains(&top) && cold.is_none_or(str::is_empty) {
                return Err(
                    "it is a cold-ring note: read it only with --cold \"<reason>\"".to_string(),
                );
            }
            return vault::read_note(root, &rel)
                .map(|n| Found::Cold(Box::new(n)))
                .map_err(|e| format!("cannot read {rel}: {e}"));
        }
    }
    let names: Vec<String> = {
        let mut order: Vec<&VaultNote> = v.notes.values().collect();
        order.sort_by(|a, b| a.rel.cmp(&b.rel));
        order.into_iter().map(VaultNote::key).collect()
    };
    let close = crate::write::close_matches(&k, &names, 3, 0.6);
    let hint = if close.is_empty() {
        String::new()
    } else {
        let titles: Vec<&str> = close.iter().map(|c| v.notes[c].title.as_str()).collect();
        format!("; did you mean: {}?", titles.join(", "))
    };
    Err(format!("no node named \"{title}\"{hint}"))
}

/// `cmd_read`.
pub fn run(
    root: &Path,
    title: &str,
    full: bool,
    cold: Option<&str>,
    session: Option<&str>,
    by: Option<&str>,
) -> Outcome {
    let mut out = Vec::new();
    match run_inner(root, title, full, cold, session, by, &mut out) {
        Ok(()) => Outcome { out, err: None },
        Err(e) => Outcome { out, err: Some(e) },
    }
}

fn run_inner(
    root: &Path,
    title: &str,
    full: bool,
    cold: Option<&str>,
    session: Option<&str>,
    by: Option<&str>,
    out: &mut Vec<String>,
) -> Result<(), (String, i32)> {
    let one = |m: String| (m, 1);
    let (v, pre) = crate::snapshot::load_or_build(root)
        .map_err(|e| one(format!("cannot read {}: {e}", root.display())))?;
    let ses = Sessions::new(root).with_titles(state::titles_by_key(&v));
    let sid = match session {
        Some(s) => s.to_string(),
        None => {
            let (sid, notes) = ses.auto(None, true, by).map_err(one)?;
            out.extend(notes);
            sid
        }
    };
    let mut data = ses.load(&sid).map_err(one)?;
    let mode_name = data
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("normal")
        .to_string();
    let mode =
        state::mode(&mode_name).ok_or_else(|| one(format!("unknown mode \"{mode_name}\"")))?;
    let found = lookup(&v, root, title, cold).map_err(one)?;
    let n: &VaultNote = match &found {
        Found::Net(n) => n,
        Found::Cold(n) => n,
    };
    let key = crate::score::weight_key(n);
    let host = crate::recall::host_system(root);
    let max_layer = v
        .notes
        .values()
        .filter_map(|x| x.layer())
        .max()
        .unwrap_or(3)
        .clamp(3, 5);
    let sc = crate::score::Scorer::with_prebuilt(&v, root, &host, max_layer, pre);
    let path = n.rel.replace('\\', "/");
    if str_list(&data, "visited").contains(&key) {
        let excerpted = str_list(&data, "excerpted");
        if !(full && excerpted.contains(&key)) {
            return Err((
                format!(
                    "\"{}\" was already read in this session: it is already in your context",
                    n.title
                ),
                2,
            ));
        }
        // the rest of a body first handed over as an excerpt costs no new body from the budget
        if let Some(a) = data.get_mut("excerpted").and_then(Value::as_array_mut) {
            if let Some(i) = a.iter().position(|x| x.as_str() == Some(key.as_str())) {
                a.remove(i);
            }
        }
        ses.save(&sid, &data).map_err(one)?;
        out.push(format!(
            "# [L{}] {} ({path}) · in full · {} tok",
            n.layer().map_or("None".to_string(), |l| l.to_string()),
            n.title,
            n.tokens
        ));
        let (lines, _) = crate::recall::body_lines(&sc, n, "");
        let handed = lines.join("\n");
        out.push(handed.clone());
        let already = data
            .get_mut("excerpt_tokens")
            .and_then(Value::as_object_mut)
            .and_then(|o| o.remove(&key))
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        let amount = count_tokens(&handed).saturating_sub(already as usize);
        data.insert(
            "tokens_read".into(),
            (json_u64(&data, "tokens_read") + amount as u64).into(),
        );
        ses.save(&sid, &data).map_err(one)?;
        add_tokens_read(root, &key, amount).map_err(one)?;
        out.push(budget_line(&data, &mode));
        return Ok(());
    }
    if json_u64(&data, "query_bodies") >= u64::from(mode.bodies) {
        return Err((
            format!(
                "query budget exhausted ({} bodies): answer with what you have or run a new recall if the question changed",
                mode.bodies
            ),
            2,
        ));
    }
    if json_u64(&data, "total_bodies") >= u64::from(mode.session_bodies) {
        return Err((
            format!(
                "session budget exhausted ({} bodies): answer with what you have or delegate to a subagent in deep mode",
                mode.session_bodies
            ),
            2,
        ));
    }
    let parent = n.up().map(|u| format!(" · ↑ {u}")).unwrap_or_default();
    let layer = match n.layer() {
        Some(l) if l != 0 => format!("L{l}"),
        _ => "cold".to_string(),
    };
    out.push(format!(
        "# [{layer}] {} ({path}){parent} · {} · {} tok",
        n.title,
        n.status(),
        n.tokens
    ));
    if !n.summary().is_empty() {
        out.push(format!("summary: {}", n.summary()));
    }
    let query = if full {
        String::new()
    } else {
        data.get("query")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let (lines, excerpted) = crate::recall::body_lines(&sc, n, &query);
    let handed = lines.join("\n");
    out.push(handed.clone());
    let amount = count_tokens(&handed);
    if excerpted {
        let ex = data
            .entry("excerpted")
            .or_insert_with(|| Value::Array(vec![]));
        if let Some(a) = ex.as_array_mut() {
            a.push(key.clone().into());
        }
    }
    if str_list(&data, "excerpted").contains(&key) {
        let et = data
            .entry("excerpt_tokens")
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(o) = et.as_object_mut() {
            o.insert(key.clone(), amount.into());
        }
    }
    if let Some(a) = data.get_mut("visited").and_then(Value::as_array_mut) {
        a.push(key.clone().into());
    } else {
        data.insert("visited".into(), Value::Array(vec![key.clone().into()]));
    }
    for (k, add) in [
        ("query_bodies", 1),
        ("total_bodies", 1),
        ("tokens_read", amount as u64),
    ] {
        data.insert(k.into(), (json_u64(&data, k) + add).into());
    }
    ses.save(&sid, &data).map_err(one)?;
    add_tokens_read(root, &key, amount).map_err(one)?;
    out.push(budget_line(&data, &mode));
    state::record(
        root,
        "read",
        std::slice::from_ref(&key),
        Some(&sid),
        None,
        &Map::new(),
    )
    .map_err(one)?;
    Ok(())
}
