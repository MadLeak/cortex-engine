//! Keep every cortex on the latest Cortex, checked each time an agent starts a task (`brief`): scripts/hub_update.py.
//!
//! 1. This vault, at once: a vault whose engine is older than the hub's gets the hub's engine (copied in process from
//!    `template-vault/_brain/scripts` and `.githooks`, one commit `engine: v<version>` by the Cortex hub), and a vault
//!    whose data is behind its engine's schema gets its migrations in process (`migrate --commit`). Deterministic, no model.
//! 2. A newer Cortex, said once a day: in the background, at most every CORTEX_UPDATE_HOURS (24), the hub reads the engine
//!    version on the default branch of CORTEX_UPDATE_REPO (MadLeak/cortex-engine) from the first 4 KB of brain_core.py
//!    (through `curl`: the hub carries no TLS client of its own). CORTEX_UPDATE_CHECK=0 turns the check off.
//!
//! Never an error for the agent: whatever fails here comes back as one line, or nothing.
use crate::settings::{env_refs, git_run, tail};
use regex::Regex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

const CORE: &str = "template-vault/_brain/scripts/brain_core.py";

fn hub_identity() -> Vec<(String, String)> {
    [
        ("GIT_AUTHOR_NAME", "Cortex hub"),
        ("GIT_AUTHOR_EMAIL", "hub@cortex.local"),
        ("GIT_COMMITTER_NAME", "Cortex hub"),
        ("GIT_COMMITTER_EMAIL", "hub@cortex.local"),
    ]
    .iter()
    .map(|(k, v)| ((*k).into(), (*v).into()))
    .collect()
}

fn version_line() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r#"(?m)^VERSION = "([^"]+)""#).expect("a valid pattern"))
}

/// The engine repository the hub carries (`--engine`, CORTEX_ENGINE): None outside it.
pub fn engine_root() -> Option<PathBuf> {
    std::env::var("CORTEX_ENGINE")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// `version_tuple`: the first three numbers of a version.
pub fn version_tuple(v: &str) -> Vec<u64> {
    let digits = Regex::new(r"\d+").expect("a valid pattern");
    let mut out: Vec<u64> = digits
        .find_iter(v)
        .take(3)
        .filter_map(|m| m.as_str().parse().ok())
        .collect();
    out.truncate(3);
    out
}

pub fn file_version(core: &Path) -> String {
    let Ok(b) = std::fs::read(core) else {
        return String::new();
    };
    version_line()
        .captures(&String::from_utf8_lossy(&b))
        .map_or(String::new(), |m| m[1].to_string())
}

/// The engine this hub carries: what every vault is brought up to.
pub fn hub_version(engine: &Path) -> String {
    file_version(&engine.join("template-vault/_brain/scripts/brain_core.py"))
}

fn schema_of(config: &Path) -> i64 {
    std::fs::read(config)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|c| c.get("schema").cloned())
        .and_then(|s| match s {
            Value::Number(n) => n.as_i64(),
            Value::String(t) => t.trim().parse().ok(),
            Value::Bool(b) => Some(i64::from(b)),
            _ => None,
        })
        .unwrap_or(0)
}

pub fn current_schema(engine: &Path) -> i64 {
    schema_of(&engine.join("template-vault/_brain/config.json"))
}

pub fn vault_schema(v: &Path) -> i64 {
    schema_of(&v.join("_brain/config.json"))
}

