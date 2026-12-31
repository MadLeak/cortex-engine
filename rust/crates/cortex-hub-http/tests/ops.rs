//! The panel's writes against what the Python hub answers: rust/fixtures/golden/ops.json, recorded from scripts/cortex_hub.py
//! by rust/tools/gen_golden_ops.py (one cortex's settings and their actions, "connect an agent", the review's decisions).
//! The vaults are made by scripts/new_vault.py, as the Python run made them; the binary is started on them and every request
//! is sent with the page's CSRF token and a same-origin header. Status, content type and the normalised body are compared.
use regex::Regex;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Answer {
    status: u16,
    ctype: String,
    body: String,
}

fn ask(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> Answer {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(300)))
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
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let status = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let ctype = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default();
    Answer {
        status,
        ctype,
        body: String::from_utf8_lossy(&raw[split + 4..]).into_owned(),
    }
}

struct Norm {
    paths: Regex,
    mem: Regex,
    iso: Regex,
    hash: Regex,
    ago: Regex,
    run: Regex,
    since: Regex,
    port: Regex,
}

impl Norm {
    fn new() -> Norm {
        Norm {
            paths: Regex::new(r#"(?:[A-Za-z]:)?[^\s"']*?vaults[\\/]+"#).unwrap(),
            mem: Regex::new(r#"(?:[A-Za-z]:)?[^\s"']*?claude-projects[\\/]+"#).unwrap(),
            iso: Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:[+-]\d\d:\d\d)?").unwrap(),
            hash: Regex::new(r"\b[0-9a-f]{7,40}\b").unwrap(),
            ago: Regex::new(r"\d+ (?:second|minute|hour|day)s? ago").unwrap(),
            run: Regex::new(r"[A-Za-z0-9_-]+").unwrap(),
            since: Regex::new(r"since \d{4}-\d\d-\d\d").unwrap(),
            port: Regex::new(r"localhost:\d{2,5}").unwrap(),
        }
    }

    fn text(&self, t: &str) -> String {
        let t = self.paths.replace_all(t, "<root>/");
        let t = self.mem.replace_all(&t, "<mem>/");
        let t = self.iso.replace_all(&t, "<T>");
        let t = self.hash.replace_all(&t, "<H>");
        let t = self.ago.replace_all(&t, "<ago>");
        let t = self.run.replace_all(&t, |m: &regex::Captures| {
            if m[0].len() == 43 {
                "<TOKEN>".to_string()
            } else {
                m[0].to_string()
            }
        });
        let t = self.since.replace_all(&t, "since <D>");
        self.port.replace_all(&t, "localhost:<P>").into_owned()
    }
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

#[test]
fn the_panels_writes_answer_what_the_python_hub_answers() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/ops.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let base = std::env::temp_dir().join(format!("hub-http-ops-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (root, data, mem) = (
        base.join("vaults"),
        base.join("data"),
        base.join("claude-projects"),
    );
    std::fs::create_dir_all(&root).unwrap();
    let python = if cfg!(windows) { "python" } else { "python3" };
    for v in g["vaults"].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        let mut cmd = Command::new(python);
        cmd.arg(repo.join("scripts/new_vault.py"))
            .arg(root.join(name))
            .args([
                "--name",
                name,
                "--agent",
                "tester",
                "--owner",
                "Ada",
                "--learner",
                "tester",
                "--git-name",
                "Base",
                "--git-email",
                "base@x.test",
            ])
            .env("PYTHONUTF8", "1")
            .env("CORTEX_STARTER_PACKS", "0");
        if let Some(f) = v["from"].as_str() {
            cmd.arg("--from").arg(repo.join(f));
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    for (rel, text) in g["data"].as_object().unwrap() {
        write(&data.join(rel), text.as_str().unwrap());
    }
    let keys: Vec<&str> = g["keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap())
        .collect();
    let items: String = keys
        .iter()
        .map(|k| {
            format!(
                "{}\n",
                serde_json::json!({"id": k, "action": "consolidate", "title": k})
            )
        })
        .collect();
    write(&data.join("review").join("Fern Cortex.jsonl"), &items);
    for (rel, text) in g["memories"].as_object().unwrap() {
        write(&mem.join(rel), text.as_str().unwrap());
    }
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cortex-mcp"));
    cmd.env("CORTEX_STARTER_PACKS", "0");
    cmd.args(["serve", "--vaults"])
        .arg(&root)
        .args(["--port", "0", "--data"])
        .arg(&data)
        .args(["--domain", g["domain"].as_str().unwrap(), "--engine"])
        .arg(&repo)
        .env("CORTEX_MEMORY_ROOT", &mem)
        .stderr(Stdio::piped())
        .stdout(Stdio::null());
    for (k, v) in g["env"].as_object().unwrap() {
        cmd.env(k, v.as_str().unwrap());
    }
    let mut child = cmd.spawn().expect("the server starts");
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
    let _server = Server(child);
    let page = ask(port, "GET", "/", &[], None);
    let csrf = Regex::new(r#"name="cortex-csrf" content="([^"]+)""#)
        .unwrap()
        .captures(&page.body)
        .expect("the page carries the token")[1]
        .to_string();
    let norm = Norm::new();
    let mut bad = Vec::new();
    for s in g["steps"].as_array().unwrap() {
        let (name, method, path) = (
            s["name"].as_str().unwrap(),
            s["method"].as_str().unwrap(),
            s["path"].as_str().unwrap(),
        );
        let extra = &s["extra"];
        let mut headers: Vec<(String, String)> = Vec::new();
        if method == "POST" {
            if extra.get("csrf") != Some(&Value::Bool(false)) {
                headers.push(("X-Cortex-Csrf".into(), csrf.clone()));
            }
            match extra.get("origin") {
                None => headers.push(("Origin".into(), format!("http://127.0.0.1:{port}"))),
                Some(Value::String(o)) => headers.push(("Origin".into(), o.clone())),
                Some(_) => {}
            }
        }
        let body = match &s["body"] {
            Value::Null => None,
            Value::String(t) => Some(t.clone()),
            other => Some(other.to_string()),
        }
        .map(|mut t| {
            for (i, k) in keys.iter().enumerate() {
                t = t.replace(&format!("$K{}", i + 1), k);
            }
            t
        });
        if body.is_some() {
            headers.push(("Content-Type".into(), "application/json".into()));
        }
        let a = ask(port, method, path, &headers, body.as_deref());
        let got = norm.text(&a.body);
        let mut diffs = Vec::new();
        if u64::from(a.status) != s["status"].as_u64().unwrap() {
            diffs.push(format!("status {} != {}", a.status, s["status"]));
        }
        if Some(a.ctype.as_str()) != s["type"].as_str() {
            diffs.push(format!("type {:?} != {}", a.ctype, s["type"]));
        }
        if got != s["text"].as_str().unwrap() {
            diffs.push(format!(
                "body\n  want: {}\n  got:  {got}",
                s["text"].as_str().unwrap()
            ));
        }
        if !diffs.is_empty() {
            bad.push(format!("{name}: {}", diffs.join("; ")));
        }
        if let Some(secs) = extra.get("sleep").and_then(Value::as_f64) {
            std::thread::sleep(std::time::Duration::from_secs_f64(secs));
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
