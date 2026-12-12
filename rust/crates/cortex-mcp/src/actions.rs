//! The `cortex` tool: one action, simple or combined, and `cortex_curate`. Port of `argv_for`, `run`, `ask`,
//! `brief`, `finish`, `curate` and `curate_argv` of scripts/cortex_mcp.py, for one vault with no combined cortexes
//! (the hub's bridges, forum, approvals and git commit are not ported: see the crate's README section in the list of
//! unported features).
use crate::engine::{self, Call, NOT_PORTED};
use crate::schema::{self, ACTIONS, SIBLING_OK};
use cortex_index::write::LearnArgs;
use regex::Regex;
use serde_json::{Map, Value};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

/// The engine version this server answers for (`engine_version` of the Python server reads it from `brain.py`).
pub const ENGINE_VERSION: &str = "2.38.2";
/// Where a text answer is cut, saying so (a client caps its own results anyway).
pub const MAX_TEXT: usize = 20_000;
/// Calls a `batch` may carry.
pub const MAX_STEPS: usize = 12;
/// What `brain_core.FORBIDDEN` keeps out of a title.
const TITLE_FORBIDDEN: &str = ":?/\\#^[]|*\"<>";

/// The call is wrong before the engine is even asked: bad action, missing argument, no vault.
#[derive(Debug, Clone)]
pub struct BadCall(pub String);

type Res = Result<(bool, String), BadCall>;

fn bad<T>(m: impl Into<String>) -> Result<T, BadCall> {
    Err(BadCall(m.into()))
}

/// One vault as one agent sees it (`Server` in Python): where it is, what it is called, who authors its learnings.
#[derive(Debug, Clone)]
pub struct St {
    pub vault: PathBuf,
    pub by: Option<String>,
    pub curator: bool,
    pub name: String,
    pub version: String,
    pub timeout: Duration,
}

impl St {
    pub fn new(vault: PathBuf, by: Option<String>, curator: bool, timeout: Duration) -> St {
        let name = std::fs::read_to_string(vault.join("_brain").join("config.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|c| {
                c.get("vault")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
            })
            .unwrap_or_else(|| folder(&vault));
        St {
            vault,
            by,
            curator,
            name,
            version: ENGINE_VERSION.to_string(),
            timeout,
        }
    }

    /// Whether this server offers `cortex_curate`.
    pub fn curates(&self) -> bool {
        self.curator && !schema::curate_spec().is_empty()
    }
}

