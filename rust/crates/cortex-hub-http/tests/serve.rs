//! One process serves MCP and the owner's surface: the `cortex-mcp` binary started with a data folder.
#[path = "mcp_common/mod.rs"]
mod common;
use common::*;
use serde_json::json;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(args: &[&str], vaults: &std::path::Path) -> (Server, u16) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cortex-mcp"))
        .args(["serve", "--vaults"])
        .arg(vaults)
        .args(["--port", "0"])
        .args(args)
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

#[test]
fn one_process_serves_mcp_and_the_owner_surface() {
    let (vaults, _) = fresh_fern("serve-both");
    let data = vaults.parent().unwrap().join("data");
    let (_s, port) = start(&["--data", data.to_str().unwrap()], &vaults);
    // the owner's surface
    let r = http(port, "GET", "/api/approvals", &[], None);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json(), json!({"items": []}));
    let r = http(port, "GET", "/nowhere", &[], None);
    assert_eq!(r.status, 404);
    // a foreign Host is refused by the owner's gate
    {
        use std::io::{Read, Write};
        let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(
            b"GET /api/approvals HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 421"), "{out}");
    }
    // and MCP, behind the vault's token
    let r = rpc(
        port,
        "/mcp/fern-cortex",
        &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(
        r.json()["result"]["serverInfo"]["name"].as_str().is_some(),
        "{}",
        r.body
    );
}

#[test]
fn mcp_only_serves_no_owner_routes() {
    let (vaults, _) = fresh_fern("serve-mcp-only");
    let (_s, port) = start(&["--mcp-only"], &vaults);
    assert_eq!(http(port, "GET", "/api/approvals", &[], None).status, 404);
}

fn git(repo: &std::path::Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Base")
        .env("GIT_AUTHOR_EMAIL", "base@x.test")
        .env("GIT_COMMITTER_NAME", "Base")
        .env("GIT_COMMITTER_EMAIL", "base@x.test")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn finish(port: u16, path: &str) -> String {
    rpc(
        port,
        path,
        &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"cortex","arguments":{
            "action":"finish","used":["Soil pH is 6.4"],"learnings":[{"up":"Water before 9 am",
            "title":"Evening watering also works","summary":"Evening is fine for ferns in July.",
            "content":"Evening watering worked in July.","evidence":"Tried on July 9.",
            "truth":"historical","type":"procedure"}]}}}),
    )
    .body
}

#[test]
fn a_finished_task_is_committed_by_the_hub_and_not_by_the_standalone_server() {
    for (tag, extra, commits) in [
        ("serve-commit", vec![], true),
        ("serve-nocommit", vec!["--no-commit"], false),
        ("serve-mcp-only-commit", vec!["--mcp-only"], false),
    ] {
        let (vaults, vault) = fresh_fern(tag);
        git(&vault, &["init", "-q"]);
        git(&vault, &["config", "core.autocrlf", "false"]);
        git(&vault, &["add", "-A"]);
        git(&vault, &["commit", "-q", "-m", "baseline"]);
        let (_s, port) = start(&extra, &vaults);
        let body = finish(port, "/mcp/fern-cortex?by=tester");
        assert!(body.contains("## learn 1"), "{body}");
        let log = git(&vault, &["log", "--format=%an|%s|%b"]);
        if commits {
            assert!(body.contains("## commit\\ncommitted "), "{body}");
            assert!(
                log.starts_with(
                    "tester|learning: Evening watering also works|by tester through the Cortex MCP"
                ),
                "{log}"
            );
        } else {
            assert!(!body.contains("## commit"), "{body}");
            assert!(log.starts_with("Base|baseline"), "{log}");
        }
    }
}

#[test]
fn the_pages_hear_what_changes_and_nothing_else() {
    use std::io::{Read, Write};
    let (vaults, vault) = fresh_fern("serve-events");
    let data = vaults.parent().unwrap().join("data");
    let (_s, port) = start(&["--data", data.to_str().unwrap()], &vaults);
    let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .unwrap();
    write!(
        c,
        "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
    )
    .unwrap();
    let mut heard = String::new();
    let mut until = |wanted: &str, c: &mut std::net::TcpStream| {
        let mut buf = [0u8; 1024];
        while !heard.contains(wanted) {
            let n = c
                .read(&mut buf)
                .unwrap_or_else(|e| panic!("no {wanted:?} in {heard:?}: {e}"));
            assert!(n > 0, "closed before {wanted:?}: {heard:?}");
            heard.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        heard.clone()
    };
    let first = until("event: ready", &mut c);
    assert!(first.contains("text/event-stream"), "{first}");
    std::fs::create_dir_all(vault.join("_inbox")).unwrap();
    std::fs::write(vault.join("_inbox").join("new.md"), "a new note").unwrap();
    let all = until("data: graph", &mut c);
    assert!(all.contains("event: change"), "{all}");
    assert!(
        !all.contains("a new note") && !all.contains("new.md"),
        "names only: {all}"
    );
}
