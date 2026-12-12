//! The engine calls behind the `cortex` tool, in process: where `cortex_mcp.py` runs the vault's own `brain.py` and
//! hands back its stdout, this runs the Rust engine library and produces the same stdout, stderr and exit code, so
//! `interpret` (the Python `interpret`) turns them into the tool's answer the same way.
//!
//! `recall`, `credit` and `learn` are the library's; `read` is written here from `cmd_read` (the CLI's `read` is a
//! plain dump without the budget); the session texts `brief` and `finish` need are written from `cmd_session`.
use cortex_core::vault::{Vault, VaultNote};
use cortex_core::{count_tokens, norm};
use cortex_index::state::{self, Sessions};
use serde_json::{Map, Value};
use std::path::Path;

/// What a verb that exists in the Python engine but not yet in the Rust one answers.
pub const NOT_PORTED: &str = "not yet ported in the Rust engine";
/// What `brain.py` puts in front of every error it raises itself.
pub const ENGINE_MARK: &str = "✖";

/// One engine call: the verb and its arguments, checked.
#[derive(Debug, Clone)]
pub enum Call {
    Recall {
        query: String,
        all: bool,
        no_body: bool,
        mode: Option<String>,
        session: Option<String>,
        by: Option<String>,
    },
    Read {
        title: String,
        full: bool,
        cold: Option<String>,
        session: Option<String>,
        by: Option<String>,
    },
    Credit {
        used: Vec<String>,
        session: Option<String>,
        by: Option<String>,
    },
    Learn(Box<cortex_index::write::LearnArgs>),
    Stats,
    Session,
}

impl Call {
    /// The engine verb (the first word of its command line).
    pub fn verb(&self) -> &'static str {
        match self {
            Call::Recall { .. } => "recall",
            Call::Read { .. } => "read",
            Call::Credit { .. } => "credit",
            Call::Learn(_) => "learn",
            Call::Stats => "stats",
            Call::Session => "session",
        }
    }
}

/// An engine call's exit code and output.
#[derive(Debug, Clone, Default)]
pub struct Run {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Run {
    fn ok(lines: Vec<String>) -> Run {
        let mut out = lines.join("\n");
        out.push('\n');
        Run {
            code: 0,
            out,
            err: String::new(),
        }
    }

    /// A verb or flag the Rust engine does not have yet: an error that is not the engine's own (no mark).
    pub fn not_ported(what: &str) -> Run {
        Run {
            code: 1,
            out: String::new(),
            err: format!("{NOT_PORTED}: {what}"),
        }
    }

