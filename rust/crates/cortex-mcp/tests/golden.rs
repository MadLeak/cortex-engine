//! Replays the conversation rust/fixtures/golden/mcp.json (recorded from the Python server by
//! rust/tools/gen_golden_mcp.py) against the Rust server on a fresh copy of examples/fern-cortex and compares the
//! normalised answers exactly. Steps marked `pending` are not ported yet: they must answer "not yet ported".
mod common;
use common::*;
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts the binary on an ephemeral port; returns it once it says where it listens.
fn start(vaults: &std::path::Path) -> (Server, u16) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cortex-mcp"))
        .args(["serve", "--vaults"])
        .arg(vaults)
        .args(["--port", "0"])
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
    // keep draining the journal so the server never blocks on a full pipe
    std::thread::spawn(move || for _ in lines {});
    (Server(child), port)
}

#[test]
fn the_rust_server_answers_the_python_conversation() {
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/mcp.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let rules = normalizer(&golden["normalize"]);
    let pending = golden["pending_text"].as_str().unwrap();
    let (vaults, _) = fresh_fern("golden");
    let (_server, port) = start(&vaults);
    let token = golden["token"].as_str().unwrap();
    let mut failures = Vec::new();
    let steps = golden["steps"].as_array().unwrap();
    for s in steps {
        let name = s["name"].as_str().unwrap();
        let headers: Vec<(String, String)> = s["headers"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().replace("$TOKEN", token)))
            .collect();
        let body = match (s.get("body"), s.get("raw")) {
            (Some(b), _) => Some(b.to_string()),
            (_, Some(r)) => Some(r.as_str().unwrap().to_string()),
            _ => None,
        };
        let got = http(
            port,
            s["method"].as_str().unwrap(),
            s["path"].as_str().unwrap(),
            &headers,
            body.as_deref(),
        );
        let want = &s["expect"];
        if s.get("pending").is_some() {
            let j = got.json();
            let text = j["result"]["content"][0]["text"].as_str().unwrap_or("");
            if got.status != 200 || j["result"]["isError"] != true || !text.starts_with(pending) {
                failures.push(format!(
                    "{name}: expected a refusal starting {pending:?}, got {} {}",
                    got.status, got.body
                ));
            }
            continue;
        }
        let mut problems = Vec::new();
        if got.status as u64 != want["status"].as_u64().unwrap() {
            problems.push(format!("status {} != {}", got.status, want["status"]));
        }
        for (k, v) in want["headers"].as_object().unwrap() {
            if got.header(k) != v.as_str() {
                problems.push(format!("header {k}: {:?} != {v}", got.header(k)));
            }
        }
        let norm = normalise(&rules, &got.body);
        let got_body: Value = if norm.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&norm).unwrap_or(Value::String(norm.clone()))
        };
        let want_body = want.get("body").cloned().unwrap_or(Value::Null);
        if got_body != want_body {
            problems.push(format!(
                "body differs\n  want: {}\n  got:  {}",
                serde_json::to_string_pretty(&want_body).unwrap(),
                serde_json::to_string_pretty(&got_body).unwrap()
            ));
        }
        if !problems.is_empty() {
            failures.push(format!("{name}: {}", problems.join("; ")));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} steps differ:\n{}",
        failures.len(),
        steps.len(),
        failures.join("\n\n")
    );
}
