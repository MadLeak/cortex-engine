//! Repite sobre copias nuevas de `examples/` cada caso de `fixtures/golden/write.json` (generado por
//! `tools/gen_golden_write.py` con brain_core) y compara mensajes, códigos y los bytes que se escribieron.
//! Un proceso de pruebas aparte: el reloj inyectado (`CORTEX_FAKE_NOW`) es global y los casos corren en serie.
use cortex_core::note::{Body, Fm, FmMap};
use cortex_core::vault::VaultNote;
use cortex_index::score::weight_key;
use cortex_index::{state, write};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// El reloj inyectado es global: las pruebas que lo mueven van de una en una.
static CLOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn golden() -> Value {
    let p = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/golden/write.json"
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
    let group = regex::Regex::new(r#""g": "[0-9a-f]{8}""#).unwrap();
    let t = t.replace("\r\n", "\n");
    let t = re.replace_all(&t, "${1}-########");
    group.replace_all(&t, "\"g\": \"########\"").into_owned()
}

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
        if (rel.starts_with("_brain/state/") && rel != "_brain/state/usage.jsonl")
            || rel.ends_with(".lock")
            || rel.ends_with(".tmp")
        {
            continue;
        }
        let bytes = std::fs::read(&p).unwrap();
        out.insert(rel, norm_text(&String::from_utf8(bytes).unwrap()));
    }
}

