//! Repite sobre copias nuevas de `examples/` cada caso de `fixtures/golden/read.json` (generado por
//! `tools/gen_golden_read.py` con `cmd_read` de brain_core) y compara lo impreso, el código de salida y los bytes
//! de los archivos de estado que cambió (sesiones, tokens_read.json, usage.jsonl).
use cortex_index::{read, state};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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

/// Session files compare as JSON: Python writes the keys in insertion order, Rust sorted; both read either.
fn canon(rel: &str, text: &str) -> String {
    if rel.contains("/sessions/") {
        if let Ok(v) = serde_json::from_str::<Value>(text) {
            // `touched` is the wall clock (time.time): not under the injected instant
            let mut v = v;
            if let Some(t) = v.get_mut("touched") {
                *t = Value::Null;
            }
            return v.to_string();
        }
    }
    text.to_string()
}

fn sid_norm(t: &str) -> String {
    regex::Regex::new(r"s20261120-103000-[0-9a-f]{4}")
        .unwrap()
        .replace_all(t, "s20261120-103000-xxxx")
        .into_owned()
}

fn snapshot(root: &Path) -> BTreeMap<String, String> {
    fn walk(dir: &Path, base: &Path, out: &mut BTreeMap<String, String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if e.file_type().unwrap().is_dir() {
                walk(&p, base, out);
                continue;
            }
            let rel = p
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if rel.starts_with("_brain/state/sessions/")
                || rel == "_brain/state/usage.jsonl"
                || rel == "_brain/state/tokens_read.json"
            {
                let text = String::from_utf8(std::fs::read(&p).unwrap()).unwrap();
                let text = text.replace("\r\n", "\n");
                out.insert(rel.clone(), canon(&rel, &text));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn run_read(root: &Path, c: &Value) -> Value {
    let opt = |k: &str| c.get(k).and_then(Value::as_str);
    let r = read::run(
        root,
        c["title"].as_str().unwrap(),
        c.get("full").and_then(Value::as_bool).unwrap_or(false),
        opt("cold"),
        opt("session"),
        opt("by"),
    );
    let mut out = r.out.join("\n");
    if !r.out.is_empty() {
        out.push('\n');
    }
    match r.err {
        None => serde_json::json!({"out": out, "err": "", "code": 0}),
        Some((m, code)) => serde_json::json!({"out": out, "err": m, "code": code}),
    }
}

fn run_step(root: &Path, st: &Value) {
    if let Some(rel) = st.get("write") {
        let p = root.join(rel.as_str().unwrap());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, st["text"].as_str().unwrap()).unwrap();
    } else if let Some(s) = st.get("session") {
        let data = s["data"].as_object().unwrap().clone();
        state::Sessions::new(root)
            .save(s["sid"].as_str().unwrap(), &data)
            .unwrap();
    } else if let Some(r) = st.get("read") {
        run_read(root, r);
    } else {
        panic!("step desconocido: {st}");
    }
}

#[test]
fn read_matches_python() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/read.json"
        ))
        .unwrap(),
    )
    .unwrap();
    std::env::set_var("CORTEX_FAKE_NOW", g["now"].as_str().unwrap());
    let tmp = std::env::temp_dir().join(format!("cortex-read-golden-{}", std::process::id()));
    let mut bad = Vec::new();
    for case in g["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let root = tmp.join(case["vault"].as_str().unwrap());
        let _ = std::fs::remove_dir_all(&root);
        copy_dir(&example(case["vault"].as_str().unwrap()), &root);
        for st in case["steps"].as_array().unwrap() {
            run_step(&root, st);
        }
        let before = snapshot(&root);
        let mut got = run_read(&root, &case["call"]);
        got["out"] = Value::String(sid_norm(got["out"].as_str().unwrap()));
        let want = &case["result"];
        if got != *want {
            bad.push(format!("{name}: got {got}\n   want {want}"));
        }
        let changed: BTreeMap<String, String> = snapshot(&root)
            .into_iter()
            .filter(|(k, v)| before.get(k) != Some(v))
            .map(|(k, v)| (sid_norm(&k), sid_norm(&v)))
            .collect();
        let want_changed: BTreeMap<String, String> = case["changed"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), canon(k, v.as_str().unwrap())))
            .collect();
        if changed != want_changed {
            bad.push(format!(
                "{name}: files\n got  {changed:#?}\n want {want_changed:#?}"
            ));
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(
        bad.is_empty(),
        "{} cases differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
}
