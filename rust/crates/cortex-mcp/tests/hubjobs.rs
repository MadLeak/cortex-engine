//! The hub's settings, sync, REM schedule and update notes against Python: rust/fixtures/golden/hubjobs.json, recorded by
//! rust/tools/gen_golden_hubjobs.py from scripts/hub_settings.py, hub_sync.py, hub_rem.py and hub_update.py on real
//! temporary repositories (a local bare repository is the remote: no network is touched). The same repositories are built
//! here and every action's answer, and what git and the state files hold afterwards, are compared.
//! The schedulers are also driven with an injected clock and runner.
use cortex_mcp::{rem, settings, sync, update};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

const IDENT: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "Base"),
    ("GIT_AUTHOR_EMAIL", "base@x.test"),
    ("GIT_COMMITTER_NAME", "Base"),
    ("GIT_COMMITTER_EMAIL", "base@x.test"),
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn git(repo: &Path, args: &[&str]) -> (bool, String, String) {
    cortex_mcp::gitcommit::git(repo, args, &IDENT).unwrap()
}

fn minutes_ago(m: f64) -> String {
    let t =
        chrono::Local::now().fixed_offset() - chrono::Duration::milliseconds((m * 60_000.0) as i64);
    sync::iso(t)
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn apply(base: &Path, repo: &Path, op: &Value) {
    let root = repo.parent().unwrap();
    if let Some(s) = op.as_str() {
        match s {
            "commit_all" => {
                git(repo, &["add", "-A"]);
                let r = git(repo, &["commit", "-q", "-m", "baseline"]);
                assert!(r.0, "{}", r.2);
            }
            "bare" => {
                let bare = base.join("remote.git");
                let st = Command::new("git")
                    .args(["init", "-q", "--bare", "-b", "main"])
                    .arg(&bare)
                    .status()
                    .unwrap();
                assert!(st.success());
                git(repo, &["remote", "add", "origin", &bare.to_string_lossy()]);
                let r = git(repo, &["push", "-q", "-u", "origin", "HEAD"]);
                assert!(r.0, "{}", r.2);
            }
            "lock" => std::fs::write(repo.join(".git").join("index.lock"), "").unwrap(),
            "detach" => {
                git(repo, &["checkout", "-q", "--detach"]);
            }
            "branch_new" => {
                git(repo, &["checkout", "-q", "-b", "feature"]);
            }
            "no_engine" => std::fs::remove_dir_all(repo.join("_brain").join("scripts")).unwrap(),
            other => panic!("{other}"),
        }
    } else if op.get("init").is_some() {
        std::fs::create_dir_all(repo).unwrap();
        assert!(git(repo, &["init", "-q", "-b", "main"]).0);
    } else if let Some(w) = op.get("write") {
        write(&repo.join(w[0].as_str().unwrap()), w[1].as_str().unwrap());
    } else if let Some(s) = op.get("stage") {
        git(repo, &["add", s.as_str().unwrap()]);
    } else if let Some(h) = op.get("hook") {
        let p = repo.join(".git").join("hooks").join("pre-commit");
        write(&p, &format!("#!/bin/sh\n{}", h.as_str().unwrap()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    } else if let Some(p) = op.get("peer") {
        let peer = base.join("peer");
        if !peer.exists() {
            let st = Command::new("git")
                .args(["clone", "-q"])
                .arg(base.join("remote.git"))
                .arg(&peer)
                .status()
                .unwrap();
            assert!(st.success());
        }
        write(&peer.join(p[0].as_str().unwrap()), p[1].as_str().unwrap());
        git(&peer, &["add", "-A"]);
        let name = format!("peer: {}", p[0].as_str().unwrap());
        assert!(git(&peer, &["commit", "-q", "-m", &name]).0);
        assert!(git(&peer, &["push", "-q", "origin", "HEAD"]).0);
    } else if let Some(c) = op.get("config") {
        let p = repo.join("_brain").join("config.json");
        let mut cfg: Map<String, Value> = std::fs::read(&p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        for (k, v) in c.as_object().unwrap() {
            cfg.insert(k.clone(), v.clone());
        }
        write(
            &p,
            &format!(
                "{}\n",
                cortex_hub::pyjson::dumps(&Value::Object(cfg), false, Some(2))
            ),
        );
        if repo.join(".git").exists() {
            git(repo, &["add", "-A"]);
            git(repo, &["commit", "-q", "-m", "config"]);
        }
    } else if let Some(s) = op.get("sync_state") {
        let mut st = Map::new();
        st.insert(
            "Fern".into(),
            json!({"t": minutes_ago(s[0].as_f64().unwrap()), "committed": false, "pulled": 0, "pushed": 0, "result": s[1]}),
        );
        sync::write_state(root, &st);
    } else if let Some(m) = op.get("rem_state") {
        let mut st = Map::new();
        st.insert(
            "Fern".into(),
            json!({"t": minutes_ago(m.as_f64().unwrap()), "done": 3, "left": 1,
            "result": "dreamed 3 notes, 1 left", "manual": false}),
        );
        rem::write_state(root, &st);
    } else if op.get("newvault").is_some() {
        let py = if cfg!(windows) { "python" } else { "python3" };
        let r = Command::new(py)
            .arg(repo_root().join("scripts/new_vault.py"))
            .arg(repo)
            .args([
                "--name",
                "Fern",
                "--agent",
                "tester",
                "--owner",
                "Ada",
                "--learner",
                "tester",
                "--git-name",
                "Base",
                "--git-email",
                "base@x.test",
            ])
            .env("PYTHONUTF8", "1")
            .env("CORTEX_STARTER_PACKS", "0")
            .output()
            .unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    } else if let Some(v) = op.get("engine_version") {
        let core = repo.join("_brain/scripts/brain_core.py");
        let text = std::fs::read_to_string(&core).unwrap();
        let re = Regex::new(r#"(?m)^VERSION = "[^"]+""#).unwrap();
        let text = re.replace(
            &text,
            format!("VERSION = \"{}\"", v.as_str().unwrap()).as_str(),
        );
        std::fs::write(&core, text.as_bytes()).unwrap();
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "-q", "--no-verify", "-m", "older engine"]);
    } else if let Some(u) = op.get("update_state") {
        let latest = if u[0] == "HUB" {
            update::hub_version(&repo_root())
        } else {
            u[0].as_str().unwrap().to_string()
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        write(
            &root.join(".cortex-hub").join("update-state.json"),
            &json!({"latest": latest, "checked": now, "error": ""}).to_string(),
        );
    } else {
        panic!("{op}");
    }
}

struct Norm {
    base: String,
    iso: Regex,
    remote: Regex,
    hash: Regex,
    ago: Regex,
}

impl Norm {
    fn new(base: &Path) -> Norm {
        Norm {
            base: base.to_string_lossy().into_owned(),
            iso: Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:[+-]\d\d:\d\d|Z)?").unwrap(),
            remote: Regex::new(r#"(?:[A-Za-z]:)?[^\s"']*remote\.git"#).unwrap(),
            hash: Regex::new(r"\b[0-9a-f]{7,40}\b").unwrap(),
            ago: Regex::new(r"\d+ (?:second|minute|hour|day)s? ago").unwrap(),
        }
    }

    fn text(&self, t: &str) -> String {
        let t = t
            .replace(&self.base, "<tmp>")
            .replace(&self.base.replace('\\', "/"), "<tmp>")
            .replace(&self.base.replace('\\', "\\\\"), "<tmp>");
        let t = self.remote.replace_all(&t, "<tmp>/remote.git");
        let t = self.iso.replace_all(&t, "<T>");
        let t = self.hash.replace_all(&t, "<H>");
        self.ago.replace_all(&t, "<ago>").into_owned()
    }

    fn value(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.text(s)),
            Value::Array(a) => Value::Array(a.iter().map(|x| self.value(x)).collect()),
            Value::Object(o) => {
                Value::Object(o.iter().map(|(k, x)| (k.clone(), self.value(x))).collect())
            }
            other => other.clone(),
        }
    }
}

fn bad(e: String) -> Value {
    Value::String(e)
}

fn act(repo: &Path, a: &Value, https: bool, up: &Arc<update::Upstream>) -> Value {
    let obj = a.as_object().unwrap();
    let (k, arg) = obj.iter().next().unwrap();
    let root = repo.parent().unwrap();
    let sched = || {
        let r = repo.to_path_buf();
        Arc::new(sync::Scheduler::new(
            root.to_path_buf(),
            Arc::new(move || vec![("Fern".to_string(), r.clone())]),
        ))
    };
    let remsched = || {
        let r = repo.to_path_buf();
        rem::Scheduler::new(
            root.to_path_buf(),
            Arc::new(move || vec![("Fern".to_string(), r.clone())]),
        )
    };
    match k.as_str() {
        "save" => match settings::save(repo, arg.as_object().unwrap()) {
            Ok(m) => json!(m),
            Err(e) => bad(format!("ValueError: {e}")),
        },
        "read" => settings::read(repo, arg.as_str().unwrap()),
        "remote" => match settings::set_remote(repo, arg.as_str().unwrap()) {
            Ok(m) => json!(m),
            Err(e) => bad(format!("ValueError: {e}")),
        },
        "token" => match settings::set_push_token(repo, arg.as_str().unwrap()) {
            Ok(m) => json!(m),
            Err(e) => bad(format!("ValueError: {e}")),
        },
        "push" => match settings::push(repo) {
            Ok(m) => json!(m),
            Err(settings::Failure::Bad(e)) => bad(format!("ValueError: {e}")),
            Err(settings::Failure::Failed(e)) => bad(format!("RuntimeError: {e}")),
        },
        "delete" => {
            let typed = if arg == "<NAME>" {
                "Fern"
            } else {
                arg.as_str().unwrap()
            };
            match settings::delete(repo, typed) {
                Ok(m) => json!(m),
                Err(settings::Failure::Bad(e)) | Err(settings::Failure::Failed(e)) => {
                    bad(format!("ValueError: {e}"))
                }
            }
        }
        "cycle" => Value::Object(sync::cycle_at(
            repo,
            arg.as_bool().unwrap(),
            https,
            &sync::iso(sync::system_clock()()),
        )),
        "stale" => json!(sync::stale_at(repo, sync::system_clock()())),
        "pull" => json!(sync::pull_if_stale_at(repo, sync::system_clock()())),
        "due" => {
            let last = if arg.is_null() {
                None
            } else {
                Some(
                    json!({"t": minutes_ago(arg["min"].as_f64().unwrap()), "result": arg["result"]}),
                )
            };
            json!(sched().due(repo, last.as_ref()))
        }
        "rem_due" => {
            let last = arg.as_f64().map(minutes_ago);
            json!(remsched().due(repo, last.as_deref()))
        }
        "status" => {
            if arg == "sync" {
                sched().status("Fern", repo)
            } else {
                let mut s = remsched().status("Fern", repo);
                s["model"] = json!("<model>");
                s
            }
        }
        "brief" => json!(update::on_brief_with(up, Some(&repo_root()), repo, false)),
        other => panic!("{other}"),
    }
}

fn after(repo: &Path) -> Value {
    if !repo.join(".git").exists() {
        return json!({});
    }
    let lines = |s: String| -> Vec<Value> {
        s.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| json!(l))
            .collect()
    };
    let mut files: Vec<String> = Vec::new();
    fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            let rel = p
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if rel
                .split('/')
                .any(|c| matches!(c, ".git" | "__pycache__" | "generated" | "state"))
            {
                continue;
            }
            if p.is_dir() {
                walk(&p, root, out);
            } else if rel.ends_with(".md") || rel.ends_with(".json") {
                out.push(rel);
            }
        }
    }
    walk(repo, repo, &mut files);
    files.sort();
    files.truncate(40);
    let has_remote = !git(repo, &["remote"]).1.trim().is_empty();
    json!({
        "log": lines(git(repo, &["log", "--format=%an|%s"]).1.trim().to_string()),
        "status": lines(git(repo, &["status", "--porcelain"]).1.trim().to_string()),
        "ahead": if has_remote { git(repo, &["rev-list", "--count", "origin/main..HEAD"]).1.trim().to_string() } else { String::new() },
        "files": files,
    })
}

