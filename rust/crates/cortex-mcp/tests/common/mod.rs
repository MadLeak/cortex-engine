//! Shared by the integration tests: a fresh copy of examples/fern-cortex, a tiny HTTP/1.1 client, normalisation.
#![allow(dead_code)]
use regex::Regex;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};

pub const TOKEN: &str = "test-token-fern";

pub fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples")
}

pub fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() {
            copy_dir(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

/// `<tmp>/vaults/fern-cortex`, a fresh copy with the test token; returns `(vaults folder, vault folder)`.
pub fn fresh_fern(tag: &str) -> (PathBuf, PathBuf) {
    let base = std::env::temp_dir().join(format!("cortex-mcp-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let vaults = base.join("vaults");
    let vault = vaults.join("fern-cortex");
    copy_dir(&examples().join("fern-cortex"), &vault);
    std::fs::create_dir_all(vault.join("_brain").join("state")).unwrap();
    std::fs::write(
        vault.join("_brain").join("state").join("mcp.token"),
        format!("{TOKEN}\n"),
    )
    .unwrap();
    (vaults, vault)
}

pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Resp {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

/// One request over a fresh connection (`Connection: close`).
pub fn http(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> Resp {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(60)))
        .unwrap();
    let mut req =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).unwrap();
    if let Some(b) = body {
        s.write_all(b.as_bytes()).unwrap();
    }
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a response");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.lines();
    let status = lines
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let mut body = raw[split + 4..].to_vec();
    if headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("transfer-encoding") && v.contains("chunked"))
    {
        body = dechunk(&body);
    }
    Resp {
        status,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    }
}

fn dechunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(i) = b.windows(2).position(|w| w == b"\r\n") {
        let n = usize::from_str_radix(String::from_utf8_lossy(&b[..i]).trim(), 16).unwrap_or(0);
        if n == 0 {
            break;
        }
        out.extend_from_slice(&b[i + 2..i + 2 + n]);
        b = &b[i + 2 + n + 2..];
    }
    out
}

/// A POST of a JSON-RPC message to `/mcp/fern-cortex...` with the test token.
pub fn rpc(port: u16, path: &str, msg: &Value) -> Resp {
    http(
        port,
        "POST",
        path,
        &[
            ("Authorization".into(), format!("Bearer {TOKEN}")),
            ("Content-Type".into(), "application/json".into()),
        ],
        Some(&msg.to_string()),
    )
}

pub fn normalizer(pairs: &Value) -> Vec<(Regex, String)> {
    pairs
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                Regex::new(p[0].as_str().unwrap()).unwrap(),
                p[1].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

pub fn normalise(rules: &[(Regex, String)], text: &str) -> String {
    let mut t = text.to_string();
    for (re, rep) in rules {
        t = re.replace_all(&t, rep.as_str()).into_owned();
    }
    t
}
