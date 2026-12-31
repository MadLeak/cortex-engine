//! REM dreaming inside the hub (engine 2.22.0): the questions each note answers (doc2query), written by the local model
//! server (Strata, `CORTEX_STRATA`), on a schedule or on demand, one cortex at a time: scripts/hub_rem.py.
//!
//! Enabled per cortex (`rem_enabled` in `_brain/config.json`, off by default), every `rem_interval_minutes`, for at most
//! `rem_budget_minutes` per run, hottest notes first. A run refuses unless the owner's identity is set, never starts the
//! model server (when it does not answer, the run is skipped and tried again at the next interval), asks the model for the
//! questions in small batches, imports the answers in process (`cortex_index::maint::cmd_questions_import_text`) and
//! commits `_brain/questions.jsonl` as the owner. The model server is spoken to over plain HTTP (the hub carries no TLS
//! client).
use crate::settings::{env_refs, git_run, owner_env, read_config, tail};
use crate::sync::{busy, iso, read_state_at, system_clock, write_state_at, Clock, TICK};
use chrono::{DateTime, FixedOffset};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Notes per model call.
pub const BATCH: usize = 3;
const DEFAULT_STRATA: &str = "http://localhost:8080";
const REM_PROMPT: &str = "For each note below, write 5 English and 5 Spanish questions that a person or an agent would type to find it\nand that it specifically answers. Vary the wording (synonyms, everyday words; at most one question reuses the title),\ninclude one 3-5 word keyword query, one question about a concrete fact (name, number, command, date) and one how/why\nquestion. Spanish ones are natural Latin American Spanish written on their own, not translations; names, commands and\nidentifiers stay as they are. Output only JSON Lines, one per note, nothing else:\n{\"id\": \"<ID as given>\", \"en\": [5 questions], \"es\": [5 questions]}";

/// The model server's address: CORTEX_STRATA, else http://localhost:8080.
pub fn strata_url() -> String {
    std::env::var("CORTEX_STRATA").unwrap_or_else(|_| DEFAULT_STRATA.into())
}

/// The three keys the schedule reads.
pub struct Settings {
    pub enabled: bool,
    pub interval: f64,
    pub budget: f64,
}

pub fn settings(v: &Path) -> Settings {
    let cfg = read_config(v);
    let num = |k: &str, d: f64| match cfg.get(k) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(d),
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        _ => d,
    };
    Settings {
        enabled: cfg.get("rem_enabled") == Some(&Value::Bool(true)),
        interval: num("rem_interval_minutes", 1440.0),
        budget: num("rem_budget_minutes", 30.0),
    }
}

fn state_file(root: &Path) -> PathBuf {
    root.join(".cortex-hub").join("rem-state.json")
}

pub fn read_state(root: &Path) -> Map<String, Value> {
    read_state_at(&state_file(root))
}

pub fn write_state(root: &Path, state: &Map<String, Value>) {
    write_state_at(&state_file(root), "rem-state.json", state);
}

/// HTTP/HTTPS request via `ureq` + `rustls`: returns `(status, body)`.
fn http(
    method: &str,
    url: &str,
    headers: &[(&str, String)],
    body: Option<&str>,
    secs: u64,
) -> Result<(u16, String), String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("only http:// or https:// model servers are supported".into());
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(secs)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut resp = if method.eq_ignore_ascii_case("POST") {
        let mut req = agent.post(url);
        for (k, v) in headers {
            req = req.header(*k, v.as_str());
        }
        req.send(body.unwrap_or("").as_bytes())
    } else {
        let mut req = agent.get(url);
        for (k, v) in headers {
            req = req.header(*k, v.as_str());
        }
        req.call()
    }
    .map_err(|e| e.to_string())?;
    let code = resp.status().as_u16();
    let mut text = String::new();
    let _ = resp.body_mut().as_reader().read_to_string(&mut text);
    Ok((code, text))
}

/// Whether the model server answers /health with status ok.
pub fn strata_up(url: &str) -> bool {
    http("GET", &format!("{url}/health"), &[], None, 5)
        .ok()
        .and_then(|(_, b)| serde_json::from_str::<Value>(&b).ok())
        .is_some_and(|j| j.get("status").and_then(Value::as_str) == Some("ok"))
}

