//! The panel's routes against what the Python hub answers: rust/fixtures/golden/panel.json, recorded from scripts/cortex_hub.py
//! by rust/tools/gen_golden_panel.py (the page shell and its views, the installable app, each cortex's own host and
//! `/v/<cortex>/`, `/api/vaults`, the review lists and the memory folders). The folders are built from the fixture's `setup`.
use cortex_hub::users;
use cortex_hub_http::owner::{Config, Owner};
use regex::Regex;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::Arc;

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Answer {
    fn header(&self, k: &str) -> Option<String> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.clone())
    }
}

fn ask(port: u16, method: &str, path: &str, host: &str) -> Answer {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let body = if method == "POST" {
        "Content-Length: 0\r\n"
    } else {
        ""
    };
    s.write_all(
        format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n{body}Connection: close\r\n\r\n")
            .as_bytes(),
    )
    .unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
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
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    Answer {
        status,
        headers,
        body: raw[split + 4..].to_vec(),
    }
}

fn b64(b: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn instant(minus_min: i64) -> String {
    (chrono::Local::now().naive_local() - chrono::Duration::minutes(minus_min))
        .format("%Y-%m-%dT%H:%M:%S")
        .to_string()
}

fn materialise(base: &Path, setup: &Value) {
    let sub = |s: &str| {
        s.replace("<NOW-30H>", &instant(30 * 60))
            .replace("<NOW-2H>", &instant(120))
            .replace("<NOW-1H>", &instant(60))
            .replace("<NOW-40M>", &instant(40))
            .replace("<NOW-30M>", &instant(30))
            .replace("<NOW-5M>", &instant(5))
    };
    for (v, files) in setup["vaults"].as_object().unwrap() {
        for (rel, text) in files.as_object().unwrap() {
            write(
                &base.join("vaults").join(v).join(rel),
                &sub(text.as_str().unwrap()),
            );
        }
    }
    for k in ["data", "review"] {
        for (rel, text) in setup[k].as_object().unwrap() {
            write(&base.join("data").join(rel), text.as_str().unwrap());
        }
    }
    for (rel, text) in setup["memories"].as_object().unwrap() {
        write(
            &base.join("claude-projects").join(rel),
            text.as_str().unwrap(),
        );
    }
}

fn normalise(text: &str, re: &[Regex]) -> String {
    let t = re[0].replace_all(text, "<T>");
    re[1].replace_all(&t, "${1}:<P>/").into_owned()
}

#[test]
fn the_panel_answers_what_the_python_hub_answers() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/panel.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let domain = g["domain"].as_str().unwrap().to_string();
    let base = std::env::temp_dir().join(format!("hub-http-panel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    materialise(&base, &g["setup"]);
    std::env::set_var("CORTEX_MEMORY_ROOT", base.join("claude-projects"));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut cfg = Config::localhost(base.join("vaults"));
    cfg.data = Some(base.join("data"));
    cfg.public_port = port;
    cfg.domain = Some(domain.clone());
    cfg.allowed.insert(domain.clone());
    cfg.engine = Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    let owner = Arc::new(Owner::new(cfg, Arc::new(users::Store::memory())));
    let csrf = owner.csrf.clone();
    let o = owner.clone();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let l = tokio::net::TcpListener::from_std(listener).unwrap();
            let _ = cortex_hub_http::serve(l, o, None).await;
        });
    });
    let re = [
        Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d").unwrap(),
        Regex::new(r"(localhost):\d{2,5}/").unwrap(),
    ];
    let mut bad = Vec::new();
    for s in g["steps"].as_array().unwrap() {
        let name = s["name"].as_str().unwrap();
        let host = match s["host"].as_str() {
            Some(h) if h.starts_with('!') => format!("{}:{port}", &h[1..]),
            Some(h) => format!("{h}.{domain}:{port}"),
            None => format!("127.0.0.1:{port}"),
        };
        let a = ask(
            port,
            s["method"].as_str().unwrap(),
            s["path"].as_str().unwrap(),
            &host,
        );
        let mut diffs = Vec::new();
        if a.status as u64 != s["status"].as_u64().unwrap() {
            diffs.push(format!("status {} != {}", a.status, s["status"]));
        }
        let ctype = a.header("Content-Type");
        if ctype.as_deref() != s["type"].as_str() {
            diffs.push(format!("type {:?} != {}", ctype, s["type"]));
        }
        if a.header("Location").as_deref() != s["location"].as_str() {
            diffs.push(format!(
                "location {:?} != {}",
                a.header("Location"),
                s["location"]
            ));
        }
        if a.header("Content-Disposition").as_deref() != s["disposition"].as_str() {
            diffs.push("content-disposition".to_string());
        }
        if s["method"] != "HEAD" {
            if s["path"] == "/icon.svg" {
                // The icon was redrawn, so the Python hub's no longer applies: it must be this hub's own asset.
                if a.body != include_bytes!("../src/assets/icon.svg") {
                    diffs.push("icon bytes".to_string());
                }
            } else if let Some(want) = s["body"].as_str() {
                let got = normalise(&String::from_utf8_lossy(&a.body), &re);
                if got != want {
                    diffs.push(format!("body\n  want: {want}\n  got:  {got}"));
                }
            } else if let Some(want) = s["b64"].as_str() {
                if b64(&a.body) != want {
                    diffs.push("png bytes".to_string());
                }
            } else if s["sha"].as_str().is_some() {
                // The page shell was restyled (the Cozy design), so the Python hub's sha no longer applies: the shell
                // must still be one whole page that carries this hub's CSRF token and has no placeholder left.
                let text = String::from_utf8(a.body.clone()).unwrap();
                let carries =
                    text.contains(&format!(r#"<meta name="cortex-csrf" content="{csrf}">"#));
                if !(text.starts_with("<!doctype html>")
                    && text.trim_end().ends_with("</html>")
                    && carries
                    && !text.contains("__CSRF__")
                    && !text.contains("__CREDIT__"))
                {
                    diffs.push(format!("page shell malformed ({} bytes)", text.len()));
                }
            }
        }
        if !diffs.is_empty() {
            bad.push(format!("{name}: {}", diffs.join("; ")));
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    assert!(
        bad.is_empty(),
        "{} of {} steps differ:\n{}",
        bad.len(),
        g["steps"].as_array().unwrap().len(),
        bad.join("\n")
    );
}
