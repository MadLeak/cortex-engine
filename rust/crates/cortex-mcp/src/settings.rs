//! A cortex's settings, as the hub's Settings dialog reads and changes them: scripts/hub_settings.py. On this machine only,
//! one cortex at a time, every change explicit: the config keys the engine reads (written to `_brain/config.json` and
//! committed as the owner), the git remote's URL, a push token (kept out of git, never sent back to a browser), "Save to
//! remote", the MCP token's rotation and the cortex's deletion with its exact name typed in.
use crate::gitcommit::{commit_paths, git};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// `PUSH_TOKEN`: where a cortex keeps its own push token, relative to the vault.
pub const PUSH_TOKEN: [&str; 3] = ["_brain", "state", "remote.token"];
/// A file mounted read-only from outside the vaults folder (compose.yaml).
pub const SECRET_PUSH_TOKEN: &str = "/run/secrets/push.token";

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Slug,
    Int,
    Bool,
}

/// key, kind, low, high, what it does: the keys the engine reads from `_brain/config.json`, in the dialog's order.
const CONFIG: [(&str, Kind, i64, i64, &str); 14] = [
    (
        "vault",
        Kind::Text,
        1,
        48,
        "the cortex's name, as panels and the agent see it (its folder stays)",
    ),
    (
        "learner",
        Kind::Slug,
        1,
        32,
        "the agent that learns here: its learnings and commits carry this name",
    ),
    (
        "auto_idle_minutes",
        Kind::Int,
        5,
        1440,
        "minutes without a call before a fallback session closes",
    ),
    (
        "half_life_days",
        Kind::Int,
        1,
        3650,
        "days for an unused node's weight to halve",
    ),
    (
        "confirm_sessions",
        Kind::Int,
        1,
        20,
        "sessions in which a provisional learning must help before it becomes a seed",
    ),
    (
        "confirm_min_days",
        Kind::Int,
        0,
        60,
        "days those sessions must span at least",
    ),
    (
        "max_provisional",
        Kind::Int,
        1,
        500,
        "provisional learnings allowed to wait; past it, learnings go to _inbox",
    ),
    (
        "ideas_min_count",
        Kind::Int,
        2,
        50,
        "nodes a word must recur in before the ideas miner proposes a concept for it",
    ),
    (
        "rem_enabled",
        Kind::Bool,
        0,
        1,
        "dream the questions each note answers on a schedule (needs the local model server)",
    ),
    (
        "rem_interval_minutes",
        Kind::Int,
        15,
        10080,
        "minutes between two dreaming runs",
    ),
    (
        "rem_budget_minutes",
        Kind::Int,
        1,
        240,
        "most minutes one dreaming run may take",
    ),
    (
        "sync_enabled",
        Kind::Bool,
        0,
        1,
        "keep this cortex in step with its remote: commit what changed here, pull, push",
    ),
    (
        "sync_interval_minutes",
        Kind::Int,
        1,
        1440,
        "minutes between two syncs",
    ),
    (
        "sync_idle_minutes",
        Kind::Int,
        5,
        10080,
        "minutes without a sync after which a task starting here pulls first",
    ),
];

/// The engine's own defaults for the keys it reads.
pub fn default_of(key: &str) -> Option<Value> {
    Some(match key {
        "auto_idle_minutes" => json!(30),
        "half_life_days" => json!(30),
        "confirm_sessions" => json!(3),
        "confirm_min_days" => json!(2),
        "max_provisional" => json!(50),
        "ideas_min_count" => json!(4),
        "rem_enabled" => json!(false),
        "rem_interval_minutes" => json!(1440),
        "rem_budget_minutes" => json!(30),
        "sync_enabled" => json!(false),
        "sync_interval_minutes" => json!(10),
        "sync_idle_minutes" => json!(30),
        _ => return None,
    })
}

fn config_keys() -> impl Iterator<Item = &'static (&'static str, Kind, i64, i64, &'static str)> {
    CONFIG.iter()
}

