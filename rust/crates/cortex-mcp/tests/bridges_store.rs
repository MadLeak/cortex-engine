//! The owner's combinations against Python: rust/fixtures/golden/bridges.json, recorded by rust/tools/gen_golden_bridges.py
//! from scripts/hub_bridges.py's `Store` (create, enabled, mode, delete, list, peers and `sync`) over a sequence of calls;
//! after each call the groups file and every cortex's config.json are compared byte for byte (ids and instants normalised).
use cortex_mcp::bridges::Store;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn the_combinations_are_kept_as_python_keeps_them() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/bridges.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let base = std::env::temp_dir().join(format!("bridges-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("vaults");
    for (n, cfg) in g["vaults"].as_object().unwrap() {
        let d = root.join(n).join("_brain");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("config.json"),
            cortex_hub::pyjson::dumps(cfg, false, None),
        )
        .unwrap();
    }
    let path = base.join("data").join("bridges.json");
    let store = Store::open(&path);
    let known: BTreeSet<String> = g["vaults"].as_object().unwrap().keys().cloned().collect();
    let (id_re, t_re) = (
        Regex::new(r"br-[0-9a-f]{6}").unwrap(),
        Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d").unwrap(),
    );
    let (mut ids, mut made): (BTreeMap<String, String>, Vec<String>) = Default::default();
    let mut norm = |text: &str| -> String {
        let t = id_re.replace_all(text, |c: &regex::Captures| {
            let n = ids.len() + 1;
            ids.entry(c[0].to_string())
                .or_insert_with(|| format!("$G{n}"))
                .clone()
        });
        t_re.replace_all(&t, "<T>").into_owned()
    };
    let mut bad = Vec::new();
    for (n, step) in g["steps"].as_array().unwrap().iter().enumerate() {
        let call = step["call"].as_array().unwrap();
        let m = call[0].as_str().unwrap();
        let arg = |i: usize| -> Value {
            match call.get(i) {
                Some(Value::String(s)) if s == "$NOPE" => json!("br-ffffff"),
                Some(Value::String(s)) if s.starts_with("$G") => {
                    json!(made[s[2..].parse::<usize>().unwrap() - 1])
                }
                Some(v) => v.clone(),
                None => Value::Null,
            }
        };
        let id = arg(1).as_str().unwrap_or("").to_string();
        let res: Result<Value, (&str, String)> = match m {
            "list" => Ok(Value::Array(store.list())),
            "create" => store
                .create(Some(&arg(1)), &arg(2), Some(&arg(3)), Some(&known))
                .map_err(|e| ("ValueError", e)),
            "peers" => Ok(json!(store.peers(arg(1).as_str().unwrap()))),
            "sync" => Ok(json!(store.sync(&root))),
            "set_enabled" => match store.set_enabled(&id, &arg(2)) {
                Ok(Some(v)) => Ok(v),
                Ok(None) => Err(("KeyError", String::new())),
                Err(e) => Err(("ValueError", e)),
            },
            "set_mode" => match store.set_mode(&id, &arg(2)) {
                Ok(Some(v)) => Ok(v),
                Ok(None) => Err(("KeyError", String::new())),
                Err(e) => Err(("ValueError", e)),
            },
            "delete" => match store.delete(&id) {
                Ok(true) => Ok(Value::Null),
                Ok(false) => Err(("KeyError", String::new())),
                Err(e) => Err(("ValueError", e)),
            },
            other => panic!("{other}"),
        };
        if m == "create" {
            if let Ok(v) = &res {
                made.push(v["id"].as_str().unwrap().to_string());
            }
        }
        let got = match &res {
            Ok(v) => json!({"ok": v}),
            Err((k, msg)) => json!({"error": k, "message": msg}),
        };
        let got: Value = serde_json::from_str(&norm(&got.to_string())).unwrap();
        let want = &step["res"];
        let same = if want.get("error").is_some_and(|e| e == "KeyError") {
            got["error"] == "KeyError"
        } else {
            got == *want
        };
        if !same {
            bad.push(format!("call {n} {call:?}: {got} != {want}"));
        }
        let file = std::fs::read_to_string(&path).ok();
        let file = file.map(|f| norm(&f));
        if file.as_deref() != step["files"]["bridges"].as_str() {
            bad.push(format!(
                "call {n} {call:?}: the groups file\\n{}\\n!=\\n{}",
                file.unwrap_or_default(),
                step["files"]["bridges"]
            ));
        }
        for (v, want) in step["files"]["configs"].as_object().unwrap() {
            let have =
                std::fs::read_to_string(root.join(v).join("_brain").join("config.json")).unwrap();
            if have != want.as_str().unwrap() {
                bad.push(format!(
                    "call {n} {call:?}: {v}'s config.json {have:?} != {want}"
                ));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
