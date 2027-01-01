//! Replays the conversation rust/fixtures/golden/mcp.json (recorded from the Python server by
//! rust/tools/gen_golden_mcp.py) against the Rust server on a fresh copy of examples/fern-cortex and compares the
//! normalised answers exactly. Steps marked `pending` are not ported yet: they must answer "not yet ported".
#[path = "mcp_common/mod.rs"]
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
fn start(
    vaults: &std::path::Path,
    extra: &[&std::ffi::OsStr],
    env: &[(&str, &str)],
) -> (Server, u16) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cortex-mcp"))
        .args(["serve", "--vaults"])
        .arg(vaults)
        .args(["--port", "0", "--mcp-only"])
        .args(extra)
        .env("CORTEX_SYSTEM", "windows")
        .envs(env.iter().copied())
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

fn fixture() -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/mcp.json"
        ))
        .unwrap(),
    )
    .unwrap()
}

/// Replays `steps` against the server on `port`; returns what differs. A step may `save` the first group of a
/// pattern over its answer's text as `$NAME` for the steps after it (random ids): the answers then say `<NAME>`.
fn replay(
    steps: &[Value],
    port: u16,
    token: &str,
    rules: &[(regex::Regex, String)],
    pending: &str,
) -> Vec<String> {
    let mut failures = Vec::new();
    let mut saved: Vec<(String, String)> = Vec::new();
    for s in steps {
        let name = s["name"].as_str().unwrap();
        let headers: Vec<(String, String)> = s["headers"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().replace("$TOKEN", token)))
            .collect();
        let mut body = match (s.get("body"), s.get("raw")) {
            (Some(b), _) => Some(b.to_string()),
            (_, Some(r)) => Some(r.as_str().unwrap().to_string()),
            _ => None,
        };
        let mut path = s["path"].as_str().unwrap().to_string();
        for (k, v) in &saved {
            body = body.map(|b| b.replace(&format!("${k}"), v));
            path = path.replace(&format!("${k}"), v);
        }
        if !saved.is_empty() || s.get("save").is_some() {
            // a replay of the forum: each step comes a moment after the one before, as it did in Python
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let got = http(
            port,
            s["method"].as_str().unwrap(),
            &path,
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
        let mut raw = got.body.clone();
        for (k, id) in &saved {
            raw = raw.replace(id.as_str(), &format!("<{k}>"));
        }
        if let Some(saves) = s.get("save").and_then(Value::as_object) {
            for (k, pat) in saves {
                let text = got.json()["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                let re = regex::Regex::new(pat.as_str().unwrap()).unwrap();
                match re.captures(&text).and_then(|c| c.get(1)) {
                    Some(m) => {
                        raw = raw.replace(m.as_str(), &format!("<{k}>"));
                        saved.push((k.clone(), m.as_str().to_string()));
                    }
                    None => problems.push(format!("nothing to save as {k} in {text:?}")),
                }
            }
        }
        let norm = normalise(rules, &raw);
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
    failures
}

#[test]
fn the_rust_server_answers_the_python_conversation() {
    let golden = fixture();
    let rules = normalizer(&golden["normalize"]);
    let pending = golden["pending_text"].as_str().unwrap();
    let (vaults, _) = fresh_fern("golden");
    // ages and proposals depend on the date: run on the day the conversation was recorded
    let (_server, port) = start(&vaults, &[], &[("CORTEX_FAKE_NOW", "2026-12-19T12:00:00")]);
    let steps = golden["steps"].as_array().unwrap();
    let failures = replay(
        steps,
        port,
        golden["token"].as_str().unwrap(),
        &rules,
        pending,
    );
    assert!(
        failures.is_empty(),
        "{} of {} steps differ:\n{}",
        failures.len(),
        steps.len(),
        failures.join("\n\n")
    );
}

/// The hub's forum: the same service with a forum store attached (`--forum`), against Python's `hub_forum` behind
/// `Hub(forum=...)`: the posts, replies, reads, lists, refusals, the brief's `## forum` section and the instructions.
#[test]
fn the_rust_forum_answers_the_python_hub_conversation() {
    let golden = fixture();
    let rules = normalizer(&golden["forum_normalize"]);
    let pending = golden["pending_text"].as_str().unwrap();
    let (vaults, _) = fresh_fern("golden-forum");
    let file = vaults.parent().unwrap().join("data").join("forum.json");
    let (_server, port) = start(&vaults, &["--forum".as_ref(), file.as_os_str()], &[]);
    let steps = golden["forum_steps"].as_array().unwrap();
    let failures = replay(
        steps,
        port,
        golden["token"].as_str().unwrap(),
        &rules,
        pending,
    );
    assert!(
        failures.is_empty(),
        "{} of {} forum steps differ:\n{}",
        failures.len(),
        steps.len(),
        failures.join("\n\n")
    );
    // what the service saved is a forum Python reads: its threads are all there
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert!(saved["threads"].as_object().unwrap().len() >= 13);
}
