//! Repite sobre copias nuevas de `examples/` cada caso de `fixtures/golden/curate.json` (generado por
//! `tools/gen_golden_curate.py` con brain_core) y compara mensajes, códigos, los bytes que se escribieron, los que se
//! borraron y las carpetas que aparecieron o desaparecieron. Un proceso de pruebas aparte: el reloj inyectado
//! (`CORTEX_FAKE_NOW`) es global y los casos corren en serie.
use cortex_index::curate;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

static CLOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn golden() -> Value {
    let p = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/golden/curate.json"
    );
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../examples")
        .join(name)
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap().flatten() {
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), to).unwrap();
        }
    }
}

/// Ids a `YYYYMMDD-HHMMSS-########` y LF (como el generador).
fn norm_text(t: &str) -> String {
    let re = regex::Regex::new(r"(\d{8}-\d{6})-[0-9a-f]{8}").unwrap();
    re.replace_all(&t.replace("\r\n", "\n"), "${1}-########")
        .into_owned()
}

fn walk(
    dir: &Path,
    base: &Path,
    files: &mut BTreeMap<String, String>,
    dirs: &mut BTreeSet<String>,
) {
    let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        let rel = p
            .strip_prefix(base)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let is_dir = e.file_type().unwrap().is_dir();
        let slashed = format!("/{rel}");
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        if is_dir {
            if !slashed.contains("/_brain") {
                dirs.insert(rel);
            }
            walk(&p, base, files, dirs);
            continue;
        }
        if (slashed.contains("/_brain/state") && name != "usage.jsonl")
            || rel.contains("__pycache__")
            || rel.ends_with(".lock")
            || rel.ends_with(".tmp")
        {
            continue;
        }
        let bytes = std::fs::read(&p).unwrap();
        files.insert(rel, norm_text(&String::from_utf8(bytes).unwrap()));
    }
}

fn snapshot(root: &Path) -> (BTreeMap<String, String>, BTreeSet<String>) {
    let (mut files, mut dirs) = (BTreeMap::new(), BTreeSet::new());
    walk(root, root, &mut files, &mut dirs);
    (files, dirs)
}

fn set_now(iso: &str) {
    std::env::set_var("CORTEX_FAKE_NOW", iso);
}

fn opt(a: &Value, k: &str) -> Option<String> {
    a.get(k).and_then(Value::as_str).map(str::to_string)
}

fn req(a: &Value, k: &str) -> String {
    opt(a, k).unwrap_or_default()
}

fn strs(a: &Value, k: &str) -> Option<Vec<String>> {
    a.get(k)
        .and_then(Value::as_array)
        .map(|l| l.iter().map(|x| x.as_str().unwrap().to_string()).collect())
}

fn run_cmd(root: &Path, kind: &str, a: &Value) -> Value {
    let r = match kind {
        "new" => curate::new(
            root,
            &curate::NewArgs {
                layer: a["layer"].as_i64().unwrap(),
                typ: opt(a, "type"),
                up: opt(a, "up"),
                title: req(a, "title"),
                summary: req(a, "summary"),
                aliases: strs(a, "aliases"),
                source: opt(a, "source"),
                system: strs(a, "system"),
                verify_intent: opt(a, "verify_intent"),
                verify_keywords: strs(a, "verify_keywords"),
                verify: strs(a, "verify"),
            },
        ),
        "link" => curate::link(
            root,
            &curate::LinkArgs {
                source: req(a, "source"),
                target: req(a, "target"),
                typ: req(a, "type"),
                reason: req(a, "reason"),
            },
        ),
        "unlink" => curate::unlink(root, &req(a, "source"), &req(a, "target")),
        "move" => curate::move_node(root, &req(a, "title"), &req(a, "up")),
        "promote" => curate::promote(root, &req(a, "title")),
        "demote" => curate::demote(
            root,
            &req(a, "title"),
            &req(a, "up"),
            opt(a, "type").as_deref(),
        ),
        "rename" => curate::rename(root, &req(a, "old"), &req(a, "new")),
        "status" => curate::status(root, &req(a, "title"), &req(a, "status")),
        "edit" => curate::edit(
            root,
            &curate::EditArgs {
                title: req(a, "title"),
                section: opt(a, "section"),
                text: opt(a, "text"),
                append: opt(a, "append"),
                summary: opt(a, "summary"),
            },
        ),
        other => panic!("comando desconocido: {other}"),
    };
    match r {
        Ok(text) => json!({"ok": true, "text": norm_text(&text), "code": 0}),
        Err(e) => json!({"ok": false, "text": norm_text(&e.msg), "code": e.code}),
    }
}

fn run_step(case_dir: &Path, vault: &str, step: &Value) {
    if let Some(now) = step.get("now") {
        set_now(now.as_str().unwrap());
    } else if let Some(rel) = step.get("write") {
        let p = case_dir.join(rel.as_str().unwrap());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, step["text"].as_str().unwrap()).unwrap();
    } else if let Some(rel) = step.get("mkdir") {
        std::fs::create_dir_all(case_dir.join(rel.as_str().unwrap())).unwrap();
    } else if let Some(c) = step.get("cmd") {
        let v = c.get("vault").and_then(Value::as_str).unwrap_or(vault);
        run_cmd(&case_dir.join(v), c["kind"].as_str().unwrap(), &c["args"]);
    } else {
        panic!("step desconocido: {step}");
    }
}

#[test]
fn cases_match_python_bytes() {
    let _clock = CLOCK.lock().unwrap_or_else(|e| e.into_inner());
    let g = golden();
    let tmp = std::env::temp_dir().join(format!("cortex-curate-golden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let default_now = g["now"].as_str().unwrap();
    let cases = g["cases"].as_array().unwrap();
    assert!(cases.len() > 200, "fixture truncado: {} casos", cases.len());
    let mut bad = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let vault = case["vault"].as_str().unwrap();
        let dir = tmp.join(name);
        for v in ["fern-cortex", "kitchen-cortex"] {
            copy_dir(&example(v), &dir.join(v));
        }
        let (before, before_dirs) = snapshot(&dir);
        set_now(default_now);
        for st in case["steps"].as_array().unwrap() {
            run_step(&dir, vault, st);
        }
        let op = &case["op"];
        let result = run_cmd(&dir.join(vault), op["kind"].as_str().unwrap(), &op["args"]);
        let (after, after_dirs) = snapshot(&dir);
        let changed: BTreeMap<String, String> = after
            .iter()
            .filter(|(k, v)| before.get(*k) != Some(*v))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let deleted: Vec<&String> = before.keys().filter(|k| !after.contains_key(*k)).collect();
        let added: Vec<&String> = after_dirs.difference(&before_dirs).collect();
        let removed: Vec<&String> = before_dirs.difference(&after_dirs).collect();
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
            let keys: BTreeSet<&String> = changed.keys().chain(want.keys()).collect();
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
        for (what, got, key) in [
            ("deleted", json!(deleted), "deleted"),
            ("dirs_added", json!(added), "dirs_added"),
            ("dirs_removed", json!(removed), "dirs_removed"),
        ] {
            if got != case[key] {
                bad.push(format!(
                    "{name}: {what}\n  rust   {got}\n  python {}",
                    case[key]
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
