//! Combined cortexes: replays rust/fixtures/golden/comb.json (recorded from the Python server by
//! rust/tools/gen_golden_comb.py) against the Rust server on fresh copies of examples/fern-cortex and
//! examples/kitchen-cortex configured as siblings, in four scenarios (the config's siblings under the vaults' own names
//! and under their folder names; the hub's `read` and `maintain` combinations), and compares exactly the normalised
//! answers, the cross-cortex telemetry (without its instants) and the peer events of both vaults' feeds.
#[path = "mcp_common/mod.rs"]
mod common;
use common::*;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(vaults: &Path, extra: &[&std::ffi::OsStr]) -> (Server, u16) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cortex-mcp"))
        .args(["serve", "--vaults"])
        .arg(vaults)
        .args(["--port", "0"])
        .args(extra)
        .env("CORTEX_SYSTEM", "windows")
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .expect("the server starts");
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let port = loop {
        let line = lines
            .next()
            .expect("the server says where it listens")
            .unwrap();
        if let Some(rest) = line.split("http://127.0.0.1:").nth(1) {
            break rest.split('/').next().unwrap().parse::<u16>().unwrap();
        }
    };
    std::thread::spawn(move || for _ in lines {});
    (Server(child), port)
}

fn fixture() -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/comb.json"
        ))
        .unwrap(),
    )
    .unwrap()
}

/// `<tmp>/<tag>/vaults/{fern-cortex,kitchen-cortex}`: fresh copies with the scenario's siblings in their configs.
fn fresh(tag: &str, siblings: &Value) -> (PathBuf, PathBuf) {
    let base = std::env::temp_dir().join(format!("cortex-comb-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let vaults = base.join("vaults");
    for name in ["fern-cortex", "kitchen-cortex"] {
        let vault = vaults.join(name);
        copy_dir(&examples().join(name), &vault);
        std::fs::create_dir_all(vault.join("_brain").join("state")).unwrap();
        let cfg = vault.join("_brain").join("config.json");
        let mut c: Value = serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
        c["siblings"] = siblings[name].clone();
        std::fs::write(&cfg, serde_json::to_string_pretty(&c).unwrap() + "\n").unwrap();
    }
    std::fs::write(
        vaults
            .join("fern-cortex")
            .join("_brain")
            .join("state")
            .join("mcp.token"),
        format!("{TOKEN}\n"),
    )
    .unwrap();
    (base, vaults)
}

fn answer_of(got: &Resp, rules: &[(regex::Regex, String)]) -> Value {
    let norm = normalise(rules, &got.body);
    if norm.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&norm).unwrap_or(Value::String(norm))
    }
}

/// The telemetry lines without their instant.
fn telemetry(file: &Path) -> Vec<Value> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .map(|l| {
            let mut e: Value = serde_json::from_str(l).unwrap();
            e.as_object_mut().unwrap().remove("t");
            e
        })
        .collect()
}

/// The peer events of a vault's feed, without their instants.
fn peer_events(vault: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(vault.join("_brain").join("state").join("activity.js"))
        .unwrap_or_default();
    let Some(body) = text.strip_prefix("window.BRAIN_ACTIVITY = ") else {
        return Vec::new();
    };
    let data: Value = serde_json::from_str(body.trim_end().trim_end_matches(';')).unwrap();
    data["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["e"].as_str().is_some_and(|k| k.starts_with("peer-")))
        .map(|e| {
            let mut e = e.clone();
            e.as_object_mut().unwrap().remove("t");
            e
        })
        .collect()
}

#[test]
fn the_rust_server_answers_the_python_conversations_of_combined_cortexes() {
    let golden = fixture();
    let rules = normalizer(&golden["normalize"]);
    let token = golden["token"].as_str().unwrap();
    for sc in golden["scenarios"].as_array().unwrap() {
        let name = sc["name"].as_str().unwrap();
        let (base, vaults) = fresh(name, &sc["siblings"]);
        let data = base.join("data");
        let mut extra: Vec<std::ffi::OsString> = Vec::new();
        if sc["bridges"].is_object() {
            std::fs::create_dir_all(&data).unwrap();
            std::fs::write(data.join("bridges.json"), sc["bridges"].to_string()).unwrap();
            extra.push("--bridges".into());
            extra.push(data.join("bridges.json").into_os_string());
            if sc["approvals"].as_bool() == Some(true) {
                extra.push("--approvals".into());
                extra.push(data.join("approvals.json").into_os_string());
            }
        }
        let extra_ref: Vec<&std::ffi::OsStr> = extra.iter().map(|s| s.as_os_str()).collect();
        let (server, port) = start(&vaults, &extra_ref);
        let steps = sc["steps"].as_array().unwrap();
        let mut failures = Vec::new();
        let mut saved: Vec<(String, String)> = Vec::new();
        for s in steps {
            let headers: Vec<(String, String)> = s["headers"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap().replace("$TOKEN", token)))
                .collect();
            let mut body = s.get("body").map(Value::to_string);
            for (k, v) in &saved {
                body = body.map(|b| b.replace(&format!("${k}"), v));
            }
            let mut got = http(
                port,
                s["method"].as_str().unwrap(),
                s["path"].as_str().unwrap(),
                &headers,
                body.as_deref(),
            );
            // random ids: a step may `save` the first group of a pattern over its answer's text as $NAME
            for (k, id) in &saved {
                got.body = got.body.replace(id.as_str(), &format!("<{k}>"));
            }
            if let Some(saves) = s.get("save").and_then(Value::as_object) {
                for (k, pat) in saves {
                    let text = got.json()["result"]["content"][0]["text"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    let re = regex::Regex::new(pat.as_str().unwrap()).unwrap();
                    let m = re
                        .captures(&text)
                        .and_then(|c| c.get(1))
                        .expect("an id to save");
                    got.body = got.body.replace(m.as_str(), &format!("<{k}>"));
                    saved.push((k.clone(), m.as_str().to_string()));
                }
            }
            let want = &s["expect"];
            let mut problems = Vec::new();
            if got.status as u64 != want["status"].as_u64().unwrap() {
                problems.push(format!("status {} != {}", got.status, want["status"]));
            }
            let (got_body, want_body) = (
                answer_of(&got, &rules),
                want.get("body").cloned().unwrap_or(Value::Null),
            );
            if got_body != want_body {
                problems.push(format!(
                    "body differs\n  want: {}\n  got:  {}",
                    serde_json::to_string_pretty(&want_body).unwrap(),
                    serde_json::to_string_pretty(&got_body).unwrap()
                ));
            }
            if !problems.is_empty() {
                failures.push(format!("[{name}] {}: {}", s["name"], problems.join("; ")));
            }
        }
        drop(server);
        let after = &sc["after"];
        let got_after = json!({
            "telemetry": telemetry(&data.join("bridge_telemetry.jsonl")),
            "feeds": {
                "fern-cortex": peer_events(&vaults.join("fern-cortex")),
                "kitchen-cortex": peer_events(&vaults.join("kitchen-cortex")),
            }
        });
        if &got_after != after {
            failures.push(format!(
                "[{name}] what was left behind differs\n  want: {}\n  got:  {}",
                serde_json::to_string_pretty(after).unwrap(),
                serde_json::to_string_pretty(&got_after).unwrap()
            ));
        }
        assert!(
            failures.is_empty(),
            "{} problems in {name} ({} steps):\n{}",
            failures.len(),
            steps.len(),
            failures.join("\n\n")
        );
    }
}