/// The questions the model wrote for these notes, by id: {id: {en: [...], es: [...]}}.
pub fn strata_questions(
    notes: &[Value],
    url: &str,
    key_file: Option<&Path>,
) -> Result<Map<String, Value>, String> {
    let field = |n: &Value, k: &str| n.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let text = format!(
        "{REM_PROMPT}\n\n{}",
        notes
            .iter()
            .map(|n| format!(
                "### ID: {}\nTITLE: {}\nSUMMARY: {}\nTEXT: {}\n",
                field(n, "id"),
                field(n, "title"),
                field(n, "summary"),
                field(n, "text")
            ))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let body = json!({"messages": [{"role": "user", "content": text}], "temperature": 0.7,
        "max_tokens": 700 * notes.len(), "chat_template_kwargs": {"enable_thinking": false}});
    let mut headers = vec![("Content-Type", "application/json".to_string())];
    if let Some(k) = key_file.filter(|k| k.exists()) {
        let key = std::fs::read_to_string(k).map_err(|e| e.to_string())?;
        headers.push(("Authorization", format!("Bearer {}", key.trim())));
    }
    let (code, raw) = http(
        "POST",
        &format!("{url}/v1/chat/completions"),
        &headers,
        Some(&body.to_string()),
        900,
    )?;
    if code >= 400 {
        return Err(format!("HTTP Error {code}"));
    }
    let reply = serde_json::from_str::<Value>(&raw)
        .map_err(|e| e.to_string())?
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .ok_or("KeyError")?
        .to_string();
    let wanted: BTreeSet<String> = notes.iter().map(|n| field(n, "id")).collect();
    let mut got = Map::new();
    let mut rest = reply.as_str();
    while let Some(a) = rest.find('{') {
        let Some(len) = rest[a..].find('}') else {
            break;
        };
        let piece = &rest[a..=a + len];
        if piece[1..].contains('{') {
            rest = &rest[a + 1..];
            continue;
        }
        rest = &rest[a + len + 1..];
        let Ok(Value::Object(d)) = serde_json::from_str::<Value>(piece) else {
            continue;
        };
        let id = match d.get("id") {
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => continue,
        };
        if !wanted.contains(&id) {
            continue;
        }
        let mut langs = Map::new();
        for lang in ["en", "es"] {
            let mut qs: Vec<String> = Vec::new();
            for q in d.get(lang).and_then(Value::as_array).into_iter().flatten() {
                let t = match q {
                    Value::String(s) => s.trim().to_string(),
                    other => other.to_string().trim().to_string(),
                };
                if t.chars().count() > 3 && !qs.contains(&t) {
                    qs.push(t);
                }
            }
            qs.truncate(5);
            langs.insert(lang.into(), json!(qs));
        }
        if langs
            .values()
            .any(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        {
            got.insert(id, Value::Object(langs));
        }
    }
    Ok(got)
}

fn import_questions(v: &Path, payload: &str) -> Result<(bool, String), String> {
    let mut lines = Vec::new();
    match cortex_index::maint::cmd_questions_import_text(v, payload, &mut lines) {
        Ok(code) => Ok((code == 0, lines.join("\n"))),
        Err(e) => Ok((false, e.msg)),
    }
}

/// Commits `_brain/questions.jsonl` as the owner (and only as the owner).
fn commit_questions(v: &Path, count: usize) -> String {
    let Some(env) = owner_env() else {
        return "not committed: set CORTEX_GIT_NAME and CORTEX_GIT_EMAIL".into();
    };
    if git_run(v, &["rev-parse", "--is-inside-work-tree"], &[])
        .out
        .trim()
        != "true"
    {
        return "not committed: not a git repository".into();
    }
    if !git_run(v, &["diff", "--cached", "--name-only"], &[])
        .out
        .trim()
        .is_empty()
    {
        return "not committed: something else is staged".into();
    }
    git_run(v, &["add", "--", "_brain/questions.jsonl"], &[]);
    let r = git_run(
        v,
        &[
            "commit",
            "-q",
            "-m",
            &format!("rem: questions for {count} notes"),
        ],
        &env_refs(&env),
    );
    if r.ok {
        "committed as the owner".into()
    } else {
        format!(
            "not committed: {}",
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
}

/// One run on one cortex. Returns {t, done, left, result}; never raises for an expected refusal.
pub fn dream(
    v: &Path,
    minutes: f64,
    strata: Option<&str>,
    key: Option<&Path>,
    t: &str,
) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("t".into(), json!(t));
    out.insert("done".into(), json!(0));
    out.insert("left".into(), json!(0));
    let skip = |mut out: Map<String, Value>, why: String| {
        out.insert("result".into(), json!(why));
        out
    };
    let url = strata.map_or_else(strata_url, String::from);
    if owner_env().is_none() {
        return skip(out, "skipped: set CORTEX_GIT_NAME and CORTEX_GIT_EMAIL (what REM writes is committed as the owner)".into());
    }
    if busy(v) {
        return skip(out, "skipped: git is busy in this cortex".into());
    }
    if !strata_up(&url) {
        return skip(
            out,
            format!("skipped: the model server does not answer at {url}"),
        );
    }
    let mut todo = match cortex_index::maint::questions_todo_for_rem(v) {
        Ok(list) => list,
        Err(_) => return skip(
            out,
            "skipped: this cortex's engine cannot list its questions (needs engine 2.7.0 or newer)"
                .into(),
        ),
    };
    todo.sort_by(|a, b| {
        let w = |n: &Value| n.get("w").and_then(Value::as_f64).unwrap_or(0.0);
        w(b).partial_cmp(&w(a)).unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut got: Map<String, Value> = Map::new();
    let (deadline, mut failed) = (
        Instant::now() + Duration::from_secs_f64(minutes * 60.0),
        0usize,
    );
    let mut error: Option<String> = None;
    for batch in todo.chunks(BATCH) {
        if Instant::now() >= deadline {
            break;
        }
        let answers = match strata_questions(batch, &url, key) {
            Ok(a) => a,
            Err(e) => {
                error = Some(format!("model call failed ({e}); stopped"));
                break;
            }
        };
        let id_of = |n: &Value| {
            n.get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        failed += batch
            .iter()
            .filter(|n| !answers.contains_key(&id_of(n)))
            .count();
        let done: Vec<String> = batch
            .iter()
            .map(id_of)
            .filter(|i| answers.contains_key(i))
            .collect();
        for (k, x) in answers {
            got.insert(k, x);
        }
        if !done.is_empty() {
            let note = format!("REM {} notes", got.len());
            let mut lines = Vec::new();
            let _ = cortex_index::maint::cmd_activity(
                v,
                &cortex_index::maint::ActivityArgs {
                    event: "dreamed".into(),
                    nodes: Some(done.join("\n")),
                    note: Some(note),
                    alarm: false,
                },
                &mut lines,
            );
        }
    }
    let mut commit = None;
    if !got.is_empty() {
        let lines: String = got
            .iter()
            .map(|(k, x)| {
                let mut m = Map::new();
                m.insert("id".into(), json!(k));
                if let Value::Object(o) = x {
                    m.extend(o.clone());
                }
                format!(
                    "{}\n",
                    cortex_hub::pyjson::dumps(&Value::Object(m), false, None)
                )
            })
            .collect();
        let imp = import_questions(v, &lines);
        match imp {
            Ok((true, _)) => commit = Some(commit_questions(v, got.len())),
            Ok((false, text)) => {
                return skip(
                    out,
                    format!("the engine refused the questions: {}", tail(&text, 300)),
                )
            }
            Err(e) => return skip(out, format!("the engine refused the questions: {e}")),
        }
    }
    let left = todo.len() - got.len();
    out.insert("done".into(), json!(got.len()));
    out.insert("left".into(), json!(left));
    let mut result = format!("dreamed {} notes", got.len());
    if failed > 0 {
        result.push_str(&format!(", {failed} unparsed"));
    }
    result.push_str(&format!(", {left} left"));
    if let Some(e) = &error {
        result.push_str(&format!(" ({e})"));
    }
    if let Some(c) = &commit {
        result.push_str(&format!("; {c}"));
    }
    if let Some(e) = error {
        out.insert("error".into(), json!(e));
    }
    if let Some(c) = commit {
        out.insert("commit".into(), json!(c));
    }
    out.insert("result".into(), json!(result));
    out
}

/// What one run of a dream is: the real one, or a test's. It gets the vault and its budget in minutes.
pub type Runner = Arc<dyn Fn(&Path, f64) -> Map<String, Value> + Send + Sync>;

/// Runs the cortexes whose REM is on, when their interval is up, one run at a time; also on demand.
pub struct Scheduler {
    root: PathBuf,
    listing: Arc<dyn Fn() -> Vec<(String, PathBuf)> + Send + Sync>,
    runner: Runner,
    clock: Clock,
    running: Mutex<BTreeSet<String>>,
}

impl Scheduler {
    pub fn new(
        root: PathBuf,
        listing: Arc<dyn Fn() -> Vec<(String, PathBuf)> + Send + Sync>,
    ) -> Scheduler {
        let clock = system_clock();
        let c = clock.clone();
        let runner: Runner =
            Arc::new(move |v: &Path, minutes: f64| dream(v, minutes, None, None, &iso(c())));
        Scheduler {
            root,
            listing,
            runner,
            clock,
            running: Mutex::new(BTreeSet::new()),
        }
    }

    /// A scheduler that asks this clock the time and runs this instead of a dream.
    pub fn with(mut self, clock: Clock, runner: Runner) -> Scheduler {
        self.clock = clock;
        self.runner = runner;
        self
    }

    fn running(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn due(&self, v: &Path, last: Option<&str>) -> bool {
        let s = settings(v);
        if !s.enabled {
            return false;
        }
        let Some(last) = last.filter(|l| !l.is_empty()) else {
            return true;
        };
        match DateTime::<FixedOffset>::parse_from_rfc3339(last) {
            Ok(t) => ((self.clock)() - t).num_milliseconds() as f64 / 1000.0 >= s.interval * 60.0,
            Err(_) => true,
        }
    }

    /// Dreams one cortex now. None when it is already dreaming. `reserved`: the caller already marked it running.
    pub fn run(
        &self,
        name: &str,
        v: &Path,
        manual: bool,
        reserved: bool,
    ) -> Option<Map<String, Value>> {
        if !reserved && !self.running().insert(name.to_string()) {
            return None;
        }
        let mut res = (self.runner)(v, settings(v).budget);
        res.insert("manual".into(), json!(manual));
        let mut st = read_state(&self.root);
        st.insert(name.to_string(), Value::Object(res.clone()));
        write_state(&self.root, &st); // the result is on disk before the cortex stops counting as running
        self.running().remove(name);
        Some(res)
    }

    /// On demand, in the background: false when this cortex is already dreaming. It counts as running at once.
    pub fn start_now(self: &Arc<Self>, name: &str, v: &Path) -> bool {
        if !self.running().insert(name.to_string()) {
            return false;
        }
        let (me, name, v) = (self.clone(), name.to_string(), v.to_path_buf());
        std::thread::spawn(move || {
            me.run(&name, &v, true, true);
        });
        true
    }

    /// One look at the schedule.
    pub fn tick(&self) {
        for (name, v) in (self.listing)() {
            if self.running().contains(&name) {
                continue;
            }
            let st = read_state(&self.root);
            let last = st
                .get(&name)
                .and_then(|x| x.get("t"))
                .and_then(Value::as_str);
            if self.due(&v, last) {
                self.run(&name, &v, false, false);
            }
        }
    }

    pub fn start(self: &Arc<Self>) {
        let me = self.clone();
        std::thread::spawn(move || loop {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| me.tick()));
            std::thread::sleep(Duration::from_secs_f64(TICK));
        });
    }

    pub fn status(&self, name: &str, v: &Path) -> Value {
        let s = settings(v);
        let st = read_state(&self.root);
        let last = st.get(name).cloned().unwrap_or(json!({}));
        let get = |k: &str| last.get(k).cloned().unwrap_or(Value::Null);
        let num = |x: f64| {
            if x.fract() == 0.0 {
                json!(x as i64)
            } else {
                json!(x)
            }
        };
        json!({"enabled": s.enabled, "interval": num(s.interval), "running": self.running().contains(name),
            "last": get("t"), "result": get("result"), "model": strata_url()})
    }
}