fn slug_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^[\w-]+$").expect("a valid pattern"))
}

fn text_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9 ._-]*$").expect("a valid pattern"))
}

fn remote_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"^(?:https://[A-Za-z0-9.-]+(?::\d+)?/[\w.~/-]+?(?:\.git)?|git@[A-Za-z0-9.-]+:[\w.~/-]+?(?:\.git)?)$")
            .expect("a valid pattern")
    })
}

/// What `git -C vault args` printed, as Python's `hub_settings.git` gives it: (return code, stdout, stderr).
pub struct Git {
    pub ok: bool,
    pub out: String,
    pub err: String,
}

pub fn git_run(v: &Path, args: &[&str], env: &[(&str, &str)]) -> Git {
    match git(v, args, env) {
        Some((ok, out, err)) => Git { ok, out, err },
        None => Git {
            ok: false,
            out: String::new(),
            err: "git did not run".into(),
        },
    }
}

/// The owner's identity as the environment git reads it, or None when the hub does not know who the owner is.
pub fn owner_env() -> Option<Vec<(String, String)>> {
    let env_of = |k: &str| std::env::var(k).unwrap_or_default();
    let (name, email) = (env_of("CORTEX_GIT_NAME"), env_of("CORTEX_GIT_EMAIL"));
    if name.is_empty() || email.is_empty() {
        return None;
    }
    Some(vec![
        ("GIT_AUTHOR_NAME".into(), name.clone()),
        ("GIT_AUTHOR_EMAIL".into(), email.clone()),
        ("GIT_COMMITTER_NAME".into(), name),
        ("GIT_COMMITTER_EMAIL".into(), email),
    ])
}