fn name_of(v: &Path) -> String {
    v.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn hub_git(v: &Path, args: &[&str]) -> crate::settings::Git {
    let id = hub_identity();
    git_run(v, args, &env_refs(&id))
}

const ENGINE_FILES: [&str; 6] = [
    "brain.py",
    "brain_core.py",
    "snowball.py",
    "panel.html",
    "lexicon_es.tsv",
    "synonyms_en.tsv",
];

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    if !src.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "__pycache__" {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if from.is_file() {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn mark_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(perms.mode() | 0o111);
        let _ = std::fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
fn mark_executable(_path: &Path) {}

/// Pure-Rust port of `scripts/upgrade_engine.py` for a single vault.
fn copy_engine_files(engine: &Path, v: &Path) -> Result<(Vec<String>, bool), String> {
    let src = engine.join("template-vault/_brain/scripts");
    let dest = v.join("_brain/scripts");
    if !dest.join("brain.py").is_file() && !v.join("_brain/config.json").is_file() {
        return Err(format!(
            "skip   {}: no _brain/scripts/brain.py",
            v.display()
        ));
    }
    std::fs::create_dir_all(&dest).map_err(|e| format!("FAILED {}: {e}", v.display()))?;
    let mut changed = Vec::new();
    for f in ENGINE_FILES {
        let from = src.join(f);
        if !from.is_file() {
            continue;
        }
        let to = dest.join(f);
        let same = std::fs::read(&from)
            .ok()
            .zip(std::fs::read(&to).ok())
            .is_some_and(|(a, b)| a == b);
        if !same {
            std::fs::copy(&from, &to).map_err(|e| {
                format!(
                    "FAILED {}: the engine was only partly copied ({e}); run the update again once the cause is fixed",
                    v.display()
                )
            })?;
            changed.push(f.to_string());
        }
    }
    for sub in ["tests", "migrations"] {
        copy_dir_recursive(&src.join(sub), &dest.join(sub)).map_err(|e| {
            format!(
                "FAILED {}: the engine was only partly copied ({e}); run the update again once the cause is fixed",
                v.display()
            )
        })?;
    }
    let hooks_src = engine.join("template-vault/.githooks");
    let hooks_dst = v.join(".githooks");
    if hooks_src.is_dir() {
        if let Ok(rd) = std::fs::read_dir(&hooks_src) {
            for entry in rd.flatten() {
                let from = entry.path();
                if !from.is_file() {
                    continue;
                }
                let to = hooks_dst.join(entry.file_name());
                let same = std::fs::read(&from)
                    .ok()
                    .zip(std::fs::read(&to).ok())
                    .is_some_and(|(a, b)| a == b);
                if !same {
                    std::fs::create_dir_all(&hooks_dst).map_err(|e| {
                        format!(
                            "FAILED {}: the engine was only partly copied ({e})",
                            v.display()
                        )
                    })?;
                    std::fs::copy(&from, &to).map_err(|e| {
                        format!(
                            "FAILED {}: the engine was only partly copied ({e})",
                            v.display()
                        )
                    })?;
                    mark_executable(&to);
                }
            }
        }
    }
    let mut doctor_out = Vec::new();
    let _ = cortex_index::maint::doctor::cmd_doctor(v, &mut doctor_out);
    Ok((changed, true))
}

/// The generated views (Panel.html, graph.json, MAP) on the new engine. "" when it worked, else why it did not.
fn rebuild(v: &Path) -> String {
    let mut out = Vec::new();
    match cortex_index::build::cmd_build(
        v,
        &cortex_index::build::BuildArgs { quiet: true },
        &mut out,
    ) {
        Ok(0) => String::new(),
        Ok(_) => format!(" (the build failed: {})", tail(&out.join("\n"), 200)),
        Err(e) => format!(" (the build failed: {})", tail(&e.msg, 200)),
    }
}

/// The vault on engine `want`: "" when it already is, else one line saying what happened. A newer engine is left
/// alone. Committed by the Cortex hub when the vault has commits and nothing else is staged.
pub fn upgrade_one(engine: &Path, v: &Path, want: &str, why: &str) -> String {
    let name = name_of(v);
    let have = {
        let h = file_version(&v.join("_brain/scripts/brain_core.py"));
        if h.is_empty() {
            "?".to_string()
        } else {
            h
        }
    };
    if version_tuple(&have) >= version_tuple(want) {
        return if version_tuple(&have) > version_tuple(want) {
            format!("{name}: engine v{have} is newer than the hub's v{want}: left alone")
        } else {
            String::new()
        };
    }
    if let Err(why) = copy_engine_files(engine, v) {
        return format!("{name}: upgrade from v{have} failed: {}", tail(&why, 300));
    }
    if !hub_git(v, &["rev-parse", "-q", "--verify", "HEAD"]).ok {
        return format!(
            "{name}: engine v{have} -> v{want} (no first commit yet: left for its owner to commit)"
        );
    }
    if !hub_git(v, &["diff", "--cached", "--name-only"])
        .out
        .trim()
        .is_empty()
    {
        return format!(
            "{name}: engine v{have} -> v{want} (something else is staged: left uncommitted)"
        );
    }
    hub_git(v, &["add", "--", "_brain/scripts", ".githooks"]);
    let c = hub_git(
        v,
        &["commit", "-q", "-m", &format!("engine: v{want}"), "-m", why],
    );
    let mut line = format!("{name}: engine v{have} -> v{want}");
    if !c.ok {
        line.push_str(&format!(
            " (the commit was refused: {})",
            tail(
                if c.err.trim().is_empty() {
                    &c.out
                } else {
                    &c.err
                },
                200
            )
        ));
    }
    line + &rebuild(v)
}

/// The vault's data up to its engine's schema (engine 2.17+): in-process `migrate --commit`, one commit per migration
/// by the Cortex hub. A migration that cannot run waits and says why.
pub fn migrate_one(v: &Path) -> Vec<String> {
    if version_tuple(&file_version(&v.join("_brain/scripts/brain_core.py"))) < vec![2, 17, 0] {
        return Vec::new();
    }
    let id = hub_identity();
    let refs = env_refs(&id);
    let mut lines = Vec::new();
    let res = cortex_index::migrate::cmd_migrate_with_env(
        v,
        &cortex_index::migrate::MigrateArgs {
            dry_run: false,
            commit: true,
        },
        &refs,
        &mut lines,
    );
    let name = name_of(v);
    if let Err(e) = res {
        lines.push(e.msg);
    }
    lines
        .iter()
        .filter(|x| !x.trim().is_empty() && !x.starts_with("schema "))
        .map(|x| format!("{name}: {}", x.trim()))
        .collect()
}

/// For `brief`: the vault on the hub's engine and schema. Two small reads when it already is (the common case).
pub fn bring_current(engine: &Path, v: &Path) -> Vec<String> {
    let want = hub_version(engine);
    if want.is_empty() || file_version(&v.join("_brain/scripts/brain_core.py")).is_empty() {
        return Vec::new(); // no engine we can read: not ours to touch
    }
    let mut out = Vec::new();
    let line = upgrade_one(
        engine,
        v,
        &want,
        "upgraded by the Cortex hub when an agent started a task",
    );
    if !line.is_empty() && !line.contains("left alone") {
        out.push(line);
    }
    if vault_schema(v) < current_schema(engine) {
        out.extend(migrate_one(v));
    }
    out
}

// ---- 2. a newer Cortex published upstream

/// Reads the first 4 KB of the engine's core on the default branch: the version it carries.
pub type Fetcher = Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// The version in the text a fetch gave back.
pub fn version_in(head: &str) -> Result<String, String> {
    version_line()
        .captures(head)
        .map(|m| m[1].to_string())
        .ok_or_else(|| "no VERSION line in the first 4 KB".into())
}

fn curl_fetch(url: &str) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .build()
        .into();
    let mut resp = agent
        .get(url)
        .header("Range", "bytes=0-4095")
        .header("User-Agent", "cortex-hub")
        .call()
        .map_err(|e| e.to_string())?;
    let mut buf = Vec::with_capacity(8192);
    use std::io::Read;
    let _ = resp.body_mut().as_reader().take(8192).read_to_end(&mut buf);
    version_in(&String::from_utf8_lossy(&buf))
}

#[derive(Default)]
struct UpState {
    latest: String,
    checked: f64,
    error: String,
    running: bool,
    loaded: bool,
}

/// The latest engine version on the default branch of the repository, asked at most once per interval, in a background
/// thread so that `brief` never waits on the network. One per process.
pub struct Upstream {
    state: Mutex<UpState>,
    fetcher: Fetcher,
    clock: Arc<dyn Fn() -> f64 + Send + Sync>,
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

impl Upstream {
    pub fn new(fetcher: Fetcher, clock: Arc<dyn Fn() -> f64 + Send + Sync>) -> Arc<Upstream> {
        Arc::new(Upstream {
            state: Mutex::new(UpState::default()),
            fetcher,
            clock,
        })
    }

    fn st(&self) -> std::sync::MutexGuard<'_, UpState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn enabled() -> bool {
        !matches!(
            std::env::var("CORTEX_UPDATE_CHECK")
                .unwrap_or_else(|_| "1".into())
                .trim()
                .to_lowercase()
                .as_str(),
            "0" | "false" | "no" | "off"
        )
    }

    /// Seconds between two checks (CORTEX_UPDATE_HOURS, 24 by default, at least one hour).
    pub fn interval() -> f64 {
        std::env::var("CORTEX_UPDATE_HOURS")
            .ok()
            .map_or(Some(24.0), |s| s.trim().parse::<f64>().ok())
            .map_or(24.0 * 3600.0, |h| h.max(1.0) * 3600.0)
    }

    pub fn url() -> String {
        let repo =
            std::env::var("CORTEX_UPDATE_REPO").unwrap_or_else(|_| "MadLeak/cortex-engine".into());
        let repo = repo.trim().trim_matches('/');
        let branch = std::env::var("CORTEX_UPDATE_BRANCH").unwrap_or_else(|_| "main".into());
        let branch = if branch.trim().is_empty() {
            "main"
        } else {
            branch.trim()
        };
        format!("https://raw.githubusercontent.com/{repo}/{branch}/{CORE}")
    }

    fn load(&self, root: &Path, st: &mut UpState) {
        if st.loaded {
            return;
        }
        st.loaded = true;
        if let Some(Value::Object(o)) =
            std::fs::read(root.join(".cortex-hub").join("update-state.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        {
            st.latest = o
                .get("latest")
                .map_or(String::new(), |x| x.as_str().unwrap_or("").to_string());
            st.checked = o.get("checked").and_then(Value::as_f64).unwrap_or(0.0);
            st.error = o
                .get("error")
                .map_or(String::new(), |x| x.as_str().unwrap_or("").to_string());
        }
    }

    fn save(&self, root: &Path, st: &UpState) {
        let d = root.join(".cortex-hub");
        if !d.is_dir() {
            return; // only where the hub keeps its data
        }
        let text = cortex_hub::pyjson::dumps_ascii(
            &json!({"latest": st.latest, "checked": st.checked, "error": st.error}),
            false,
            None,
        );
        let tmp = d.join("update-state.json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, d.join("update-state.json"));
        }
    }

    /// One check, now: offline, blocked or renamed is a line, tried again next interval.
    pub fn run(&self, root: &Path) {
        let (latest, error) = match (self.fetcher)(&Self::url()) {
            Ok(v) => (v, String::new()),
            Err(e) => (String::new(), e.chars().take(200).collect()),
        };
        let mut st = self.st();
        if !latest.is_empty() {
            st.latest = latest;
        }
        st.error = error;
        st.checked = (self.clock)();
        st.running = false;
        self.save(root, &st);
    }

    /// Start a check when the last one is older than the interval (none at all: now). Returns whether one started.
    pub fn poke(self: &Arc<Self>, root: &Path, background: bool) -> bool {
        if !Self::enabled() {
            return false;
        }
        {
            let mut st = self.st();
            self.load(root, &mut st);
            if st.running || (self.clock)() - st.checked < Self::interval() {
                return false;
            }
            st.running = true;
        }
        if background {
            let (me, root) = (self.clone(), root.to_path_buf());
            std::thread::spawn(move || me.run(&root));
        } else {
            self.run(root);
        }
        true
    }

    /// One line for `brief` when a newer Cortex is published, else "".
    pub fn notice(&self, have: &str) -> String {
        let latest = self.st().latest.clone();
        if latest.is_empty() || have.is_empty() || version_tuple(&latest) <= version_tuple(have) {
            return String::new();
        }
        format!(
            "update available: Cortex v{latest} is published; this hub runs v{have}. Tell the owner to apply it: in \
the Cortex engine folder run `git pull` and then `docker compose up -d --build`. Every cortex is brought \
up to it on its next brief; nothing in it is lost."
        )
    }
}

/// The process's own upstream check.
pub fn upstream() -> &'static Arc<Upstream> {
    static U: OnceLock<Arc<Upstream>> = OnceLock::new();
    U.get_or_init(|| Upstream::new(Arc::new(curl_fetch), Arc::new(now_secs)))
}

/// Everything `brief` adds about updates, as one section body, or "" when there is nothing to say.
pub fn on_brief_with(
    up: &Arc<Upstream>,
    engine: Option<&Path>,
    v: &Path,
    background: bool,
) -> String {
    let lines = engine.map_or_else(Vec::new, |e| bring_current(e, v));
    if engine.is_some() {
        // without the engine repository there is no version to compare with: nothing to ask upstream
        up.poke(v.parent().unwrap_or(Path::new("")), background);
    }
    let note = up.notice(&engine.map_or(String::new(), hub_version));
    let mut all = lines;
    if !note.is_empty() {
        all.push(note);
    }
    all.join("\n")
}

/// What the hub does for every vault when it starts: each on the hub's engine (`engine: v<version>`), then each one's data
/// up to its schema. One line for each thing done.
pub fn upgrade_all(engine: &Path, vaults: &[PathBuf]) -> Vec<String> {
    let want = hub_version(engine);
    let mut out: Vec<String> = Vec::new();
    if !want.is_empty() {
        out.extend(
            vaults
                .iter()
                .map(|v| upgrade_one(engine, v, &want, "upgraded by the Cortex hub on start"))
                .filter(|l| !l.is_empty()),
        );
    }
    for v in vaults {
        out.extend(migrate_one(v));
    }
    out
}

pub fn on_brief(v: &Path) -> String {
    let engine = engine_root();
    on_brief_with(upstream(), engine.as_deref(), v, true)
}
