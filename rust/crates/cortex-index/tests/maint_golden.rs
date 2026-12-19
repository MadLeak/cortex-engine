//! Repite sobre copias nuevas cada caso de `fixtures/golden/maint.json` (generado por `tools/gen_golden_maint.py`
//! con brain_core): `session`, `stats`, `lint`, `doctor`, `activity`, `questions`, `ideas`, `affinity`, `layers` y
//! `externals`, sobre `examples/`, `template-vault` y las bóvedas sintéticas, algunas con fallos puestos a propósito.
//! Compara la salida, el error, el código de salida y los bytes de cada archivo que el caso cambió. Un solo test:
//! el reloj inyectado (`CORTEX_FAKE_NOW`) es global.
use cortex_core::norm;
use cortex_index::maint::{self, audit, ideas, layers, MVault};
use cortex_index::state::{self, Sessions};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn golden() -> Value {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/golden/maint.json");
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

fn pin_mtime(p: &Path) {
    let day = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_797_076_800);
    std::fs::File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(day)
        .unwrap();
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
            std::fs::copy(e.path(), &to).unwrap();
            // Python's audit takes `created` from the file's mtime: pin it to the day the golden was captured.
            pin_mtime(&to);
        }
    }
}

struct Norm {
    forms: Vec<String>,
    id: regex::Regex,
    sid: regex::Regex,
    tail: regex::Regex,
    group: regex::Regex,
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
        self.sid.replace_all(&t, "${1}-####").into_owned()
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
            || (rel.starts_with("_brain/state/")
                && rel != "_brain/state/usage.jsonl"
                && rel != "_brain/state/tokens_read.json")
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

fn fill(v: &Value, root: &Path) -> Option<String> {
    s(v).map(|x| x.replace("{root}", &root.to_string_lossy()))
}

/// Salida, error y código de un comando, como los guarda el generador.
fn run_cmd(root: &Path, nm: &Norm, cmd: &Value) -> Value {
    let a = cmd["args"].as_object().cloned().unwrap_or_default();
    let get = |k: &str| a.get(k).cloned().unwrap_or(Value::Null);
    let mut out: Vec<String> = Vec::new();
    let res = match cmd["name"].as_str().unwrap() {
        "session" => maint::cmd_session(
            root,
            &maint::SessionArgs {
                action: s(&get("action")).unwrap_or("status".into()),
                mode: s(&get("mode")).unwrap_or("normal".into()),
                session: fill(&get("session"), root),
                by: s(&get("by")),
            },
            &mut out,
        ),
        "stats" => maint::cmd_stats(root, &mut out),
        "affinity" => maint::cmd_affinity(root, &mut out),
        "doctor" => maint::doctor::cmd_doctor(root, &mut out),
        "lint" => audit::cmd_lint(
            root,
            &audit::LintArgs {
                fix: get("fix").as_bool().unwrap_or(false),
                quiet: get("quiet").as_bool().unwrap_or(false),
            },
            &mut out,
        ),
        "activity" => maint::cmd_activity(
            root,
            &maint::ActivityArgs {
                event: s(&get("event")).unwrap_or("rested".into()),
                nodes: fill(&get("nodes"), root),
                note: s(&get("note")),
                alarm: get("alarm").as_bool().unwrap_or(false),
            },
            &mut out,
        ),
        "questions" => maint::cmd_questions(
            root,
            &maint::QuestionsArgs {
                action: s(&get("action")).unwrap_or("status".into()),
                file: fill(&get("file"), root),
                limit: get("limit").as_i64().unwrap_or(100),
            },
            &mut out,
        ),
        "ideas" => ideas::cmd_ideas(
            root,
            &ideas::IdeasArgs {
                min_count: get("min_count").as_i64().unwrap_or(4),
                limit: get("limit").as_i64().unwrap_or(5),
                dry_run: get("dry_run").as_bool().unwrap_or(false),
            },
            &mut out,
        ),
        "externals" => maint::cmd_externals(
            root,
            &maint::ExternalsArgs {
                clean: get("clean").as_bool().unwrap_or(false),
            },
            &mut out,
        ),
        "layers" => layers::cmd_layers(
            root,
            &layers::LayersArgs {
                to: get("to").as_i64(),
            },
            &mut out,
        ),
        other => panic!("comando desconocido {other}"),
    };
    let text: String = out.iter().map(|l| format!("{l}\n")).collect();
    let (err, code) = match res {
        Ok(c) => (Value::Null, i64::from(c)),
        Err(e) => (Value::String(nm.text(&e.msg)), i64::from(e.code)),
    };
    serde_json::json!({"out": nm.text(&text), "err": err, "code": code})
}

fn key_of(root: &Path, title: &str) -> String {
    let v = MVault::load(root).unwrap();
    v.get(&norm(title)).unwrap().key()
}

fn run_step(root: &Path, case_dir: &Path, nm: &Norm, step: &Value) {
    let obj = step.as_object().unwrap();
    if let Some(now) = obj.get("now") {
        set_now(now.as_str().unwrap());
    } else if let Some(rel) = obj.get("write") {
        let p = root.join(rel.as_str().unwrap());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, step["text"].as_str().unwrap()).unwrap();
        pin_mtime(&p);
    } else if let Some(rel) = obj.get("write_hex") {
        let hex = step["hex"].as_str().unwrap();
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let p = root.join(rel.as_str().unwrap());
        std::fs::write(&p, bytes).unwrap();
        pin_mtime(&p);
    } else if let Some(rel) = obj.get("delete") {
        let _ = std::fs::remove_file(root.join(rel.as_str().unwrap()));
    } else if let Some(m) = obj.get("mtime") {
        let f = std::fs::File::options()
            .write(true)
            .open(root.join(m["path"].as_str().unwrap()))
            .unwrap();
        let t =
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(m["epoch"].as_u64().unwrap());
        f.set_modified(t).unwrap();
    } else if let Some(epoch) = obj.get("mtime_all") {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(epoch.as_u64().unwrap());
        for rel in cortex_core::vault::scan(root).unwrap() {
            let f = std::fs::File::options()
                .write(true)
                .open(root.join(rel))
                .unwrap();
            f.set_modified(t).unwrap();
        }
    } else if let Some(u) = obj.get("usage") {
        let key = match u.get("k_title") {
            Some(t) => key_of(root, t.as_str().unwrap()),
            None => u["k"].as_str().unwrap().to_string(),
        };
        state::record(
            root,
            u["e"].as_str().unwrap(),
            &[key],
            u["session"].as_str(),
            u["group"].as_str(),
            &Map::new(),
        )
        .unwrap();
    } else if let Some(args) = obj.get("git") {
        let args: Vec<&str> = args
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        let r = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(&args)
            .output()
            .unwrap();
        assert!(r.status.success(), "git {args:?} falló");
    } else if let Some(dir) = obj.get("scripts") {
        let target = case_dir.join(dir.as_str().unwrap()).join("_brain/scripts");
        std::fs::create_dir_all(&target).unwrap();
        for f in ["brain.py", "brain_core.py", "panel.html"] {
            std::fs::copy(
                repo().join("template-vault/_brain/scripts").join(f),
                target.join(f),
            )
            .unwrap();
        }
    } else if let Some(dir) = obj.get("write_in") {
        let p = case_dir
            .join(dir.as_str().unwrap())
            .join(step["path"].as_str().unwrap());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, step["text"].as_str().unwrap()).unwrap();
    } else if let Some(cmd) = obj.get("cmd") {
        run_cmd(root, nm, cmd);
    } else if let Some(v) = obj.get("visit") {
        let by = v["by"].as_str().unwrap();
        let key = key_of(root, v["title"].as_str().unwrap());
        let ses = Sessions::new(root);
        let sid = ses.open_task(Some(by)).unwrap();
        let mut d = ses.load(&sid).unwrap();
        if let Some(Value::Array(a)) = d.get_mut("visited") {
            a.push(Value::String(key));
        }
        ses.save(&sid, &d).unwrap();
    } else {
        panic!("step desconocido: {step}");
    }
}