    /// `BrainError(msg, code)` as `main` prints it.
    pub fn fail(msg: impl AsRef<str>, code: i32) -> Run {
        Run {
            code,
            out: String::new(),
            err: format!("{ENGINE_MARK} {}", msg.as_ref()),
        }
    }
}

/// An engine call's exit code and output as `(ok, text)` for the model: see `interpret` in cortex_mcp.py.
pub fn interpret(verb: &str, r: Run) -> (bool, String) {
    let (out, err) = (r.out.trim(), r.err.trim());
    if r.code == 0 {
        return (
            true,
            if out.is_empty() {
                "(the engine answered nothing)".to_string()
            } else {
                out.to_string()
            },
        );
    }
    if r.code == 2 && err.starts_with(ENGINE_MARK) {
        let note = if verb == "learn" {
            "The vault has enough pending learnings: write this one to _inbox instead."
        } else {
            "Budget or limit spent: stop reading and answer now."
        };
        let text: Vec<&str> = [out, err, note]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect();
        return (false, text.join("\n"));
    }
    if r.code == 2 {
        let first = if err.is_empty() { out } else { err };
        let text: Vec<&str> = [first, "The arguments were wrong: fix them and retry."]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect();
        return (false, text.join("\n"));
    }
    let text = if !err.is_empty() {
        err
    } else if !out.is_empty() {
        out
    } else {
        "error: the engine failed without saying why"
    };
    (false, text.to_string())
}

/// Runs one engine call on the vault at `root`.
pub fn run(root: &Path, call: &Call) -> Run {
    match call {
        Call::Recall {
            query,
            all,
            no_body,
            mode,
            session,
            by,
        } => recall(
            root,
            query,
            *all,
            *no_body,
            mode.as_deref(),
            session.as_deref(),
            by.as_deref(),
        ),
        Call::Read {
            title,
            full,
            cold,
            session,
            by,
        } => match read(
            root,
            title,
            *full,
            cold.as_deref(),
            session.as_deref(),
            by.as_deref(),
        ) {
            Ok(lines) => Run::ok(lines),
            Err((msg, code)) => Run::fail(msg, code),
        },
        Call::Credit { used, session, by } => {
            match credit(root, used, session.as_deref(), by.as_deref()) {
                Ok(lines) => Run::ok(lines),
                Err((msg, code)) => Run::fail(msg, code),
            }
        }
        Call::Learn(a) => match cortex_index::write::learn_coded(root, a) {
            Ok(msg) => Run::ok(vec![msg]),
            Err(e) => Run::fail(e.msg, i32::from(e.code)),
        },
        Call::Stats | Call::Session => Run::not_ported(call.verb()),
    }
}

/// `run` and `interpret`.
pub fn run_engine(root: &Path, call: &Call) -> (bool, String) {
    interpret(call.verb(), run(root, call))
}

fn recall(
    root: &Path,
    query: &str,
    all: bool,
    no_body: bool,
    mode: Option<&str>,
    session: Option<&str>,
    by: Option<&str>,
) -> Run {
    if all {
        return Run::not_ported("recall --all");
    }
    if let Some(m) = mode {
        if state::mode(m).is_none() {
            return Run {
                code: 2,
                out: String::new(),
                err: format!("argument --mode: invalid choice: '{m}' (choose from 'quick', 'normal', 'deep')"),
            };
        }
    }
    let opts = cortex_index::recall::RecallOpts {
        mode: mode.map(String::from),
        session: session.map(String::from),
        by: by.map(String::from),
        no_body,
        ..Default::default()
    };
    match cortex_index::recall::run(root, query, &opts) {
        Ok(lines) => Run::ok(lines),
        // BrainError(..., 2) for the query limit, 1 for every other refusal
        Err(msg) => Run::fail(&msg, if msg.starts_with("limit of ") { 2 } else { 1 }),
    }
}

/// `Vault.node`: a title or an alias, else the error with the closest titles.
pub fn find_node<'a>(v: &'a Vault, title: &str) -> Result<&'a VaultNote, String> {
    let k = norm(title);
    if let Some(n) = v.notes.get(&k) {
        return Ok(n);
    }
    if let Some(n) = v
        .notes
        .values()
        .find(|m| m.aliases().iter().any(|a| norm(a) == k))
    {
        return Ok(n);
    }
    let close = crate::difflib::get_close_matches(&k, v.notes.keys().map(String::as_str), 3, 0.6);
    let hint = if close.is_empty() {
        String::new()
    } else {
        let titles: Vec<&str> = close.iter().map(|c| v.notes[*c].title.as_str()).collect();
        format!("; did you mean: {}?", titles.join(", "))
    };
    Err(format!("no node named \"{title}\"{hint}"))
}

fn json_u64(d: &state::Data, key: &str) -> u64 {
    d.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn visited(d: &state::Data) -> Vec<String> {
    d.get("visited")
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

/// `cmd_read`: one node's body within the session's budget. `Err((message, exit code))` is a `BrainError`.
fn read(
    root: &Path,
    title: &str,
    full: bool,
    cold: Option<&str>,
    session: Option<&str>,
    by: Option<&str>,
) -> Result<Vec<String>, (String, i32)> {
    let one = |m: String| (m, 1);
    let (v, pre) = cortex_index::snapshot::load_or_build(root)
        .map_err(|e| one(format!("cannot read {}: {e}", root.display())))?;
    let ses = Sessions::new(root).with_titles(state::titles_by_key(&v));
    let mut out = Vec::new();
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
    // a note in the cold ring (_archive...) is not in the graph: the Rust loader does not carry it yet
    let _ = cold;
    let n = find_node(&v, title).map_err(one)?;
    let key = cortex_index::score::weight_key(n);
    let host = cortex_index::recall::host_system(root);
    let max_layer = v
        .notes
        .values()
        .filter_map(|x| x.layer())
        .max()
        .unwrap_or(3)
        .clamp(3, 5);
    let sc = cortex_index::score::Scorer::with_prebuilt(&v, root, &host, max_layer, pre);
    let path = n.rel.replace('\\', "/");
    if visited(&data).contains(&key) {
        let excerpted: Vec<String> = data
            .get("excerpted")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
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
            n.layer().unwrap_or(0),
            n.title,
            n.tokens
        ));
        let (lines, _) = cortex_index::recall::body_lines(&sc, n, "");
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
        return Ok(out);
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
    let (lines, excerpted) = cortex_index::recall::body_lines(&sc, n, &query);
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
    let was_excerpted = data
        .get("excerpted")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(key.as_str())));
    if was_excerpted {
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
    Ok(out)
}

