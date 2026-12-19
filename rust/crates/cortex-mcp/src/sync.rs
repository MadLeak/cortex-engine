//! Keep a cortex in step with its remote: scripts/hub_sync.py. It starts from the latest and never holds a change only on
//! this machine. One cycle, for a cortex that turned sync on in Settings (`sync_enabled`): what changed here is committed
//! as the owner (through the vault's own pre-commit hook), the remote is fetched (a remote that moved is fast-forwarded,
//! or the local commits are rebased on it) and what is ahead is pushed (https only, the token in one HTTP header).
//! Nothing is ever forced; a rebase that conflicts is aborted and reported in Settings. No model, no network except the
//! remote.
use crate::settings::{
    b64, env_refs, git_run, owner_env, push_token_path, read_config, shared_token, tail,
};
use chrono::{DateTime, FixedOffset, Local};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Seconds between looks at the schedule.
pub const TICK: f64 = 60.0;
/// A failed cycle is tried again this soon, not after the whole interval.
pub const RETRY_MINUTES: i64 = 2;
/// An agent's own folder inside the vault is never a note.
const EXCLUDE: [&str; 2] = [
    ":(exclude).claude",
    ":(exclude)_brain/state/*.token", // a token is never committed, whatever .gitignore says
];

static REQUIRE_HTTPS: AtomicBool = AtomicBool::new(true);

/// Tests turn the https rule off to use a local bare repository as the remote.
pub fn set_require_https(on: bool) {
    REQUIRE_HTTPS.store(on, Ordering::SeqCst);
}

pub fn require_https() -> bool {
    REQUIRE_HTTPS.load(Ordering::SeqCst)
}

/// What the schedule asks the time of: the real clock, or a test's own.
pub type Clock = Arc<dyn Fn() -> DateTime<FixedOffset> + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| Local::now().fixed_offset())
}

/// `datetime.now().astimezone().isoformat(timespec="seconds")`.
pub fn iso(t: DateTime<FixedOffset>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

/// The three keys the schedule reads: (enabled, interval minutes, idle minutes).
pub struct Settings {
    pub enabled: bool,
    pub interval: f64,
    pub idle: f64,
}

pub fn settings(v: &Path) -> Settings {
    let cfg = read_config(v);
    let get = |k: &str, d: f64| num(cfg.get(k)).unwrap_or(d);
    Settings {
        // Python tests `is True`: only the boolean counts
        enabled: cfg.get("sync_enabled") == Some(&Value::Bool(true)),
        interval: get("sync_interval_minutes", 10.0),
        idle: get("sync_idle_minutes", 30.0),
    }
}

pub fn state_path(root: &Path) -> PathBuf {
    root.join(".cortex-hub").join("sync-state.json")
}

pub fn read_state(root: &Path) -> Map<String, Value> {
    read_state_at(&state_path(root))
}

pub fn write_state(root: &Path, state: &Map<String, Value>) {
    write_state_at(&state_path(root), "sync-state.json", state);
}

/// A schedule's results by cortex, from the file ({} when it is missing or is not an object).
pub fn read_state_at(p: &Path) -> Map<String, Value> {
    match std::fs::read(p)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    {
        Some(Value::Object(o)) => o,
        _ => Map::new(),
    }
}

/// Written through a temporary file beside it, so a reader never sees half of it.
pub fn write_state_at(p: &Path, name: &str, state: &Map<String, Value>) {
    let text = format!(
        "{}\n",
        cortex_hub::pyjson::dumps(&Value::Object(state.clone()), false, Some(1))
    );
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, p);
    }
}

/// A git operation in flight: leave the vault alone this round.
pub fn busy(v: &Path) -> bool {
    let g = v.join(".git");
    [
        "index.lock",
        "MERGE_HEAD",
        "rebase-merge",
        "rebase-apply",
        "CHERRY_PICK_HEAD",
    ]
    .iter()
    .any(|x| g.join(x).exists())
}

/// The vault's own push token, else the shared one; "" when there is none.
pub fn token(v: &Path) -> String {
    let t = std::fs::read_to_string(push_token_path(v))
        .map(|t| t.trim().to_string())
        .unwrap_or_default();
    if t.is_empty() {
        shared_token(v)
    } else {
        t
    }
}

