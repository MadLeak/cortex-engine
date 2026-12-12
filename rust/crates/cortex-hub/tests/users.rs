//! Replays rust/fixtures/golden/users.json (recorded from scripts/hub_users.py by rust/tools/gen_golden_users.py):
//! invitations, accounts, passwords (scrypt), sessions, passkeys and access, each call answering what Python answered
//! and leaving the very same users.json on disk, byte for byte.
use cortex_hub::users::*;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

fn tmp(name: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("users-golden-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn roles(v: &Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn opt(v: &Value) -> Option<&str> {
    v.as_str()
}

fn principal(v: &Value) -> Principal {
    Principal {
        id: s(&v["id"]).into(),
        name: s(&v["name"]).into(),
        admin: v["admin"].as_bool().unwrap(),
        roles: roles(&v["roles"]),
    }
}

fn counting() -> Source {
    let (a, b, c) = (
        Arc::new(AtomicU64::new(0)),
        Arc::new(AtomicU64::new(0)),
        Arc::new(AtomicU64::new(0)),
    );
    Source {
        urlsafe: Box::new(move |k| format!("tok{:05}-{k}", a.fetch_add(1, Ordering::SeqCst) + 1)),
        hex: Box::new(move |k| {
            format!(
                "{:0width$x}",
                b.fetch_add(1, Ordering::SeqCst) + 1,
                width = 2 * k
            )
        }),
        bytes: Box::new(move |k| {
            let n = c.fetch_add(1, Ordering::SeqCst) + 1;
            let mut out = vec![0u8; k];
            out[k - 8..].copy_from_slice(&n.to_be_bytes());
            out
        }),
    }
}

fn ok<T>(r: Result<T, UserError>, f: impl FnOnce(T) -> Value) -> Result<Value, String> {
    r.map(f).map_err(|e| e.0)
}

#[test]
fn the_rust_users_answer_and_write_what_python_does() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/users.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let dir = tmp("replay");
    let path = dir.join("data").join("users.json");
    let now = Arc::new(AtomicU64::new(g["t0"].as_f64().unwrap().to_bits()));
    let n = now.clone();
    let store = Store::with(
        Some(path.clone()),
        Box::new(move || f64::from_bits(n.load(Ordering::SeqCst))),
        counting(),
    );
    let key_admin = principal(&g["key_admin"]);
    let mut failures = Vec::new();
    for (i, o) in g["ops"].as_array().unwrap().iter().enumerate() {
        now.store(o["now"].as_f64().unwrap().to_bits(), Ordering::SeqCst);
        let a = o["args"].as_array().unwrap();
        let got: Result<Value, String> = match s(&o["op"]) {
            "invite" => ok(
                store.invite(
                    s(&a[0]),
                    a[1].as_bool().unwrap(),
                    roles(&a[2]),
                    s(&a[3]),
                    a.get(4).and_then(opt),
                ),
                |t| json!(t),
            ),
            "pending" => Ok(store.pending(s(&a[0])).unwrap_or(Value::Null)),
            "accept" => ok(store.accept(s(&a[0]), s(&a[1]), s(&a[2])), |p| p.to_value()),
            "list_invites" => Ok(json!(store.list_invites())),
            "list_users" => Ok(json!(store.list_users())),
            "cancel_invite" => ok(store.cancel_invite(s(&a[0])), |_| Value::Null),
            "authenticate" => Ok(store
                .authenticate(s(&a[0]), s(&a[1]))
                .map_or(Value::Null, |p| p.to_value())),
            "new_session" => Ok(json!(store.new_session(s(&a[0]), s(&a[1]), opt(&a[2])))),
            "session" => {
                let who = store.session(
                    s(&a[0]),
                    (!a[1].is_null()).then_some(&key_admin),
                    opt(&a[2]),
                );
                Ok(who.map_or(Value::Null, |p| p.to_value()))
            }
            "sessions_of" => Ok(json!(store.sessions_of(s(&a[0]), s(&a[1])))),
            "end_session_id" => ok(store.end_session_id(s(&a[0]), s(&a[1])), |_| Value::Null),
            "end_session" => {
                store.end_session(s(&a[0]));
                Ok(Value::Null)
            }
            "end_sessions_of" => Ok(json!(store.end_sessions_of(s(&a[0])))),
            "change_password" => ok(
                store.change_password(s(&a[0]), s(&a[1]), s(&a[2]), a.get(3).and_then(opt)),
                |_| Value::Null,
            ),
            "set_access" => ok(
                store.set_access(s(&a[0]), a[1].as_bool().unwrap(), roles(&a[2])),
                |p| p.to_value(),
            ),
            "add_passkey" => ok(store.add_passkey(s(&a[0]), &a[1], s(&a[2])), |_| {
                Value::Null
            }),
            "passkeys_of" => Ok(json!(store.passkeys_of(s(&a[0])))),
            "credential_ids" => Ok(json!(store.credential_ids(s(&a[0])))),
            "find_passkey" => Ok(store
                .find_passkey(s(&a[0]))
                .map_or(json!([null, null]), |(uid, pk)| json!([uid, pk]))),
            "used_passkey" => ok(
                store.used_passkey(s(&a[0]), s(&a[1]), a[2].as_u64().unwrap() as u32),
                |p| p.to_value(),
            ),
            "remove_passkey" => ok(store.remove_passkey(s(&a[0]), s(&a[1])), |_| Value::Null),
            "delete_user" => ok(store.delete_user(s(&a[0])), |_| Value::Null),
            other => panic!("unknown op {other}"),
        };
        let want = &o["want"];
        let label = format!("op {i} {} {}", o["op"], o["args"]);
        match (want.get("ok"), want.get("err"), &got) {
            (Some(w), _, Ok(v)) if w == v => {}
            (Some(w), _, other) => failures.push(format!("{label}: want {w}, got {other:?}")),
            (_, Some(e), Err(m)) if s(e) == "<KeyError>" || s(e) == m => {}
            (_, Some(e), other) => {
                failures.push(format!("{label}: want refusal {e}, got {other:?}"))
            }
            _ => failures.push(format!("{label}: malformed")),
        }
        let disk = std::fs::read_to_string(&path)
            .ok()
            .map(|t| t.replace("\r\n", "\n"));
        if disk.as_deref() != o["file"].as_str() {
            failures.push(format!(
                "{label}: users.json differs\n--- want\n{}\n--- got\n{}",
                o["file"].as_str().unwrap_or("(none)"),
                disk.unwrap_or_default()
            ));
        }
        if failures.len() > 3 {
            break;
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn passwords_roles_rights_and_names_answer_what_python_does() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/users.json"
        ))
        .unwrap(),
    )
    .unwrap();
    for h in g["hashes"].as_array().unwrap() {
        let salt: Vec<u8> = (0..32)
            .step_by(2)
            .map(|i| u8::from_str_radix(&s(&h["hash"][1])[i..i + 2], 16).unwrap())
            .collect();
        assert_eq!(hash_password(s(&h["hash"][0]), &salt), s(&h["hash"][2]));
    }
    for c in g["checks"].as_array().unwrap() {
        assert_eq!(
            check_password(s(&c[0]), s(&c[1])),
            c[2].as_bool().unwrap(),
            "check {c}"
        );
    }
    for c in g["password_ok"].as_array().unwrap() {
        let Some(pw) = c[0].as_str() else {
            continue; // not a string: the HTTP layer hands over text only
        };
        match password_ok(pw) {
            Ok(p) => assert_eq!(json!(p), c[1]["ok"], "{c}"),
            Err(e) => assert_eq!(json!(e.0), c[1]["err"], "{c}"),
        }
    }
    for c in g["clean_roles"].as_array().unwrap() {
        let names: Option<BTreeSet<String>> = c[1]
            .as_array()
            .map(|a| a.iter().map(|x| s(x).to_string()).collect());
        match clean_roles(&c[0], names.as_ref()) {
            Ok(m) => assert_eq!(Value::Object(m), c[2]["ok"], "{c}"),
            Err(e) => assert_eq!(json!(e.0), c[2]["err"], "{c}"),
        }
    }
    for c in g["allows"].as_array().unwrap() {
        let who = c[0].as_object().map(|o| Principal {
            id: "x".into(),
            name: "x".into(),
            admin: o["admin"].as_bool().unwrap(),
            roles: o.get("roles").map_or_else(Map::new, roles),
        });
        assert_eq!(
            allows(who.as_ref(), s(&c[1]), c[2].as_str()),
            c[3].as_bool().unwrap(),
            "allows {c}"
        );
    }
    for c in g["names"].as_array().unwrap() {
        assert_eq!(name_ok(s(&c[0])), c[1].as_bool().unwrap(), "name {c}");
    }
}
