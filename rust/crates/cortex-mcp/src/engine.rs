//! The engine calls behind the `cortex` tool, in process: where `cortex_mcp.py` runs the vault's own `brain.py` and
//! hands back its stdout, this runs the Rust engine library and produces the same stdout, stderr and exit code, so
//! `interpret` (the Python `interpret`) turns them into the tool's answer the same way.
//!
//! `recall`, `read`, `credit` and `learn` are the library's; the session texts `brief` and `finish` need are written from `cmd_session`.
use cortex_core::norm;
use cortex_core::vault::{Vault, VaultNote};
use cortex_index::state::{self, Sessions};
use cortex_index::write::BrainError;
use serde_json::Map;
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
    /// `session status`: the budget left of the session a call would use.
    Session {
        session: Option<String>,
        by: Option<String>,
    },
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
            Call::Session { .. } => "session",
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
    /// Exit code 0 and these lines on stdout.
    pub fn ok(lines: Vec<String>) -> Run {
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

    /// What a maintenance command left: its lines on stdout, then its exit code or its `BrainError` as `main` prints it.
    pub fn from_maint(r: Result<u8, BrainError>, lines: Vec<String>) -> Run {
        let mut out = lines.join("\n");
        if !lines.is_empty() {
            out.push('\n');
        }
        match r {
            Ok(code) => Run {
                code: i32::from(code),
                out,
                err: String::new(),
            },
            Err(e) => Run {
                code: i32::from(e.code),
                out,
                err: format!("{ENGINE_MARK} {}", e.msg),
            },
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
        } => {
            let r = cortex_index::read::run(
                root,
                title,
                *full,
                cold.as_deref(),
                session.as_deref(),
                by.as_deref(),
            );
            match r.err {
                None => Run::ok(r.out),
                Some((msg, code)) => Run::fail(msg, code),
            }
        }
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
        Call::Stats => {
            let mut out = Vec::new();
            let r = cortex_index::maint::cmd_stats(root, &mut out);
            Run::from_maint(r, out)
        }
        Call::Session { session, by } => session_status(root, session.as_deref(), by.as_deref()),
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
        all,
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

/// `cmd_credit`: counts the nodes that helped and rewrites the vault's hot memory (generated/hot.md, state/hot.jsonl).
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
    cortex_index::hot::write_hot(root).map_err(|e| one(e.msg))?;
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
    let mut out = Vec::new();
    let r = cortex_index::maint::cmd_session(
        root,
        &cortex_index::maint::SessionArgs {
            action: "status".into(),
            mode: "normal".into(),
            session: session.map(String::from),
            by: by.map(String::from),
        },
        &mut out,
    );
    Run::from_maint(r, out)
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