fn snapshot(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn set_now(iso: &str) {
    std::env::set_var("CORTEX_FAKE_NOW", iso);
}

fn key_of(root: &Path, title: &str) -> String {
    let ctx = write::Ctx::load(root).unwrap();
    weight_key(ctx.node(title).unwrap())
}

fn strs(v: &Value) -> Option<Vec<String>> {
    v.as_array()
        .map(|a| a.iter().map(|x| x.as_str().unwrap().to_string()).collect())
}

fn opt(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

fn learn_args(d: &Value) -> write::LearnArgs {
    write::LearnArgs {
        title: d["title"].as_str().unwrap().into(),
        summary: d["summary"].as_str().unwrap().into(),
        up: d["up"].as_str().unwrap().into(),
        content: d["content"].as_str().unwrap().into(),
        evidence: d["evidence"].as_str().unwrap().into(),
        typ: opt(&d["type"]),
        by: opt(&d["by"]),
        truth: opt(&d["truth"]).unwrap_or_else(|| "current".into()),
        contradicts: opt(&d["contradicts"]),
        verify_intent: opt(&d["verify_intent"]),
        verify_keywords: strs(&d["verify_keywords"]),
        verify: strs(&d["verify"]),
        system: strs(&d["system"]),
    }
}

fn run_learn(root: &Path, d: &Value) -> Value {
    match write::learn_coded(root, &learn_args(d)) {
        Ok(text) => serde_json::json!({"ok": true, "text": norm_text(&text), "code": 0}),
        Err(e) => serde_json::json!({"ok": false, "text": norm_text(&e.msg), "code": e.code}),
    }
}

fn run_step(root: &Path, step: &Value) {
    if let Some(now) = step.get("now") {
        set_now(now.as_str().unwrap());
    } else if let Some(rel) = step.get("write") {
        let p = root.join(rel.as_str().unwrap());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, step["text"].as_str().unwrap()).unwrap();
    } else if let Some(l) = step.get("learn") {
        run_learn(root, l);
    } else if let Some(u) = step.get("usage") {
        let key = match u.get("k_title") {
            Some(t) => key_of(root, t.as_str().unwrap()),
            None => u["k"].as_str().unwrap().to_string(),
        };
        state::record(
            root,
            u["e"].as_str().unwrap(),
            &[key],
            u["session"].as_str(),
            None,
            &Map::new(),
        )
        .unwrap();
    } else {
        panic!("step desconocido: {step}");
    }
}

fn fm_value(v: &Value) -> Fm {
    match v {
        Value::String(s) => Fm::Str(s.clone()),
        Value::Array(a) => Fm::List(a.iter().map(fm_value).collect()),
        other => panic!("valor de front matter no soportado: {other}"),
    }
}

fn run_op(root: &Path, op: &Value) -> Value {
    match op["kind"].as_str().unwrap() {
        "learn" => run_learn(root, &op["args"]),
        "confirm" => {
            let keys: Vec<String> = op["titles"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| {
                    let t = t.as_str().unwrap();
                    if t.starts_with("t:") {
                        t.to_string()
                    } else {
                        key_of(root, t)
                    }
                })
                .collect();
            let done = write::confirm_provisional(root, &keys).unwrap();
            serde_json::json!({"ok": true, "confirmed": done})
        }
        "credit" => {
            let titles = op["titles"].as_array().unwrap();
            let keys: Vec<String> = titles
                .iter()
                .map(|t| key_of(root, t.as_str().unwrap()))
                .collect();
            let mut lines = vec![format!("credited {} nodes", keys.len())];
            lines.extend(write::credit(root, &keys, op["session"].as_str().unwrap()).unwrap());
            // known difference: Python 2.40.0 computes hot.md from the events it read before recording this credit
            let _ = std::fs::remove_file(root.join("_brain/generated/hot.md"));
            serde_json::json!({"ok": true, "text": norm_text(&lines.join("\n"))})
        }
        "save_node" => {
            let ctx = write::Ctx::load(root).unwrap();
            let n = ctx.node(op["title"].as_str().unwrap()).unwrap();
            let mut fm: FmMap = n.fm.clone();
            for (k, v) in op["fm"].as_object().unwrap() {
                fm.insert(k.clone(), fm_value(v));
            }
            let body = format!("{}{}", n.text, op["body_append"].as_str().unwrap_or(""));
            write::save_node(root, &n.rel, &mut fm, &body, op["touch"].as_bool().unwrap()).unwrap();
            serde_json::json!({"ok": true})
        }
        other => panic!("op desconocida: {other}"),
    }
}

#[test]
fn cases_match_python_bytes() {
    let _clock = CLOCK.lock().unwrap_or_else(|e| e.into_inner());
    let g = golden();
    let tmp = std::env::temp_dir().join(format!("cortex-write-golden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let default_now = g["now"].as_str().unwrap();
    let mut bad = Vec::new();
    for case in g["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let vault = case["vault"].as_str().unwrap();
        let root = tmp.join(format!("{name}-{vault}"));
        copy_dir(&example(vault), &root);
        let before = snapshot(&example(vault));
        set_now(default_now);
        for st in case["steps"].as_array().unwrap() {
            run_step(&root, st);
        }
        let result = run_op(&root, &case["op"]);
        let after = snapshot(&root);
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

fn spec_note(ctx: &write::Ctx, spec: &Value) -> Option<VaultNote> {
    if spec.is_null() {
        return None;
    }
    if spec.get("vault").is_some() {
        return Some(ctx.node(spec["title"].as_str().unwrap()).unwrap().clone());
    }
    let mut fm = FmMap::new();
    if let Some(l) = spec["layer"].as_i64() {
        fm.insert("layer".into(), Fm::Int(l));
    }
    Some(VaultNote {
        rel: spec["rel"].as_str().unwrap().into(),
        title: spec["title"].as_str().unwrap().into(),
        fm,
        text: String::new(),
        body: Body::default(),
        tokens: 0,
    })
}

fn out_of(r: Result<Value, String>) -> Value {
    match r {
        Ok(v) => serde_json::json!({"ok": v}),
        Err(e) => serde_json::json!({"err": e}),
    }
}

#[test]
fn pure_functions_match_python() {
    let g = golden();
    let p = &g["pure"];
    let fern = write::Ctx::load(&example("fern-cortex")).unwrap();
    let kitchen = write::Ctx::load(&example("kitchen-cortex")).unwrap();
    let ctx_of = |name: &str| {
        if name == "fern-cortex" {
            &fern
        } else {
            &kitchen
        }
    };
    let mut bad: Vec<String> = Vec::new();
    let mut check = |what: &str, input: &Value, got: Value, want: &Value| {
        if &got != want {
            bad.push(format!("{what} {input}\n  rust   {got}\n  python {want}"));
        }
    };
    for c in p["sensitive"].as_array().unwrap() {
        let allowed: BTreeSet<String> = strs(&c["allowed"]).unwrap().into_iter().collect();
        let got = write::sensitive(c["text"].as_str().unwrap(), &allowed);
        check("sensitive", &c["text"], serde_json::json!(got), &c["out"]);
    }
    for c in p["contract_errors"].as_array().unwrap() {
        let got = write::contract_errors(
            c["intent"].as_str(),
            &strs(&c["keywords"]).unwrap(),
            &strs(&c["checks"]).unwrap(),
        );
        check("contract_errors", c, serde_json::json!(got), &c["out"]);
    }
    for c in p["add_to_section"].as_array().unwrap() {
        let got = write::add_to_section(
            c["body"].as_str().unwrap(),
            c["section"].as_str().unwrap(),
            c["line"].as_str().unwrap(),
        );
        check("add_to_section", c, serde_json::json!(got), &c["out"]);
    }
    for c in p["tokens"].as_array().unwrap() {
        let got: Vec<String> = write::tokens(c["in"].as_str().unwrap())
            .into_iter()
            .collect();
        check("tokens", &c["in"], serde_json::json!(got), &c["out"]);
    }
    for c in p["validate_title"].as_array().unwrap() {
        let ctx = ctx_of(c["vault"].as_str().unwrap());
        let got = write::validate_title(
            &ctx.titles,
            c["title"].as_str().unwrap(),
            c["except"].as_str(),
        );
        check(
            "validate_title",
            c,
            out_of(got.map(|()| Value::Null)),
            &c["out"],
        );
    }
    for c in p["validate_summary"].as_array().unwrap() {
        let got = write::validate_summary(c["summary"].as_str().unwrap());
        check(
            "validate_summary",
            c,
            out_of(got.map(|()| Value::Null)),
            &c["out"],
        );
    }
    for c in p["node_lookup"].as_array().unwrap() {
        let ctx = ctx_of(c["vault"].as_str().unwrap());
        let got = ctx
            .node(c["name"].as_str().unwrap())
            .map(|n| Value::String(n.title.clone()))
            .map_err(|e| e.msg);
        check("node_lookup", c, out_of(got), &c["out"]);
    }
    for c in p["validate_parent"].as_array().unwrap() {
        let parent = spec_note(&fern, &c["parent"]);
        let got = write::validate_parent(c["layer"].as_i64().unwrap(), parent.as_ref());
        check(
            "validate_parent",
            c,
            out_of(got.map(|()| Value::Null)),
            &c["out"],
        );
    }
    for c in p["expected_path"].as_array().unwrap() {
        let parent = spec_note(&fern, &c["parent"]);
        let got = write::expected_path(
            c["layer"].as_i64().unwrap(),
            c["title"].as_str().unwrap(),
            parent.as_ref(),
        );
        check(
            "expected_path",
            c,
            out_of(got.map(Value::String)),
            &c["out"],
        );
    }
    assert!(
        bad.is_empty(),
        "{} differences:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn new_id_and_today_have_python_shape() {
    let _clock = CLOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_now("2026-11-20T10:30:05");
    let id = write::new_id();
    let re = regex::Regex::new(r"^20261120-103005-[0-9a-f]{8}$").unwrap();
    assert!(re.is_match(&id), "{id}");
    assert_eq!(write::today(), "2026-11-20");
}
