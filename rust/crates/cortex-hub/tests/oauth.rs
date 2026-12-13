//! Replays rust/fixtures/golden/oauth.json (recorded from scripts/hub_oauth.py by rust/tools/gen_golden_oauth.py): the
//! helpers (redirect URIs, PKCE, addresses, limiters, metadata) and the store (registration, codes, exchange, refresh
//! rotation and reuse, access checks, revoke, sessions, aging) answer what Python answered, raise the same alerts and
//! leave Python's oauth.json text.
use cortex_hub::oauth::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect()
}

fn form(v: &Value) -> BTreeMap<String, String> {
    v.as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
        .collect()
}

fn err(e: OAuthError) -> Value {
    json!({"err": [e.error, e.description, e.status]})
}

#[test]
fn the_rust_oauth_answers_and_writes_what_python_does() {
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/oauth.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let resources: BTreeMap<String, String> = golden["resources"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
        .collect();
    let vault_for = |r: &str| resources.get(r).cloned();
    let dir = std::env::temp_dir().join(format!("oauth-golden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("data").join("oauth.json");
    let now = Arc::new(AtomicU64::new(golden["t0"].as_f64().unwrap().to_bits()));
    let counter = Arc::new(AtomicU64::new(0));
    let alerts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let open = || {
        let (n, c, a) = (now.clone(), counter.clone(), alerts.clone());
        Store::with(
            Some(path.clone()),
            Box::new(move || f64::from_bits(n.load(Ordering::SeqCst))),
            Box::new(move |k| format!("tok{:05}-{k}", c.fetch_add(1, Ordering::SeqCst) + 1)),
            Box::new(move |kind, vault, detail| {
                a.lock().unwrap().push(json!([kind, vault, detail]));
            }),
        )
    };
    let mut store = open();
    let mut failures = Vec::new();
    for (i, o) in golden["ops"].as_array().unwrap().iter().enumerate() {
        if let Some(t) = o["now"].as_f64() {
            now.store(t.to_bits(), Ordering::SeqCst);
        }
        alerts.lock().unwrap().clear();
        let s = |k: &str| o[k].as_str().unwrap_or("").to_string();
        let got = match o["op"].as_str().unwrap() {
            "clean_uri" => {
                json!({"ok": strs(&o["uris"]).iter().map(|u| clean_uri(u)).collect::<Vec<_>>()})
            }
            "redirect_ok" => {
                json!({"ok": strs(&o["uris"]).iter().map(|u| redirect_ok(u)).collect::<Vec<_>>()})
            }
            "redirect_matches" => {
                let reg = strs(&o["registered"]);
                json!({"ok": strs(&o["given"]).iter().map(|g| redirect_matches(&reg, g)).collect::<Vec<_>>()})
            }
            "pkce" => json!({"ok": o["pairs"].as_array().unwrap().iter()
                .map(|p| pkce_ok(p[0].as_str(), p[1].as_str().unwrap())).collect::<Vec<_>>()}),
            "with_query" => json!({"ok": o["cases"].as_array().unwrap().iter().map(|c| {
                let params: Vec<(String, String)> = c[1].as_object().unwrap().iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())).collect();
                let refs: Vec<(&str, &str)> = params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                with_query(c[0].as_str().unwrap(), &refs)
            }).collect::<Vec<_>>()}),
            "limit_key" => {
                json!({"ok": strs(&o["addrs"]).iter().map(|a| limit_key(a)).collect::<Vec<_>>()})
            }
            "client_address" => {
                let trusted: Vec<_> = strs(&o["trusted"])
                    .iter()
                    .flat_map(|x| x.split(',').map(String::from).collect::<Vec<_>>())
                    .filter_map(|x| parse_proxy(&x))
                    .collect();
                json!({"ok": o["cases"].as_array().unwrap().iter()
                    .map(|c| client_address(c[0].as_str().unwrap(), &strs(&c[1]), &trusted)).collect::<Vec<_>>()})
            }
            "metadata" => json!({"ok": metadata(&s("base"))}),
            "stamp" => {
                json!({"ok": o["times"].as_array().unwrap().iter().map(|t| stamp(t.as_f64())).collect::<Vec<_>>()})
            }
            "limiter" => {
                let (n2,) = (now.clone(),);
                let lim = Limiter::with_clock(
                    o["limit"].as_u64().unwrap() as usize,
                    o["window"].as_f64().unwrap(),
                    o["block"].as_f64().unwrap(),
                    Box::new(move || f64::from_bits(n2.load(Ordering::SeqCst))),
                );
                let mut out = Vec::new();
                for ev in o["events"].as_array().unwrap() {
                    now.store(ev[2].as_f64().unwrap().to_bits(), Ordering::SeqCst);
                    let a = ev[1].as_str().unwrap();
                    out.push(if ev[0] == "fail" {
                        json!(lim.fail(a))
                    } else {
                        json!(lim.wait(a))
                    });
                }
                json!({"ok": out})
            }
            "register" => match store.register(&o["meta"]) {
                Ok(v) => json!({"ok": v}),
                Err(e) => err(e),
            },
            "client" => json!({"ok": store.client(o["id"].as_str())}),
            "new_code" => {
                json!({"ok": store.new_code(&s("client"), &s("redirect_uri"), &s("challenge"), &s("vault"), &s("resource"))})
            }
            "exchange" => match store.exchange(&form(&o["form"]), &vault_for) {
                Ok(v) => json!({"ok": v}),
                Err(e) => err(e),
            },
            "refresh" => match store.refresh(&form(&o["form"]), &vault_for) {
                Ok(v) => json!({"ok": v}),
                Err(e) => err(e),
            },
            "check_access" => json!({"ok": store.check_access(&s("token"), &s("vault"))}),
            "revoke" => json!({"ok": store.revoke(&s("id"))}),
            "sessions" => json!({"ok": store.sessions()}),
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
                    .take(400)
                    .collect::<String>(),
                got.to_string().chars().take(400).collect::<String>()
            ));
        }
        let raised = Value::Array(alerts.lock().unwrap().clone());
        if raised != o["alerts"] {
            failures.push(format!(
                "op {i} {}: alerts {raised} want {}",
                o["op"], o["alerts"]
            ));
        }
        if let Some(want) = o.get("file") {
            let file = std::fs::read(&path)
                .ok()
                .map(|b| String::from_utf8(b).unwrap().replace("\r\n", "\n"));
            if file.as_deref() != want.as_str() {
                let (a, b) = (
                    file.unwrap_or_default(),
                    want.as_str().unwrap_or("").to_string(),
                );
                let at = a
                    .lines()
                    .zip(b.lines())
                    .position(|(x, y)| x != y)
                    .unwrap_or(0);
                failures.push(format!(
                    "op {i} {}: oauth.json differs at line {at}: got {:?} want {:?}",
                    o["op"],
                    a.lines().nth(at),
                    b.lines().nth(at)
                ));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        failures.is_empty(),
        "{} differences:\n{}",
        failures.len(),
        failures
            .iter()
            .take(15)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