/// The folder's own name.
pub fn folder(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Python's truthiness of a JSON value.
pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// `{a.get('action')}` as Python prints it in a message.
fn act_name(a: &Map<String, Value>) -> String {
    match a.get("action") {
        Some(Value::String(s)) => s.clone(),
        _ => "None".to_string(),
    }
}

fn text(a: &Map<String, Value>, key: &str) -> Result<String, BadCall> {
    match a.get(key) {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(s.clone()),
        _ => bad(format!("{} needs {key} as a non-empty string", act_name(a))),
    }
}

fn words(a: &Map<String, Value>, key: &str) -> Result<Vec<String>, BadCall> {
    let msg = || BadCall(format!("{} needs {key} as a list of strings", act_name(a)));
    match a.get(key) {
        Some(Value::Array(l)) if !l.is_empty() => l
            .iter()
            .map(|x| match x {
                Value::String(s) if !s.trim().is_empty() => Ok(s.clone()),
                _ => Err(msg()),
            })
            .collect(),
        _ => Err(msg()),
    }
}

/// The engine's own call for a tool call (`argv_for`): every key checked, nothing a shell ever sees.
pub fn call_for(a: &Map<String, Value>, by: Option<&str>) -> Result<Call, BadCall> {
    let act = match a.get("action") {
        Some(Value::String(s)) if ACTIONS.contains(&s.as_str()) => s.as_str(),
        _ => return bad(format!("action must be one of: {}", ACTIONS.join(", "))),
    };
    let takes = schema::takes(act);
    for key in a.keys() {
        if key != "action" && key != "vault" && !takes.contains(&key.as_str()) {
            return bad(format!("{act} does not take {key}"));
        }
    }
    let session = if truthy(a.get("session")) {
        Some(text(a, "session")?)
    } else {
        None
    };
    let by = by.map(String::from);
    Ok(match act {
        "recall" => Call::Recall {
            query: text(a, "query")?,
            all: truthy(a.get("all")),
            no_body: truthy(a.get("no_body")),
            mode: if truthy(a.get("mode")) {
                Some(text(a, "mode")?)
            } else {
                None
            },
            session,
            by,
        },
        "read" => Call::Read {
            title: text(a, "title")?,
            full: truthy(a.get("full")),
            cold: if truthy(a.get("cold")) {
                Some(text(a, "cold")?)
            } else {
                None
            },
            session,
            by,
        },
        "credit" => Call::Credit {
            used: words(a, "used")?,
            session,
            by,
        },
        "stats" => Call::Stats,
        "session" => Call::Session,
        _ => {
            let mut l = LearnArgs {
                up: text(a, "up")?,
                title: text(a, "title")?,
                summary: text(a, "summary")?,
                content: text(a, "content")?,
                evidence: text(a, "evidence")?,
                truth: "current".into(),
                ..LearnArgs::default()
            };
            if truthy(a.get("type")) {
                l.typ = Some(text(a, "type")?);
            }
            if truthy(a.get("truth")) {
                l.truth = text(a, "truth")?;
            }
            if truthy(a.get("contradicts")) {
                l.contradicts = Some(text(a, "contradicts")?);
            }
            if truthy(a.get("verify_intent")) {
                l.verify_intent = Some(text(a, "verify_intent")?);
            }
            if truthy(a.get("system")) {
                l.system = Some(words(a, "system")?);
            }
            if truthy(a.get("verify_keywords")) {
                l.verify_keywords = Some(words(a, "verify_keywords")?);
            }
            if let Some(Value::Array(lines)) = a.get("verify") {
                let mut v = Vec::new();
                for line in lines {
                    match line {
                        Value::String(s) if !s.trim().is_empty() => v.push(s.clone()),
                        _ => return bad("learn's verify takes read-only checks as strings"),
                    }
                }
                if !v.is_empty() {
                    l.verify = Some(v);
                }
            }
            let author = match a.get("by") {
                Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                _ => by,
            };
            if truthy(a.get("by")) && author.is_none() {
                return bad("learn needs by as a non-empty string");
            }
            l.by = author;
            Call::Learn(Box::new(l))
        }
    })
}

/// A client caps its own results anyway; say so instead of silently cutting.
pub fn cap(t: &str) -> String {
    if t.chars().count() <= MAX_TEXT {
        return t.to_string();
    }
    let cut: String = t.chars().take(MAX_TEXT).collect();
    format!("{cut}\n… cut at {MAX_TEXT} characters: ask for less.")
}

/// One simple action on this vault.
fn one(st: &St, a: &Map<String, Value>) -> Res {
    let call = call_for(a, st.by.as_deref())?;
    Ok(engine::run_engine(&st.vault, &call))
}

/// A sibling vault by its folder name: only this vault itself, because no cortex is combined with it here.
fn sibling(st: &St, name: &Value) -> Result<(), BadCall> {
    let Value::String(n) = name else {
        return bad(
            "vault takes the name of a cortex combined with this one, such as Agents Cortex",
        );
    };
    if n.trim().is_empty() || n.contains('/') || n.contains('\\') || n.starts_with('.') {
        return bad(
            "vault takes the name of a cortex combined with this one, such as Agents Cortex",
        );
    }
    if *n == folder(&st.vault) {
        return Ok(());
    }
    bad(format!(
        "no vault named {n} is combined with this cortex: the owner combines cortexes in the hub"
    ))
}

/// The cortex a write goes to: this one (a combined cortex is not ported, so nothing else can be named).
fn write_target(st: &St, name: Option<&Value>) -> Result<(), BadCall> {
    match name {
        Some(v) if truthy(Some(v)) => {
            if let Value::String(s) = v {
                if *s == folder(&st.vault) || *s == st.name {
                    return Ok(());
                }
            }
            sibling(st, v)
        }
        _ => Ok(()),
    }
}

/// `used` as this cortex's titles: a plain title is this cortex's, `Vault::Title` another cortex's.
fn credit_titles(st: &St, used: &[String]) -> Result<Vec<String>, BadCall> {
    let mut own = Vec::new();
    for u in used {
        match u.split_once("::") {
            None => own.push(u.clone()),
            Some((vname, title)) => {
                if vname.trim().is_empty() || title.trim().is_empty() {
                    return bad("a node of another cortex is named Vault::Title");
                }
                let v = vname.trim();
                if v != folder(&st.vault) && v != st.name {
                    sibling(st, &Value::String(v.to_string()))?;
                }
                own.push(title.trim().to_string());
            }
        }
    }
    Ok(own)
}

/// `Sig`: a line of recall's ranking, `[L2] Title — summary`, or from `--all` a sibling's `{Vault} [L2] Title — ...`.
fn sig_title(line: &str) -> Option<(Option<String>, String)> {
    static PLAIN: OnceLock<Regex> = OnceLock::new();
    static BRACED: OnceLock<Regex> = OnceLock::new();
    let plain = PLAIN.get_or_init(|| {
        Regex::new(r"^\[L\d\]\s+(?:(?P<vault>[^:\n]+?)::)?(?P<title>.+?)\s+—\s").expect("valid")
    });
    let braced = BRACED.get_or_init(|| {
        Regex::new(r"^\{(?P<vault>[^{}\n]+)\}\s+\[L\d\]\s+(?P<title>.+?)\s+—\s").expect("valid")
    });
    let c = braced.captures(line).or_else(|| plain.captures(line))?;
    Some((
        c.name("vault").map(|m| m.as_str().to_string()),
        c["title"].to_string(),
    ))
}

fn titles_from(recall_text: &str, n: usize) -> Vec<(Option<String>, String)> {
    recall_text
        .lines()
        .filter_map(|l| sig_title(l.trim()))
        .take(n)
        .collect()
}

/// recall, then read what it points at unless it already handed the answer over.
fn ask(st: &St, a: &Map<String, Value>) -> Res {
    let mut q = Map::new();
    q.insert("action".into(), "recall".into());
    q.insert("query".into(), text(a, "query")?.into());
    if truthy(a.get("all")) {
        q.insert("all".into(), true.into());
    }
    if truthy(a.get("session")) {
        q.insert("session".into(), a["session"].clone());
    }
    let (ok, got) = one(st, &q)?;
    let mut parts = vec![format!("## recall\n{got}")];
    if !ok || got.contains("# answer:") {
        return Ok((ok, parts.join("\n\n")));
    }
    let n = match a.get("reads") {
        None => 1,
        Some(Value::Number(n)) if n.is_i64() || n.is_u64() => match n.as_i64() {
            Some(i) if (0..=2).contains(&i) => i as usize,
            _ => return bad("ask's reads is 0, 1 or 2"),
        },
        Some(_) => return bad("ask's reads is 0, 1 or 2"),
    };
    let picks: Vec<(Option<String>, String)> = if truthy(a.get("titles")) {
        words(a, "titles")?
            .into_iter()
            .take(2)
            .map(|t| (None, t))
            .collect()
    } else {
        titles_from(&got, n)
    };
    for (vname, title) in picks {
        if let Some(v) = vname {
            // a result from a cortex that is not combined (any more): not read
            if sibling(st, &Value::String(v)).is_err() {
                continue;
            }
        }
        let mut r = Map::new();
        r.insert("action".into(), "read".into());
        r.insert("title".into(), title.clone().into());
        if truthy(a.get("session")) {
            r.insert("session".into(), a["session"].clone());
        }
        let (ok2, body) = one(st, &r)?;
        parts.push(format!("## read {title}\n{body}"));
        if !ok2 {
            break;
        }
    }
    Ok((true, parts.join("\n\n")))
}

/// The Hot section of the vault's MAP.md: the nodes needed most lately, title and summary.
fn hot(st: &St) -> String {
    let Ok(text) = std::fs::read_to_string(st.vault.join("MAP.md")) else {
        return "(this vault has no MAP.md yet)".to_string();
    };
    let (mut out, mut on) = (Vec::new(), false);
    for line in text.lines() {
        if line.starts_with("## ") {
            if on {
                break;
            }
            on = line.trim() == "## Hot";
            continue;
        }
        if on && line.starts_with("- [[") {
            out.push(line);
        }
    }
    if out.is_empty() {
        "(no Hot nodes yet)".to_string()
    } else {
        out.join("\n")
    }
}

/// Start of a task in one call: the Hot nodes, the task's own session (with the agent's name: it closes the agent's
/// previous one) and with a query the ask as well.
fn brief(st: &St, a: &Map<String, Value>) -> Res {
    let (mut sid, ok, ses) = if let Some(by) = &st.by {
        let r = engine::session_new(&st.vault, Some(by));
        let (ok, ses) = engine::interpret("session", r);
        let sid = if ok {
            ses.lines()
                .next()
                .map(|l| l.trim().to_string())
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        let ses = match &sid {
            Some(sid) => format!(
                "{ses}\nThis task's session is {sid}: your calls use it; pass session={sid} only when you run tasks in parallel. End the task with action=finish."
            ),
            None => ses,
        };
        (sid, ok, ses)
    } else {
        let (ok, ses) = engine::interpret("session", engine::session_status(&st.vault, None, None));
        (None, ok, ses)
    };
    let mut parts = vec![
        format!(
            "## hot (when a summary here answers, answer from it and credit it)\n{}",
            hot(st)
        ),
        format!(
            "## session\n{}",
            if ok { ses } else { format!("unknown: {ses}") }
        ),
    ];
    if truthy(a.get("query")) {
        let mut q: Map<String, Value> = a
            .iter()
            .filter(|(k, _)| matches!(k.as_str(), "query" | "all" | "reads"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if let Some(sid) = sid.take() {
            q.insert("session".into(), sid.into());
        }
        let (okq, got) = ask(st, &q)?;
        parts.push(got);
        return Ok((okq, parts.join("\n\n")));
    }
    Ok((true, parts.join("\n\n")))
}

/// End of a task in one call: credit, the learnings, the session closed.
fn finish(st: &St, a: &Map<String, Value>) -> Res {
    let ls: Vec<Value> = match a.get("learnings") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(l)) => l.clone(),
        Some(v) if !truthy(Some(v)) => Vec::new(),
        Some(_) => return bad("finish's learnings is a list of objects"),
    };
    if !truthy(a.get("used")) && ls.is_empty() {
        return bad("finish needs used, learnings or both");
    }
    for (i, l) in ls.iter().take(5).enumerate() {
        let title = match l.get("title") {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        };
        let mut found: Vec<char> = title
            .chars()
            .filter(|c| TITLE_FORBIDDEN.contains(*c))
            .collect();
        found.sort_unstable();
        found.dedup();
        if l.is_object() && !found.is_empty() {
            let shown: Vec<String> = found.iter().map(char::to_string).collect();
            return bad(format!(
                "learning {}: the title contains forbidden characters ({}); nothing was stored",
                i + 1,
                shown.join(" ")
            ));
        }
    }
    let titles = if truthy(a.get("used")) {
        Some(credit_titles(st, &words(a, "used")?)?)
    } else {
        None
    };
    for l in ls.iter().take(5) {
        write_target(
            st,
            l.get("vault")
                .filter(|v| truthy(Some(v)))
                .or(a.get("vault")),
        )?;
    }
    let (mut parts, mut ok) = (Vec::new(), true);
    if let Some(titles) = titles {
        let mut c = Map::new();
        c.insert("action".into(), "credit".into());
        c.insert("used".into(), titles.into());
        if truthy(a.get("session")) {
            c.insert("session".into(), a["session"].clone());
        }
        let (okc, got) = one(st, &c)?;
        parts.push(format!("## credit\n{got}"));
        ok = ok && okc;
    }
    for (i, l) in ls.iter().take(5).enumerate() {
        let Value::Object(l) = l else {
            return bad("each learning is an object with learn's fields");
        };
        let mut args = l.clone();
        args.insert("action".into(), "learn".into());
        let (okl, got) = one(st, &args)?;
        let shown = match l.get("title") {
            None => "?".to_string(),
            Some(Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
        };
        parts.push(format!("## learn {}: {shown}\n{got}", i + 1));
        ok = ok && okl;
        if !okl && got.to_lowercase().contains("stop") {
            break;
        }
    }
    if truthy(a.get("session")) || st.by.is_some() {
        let session = if truthy(a.get("session")) {
            Some(text(a, "session")?)
        } else {
            None
        };
        let r = engine::session_close(&st.vault, session.as_deref(), st.by.as_deref());
        let (_, got) = engine::interpret("session", r);
        parts.push(format!("## session\n{got}"));
    }
    Ok((ok, parts.join("\n\n")))
}

fn not_ported(what: &str) -> (bool, String) {
    (false, format!("{NOT_PORTED}: {what}"))
}

/// The cortex tool: one action, simple or combined.
pub fn run(st: &St, a: &Value) -> (bool, String) {
    let Value::Object(a) = a else {
        return (false, "error: arguments must be an object".to_string());
    };
    match run_inner(st, a) {
        Ok(r) => r,
        Err(BadCall(m)) => (false, format!("error: {m}")),
    }
}

fn run_inner(st: &St, a: &Map<String, Value>) -> Res {
    let act = a.get("action").and_then(Value::as_str).unwrap_or("");
    if truthy(a.get("vault")) {
        let v = &a["vault"];
        if act == "learn" {
            write_target(st, Some(v))?;
        } else if act == "finish" {
            // each learning finds its own cortex (write_target); credits name theirs as Vault::Title
        } else if !SIBLING_OK.contains(&act) {
            return bad(format!(
                "{} runs only on this vault; vault= is for reads, learn and finish's learnings",
                act_name(a)
            ));
        } else {
            sibling(st, v)?;
        }
    }
    let plain = |a: &Map<String, Value>| -> Map<String, Value> {
        a.iter()
            .filter(|(k, _)| k.as_str() != "vault")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    };
    match act {
        "ask" => return ask(st, &plain(a)),
        "forum" => {
            return bad("the forum lives on the Cortex hub: this server has none");
        }
        "brief" => return brief(st, &plain(a)),
        "finish" => return finish(st, a),
        "health" => return Ok(not_ported("health")),
        "batch" => {
            let steps = match a.get("steps") {
                Some(Value::Array(s)) if !s.is_empty() => s,
                _ => return bad("batch needs steps as a list of objects"),
            };
            if steps.len() > MAX_STEPS {
                return bad(format!("batch runs at most {MAX_STEPS} steps"));
            }
            let mut parts: Vec<String> = Vec::new();
            for (i, step) in steps.iter().enumerate() {
                let i = i + 1;
                let step = match step {
                    Value::Object(s)
                        if s.get("action").and_then(Value::as_str) != Some("batch") =>
                    {
                        s
                    }
                    _ => {
                        parts.push(format!(
                            "## step {i}\nerror: a step is an object, never a batch"
                        ));
                        return Ok((false, parts.join("\n\n")));
                    }
                };
                let (ok, got) = if step.contains_key("verb") {
                    curate(st, step)
                } else {
                    match run_inner(st, step) {
                        Ok(r) => r,
                        Err(BadCall(m)) => (false, format!("error: {m}")),
                    }
                };
                let name = match step
                    .get("verb")
                    .filter(|v| truthy(Some(v)))
                    .or(step.get("action"))
                {
                    Some(Value::String(s)) => s.clone(),
                    Some(v) => v.to_string(),
                    None => "None".to_string(),
                };
                let stopped = if ok {
                    ""
                } else {
                    " (failed: the batch stopped here)"
                };
                parts.push(format!("## step {i}: {name}{stopped}\n{got}"));
                if !ok {
                    return Ok((false, parts.join("\n\n")));
                }
            }
            return Ok((true, parts.join("\n\n")));
        }
        "credit"
            if !truthy(a.get("vault"))
                && a.get("used").and_then(Value::as_array).is_some_and(|u| {
                    u.iter()
                        .any(|x| x.as_str().is_some_and(|s| s.contains("::")))
                }) =>
        {
            let titles = credit_titles(st, &words(a, "used")?)?;
            let mut c = Map::new();
            c.insert("action".into(), "credit".into());
            c.insert("used".into(), titles.into());
            if truthy(a.get("session")) {
                c.insert("session".into(), a["session"].clone());
            }
            let (ok, got) = one(st, &c)?;
            return Ok((ok, format!("## credit\n{got}")));
        }
        _ => {}
    }
    one(st, &plain(a))
}

/// The curate verbs, checked against the engine's own parser spec (`curate_argv`): nothing is run, no verb of the
/// engine other than the funnel's is ported yet.
fn curate_check(verb: &Value, args: &Value) -> Result<(), BadCall> {
    let spec = schema::curate_spec();
    let Some(verb) = verb.as_str().filter(|v| spec.contains_key(*v)) else {
        let mut names: Vec<&str> = spec.keys().map(String::as_str).collect();
        names.sort_unstable();
        return bad(format!("verb must be one of: {}", names.join(", ")));
    };
    let Value::Object(args) = args else {
        return bad("args must be an object");
    };
    let list = spec[verb]["args"].as_array().cloned().unwrap_or_default();
    let known: Vec<&Value> = list.iter().collect();
    let names: Vec<&str> = known.iter().filter_map(|a| a["name"].as_str()).collect();
    for k in args.keys() {
        if !names.contains(&k.as_str()) {
            return bad(format!(
                "{verb} does not take {k}; it takes: {}",
                if names.is_empty() {
                    "nothing".to_string()
                } else {
                    names.join(", ")
                }
            ));
        }
    }
    let mut pos: Vec<String> = Vec::new();
    for arg in known {
        let name = arg["name"].as_str().unwrap_or_default();
        let required = arg["required"].as_bool().unwrap_or(false);
        let kind = arg["kind"].as_str().unwrap_or("str");
        let v = args.get(name);
        let empty = match v {
            None | Some(Value::Null) | Some(Value::Bool(false)) => true,
            Some(Value::Array(a)) => a.is_empty(),
            Some(Value::String(s)) => s.is_empty(),
            _ => false,
        };
        if empty {
            if required {
                return bad(format!("{verb} needs {name}"));
            }
            continue;
        }
        let v = v.expect("non-empty");
        let vals: Vec<&Value> = match v {
            Value::Array(l) if kind == "list" => l.iter().collect(),
            Value::Array(_) => {
                return bad(format!("{verb}'s {name} takes one value, not a list"));
            }
            other => vec![other],
        };
        for x in &vals {
            let kind_name = match x {
                Value::Null => Some("NoneType"),
                Value::Number(n) if n.is_f64() => Some("float"),
                Value::Array(_) => Some("list"),
                Value::Object(_) => Some("dict"),
                Value::Bool(_) if kind != "bool" => Some("bool"),
                _ => None,
            };
            if let Some(t) = kind_name {
                return bad(format!("{verb}'s {name} takes {kind}, not {t}"));
            }
            if let Some(choices) = arg["choices"].as_array().filter(|c| !c.is_empty()) {
                let shown = scalar(x);
                if !choices.iter().any(|c| c.as_str() == Some(shown.as_str())) {
                    let all: Vec<&str> = choices.iter().filter_map(Value::as_str).collect();
                    return bad(format!(
                        "{verb}'s {name} must be one of: {}",
                        all.join(", ")
                    ));
                }
            }
        }
        if arg["flag"].is_null() {
            pos.extend(vals.iter().map(|x| scalar(x)));
        }
    }
    if verb == "status" && pos.iter().any(|p| p == "consolidated") {
        return bad("only the vault's owner marks a node consolidated; this server was not started with --allow-consolidate");
    }
    if verb == "activity" && args.get("nodes").and_then(Value::as_str) == Some("-") {
        return bad("activity's nodes takes a file path here, not stdin");
    }
    Ok(())
}

/// `str(x)` of a string, int or bool.
fn scalar(x: &Value) -> String {
    match x {
        Value::String(s) => s.clone(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        other => other.to_string(),
    }
}

/// The `cortex_curate` tool: checked like Python's, then refused as not ported.
pub fn curate(st: &St, a: &Map<String, Value>) -> (bool, String) {
    if !st.curates() {
        return (
            false,
            "error: this server was started with --role reader: it does not curate".to_string(),
        );
    }
    let checked = (|| {
        let args = match a.get("args") {
            Some(v) if truthy(Some(v)) => v.clone(),
            _ => Value::Object(Map::new()),
        };
        write_target(st, a.get("vault"))?;
        let verb = a.get("verb").cloned().unwrap_or(Value::Null);
        if verb.as_str() == Some("create") {
            let Value::Object(o) = &args else {
                return bad("args must be an object");
            };
            let links = o.get("links").cloned().unwrap_or(Value::Null);
            if truthy(Some(&links))
                && !links
                    .as_array()
                    .is_some_and(|l| l.iter().all(Value::is_object))
            {
                return bad("create's links is a list of {target, type, reason}");
            }
            let new: Map<String, Value> = o
                .iter()
                .filter(|(k, _)| k.as_str() != "links")
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            curate_check(&Value::String("new".into()), &Value::Object(new))?;
            return Ok("create".to_string());
        }
        curate_check(&verb, &args)?;
        Ok(verb.as_str().unwrap_or_default().to_string())
    })();
    match checked {
        Ok(verb) => not_ported(&verb),
        Err(BadCall(m)) => (false, format!("error: {m}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(o) => o,
            _ => panic!("an object"),
        }
    }

    fn refused(v: Value) -> String {
        call_for(&obj(v), None).expect_err("a wrong call").0
    }

    #[test]
    fn each_action_becomes_the_engines_own_call() {
        let c = call_for(
            &obj(json!({"action": "recall", "query": "hub tls", "all": true, "no_body": true, "session": "s1"})),
            Some("bot"),
        )
        .unwrap();
        match c {
            Call::Recall {
                query,
                all,
                no_body,
                session,
                by,
                ..
            } => {
                assert_eq!((query.as_str(), all, no_body), ("hub tls", true, true));
                assert_eq!(
                    (session.as_deref(), by.as_deref()),
                    (Some("s1"), Some("bot"))
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            call_for(&obj(json!({"action": "credit", "used": ["A", "B"]})), None).unwrap(),
            Call::Credit { ref used, .. } if used == &["A", "B"]
        ));
        assert!(matches!(
            call_for(&obj(json!({"action": "stats"})), None).unwrap(),
            Call::Stats
        ));
    }

    #[test]
    fn the_server_author_is_used_only_when_the_call_gives_none() {
        let learn = |by: Value| {
            let mut a = obj(
                json!({"action": "learn", "up": "U", "title": "T", "summary": "S", "content": "C", "evidence": "E"}),
            );
            if !by.is_null() {
                a.insert("by".into(), by);
            }
            match call_for(&a, Some("server-agent")).unwrap() {
                Call::Learn(l) => l.by,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(learn(Value::Null).as_deref(), Some("server-agent"));
        assert_eq!(learn(json!("mine")).as_deref(), Some("mine"));
    }

    #[test]
    fn a_wrong_call_is_refused_before_the_engine_is_asked() {
        assert_eq!(
            refused(json!({})),
            "action must be one of: recall, read, credit, stats, learn, session"
        );
        assert_eq!(
            refused(json!({"action": "explode"})),
            "action must be one of: recall, read, credit, stats, learn, session"
        );
        assert_eq!(
            refused(json!({"action": "recall", "query": "x", "bogus": 1})),
            "recall does not take bogus"
        );
        assert_eq!(
            refused(json!({"action": "recall", "query": "  "})),
            "recall needs query as a non-empty string"
        );
        assert_eq!(
            refused(json!({"action": "credit", "used": "A"})),
            "credit needs used as a list of strings"
        );
        assert_eq!(
            refused(json!({"action": "credit", "used": ["A", ""]})),
            "credit needs used as a list of strings"
        );
        assert_eq!(
            refused(json!({"action": "learn", "up": "U"})),
            "learn needs title as a non-empty string"
        );
        assert_eq!(
            refused(
                json!({"action": "learn", "up": "U", "title": "T", "summary": "S", "content": "C", "evidence": "E", "verify": [1]})
            ),
            "learn's verify takes read-only checks as strings"
        );
    }

    #[test]
    fn a_long_answer_is_cut_saying_so_rather_than_silently() {
        let short = "x".repeat(500);
        assert_eq!(cap(&short), short);
        let long = cap(&"x".repeat(30_000));
        assert_eq!(
            long.matches('x').count(),
            MAX_TEXT,
            "it cuts at the cap, not somewhere else"
        );
        assert!(long.contains("cut at") && long.contains("ask for less"));
    }

    #[test]
    fn a_title_in_a_reply_to_ask_is_found_in_recalls_signatures() {
        let t = "[L2] Water before 9 am — Beds are watered. (weight 1.00)";
        assert_eq!(sig_title(t), Some((None, "Water before 9 am".into())));
        assert_eq!(
            sig_title("{Kitchen} [L3] Green tomatoes — chutney"),
            Some((Some("Kitchen".into()), "Green tomatoes".into()))
        );
        assert_eq!(sig_title("   ↑ [L1] Garden Plot"), None);
    }

    #[test]
    fn truthiness_is_pythons() {
        assert!(
            !truthy(None)
                && !truthy(Some(&json!(0)))
                && !truthy(Some(&json!("")))
                && !truthy(Some(&json!([])))
        );
        assert!(truthy(Some(&json!(1))) && truthy(Some(&json!("x"))) && truthy(Some(&json!([0]))));
    }
}