/// git in the vault, with the token (if any) in one header and scrubbed from what comes back: (failed, text).
fn run(v: &Path, args: &[&str], secret: &str, env: &[(String, String)]) -> (bool, String) {
    let mut full: Vec<String> = Vec::new();
    let mut basic = String::new();
    if !secret.is_empty() {
        basic = b64(format!("x-access-token:{secret}").as_bytes());
        full.extend([
            "-c".into(),
            "credential.helper=".into(),
            "-c".into(),
            format!("http.extraHeader=Authorization: Basic {basic}"),
        ]);
    }
    full.extend(args.iter().map(|s| (*s).to_string()));
    let refs: Vec<&str> = full.iter().map(String::as_str).collect();
    let mut e: Vec<(&str, &str)> = vec![("GIT_TERMINAL_PROMPT", "0")];
    e.extend(env_refs(env));
    let r = git_run(v, &refs, &e);
    let mut text = format!("{}\n{}", r.out, r.err).trim().to_string();
    for s in [secret, basic.as_str()] {
        if !s.is_empty() {
            text = text.replace(s, "<token>");
        }
    }
    (!r.ok, text)
}

/// Commit what changed here as the owner: (committed, problem). A problem stops the cycle before it pulls.
fn commit_local(v: &Path) -> (bool, String) {
    if git_run(v, &["status", "--porcelain"], &[])
        .out
        .trim()
        .is_empty()
    {
        return (false, String::new());
    }
    let Some(env) = owner_env() else {
        return (
            false,
            "not synced: set CORTEX_GIT_NAME and CORTEX_GIT_EMAIL".into(),
        );
    };
    if !git_run(v, &["diff", "--cached", "--name-only"], &[])
        .out
        .trim()
        .is_empty()
    {
        return (false, "not synced: something else is staged".into());
    }
    git_run(v, &["add", "-A", "--", ".", EXCLUDE[0], EXCLUDE[1]], &[]);
    let n = git_run(v, &["diff", "--cached", "--name-only"], &[])
        .out
        .split_whitespace()
        .count();
    if n == 0 {
        return (false, String::new());
    }
    let msg = format!(
        "sync: {n} change{} saved by the hub",
        if n != 1 { "s" } else { "" }
    );
    let r = git_run(v, &["commit", "-q", "-m", &msg], &env_refs(&env));
    if !r.ok {
        git_run(v, &["reset", "-q"], &[]); // the hook refused it (lint): leave nothing staged, report why
        let why = if r.err.trim().is_empty() {
            &r.out
        } else {
            &r.err
        };
        return (false, format!("commit refused: {}", tail(why, 200)));
    }
    (true, String::new())
}

fn result(t: &str, committed: bool, pulled: i64, pushed: i64, result: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("t".into(), json!(t));
    m.insert("committed".into(), json!(committed));
    m.insert("pulled".into(), json!(pulled));
    m.insert("pushed".into(), json!(pushed));
    m.insert("result".into(), json!(result));
    m
}

