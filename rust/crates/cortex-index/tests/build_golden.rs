//! Repite sobre copias nuevas cada caso de `fixtures/golden/build.json` (generado por `tools/gen_golden_build.py`
//! con brain_core): `build`, `precommit`, `prepush`, `consolidate`, `external add`, `import-memory`, `migrate` y los
//! ganchos `write_hot` y `log_activity`, sobre `examples/`, `template-vault` y `synth-a`. Compara la salida, el error,
//! el código de salida y los bytes de cada archivo que el caso cambió (los generados incluidos). Un solo test:
//! el reloj inyectado (`CORTEX_FAKE_NOW`) es global.
use cortex_core::norm;
use cortex_index::maint::{layers, MVault};
use cortex_index::state;
use cortex_index::{build, consolidate, hot, memory, migrate};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const KEEP_STATE: [&str; 5] = [
    "_brain/state/usage.jsonl",
    "_brain/state/tokens_read.json",
    "_brain/state/hot.jsonl",
    "_brain/state/history.csv",
    "_brain/state/activity.js",
];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn golden() -> Value {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/golden/build.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn source(name: &str) -> PathBuf {
    match name {
        "fern-cortex" | "kitchen-cortex" => repo().join("examples").join(name),
        "template-vault" => repo().join("template-vault"),
        synth => repo().join("rust/fixtures/vaults").join(synth),
    }
}

fn sibling_of(name: &str) -> Option<&'static str> {
    match name {
        "fern-cortex" => Some("kitchen-cortex"),
        "kitchen-cortex" => Some("fern-cortex"),
        _ => None,
    }
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if matches!(name.as_str(), "__pycache__" | ".git" | "tests") || name.ends_with(".pyc") {
            continue;
        }
        let to = dst.join(&name);
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), to).unwrap();
        }
    }
}

struct Norm {
    forms: Vec<String>,
    id: regex::Regex,
    sid: regex::Regex,
    tail: regex::Regex,
    group: regex::Regex,
    hash: regex::Regex,
    hash2: regex::Regex,
}

impl Norm {
    fn new(tmp: &Path) -> Norm {
        let s = tmp.to_string_lossy().into_owned();
        Norm {
            forms: vec![s.clone(), s.replace('\\', "/")],
            id: regex::Regex::new(r"(\d{8}-\d{6})-[0-9a-f]{8}").unwrap(),
            sid: regex::Regex::new(r"\b(s\d{8}-\d{6})-[0-9a-f]{4}\b").unwrap(),
            tail: regex::Regex::new(r"<TMP>/([^\n]*)").unwrap(),
            group: regex::Regex::new(r#""g": "[0-9a-f]{8}""#).unwrap(),
            hash: regex::Regex::new(r"(`)[0-9a-f]{7}(` \d{4}-)").unwrap(),
            hash2: regex::Regex::new(r#"("hash":")[0-9a-f]{7}(")"#).unwrap(),
        }
    }

    fn text(&self, t: &str) -> String {
        let mut t = t.replace("\r\n", "\n");
        for f in &self.forms {
            t = t.replace(f.as_str(), "<TMP>");
        }
        t = t.replace("<TMP>\\", "<TMP>/");
        t = self
            .tail
            .replace_all(&t, |c: &regex::Captures| {
                format!("<TMP>/{}", c[1].replace('\\', "/"))
            })
            .into_owned();
        let t = self
            .group
            .replace_all(&t, "\"g\": \"########\"")
            .into_owned();
        let t = self.id.replace_all(&t, "${1}-########").into_owned();
        let t = self.sid.replace_all(&t, "${1}-####").into_owned();
        let t = self.hash.replace_all(&t, "${1}#######${2}").into_owned();
        self.hash2.replace_all(&t, "${1}#######${2}").into_owned()
    }
}

fn walk(dir: &Path, base: &Path, nm: &Norm, out: &mut BTreeMap<String, String>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let rel = p
            .strip_prefix(base)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if e.file_type().unwrap().is_dir() {
            if rel == ".git" || rel == "_brain/scripts" || rel.ends_with("__pycache__") {
                continue;
            }
            walk(&p, base, nm, out);
            continue;
        }
        if rel.starts_with(".git/")
            || (rel.starts_with("_brain/state/") && !KEEP_STATE.contains(&rel.as_str()))
            || rel.ends_with(".lock")
            || rel.ends_with(".tmp")
            || rel.ends_with(".pyc")
        {
            continue;
        }
        let bytes = std::fs::read(&p).unwrap();
        out.insert(rel, nm.text(&String::from_utf8_lossy(&bytes)));
    }
}

fn snapshot(root: &Path, nm: &Norm) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    walk(root, root, nm, &mut out);
    out
}

fn set_now(iso: &str) {
    std::env::set_var("CORTEX_FAKE_NOW", iso);
}

