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