/// One sync of one cortex, at the time `t`. Always returns a result line; never raises, never forces.
pub fn cycle_at(v: &Path, push: bool, https_only: bool, t: &str) -> Map<String, Value> {
    let mut res = result(t, false, 0, 0, "ok");
    let set = |res: &mut Map<String, Value>, text: String| {
        res.insert("result".into(), json!(text));
    };
    if busy(v) {
        set(&mut res, "skipped: a git operation is in flight".into());
        return res;
    }
    let remote = git_run(v, &["remote", "get-url", "origin"], &[])
        .out
        .trim()
        .to_string();
    if remote.is_empty() {
        set(&mut res, "not synced: no remote set".into());
        return res;
    }
    if https_only && !remote.starts_with("https://") {
        set(&mut res, "not synced: the hub syncs over https only".into());
        return res;
    }
    let secret = if remote.starts_with("https://") {
        token(v)
    } else {
        String::new()
    };
    if https_only && secret.is_empty() {
        set(
            &mut res,
            "not synced: needs a push token (Settings, or <vaults>/.cortex-hub/push.token)".into(),
        );
        return res;
    }
    let (committed, problem) = commit_local(v);
    res.insert("committed".into(), json!(committed));
    // a commit the hook refused does not stop the rest: what the hub can do is done, and the note in the way is named
    let refused = problem.starts_with("commit refused");
    if !problem.is_empty() && !refused {
        set(&mut res, problem);
        return res;
    }
    let branch = git_run(v, &["branch", "--show-current"], &[])
        .out
        .trim()
        .to_string();
    if branch.is_empty() {
        set(&mut res, "not synced: detached HEAD".into());
        return res;
    }
    let (failed, text) = run(v, &["fetch", "-q", "origin"], &secret, &[]);
    if failed {
        set(&mut res, format!("fetch failed: {}", tail(&text, 200)));
        return res;
    }
    let up = format!("origin/{branch}");
    let has_up = git_run(v, &["rev-parse", "-q", "--verify", &up], &[]).ok;
    if has_up {
        let counts = git_run(
            v,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("HEAD...{up}"),
            ],
            &[],
        )
        .out;
        let mut it = counts
            .split_whitespace()
            .map(|x| x.parse::<i64>().unwrap_or(0));
        let (ahead, behind) = (it.next().unwrap_or(0), it.next().unwrap_or(0));
        let (failed, text) = if behind > 0 && ahead == 0 {
            run(v, &["merge", "--ff-only", "-q", &up], "", &[])
        } else if behind > 0 && refused {
            // a rebase needs a clean tree: the refused note comes first
            set(
                &mut res,
                format!("{problem} (not pulled: the remote has changes and this cortex has an uncommitted one)"),
            );
            return res;
        } else if behind > 0 {
            let env = owner_env().unwrap_or_default();
            let (failed, text) = run(v, &["rebase", &up], "", &env);
            if failed {
                run(v, &["rebase", "--abort"], "", &[]);
                set(
                    &mut res,
                    format!(
                        "diverged: this cortex and the remote both changed, left for you; nothing was lost (RUNBOOK §9, When a cortex and its remote diverge) ({})",
                        tail(&text, 160)
                    ),
                );
                return res;
            }
            (failed, text)
        } else {
            (false, String::new())
        };
        if failed {
            set(&mut res, format!("pull failed: {}", tail(&text, 200)));
            return res;
        }
        res.insert("pulled".into(), json!(behind));
    }
    if push {
        let to_push = if has_up {
            git_run(v, &["rev-list", "--count", &format!("{up}..HEAD")], &[])
                .out
                .trim()
                .parse::<i64>()
                .unwrap_or(0)
        } else {
            1
        };
        if to_push > 0 {
            let (failed, text) = run(v, &["push", "-q", "-u", "origin", "HEAD"], &secret, &[]);
            if failed {
                set(&mut res, format!("push failed: {}", tail(&text, 200)));
                return res;
            }
            res.insert("pushed".into(), json!(to_push));
        }
    }
    if refused {
        set(&mut res, problem);
    }
    res
}

/// One sync of one cortex now, by the process's rules.
pub fn cycle(v: &Path, push: bool) -> Map<String, Value> {
    cycle_at(v, push, require_https(), &iso(system_clock()()))
}

fn parse_t(s: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(s).ok()
}

/// True when sync is on and the last cycle is older than `sync_idle_minutes`: a task starting now should first pull.
pub fn stale_at(v: &Path, now: DateTime<FixedOffset>) -> bool {
    let s = settings(v);
    if !s.enabled {
        return false;
    }
    let st = read_state(v.parent().unwrap_or(Path::new("")));
    let name = v
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let last = st
        .get(&name)
        .and_then(|x| x.get("t"))
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty());
    let Some(last) = last else {
        return true;
    };
    match parse_t(last) {
        Some(t) => (now - t).num_milliseconds() as f64 / 1000.0 >= s.idle * 60.0,
        None => true,
    }
}

pub fn pull_if_stale_at(v: &Path, now: DateTime<FixedOffset>) -> String {
    if !stale_at(v, now) {
        return String::new();
    }
    let res = cycle_at(v, false, require_https(), &iso(now));
    let root = v.parent().unwrap_or(Path::new(""));
    let mut st = read_state(root);
    let name = v
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    st.insert(name, Value::Object(res.clone()));
    write_state(root, &st);
    let r = res.get("result").and_then(Value::as_str).unwrap_or("");
    if r == "ok" {
        format!(
            "sync: pulled {}",
            res.get("pulled").and_then(Value::as_i64).unwrap_or(0)
        )
    } else {
        format!("sync: {r}")
    }
}