#[test]
fn cases_match_python() {
    std::env::set_var(
        "GIT_CONFIG_GLOBAL",
        if cfg!(windows) { "nul" } else { "/dev/null" },
    );
    std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
    std::env::remove_var("CORTEX_SYSTEM");
    let g = golden();
    let tmp = std::env::temp_dir().join(format!("cortex-maint-golden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let tmp = std::fs::canonicalize(&tmp).unwrap();
    let tmp = PathBuf::from(tmp.to_string_lossy().trim_start_matches(r"\\?\"));
    let nm = Norm::new(&tmp);
    let default_now = g["now"].as_str().unwrap();
    let only = std::env::var("MAINT_ONLY").ok();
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
        let before = snapshot(&root, &nm);
        set_now(default_now);
        for st in case["steps"].as_array().unwrap() {
            run_step(&root, &case_dir, &nm, st);
        }
        let result = run_cmd(&root, &nm, &case["cmd"]);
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
        if case["activity"].as_bool().unwrap_or(false) {
            let p = root.join("_brain/state/activity.js");
            let got = std::fs::read(&p)
                .ok()
                .map(|b| nm.text(&String::from_utf8_lossy(&b)));
            if serde_json::json!(got) != case["activity_js"] {
                bad.push(format!(
                    "{name}: activity.js\n  rust   {got:?}\n  python {}",
                    case["activity_js"]
                ));
            }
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