fn s(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

fn fill_s(x: &str, root: &Path, case_dir: &Path) -> String {
    x.replace("{root}", &root.to_string_lossy())
        .replace("{case}", &case_dir.to_string_lossy())
}

/// Salida, error y código de un comando, como los guarda el generador.
fn run_cmd(root: &Path, case_dir: &Path, nm: &Norm, cmd: &Value) -> Value {
    let a = cmd["args"].as_object().cloned().unwrap_or_default();
    let get = |k: &str| a.get(k).cloned().unwrap_or(Value::Null);
    let text = |k: &str| s(&get(k)).map(|x| fill_s(&x, root, case_dir));
    let flag = |k: &str| get(k).as_bool().unwrap_or(false);
    let mut out: Vec<String> = Vec::new();
    let res = match cmd["name"].as_str().unwrap() {
        "build" => build::cmd_build(
            root,
            &build::BuildArgs {
                quiet: flag("quiet"),
            },
            &mut out,
        ),
        "precommit" => build::cmd_precommit(root, &mut out),
        "prepush" => build::cmd_prepush(
            &build::PrepushArgs {
                remote: text("remote").unwrap(),
                url: text("url").unwrap(),
            },
            &mut out,
        ),
        "consolidate" => consolidate::cmd_consolidate(
            root,
            &consolidate::ConsolidateArgs {
                apply: flag("apply"),
            },
            &mut out,
        ),
        "external" => consolidate::cmd_external_add(
            root,
            &consolidate::ExternalAddArgs {
                title: text("title").unwrap(),
                in_vault: text("in_vault").unwrap(),
                note: text("note").unwrap(),
            },
            &mut out,
        ),
        "import_memory" => memory::cmd_import_memory(
            root,
            &memory::ImportArgs {
                folders: get("folders")
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| fill_s(f.as_str().unwrap(), root, case_dir))
                    .collect(),
                label: text("label"),
                by: text("by"),
                commit: flag("commit"),
            },
            &mut out,
        ),
        "migrate" => migrate::cmd_migrate(
            root,
            &migrate::MigrateArgs {
                dry_run: flag("dry_run"),
                commit: flag("commit"),
            },
            &mut out,
        ),
        "write_hot" => hot::write_hot(root).map(|titles| {
            out.push(titles.join("\n"));
            0
        }),
        "record" => {
            let keys: Vec<String> = get("titles")
                .as_array()
                .map(|t| {
                    t.iter()
                        .map(|x| key_of(root, x.as_str().unwrap()))
                        .collect()
                })
                .unwrap_or_default();
            let extra = get("extra").as_object().cloned().unwrap_or_default();
            state::record_q(
                root,
                &text("event").unwrap(),
                &keys,
                text("session").as_deref(),
                text("group").as_deref(),
                &extra,
                text("query").as_deref(),
            )
            .map(|()| 0)
            .map_err(cortex_index::write::BrainError::new)
        }
        other => panic!("comando desconocido {other}"),
    };
    let body: String = out.iter().map(|l| format!("{l}\n")).collect();
    let (err, code) = match res {
        Ok(c) => (Value::Null, i64::from(c)),
        Err(e) => (Value::String(nm.text(&e.msg)), i64::from(e.code)),
    };
    serde_json::json!({"out": nm.text(&body), "err": err, "code": code})
}

fn key_of(root: &Path, title: &str) -> String {
    let v = MVault::load(root).unwrap();
    v.get(&norm(title)).unwrap().key()
}

fn git(root: &Path, args: &[&str]) {
    let r = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(r.status.success(), "git {args:?} falló");
}

fn run_step(root: &Path, case_dir: &Path, nm: &Norm, step: &Value) {
    let obj = step.as_object().unwrap();
    if let Some(now) = obj.get("now") {
        set_now(now.as_str().unwrap());
    } else if let Some(rel) = obj.get("write") {
        let p = root.join(rel.as_str().unwrap());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, step["text"].as_str().unwrap()).unwrap();
    } else if let Some(rel) = obj.get("delete") {
        let _ = std::fs::remove_file(root.join(rel.as_str().unwrap()));
    } else if let Some(u) = obj.get("usage") {
        let key = match u.get("k_title") {
            Some(t) => key_of(root, t.as_str().unwrap()),
            None => u["k"].as_str().unwrap().to_string(),
        };
        let extra = u
            .get("extra")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        state::record(
            root,
            u["e"].as_str().unwrap(),
            &[key],
            u["session"].as_str(),
            u["group"].as_str(),
            &extra,
        )
        .unwrap();
    } else if let Some(args) = obj.get("git") {
        let args: Vec<&str> = args
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        git(root, &args);
    } else if obj.contains_key("gitinit") {
        for args in [
            vec!["init", "-q"],
            vec!["config", "user.name", "Golden"],
            vec!["config", "user.email", "golden@example.com"],
            vec!["add", "-A"],
            vec!["commit", "-q", "-m", "baseline"],
        ] {
            git(root, &args);
        }
    } else if let Some(m) = obj.get("mark") {
        let kinds: Vec<&str> = m
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k.as_str().unwrap())
            .collect();
        let p = root.join("_brain/proposals.md");
        let text = std::fs::read_to_string(&p).unwrap();
        let lines: Vec<String> = text
            .lines()
            .map(|l| {
                if kinds
                    .iter()
                    .any(|k| l.starts_with(&format!("- [ ] {k} ::")))
                {
                    format!("- [x]{}", &l[5..])
                } else {
                    l.to_string()
                }
            })
            .collect();
        std::fs::write(p, lines.join("\n") + "\n").unwrap();
    } else if let Some(m) = obj.get("memory") {
        let base = case_dir.join(m["dir"].as_str().unwrap());
        for (rel, text) in m["files"].as_object().unwrap() {
            let f = base.join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text.as_str().unwrap()).unwrap();
        }
    } else if let Some(n) = obj.get("layers_to") {
        let mut out = Vec::new();
        layers::cmd_layers(root, &layers::LayersArgs { to: n.as_i64() }, &mut out).unwrap();
    } else if let Some(cmd) = obj.get("cmd") {
        run_cmd(root, case_dir, nm, cmd);
    } else {
        panic!("step desconocido: {step}");
    }
}

