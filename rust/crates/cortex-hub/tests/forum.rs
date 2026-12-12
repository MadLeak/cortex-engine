//! Replays rust/fixtures/golden/forum.json (recorded from scripts/hub_forum.py by rust/tools/gen_golden_forum.py): every
//! call must answer what Python answered and leave the very same forum.json on disk, byte for byte.
use cortex_hub::forum::{agent_key, line, sensitive, ForumError, News, Opening, Store};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

fn tmp(name: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("forum-golden-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}

fn opt<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v[k].as_str()
}

fn expect(r: Result<Value, ForumError>) -> Value {
    match r {
        Ok(v) => json!({"ok": v}),
        Err(e) => {
            let kind = match &e {
                ForumError::Refused(_) => "ForumError",
                ForumError::NotFound(_) => "KeyError",
                ForumError::Permission(_) => "PermissionError",
            };
            json!({"err": [kind, e.to_string()]})
        }
    }
}

#[test]
fn the_rust_forum_answers_and_writes_what_python_does() {
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/forum.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let dir = tmp("replay");
    let path = dir.join("data").join("forum.json");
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
            "create" => {
                let how = Opening {
                    agent: o["agent"].as_bool().unwrap(),
                    viewer: opt(o, "viewer"),
                    key: opt(o, "key"),
                };
                expect(
                    store
                        .create(
                            &s(o, "author"),
                            &o["category"],
                            &o["title"],
                            &o["text"],
                            &s(o, "vault"),
                            &how,
                        )
                        .map(|t| serde_json::to_value(t).unwrap()),
                )
            }
            "reply" => expect(
                store
                    .reply(
                        &s(o, "id"),
                        &s(o, "author"),
                        &o["text"],
                        o["agent"].as_bool().unwrap(),
                        opt(o, "viewer"),
                    )
                    .map(|t| serde_json::to_value(t).unwrap()),
            ),
            "get" => expect(Ok(serde_json::to_value(
                store.get(&s(o, "id"), opt(o, "viewer")),
            )
            .unwrap())),
            "listing" => expect(Ok(
                serde_json::to_value(store.listing(opt(o, "category"))).unwrap()
            )),
            "unseen" => {
                let (new, more) =
                    store.unseen(&s(o, "viewer"), o["limit"].as_u64().unwrap() as usize);
                expect(Ok(json!({"new": new, "more": more})))
            }
            "close" => expect(
                store
                    .close(&s(o, "id"), &s(o, "who"), o["closed"].as_bool().unwrap())
                    .map(|t| serde_json::to_value(t).unwrap()),
            ),
            "delete" => expect(
                store
                    .delete(&s(o, "id"), &s(o, "who"), o["post"].as_i64())
                    .map(|()| Value::Null),
            ),
            "sensitive" => expect(Ok(Value::Array(
                o["texts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| json!(sensitive(t.as_str().unwrap())))
                    .collect(),
            ))),
            "agent_key" => expect(Ok(json!(agent_key(opt(o, "by"), &s(o, "vault"))))),
            "line" => {
                let n: News = News {
                    id: s(&o["news"], "id"),
                    category: s(&o["news"], "category"),
                    title: s(&o["news"], "title"),
                    author: s(&o["news"], "author"),
                    text: s(&o["news"], "text"),
                };
                expect(Ok(json!(line(&n, 110))))
            }
            "reload" => {
                store = open();
                expect(Ok(Value::Null))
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
        let file = std::fs::read_to_string(&path).ok();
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
                "op {i} {}: forum.json differs at line {at}: got {:?} want {:?}",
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