#[test]
fn settings_sync_rem_and_update_answer_what_python_answers() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/hubjobs.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let top = std::env::temp_dir().join(format!("hubjobs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&top);
    std::env::remove_var("CORTEX_UPDATE_CHECK");
    std::env::set_var("CORTEX_PUSH_TOKEN_FILE", top.join("no-such-token"));
    std::env::set_var("PYTHONUTF8", "1");
    let mut bad = Vec::new();
    for (n, step) in g["steps"].as_array().unwrap().iter().enumerate() {
        let (sc, want) = (&step["scenario"], &step["want"]);
        let name = sc["name"].as_str().unwrap();
        let base = top.join(format!("s{n}"));
        let vaults = base.join("vaults");
        std::fs::create_dir_all(&vaults).unwrap();
        let repo = vaults.join("Fern");
        std::env::remove_var("CORTEX_GIT_NAME");
        std::env::remove_var("CORTEX_GIT_EMAIL");
        for (k, v) in sc
            .get("env")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            std::env::set_var(k, v.as_str().unwrap());
        }
        std::env::set_var("CORTEX_ENGINE", repo_root());
        let https = sc.get("https") == Some(&json!(true));
        sync::set_require_https(https);
        for op in sc["setup"].as_array().unwrap() {
            apply(&base, &repo, op);
        }
        let up = update::Upstream::new(
            Arc::new(|_| Err("no network in tests".into())),
            Arc::new(|| 0.0),
        );
        let norm = Norm::new(&base);
        let mut results = Vec::new();
        for a in sc["actions"].as_array().unwrap() {
            let r = act(&repo, a, https, &up);
            results.push(norm.value(&r));
        }
        let mut state = Map::new();
        if let Ok(b) = std::fs::read(vaults.join(".cortex-hub").join("sync-state.json")) {
            state.insert("sync".into(), serde_json::from_slice(&b).unwrap());
        }
        let got = json!({"results": results, "after": norm.value(&after(&repo)), "state": norm.value(&Value::Object(state))});
        if &got != want {
            bad.push(format!("{name}:\n  want {}\n  got  {}", want, got));
        }
    }
    let _ = std::fs::remove_dir_all(&top);
    assert!(
        bad.is_empty(),
        "{} of {} scenarios differ:\n{}",
        bad.len(),
        g["steps"].as_array().unwrap().len(),
        bad.join("\n")
    );
}