#[test]
fn remote_table_matches_python() {
    let g = golden();
    for row in g["remote"].as_array().unwrap() {
        let url = row["url"].as_str().unwrap();
        let want = row["parse"].as_array().map(|a| {
            (
                a[0].as_str().unwrap().to_string(),
                a[1].as_str().unwrap().to_string(),
            )
        });
        assert_eq!(build::parse_remote(url), want, "parse {url:?}");
        for (label, status) in [
            ("200", Some(200u16)),
            ("404", Some(404)),
            ("401", Some(401)),
            ("403", Some(403)),
            ("500", Some(500)),
            ("none", None),
        ] {
            let got = build::remote_visibility_with(url, &|_| status);
            assert_eq!(got, row["vis"][label].as_str().unwrap(), "{url:?} {label}");
        }
        let seen = std::cell::RefCell::new(Vec::new());
        build::remote_visibility_with(url, &|u| {
            seen.borrow_mut().push(u.to_string());
            Some(200)
        });
        let want_api: Vec<String> = row["api"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect();
        assert_eq!(*seen.borrow(), want_api, "api {url:?}");
    }
}

#[test]
fn cases_match_python() {
    std::env::set_var(
        "GIT_CONFIG_GLOBAL",
        if cfg!(windows) { "nul" } else { "/dev/null" },
    );
    std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
    for (k, v) in [
        ("GIT_AUTHOR_NAME", "Golden"),
        ("GIT_AUTHOR_EMAIL", "golden@example.com"),
        ("GIT_COMMITTER_NAME", "Golden"),
        ("GIT_COMMITTER_EMAIL", "golden@example.com"),
        ("GIT_AUTHOR_DATE", "2026-11-01T09:00:00"),
        ("GIT_COMMITTER_DATE", "2026-11-01T09:00:00"),
    ] {
        std::env::set_var(k, v);
    }
    std::env::remove_var("CORTEX_SYSTEM");
    std::env::remove_var("CORTEX_ALLOW_UNVERIFIED_PUSH");
    let g = golden();
    let tmp = std::env::temp_dir().join(format!("cortex-build-golden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let tmp = std::fs::canonicalize(&tmp).unwrap();
    let tmp = PathBuf::from(tmp.to_string_lossy().trim_start_matches(r"\\?\"));
    let nm = Norm::new(&tmp);
    let default_now = g["now"].as_str().unwrap();
    let only = std::env::var("BUILD_ONLY").ok();
    let mut bad: Vec<String> = Vec::new();
    for case in g["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        if only.as_deref().is_some_and(|o| o != name) {
            continue;
        }
        let vault = case["vault"].as_str().unwrap();
        let case_dir = tmp.join(name);
        let root = case_dir.join(case["dirname"].as_str().unwrap());
        copy_dir(&source(vault), &root);
        if let Some(sib) = sibling_of(vault) {
            copy_dir(&source(sib), &case_dir.join(sib));
        }
        set_now(default_now);
        for st in case["steps"].as_array().unwrap() {
            run_step(&root, &case_dir, &nm, st);
        }
        let before = snapshot(&root, &nm);
        let result = run_cmd(&root, &case_dir, &nm, &case["cmd"]);
        let after = snapshot(&root, &nm);
        let changed: BTreeMap<String, String> = after
            .iter()
            .filter(|(k, v)| before.get(*k) != Some(*v))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let deleted: Vec<&String> = before.keys().filter(|k| !after.contains_key(*k)).collect();
        if result != case["result"] {
            bad.push(format!(
                "{name}: result\n  rust   {result}\n  python {}",
                case["result"]
            ));
        }
        let want: BTreeMap<String, String> = case["files"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
            .collect();
        if changed != want {
            let keys: std::collections::BTreeSet<&String> =
                changed.keys().chain(want.keys()).collect();
            for k in keys {
                if changed.get(k) != want.get(k) {
                    bad.push(format!(
                        "{name}: file {k}\n  rust   {:?}\n  python {:?}",
                        changed.get(k),
                        want.get(k)
                    ));
                }
            }
        }
        if serde_json::json!(deleted) != case["deleted"] {
            bad.push(format!("{name}: deleted {deleted:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(
        bad.is_empty(),
        "{} differences:\n{}",
        bad.len(),
        bad.join("\n")
    );
}