pub fn env_refs(env: &[(String, String)]) -> Vec<(&str, &str)> {
    env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

/// What Python's `text=True` reads from a subprocess: UTF-8 with replacement, every line ending a "\n".
pub fn py_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

/// The last `n` characters of the trimmed text.
pub fn tail(s: &str, n: usize) -> String {
    let c: Vec<char> = s.trim().chars().collect();
    c[c.len().saturating_sub(n)..].iter().collect()
}

/// `_brain/config.json` as an object ({} when it is missing or is not one).
pub fn read_config(v: &Path) -> Map<String, Value> {
    match std::fs::read(v.join("_brain").join("config.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    {
        Some(Value::Object(o)) => o,
        _ => Map::new(),
    }
}

pub fn push_token_path(v: &Path) -> PathBuf {
    PUSH_TOKEN.iter().fold(v.to_path_buf(), |p, s| p.join(s))
}

/// One token for every cortex: the file CORTEX_PUSH_TOKEN_FILE names (default /run/secrets/push.token), else
/// `<vaults>/.cortex-hub/push.token`. Used when the cortex has none of its own.
pub fn shared_token(v: &Path) -> String {
    let named = std::env::var("CORTEX_PUSH_TOKEN_FILE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| SECRET_PUSH_TOKEN.into());
    let beside = v
        .parent()
        .map(|p| p.join(".cortex-hub").join("push.token"))
        .unwrap_or_default();
    for p in [PathBuf::from(named), beside] {
        if let Ok(t) = std::fs::read_to_string(&p) {
            let t = t.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    String::new()
}

fn own_token(v: &Path) -> String {
    std::fs::read_to_string(push_token_path(v))
        .map(|t| t.trim().to_string())
        .unwrap_or_default()
}

/// Ideas from the miner still waiting in `_inbox` for the curator.
pub fn ideas_waiting(v: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(v.join("_inbox")) else {
        return 0;
    };
    rd.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
        .filter(|e| {
            std::fs::read(e.path()).is_ok_and(|b| {
                let head: String = String::from_utf8_lossy(&b).chars().take(600).collect();
                head.contains("\nidea: \"")
            })
        })
        .count()
}

/// What the dialog shows. Secrets are never sent: only whether a push token is set.
pub fn read(v: &Path, scope: &str) -> Value {
    let cfg = read_config(v);
    let mut config = Map::new();
    for (k, ..) in config_keys() {
        let val = cfg
            .get(*k)
            .cloned()
            .or_else(|| default_of(k))
            .unwrap_or(json!(""));
        config.insert((*k).into(), val);
    }
    let empty = match config.get("vault") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => !b,
        Some(Value::Number(n)) => n.as_f64() == Some(0.0),
        Some(Value::String(t)) => t.is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::Object(o)) => o.is_empty(),
    };
    if empty {
        config.insert(
            "vault".into(),
            json!(v.file_name().unwrap_or_default().to_string_lossy()),
        );
    }
    let mut help = Map::new();
    for (k, _, _, _, what) in config_keys() {
        help.insert((*k).into(), json!(what));
    }
    let in_git = git_run(v, &["rev-parse", "--is-inside-work-tree"], &[])
        .out
        .trim()
        == "true";
    let remote = if in_git {
        git_run(v, &["remote", "get-url", "origin"], &[])
            .out
            .trim()
            .to_string()
    } else {
        String::new()
    };
    let mut out = Map::new();
    out.insert(
        "folder".into(),
        json!(v.file_name().unwrap_or_default().to_string_lossy()),
    );
    out.insert("config".into(), Value::Object(config));
    out.insert("help".into(), Value::Object(help));
    out.insert("scope".into(), json!(scope));
    out.insert(
        "schema".into(),
        cfg.get("schema").cloned().unwrap_or(json!(0)),
    );
    out.insert(
        "layers".into(),
        cfg.get("layers").cloned().unwrap_or(json!(3)),
    );
    out.insert("ideas_waiting".into(), json!(ideas_waiting(v)));
    out.insert("git".into(), json!(in_git));
    out.insert("remote".into(), json!(remote));
    out.insert(
        "push_token".into(),
        json!(
            (push_token_path(v).is_file() && !own_token(v).is_empty())
                || !shared_token(v).is_empty()
        ),
    );
    if in_git {
        let one = |args: &[&str]| git_run(v, args, &[]);
        out.insert(
            "branch".into(),
            json!(one(&["rev-parse", "--abbrev-ref", "HEAD"]).out.trim()),
        );
        out.insert(
            "uncommitted".into(),
            json!(one(&["status", "--porcelain"])
                .out
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count()),
        );
        out.insert(
            "last_commit".into(),
            json!(one(&["log", "-1", "--format=%h %an · %s · %cr"]).out.trim()),
        );
        let up = one(&["rev-list", "--count", "@{u}..HEAD"]);
        out.insert(
            "unpushed".into(),
            if up.ok {
                json!(up.out.trim().parse::<i64>().unwrap_or(0))
            } else {
                Value::Null
            },
        );
        out.insert(
            "commits".into(),
            json!(one(&["rev-list", "--count", "HEAD"])
                .out
                .trim()
                .parse::<i64>()
                .unwrap_or(0)),
        );
    }
    Value::Object(out)
}

/// Python's `str(value)` for the JSON values a request can carry.
fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => n.to_string(),
        other => cortex_hub::pyjson::dumps(other, false, None),
    }
}

/// `int(val)` of a JSON value, or None where Python raises.
fn py_int(v: &Value) -> Option<i64> {
    match v {
        Value::Bool(b) => Some(i64::from(*b)),
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)),
        Value::String(s) => s.trim().replace('_', "").parse::<i64>().ok(),
        _ => None,
    }
}