/// `cmd_credit`: counts the nodes that helped (the vault's hot memory file is not rewritten here yet).
fn credit(
    root: &Path,
    used: &[String],
    session: Option<&str>,
    by: Option<&str>,
) -> Result<Vec<String>, (String, i32)> {
    let one = |m: String| (m, 1);
    let v = cortex_core::vault::load(root)
        .map_err(|e| one(format!("cannot read {}: {e}", root.display())))?;
    let (mut keys, mut missing) = (Vec::<String>::new(), Vec::<&str>::new());
    for t in used {
        match find_node(&v, t) {
            Ok(n) => {
                let k = cortex_index::score::weight_key(n);
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
            Err(_) => missing.push(t.as_str()),
        }
    }
    let ses = Sessions::new(root).with_titles(state::titles_by_key(&v));
    let sid = match session {
        Some(s) => s.to_string(),
        None => ses.auto(None, false, by).map_err(one)?.0,
    };
    ses.mark_credited(&sid);
    let group = state::random_hex(4);
    state::record(root, "used", &keys, Some(&sid), Some(&group), &Map::new()).map_err(one)?;
    let tail = if missing.is_empty() {
        String::new()
    } else {
        format!(" · not found: {}", missing.join(", "))
    };
    let mut out = vec![format!("credited {} nodes{tail}", keys.len())];
    for title in cortex_index::write::confirm_provisional(root, &keys).map_err(one)? {
        out.push(format!("confirmed \"{title}\": provisional → seed"));
    }
    Ok(out)
}

/// `session new --by <agent>`: opens the agent's task session (the previous one closes). First line is its id.
pub fn session_new(root: &Path, by: Option<&str>) -> Run {
    let v = match cortex_core::vault::load(root) {
        Ok(v) => v,
        Err(e) => return Run::fail(format!("cannot read {}: {e}", root.display()), 1),
    };
    let ses = Sessions::new(root).with_titles(state::titles_by_key(&v));
    match ses.open("normal", by) {
        Ok((sid, notes)) => {
            let m = state::mode("normal").expect("normal mode exists");
            let mut lines = vec![
                sid,
                format!(
                    "# mode normal: {} bodies per query · {} per session · {} queries{}",
                    m.bodies,
                    m.session_bodies,
                    m.queries,
                    by.filter(|b| !b.is_empty())
                        .map(|b| format!(
                            " · the task session of {b} until session close or its next session new"
                        ))
                        .unwrap_or_default()
                ),
            ];
            lines.extend(notes);
            Run::ok(lines)
        }
        Err(e) => Run::fail(e, 1),
    }
}

/// `session close [--session S] [--by B]`.
pub fn session_close(root: &Path, session: Option<&str>, by: Option<&str>) -> Run {
    let v = match cortex_core::vault::load(root) {
        Ok(v) => v,
        Err(e) => return Run::fail(format!("cannot read {}: {e}", root.display()), 1),
    };
    let ses = Sessions::new(root).with_titles(state::titles_by_key(&v));
    let by = by.filter(|b| !b.is_empty());
    if session.is_none() && by.is_none() {
        return Run::fail("session close needs --session or --by", 1);
    }
    let sid = match session {
        Some(s) => s.to_string(),
        None => match ses.open_task(by) {
            Some(s) => s,
            None => {
                return Run::ok(vec![format!(
                    "no task session open for {}",
                    by.unwrap_or_default()
                )])
            }
        },
    };
    match ses.close(Some(&sid), by) {
        Ok(mut lines) => {
            lines.push(format!("session {sid} closed"));
            Run::ok(lines)
        }
        Err(e) => Run::fail(e, 1),
    }
}

/// `session status` (the session a call would use, looked at without touching it).
pub fn session_status(root: &Path, session: Option<&str>, by: Option<&str>) -> Run {
    let ses = Sessions::new(root);
    let by = by.filter(|b| !b.is_empty());
    let mut sid = session.map(String::from).or_else(|| ses.open_task(by));
    if sid.is_none() {
        let ptr = ses.dir().join(match by {
            Some(b) => format!("auto-{}.json", state::agent_slug(Some(b))),
            None => "auto.json".to_string(),
        });
        let cur = std::fs::read_to_string(ptr)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok());
        if let Some(cur) = cur {
            let touched = cur.get("touched").and_then(Value::as_f64).unwrap_or(0.0);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64());
            let fresh = now - touched <= ses.idle_seconds();
            sid = cur
                .get("sid")
                .and_then(Value::as_str)
                .filter(|s| fresh && ses.load(s).is_ok())
                .map(String::from);
        }
    }
    let Some(sid) = sid else {
        return Run::ok(vec![
            "no session open: the next recall or read opens one with the whole budget".to_string(),
        ]);
    };
    match ses.load(&sid) {
        Ok(d) => {
            let name = d.get("mode").and_then(Value::as_str).unwrap_or("normal");
            let Some(m) = state::mode(name) else {
                return Run::fail(format!("unknown mode \"{name}\""), 1);
            };
            let closed = if d.get("closed").is_some_and(|c| c.as_bool() == Some(true)) {
                " · closed"
            } else {
                ""
            };
            Run::ok(vec![format!(
                "session {sid} · mode {name} · queries {}/{} · bodies {}/{} · read: {}{closed}",
                json_u64(&d, "queries"),
                m.queries,
                json_u64(&d, "total_bodies"),
                m.session_bodies,
                visited(&d).len()
            )])
        }
        Err(e) => Run::fail(e, 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(code: i32, out: &str, err: &str) -> Run {
        Run {
            code,
            out: out.into(),
            err: err.into(),
        }
    }

    #[test]
    fn zero_hands_the_engines_text_over_as_the_answer() {
        assert_eq!(
            interpret("recall", run(0, "  text \n", "")),
            (true, "text".into())
        );
        assert_eq!(
            interpret("recall", run(0, "", "")),
            (true, "(the engine answered nothing)".into())
        );
    }

    #[test]
    fn a_vault_that_is_spent_says_stop_reading() {
        let (ok, t) = interpret("read", run(2, "", "✖ query budget exhausted"));
        assert!(!ok);
        assert_eq!(
            t,
            "✖ query budget exhausted\nBudget or limit spent: stop reading and answer now."
        );
    }

    #[test]
    fn a_spent_provisional_limit_tells_a_learning_where_to_go_instead() {
        let (ok, t) = interpret("learn", run(2, "", "✖ 20 provisionals"));
        assert!(!ok);
        assert!(t.ends_with(
            "The vault has enough pending learnings: write this one to _inbox instead."
        ));
    }

    #[test]
    fn wrong_arguments_come_back_as_the_engines_own_no() {
        assert_eq!(
            interpret("read", run(1, "", "✖ no node named \"x\"")),
            (false, "✖ no node named \"x\"".into())
        );
        assert_eq!(
            interpret("read", run(1, "", "")),
            (false, "error: the engine failed without saying why".into())
        );
    }

    #[test]
    fn argparse_exits_2_too_and_that_one_means_ask_again() {
        let (ok, t) = interpret("recall", run(2, "", "argument --mode: invalid choice"));
        assert!(!ok);
        assert_eq!(
            t,
            "argument --mode: invalid choice\nThe arguments were wrong: fix them and retry."
        );
    }

    #[test]
    fn a_verb_the_rust_engine_lacks_says_so_without_the_engine_mark() {
        let (ok, t) = interpret("stats", Run::not_ported("stats"));
        assert!(!ok);
        assert_eq!(t, "not yet ported in the Rust engine: stats");
    }
}