fn clock_at(t: Arc<std::sync::Mutex<chrono::DateTime<chrono::FixedOffset>>>) -> sync::Clock {
    Arc::new(move || *t.lock().unwrap())
}

#[test]
fn the_schedulers_follow_an_injected_clock_and_make_no_network_call() {
    let base = std::env::temp_dir().join(format!("hubjobs-sched-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let vaults = base.join("vaults");
    let repo = vaults.join("Fern");
    write(
        &repo.join("_brain/config.json"),
        r#"{"sync_enabled": true, "sync_interval_minutes": 10, "rem_enabled": true, "rem_interval_minutes": 60, "rem_budget_minutes": 7}"#,
    );
    let t0 = chrono::DateTime::parse_from_rfc3339("2026-01-01T10:00:00+00:00").unwrap();
    let now = Arc::new(std::sync::Mutex::new(t0));
    let ran: Arc<std::sync::Mutex<Vec<(String, f64)>>> = Arc::default();
    let listing = {
        let r = repo.clone();
        Arc::new(move || vec![("Fern".to_string(), r.clone())])
            as Arc<dyn Fn() -> Vec<(String, PathBuf)> + Send + Sync>
    };
    let (s_ran, c) = (ran.clone(), clock_at(now.clone()));
    let s = sync::Scheduler::new(vaults.clone(), listing.clone()).with(
        c.clone(),
        Arc::new(move |_v: &Path| {
            s_ran.lock().unwrap().push(("sync".into(), 0.0));
            let mut m = Map::new();
            m.insert("t".into(), json!(sync::iso(c())));
            m.insert("result".into(), json!("ok"));
            m
        }),
    );
    let (r_ran, c) = (ran.clone(), clock_at(now.clone()));
    let r = rem::Scheduler::new(vaults.clone(), listing).with(
        c.clone(),
        Arc::new(move |_v: &Path, minutes: f64| {
            r_ran.lock().unwrap().push(("rem".into(), minutes));
            let mut m = Map::new();
            m.insert("t".into(), json!(sync::iso(c())));
            m.insert("result".into(), json!("dreamed 0 notes, 0 left"));
            m
        }),
    );
    let advance = |m: i64| *now.lock().unwrap() += chrono::Duration::minutes(m);
    s.tick();
    r.tick();
    assert_eq!(
        *ran.lock().unwrap(),
        vec![("sync".to_string(), 0.0), ("rem".to_string(), 7.0)],
        "first look: both run, with the REM budget"
    );
    advance(9);
    s.tick();
    r.tick();
    assert_eq!(
        ran.lock().unwrap().len(),
        2,
        "nothing is due after 9 minutes"
    );
    advance(1);
    s.tick();
    r.tick();
    assert_eq!(
        ran.lock().unwrap().len(),
        3,
        "sync at its 10 minutes, REM not before its 60"
    );
    advance(50);
    s.tick();
    r.tick();
    let kinds: Vec<String> = ran.lock().unwrap().iter().map(|x| x.0.clone()).collect();
    assert_eq!(kinds, ["sync", "rem", "sync", "sync", "rem"]);
    let st = sync::read_state(&vaults);
    assert_eq!(st["Fern"]["manual"], json!(false));
    assert_eq!(
        s.status("Fern", &repo)["last"],
        json!(sync::iso(*now.lock().unwrap()))
    );
    // a failed sync is tried again after 2 minutes, not after the interval
    let c2 = clock_at(now.clone());
    let failing = sync::Scheduler::new(vaults.clone(), Arc::new(Vec::new)).with(
        c2.clone(),
        Arc::new(move |_v: &Path| {
            let mut m = Map::new();
            m.insert("t".into(), json!(sync::iso(c2())));
            m.insert("result".into(), json!("fetch failed: x"));
            m
        }),
    );
    failing.run("Fern", &repo, false, false);
    let last = sync::read_state(&vaults)["Fern"].clone();
    advance(1);
    assert!(!failing.due(&repo, Some(&last)));
    advance(1);
    assert!(failing.due(&repo, Some(&last)));
    // a cortex that is already running is not started twice
    assert!(s.run("Fern", &repo, false, true).is_some());
    let _ = std::fs::remove_dir_all(&base);
}