/// `a == b` as Python compares what a config file and a request hold (1 is True, 3.0 is 3).
fn py_eq(a: &Value, b: &Value) -> bool {
    let num = |v: &Value| match v {
        Value::Bool(x) => Some(f64::from(u8::from(*x))),
        Value::Number(n) => n.as_f64(),
        _ => None,
    };
    match (num(a), num(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// Validates and writes the config keys that changed, then commits `_brain/config.json` as the owner (when it had no
/// uncommitted edits of its own and nothing else is staged). Err = a bad value.
pub fn save(v: &Path, changes: &Map<String, Value>) -> Result<String, String> {
    let mut cfg = read_config(v);
    let mut changed: Vec<(String, Value)> = Vec::new();
    for (k, val) in changes {
        let Some((_, kind, low, high, _)) = config_keys().find(|c| c.0 == k) else {
            return Err(format!("unknown setting {k}"));
        };
        let val = match kind {
            Kind::Bool => {
                let on = match val {
                    Value::Bool(b) => Some(*b),
                    Value::Number(n) if n.as_f64() == Some(1.0) => Some(true),
                    Value::Number(n) if n.as_f64() == Some(0.0) => Some(false),
                    Value::String(s) if s == "true" || s == "on" => Some(true),
                    Value::String(s) if s == "false" || s == "off" => Some(false),
                    _ => None,
                };
                match on {
                    Some(b) => json!(b),
                    None => return Err(format!("{k}: on or off")),
                }
            }
            Kind::Int => {
                let Some(n) = py_int(val) else {
                    return Err(format!("{k}: a whole number"));
                };
                if !(*low..=*high).contains(&n) {
                    return Err(format!("{k}: between {low} and {high}"));
                }
                json!(n)
            }
            Kind::Text | Kind::Slug => {
                let s = py_str(val).trim().to_string();
                let len = s.chars().count() as i64;
                if !(*low..=*high).contains(&len) {
                    return Err(format!("{k}: {low} to {high} characters"));
                }
                if *kind == Kind::Slug && !slug_re().is_match(&s) {
                    return Err(format!("{k}: letters, digits, dashes or underscores"));
                }
                if *kind == Kind::Text && !text_re().is_match(&s) {
                    return Err(format!(
                        "{k}: letters, digits, spaces, dots, dashes or underscores"
                    ));
                }
                json!(s)
            }
        };
        let have = cfg.get(k).cloned().or_else(|| default_of(k));
        if !have.as_ref().is_some_and(|h| py_eq(h, &val)) {
            changed.push((k.clone(), val));
        }
    }
    if changed.is_empty() {
        return Ok("nothing changed".into());
    }
    let dirty = !git_run(
        v,
        &["status", "--porcelain", "--", "_brain/config.json"],
        &[],
    )
    .out
    .trim()
    .is_empty();
    for (k, val) in &changed {
        cfg.insert(k.clone(), val.clone());
    }
    let path = v.join("_brain").join("config.json");
    let text = format!(
        "{}\n",
        cortex_hub::pyjson::dumps(&Value::Object(cfg.clone()), false, Some(2))
    );
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    let what = changed
        .iter()
        .map(|(k, x)| format!("{k} = {}", py_display(x)))
        .collect::<Vec<_>>()
        .join(", ");
    let env = owner_env();
    let staged = !git_run(v, &["diff", "--cached", "--name-only"], &[])
        .out
        .trim()
        .is_empty();
    if dirty || env.is_none() || staged {
        return Ok(format!(
            "saved {what} (not committed: {}",
            if dirty {
                "config.json already had edits of its own)"
            } else if env.is_none() {
                "set CORTEX_GIT_NAME and CORTEX_GIT_EMAIL)"
            } else {
                "something else is staged)"
            }
        ));
    }
    git_run(v, &["add", "--", "_brain/config.json"], &[]);
    let env = owner_env().unwrap_or_default();
    let r = git_run(
        v,
        &["commit", "-q", "-m", &format!("config: {what}")],
        &env_refs(&env),
    );
    Ok(format!(
        "saved {what}{}",
        if r.ok {
            String::new()
        } else {
            format!(
                " (not committed: {})",
                tail(
                    if r.err.trim().is_empty() {
                        &r.out
                    } else {
                        &r.err
                    },
                    200
                )
            )
        }
    ))
}

/// `f"{x}"` of a validated value: True, 30, text.
fn py_display(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => py_str(other),
    }
}

/// `find_ideas`'s caller needs the Python interpreter the engine's scripts run on: CORTEX_PYTHON, else python3, else python.
pub fn python() -> String {
    static P: OnceLock<String> = OnceLock::new();
    P.get_or_init(|| {
        let mut tries: Vec<String> = Vec::new();
        if let Ok(p) = std::env::var("CORTEX_PYTHON") {
            if !p.is_empty() {
                tries.push(p);
            }
        }
        tries.push("python3".into());
        tries.push("python".into());
        for t in &tries {
            if Command::new(t)
                .args(["-c", "import sys"])
                .output()
                .is_ok_and(|o| o.status.success())
            {
                return t.clone();
            }
        }
        "python3".into()
    })
    .clone()
}

/// The ideas miner (`brain.py ideas`): notes in `_inbox` for the curator, never in the graph; committed as the owner.
pub fn find_ideas(v: &Path) -> Result<String, String> {
    if owner_env().is_none() {
        return Err(
            "set CORTEX_GIT_NAME and CORTEX_GIT_EMAIL: what the miner writes is committed as you"
                .into(),
        );
    }
    let cfg = read_config(v);
    let min = cfg
        .get("ideas_min_count")
        .cloned()
        .or_else(|| default_of("ideas_min_count"))
        .map_or_else(|| "4".into(), |x| py_str(&x));
    let out = Command::new(python())
        .arg(v.join("_brain/scripts/brain.py"))
        .arg("--vault")
        .arg(v)
        .args(["ideas", "--min-count", &min])
        .current_dir(v.parent().unwrap_or(Path::new(".")))
        .output()
        .map_err(|e| e.to_string())?;
    let text = format!("{}{}", py_text(&out.stdout), py_text(&out.stderr));
    let text = text.trim();
    if !out.status.success() {
        return Err(format!(
            "the ideas miner failed (needs engine 2.23.0 or newer):\n{}",
            tail(text, 600)
        ));
    }
    let first = text.lines().next().unwrap_or("ideas: nothing");
    if first.contains(" 0 written") {
        return Ok(first.to_string());
    }
    Ok(format!(
        "{first}; {}",
        commit_paths(
            v,
            &["_inbox", "_log/ideas.jsonl"],
            "ideas: candidates for the curator"
        )
    ))
}

/// The vault's own git remote: set, changed or removed. Nothing on the forge changes.
pub fn set_remote(v: &Path, url: &str) -> Result<String, String> {
    let url = url.trim();
    if git_run(v, &["rev-parse", "--is-inside-work-tree"], &[])
        .out
        .trim()
        != "true"
    {
        return Err("this cortex is not a git repository".into());
    }
    let have = git_run(v, &["remote", "get-url", "origin"], &[])
        .out
        .trim()
        .to_string();
    if url.is_empty() {
        if !have.is_empty() {
            git_run(v, &["remote", "remove", "origin"], &[]);
        }
        return Ok("remote removed (only from this vault's git config)".into());
    }
    let with_creds = url.starts_with("https://")
        && url[8..]
            .split('/')
            .next()
            .is_some_and(|host| host.contains('@'));
    if !remote_re().is_match(url) || with_creds {
        return Err("remote: https://host/owner/repo.git or git@host:owner/repo.git, with no credentials in it".into());
    }
    git_run(
        v,
        &[
            "remote",
            if have.is_empty() { "add" } else { "set-url" },
            "origin",
            url,
        ],
        &[],
    );
    Ok(format!("remote set to {url}"))
}

/// The push token for this vault's remote, kept in `_brain/state/remote.token` (out of git).
pub fn set_push_token(v: &Path, token: &str) -> Result<String, String> {
    let token = token.trim();
    let p = push_token_path(v);
    if token.is_empty() {
        let _ = std::fs::remove_file(&p);
        return Ok("push token removed".into());
    }
    if token.chars().count() > 512 || !token.chars().all(|c| ('\x21'..='\x7e').contains(&c)) {
        return Err("push token: one line of printable characters".into());
    }
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(&p, format!("{token}\n")).map_err(|e| e.to_string())?;
    // a vault whose .gitignore lacks the line (hand-edited, old, restored) would commit the token
    crate::token::keep_ignored(
        v,
        "the push token, never committed",
        "_brain/state/remote.token",
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
    }
    Ok("push token saved (in this vault's _brain/state/remote.token, never committed)".into())
}

/// Standard base64 with padding (`base64.b64encode`).
pub fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(char::from(T[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Save to remote: `git push` of the current branch to origin, with the vault's push token, and the vault's own pre-push
/// hook (which refuses a public repository). The token travels in one HTTP header, never in a URL or a config file; any
/// trace of it is scrubbed from the answer. Ok(message); Err(Ok) is a bad request, Err(Err) a failure of the push.
pub fn push(v: &Path) -> Result<String, Failure> {
    let remote = git_run(v, &["remote", "get-url", "origin"], &[])
        .out
        .trim()
        .to_string();
    if remote.is_empty() {
        return Err(Failure::Bad("set a remote first".into()));
    }
    if !remote.starts_with("https://") {
        return Err(Failure::Bad(
            "the hub pushes over https only (ssh keys stay on your machine): use an https remote"
                .into(),
        ));
    }
    let own = own_token(v);
    let token = if own.is_empty() { shared_token(v) } else { own };
    if token.is_empty() {
        return Err(Failure::Bad("set a push token first".into()));
    }
    let basic = b64(format!("x-access-token:{token}").as_bytes());
    let header = format!("http.extraHeader=Authorization: Basic {basic}");
    let r = git_run(
        v,
        &[
            "-c",
            "credential.helper=",
            "-c",
            &header,
            "push",
            "-u",
            "origin",
            "HEAD",
        ],
        &[("GIT_TERMINAL_PROMPT", "0")],
    );
    let text = format!("{}\n{}", r.out, r.err)
        .replace(&token, "<token>")
        .replace(&basic, "<token>");
    let text = text.trim();
    if !r.ok {
        return Err(Failure::Failed(format!(
            "push failed:\n{}",
            tail(text, 1500)
        )));
    }
    Ok(format!("saved to remote\n{}", tail(text, 800)))
}

/// Why an action did not happen: the request was wrong (a 400) or the work failed (a 500).
#[derive(Debug)]
pub enum Failure {
    Bad(String),
    Failed(String),
}

/// Deletes the cortex for good: its whole folder (notes, history, tokens). Only with its exact folder name typed.
pub fn delete(v: &Path, typed: &str) -> Result<String, Failure> {
    let name = v
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if typed != name {
        return Err(Failure::Bad(format!(
            "type the cortex's exact name, \"{name}\", to delete it"
        )));
    }
    remove_all(v).map_err(|e| Failure::Failed(e.to_string()))?;
    Ok(format!("{name} deleted"))
}

/// `shutil.rmtree` with git's read-only objects made writable first.
fn remove_all(p: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(p) {
        Ok(()) => Ok(()),
        Err(_) => {
            fn unlock(p: &Path) {
                if let Ok(rd) = std::fs::read_dir(p) {
                    for e in rd.flatten() {
                        let q = e.path();
                        if let Ok(md) = std::fs::metadata(&q) {
                            let mut perm = md.permissions();
                            #[allow(clippy::permissions_set_readonly_false)]
                            perm.set_readonly(false);
                            let _ = std::fs::set_permissions(&q, perm);
                            if md.is_dir() {
                                unlock(&q);
                            }
                        }
                    }
                }
            }
            unlock(p);
            std::fs::remove_dir_all(p)
        }
    }
}