/// For `brief`: a cortex coming back after a while is brought up to date first. Pull only, never a push, and never an
/// error to the caller: "" when nothing was needed, else a short line.
pub fn pull_if_stale(v: &Path) -> String {
    pull_if_stale_at(v, system_clock()())
}

/// What one run of a cycle is: the real one, or a test's.
pub type Runner = Arc<dyn Fn(&Path) -> Map<String, Value> + Send + Sync>;

/// Syncs the cortexes that turned it on, when their interval is up, one at a time; also on demand.
pub struct Scheduler {
    root: PathBuf,
    listing: Arc<dyn Fn() -> Vec<(String, PathBuf)> + Send + Sync>,
    runner: Runner,
    clock: Clock,
    running: Arc<Mutex<BTreeSet<String>>>,
}

impl Scheduler {
    pub fn new(
        root: PathBuf,
        listing: Arc<dyn Fn() -> Vec<(String, PathBuf)> + Send + Sync>,
    ) -> Scheduler {
        let clock = system_clock();
        let c = clock.clone();
        let runner: Runner =
            Arc::new(move |v: &Path| cycle_at(v, true, require_https(), &iso(c())));
        Scheduler {
            root,
            listing,
            runner,
            clock,
            running: Arc::new(Mutex::new(BTreeSet::new())),
        }
    }

    /// A scheduler that asks this clock the time and runs this instead of a cycle.
    pub fn with(mut self, clock: Clock, runner: Runner) -> Scheduler {
        self.clock = clock;
        self.runner = runner;
        self
    }

    fn running(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn due(&self, v: &Path, last: Option<&Value>) -> bool {
        let s = settings(v);
        if !s.enabled {
            return false;
        }
        let Some(last) = last.filter(|l| {
            l.get("t")
                .and_then(Value::as_str)
                .is_some_and(|t| !t.is_empty())
        }) else {
            return true;
        };
        let wait = if last.get("result").and_then(Value::as_str) == Some("ok") {
            s.interval
        } else {
            (RETRY_MINUTES as f64).min(s.interval)
        };
        match last.get("t").and_then(Value::as_str).and_then(parse_t) {
            Some(t) => ((self.clock)() - t).num_milliseconds() as f64 / 1000.0 >= wait * 60.0,
            None => true,
        }
    }

    /// Syncs one cortex now. None when it is already syncing. `reserved`: the caller already marked it running.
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
        let mut res = (self.runner)(v);
        res.insert("manual".into(), json!(manual));
        let mut st = read_state(&self.root);
        st.insert(name.to_string(), Value::Object(res.clone()));
        write_state(&self.root, &st);
        self.running().remove(name);
        Some(res)
    }

    /// On demand, in the background: false when this cortex is already syncing. It counts as running at once.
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

    /// One look at the schedule: every cortex whose sync is on and due is synced, one at a time.
    pub fn tick(&self) {
        for (name, v) in (self.listing)() {
            if self.running().contains(&name) {
                continue;
            }
            let st = read_state(&self.root);
            if self.due(&v, st.get(&name)) {
                self.run(&name, &v, false, false);
            }
        }
    }

    /// The scheduler's own thread: a look every minute, the first at once.
    pub fn start(self: &Arc<Self>) {
        let me = self.clone();
        std::thread::spawn(move || loop {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| me.tick()));
            std::thread::sleep(std::time::Duration::from_secs_f64(TICK));
        });
    }

    pub fn status(&self, name: &str, v: &Path) -> Value {
        let s = settings(v);
        let st = read_state(&self.root);
        let last = st.get(name).cloned().unwrap_or(json!({}));
        let get = |k: &str| last.get(k).cloned().unwrap_or(Value::Null);
        json!({"enabled": s.enabled, "interval": py_num(s.interval), "idle": py_num(s.idle),
            "running": self.running().contains(name), "last": get("t"), "result": get("result"),
            "committed": get("committed"), "pulled": get("pulled"), "pushed": get("pushed"),
            "token": !token(v).is_empty()})
    }
}

/// A whole number stays an integer in the answer, as the config held it.
fn py_num(x: f64) -> Value {
    if x.fract() == 0.0 {
        json!(x as i64)
    } else {
        json!(x)
    }
}
