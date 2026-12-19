//! Replays rust/fixtures/golden/approvals.json (recorded from scripts/hub_approvals.py by
//! rust/tools/gen_golden_approvals.py): every call answers what Python answered, and the approvals.json left on disk is
//! Python's text (line ends compared as `\n`: each writes the platform's own).
use cortex_hub::approvals::{fingerprint, ApprovalError, Bound, Store};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}

fn err(e: ApprovalError) -> Value {
    let (k, m) = match e {
        ApprovalError::Value(m) => ("ValueError", m),
        ApprovalError::Key(m) => ("KeyError", m),
        ApprovalError::Overflow(m) => ("OverflowError", m),
    };
    json!({"err": [k, m]})
}

#[test]
fn the_rust_store_answers_and_writes_what_python_does() {
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/approvals.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let dir = std::env::temp_dir().join(format!("approvals-golden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("data").join("approvals.json");
    let now = Arc::new(AtomicU64::new(golden["t0"].as_f64().unwrap().to_bits()));
    let counter = Arc::new(AtomicU64::new(0));
    let open = || {
        let (n, c) = (now.clone(), counter.clone());
        Store::with(
            Some(path.clone()),
            Box::new(move || f64::from_bits(n.load(Ordering::SeqCst))),
            Box::new(move || format!("{:08x}", c.fetch_add(1, Ordering::SeqCst) + 1)),
        )
    };
    let mut store = open();
    let mut failures = Vec::new();
    for (i, o) in golden["ops"].as_array().unwrap().iter().enumerate() {
        if let Some(t) = o["now"].as_f64() {
            now.store(t.to_bits(), Ordering::SeqCst);
        }
        let got = match o["op"].as_str().unwrap() {
            "ask" => match store.ask(
                &s(o, "vault"),
                o["by"].as_str(),
                &s(o, "verb"),
                &o["args"],
                &s(o, "layer"),
                o["origin"].as_str(),
                &Bound {
                    state: s(o, "state"),
                    node: o["node"].as_object().cloned().unwrap_or_default(),
                },
            ) {
                Ok(r) => json!({"ok": r.to_value(true)}),
                Err(e) => err(e),
            },
            "get" => json!({"ok": store.get(&s(o, "id")).map(|r| r.to_value(true))}),
            "use" => match store.r#use(
                &s(o, "id"),
                &s(o, "vault"),
                &s(o, "verb"),
                &o["args"],
                &s(o, "state"),
            ) {
                Ok(()) => json!({"ok": [true, ""]}),
                Err(why) => json!({"ok": [false, why]}),
            },
            "refund" => {
                store.refund(&s(o, "id"));
                json!({"ok": null})
            }
            "decide" => match store.decide(&s(o, "id"), &s(o, "decision"), &s(o, "who")) {
                Ok(r) => json!({"ok": r.to_value(true)}),
                Err(e) => err(e),
            },
            "decide_many" => {
                let forbid: Vec<String> = o["forbid"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap().to_string())
                    .collect();
                let allow = |v: &str| !forbid.iter().any(|f| f == v);
                json!({"ok": store.decide_many(o["decisions"].as_array().unwrap(), &s(o, "who"), Some(&allow))})
            }
            "listing" => {
                let vaults: Vec<String> = o["vaults"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap().to_string())
                    .collect();
                let refs: Vec<&str> = vaults.iter().map(String::as_str).collect();
                json!({"ok": store.listing(&refs).iter().map(|r| r.to_value(false)).collect::<Vec<_>>()})
            }
            "fingerprint" => {
                json!({"ok": fingerprint(&s(o, "vault"), &s(o, "verb"), &o["args"])})
            }
            "reload" => {
                store = open();
                json!({"ok": null})
            }
            other => panic!("unknown op {other}"),
        };
        if got != o["expect"] {
            failures.push(format!(
                "op {i} {}: want {} got {}",
                o["op"],
                o["expect"]
                    .to_string()
                    .chars()
                    .take(300)
                    .collect::<String>(),
                got.to_string().chars().take(300).collect::<String>()
            ));
        }
        let file = std::fs::read(&path)
            .ok()
            .map(|b| String::from_utf8(b).unwrap().replace("\r\n", "\n"));
        let want = o["file"].as_str().map(String::from);
        if file != want {
            let (a, b) = (
                file.clone().unwrap_or_default(),
                want.clone().unwrap_or_default(),
            );
            let at = a
                .lines()
                .zip(b.lines())
                .position(|(x, y)| x != y)
                .unwrap_or(0);
            failures.push(format!(
                "op {i} {}: approvals.json differs at line {at}: got {:?} want {:?}",
                o["op"],
                a.lines().nth(at),
                b.lines().nth(at)
            ));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        failures.is_empty(),
        "{} differences:\n{}",
        failures.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
