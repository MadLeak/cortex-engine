//! The combined panel's data and the Smart Split against what the Python hub answers: rust/fixtures/golden/split.json,
//! recorded from scripts/cortex_hub.py by rust/tools/gen_golden_split.py. The vaults are made by scripts/new_vault.py
//! (two from the examples), the telemetry and the live feeds are seeded from the fixture, the binary is started on them and
//! every request is sent as the panel sends it. Status, content type and the normalised body are compared, and so is what
//! the split left in the cortexes (transfer notes, archive proposals, configs, the commits' authors and subjects).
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
    let mut req = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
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
    iso: Regex,
    group: Regex,
    hash: Regex,
    port: Regex,
    today: String,
}

impl Norm {
    fn new() -> Norm {
        Norm {
            paths: Regex::new(r#"(?:[A-Za-z]:)?[^\s"']*?vaults[\\/]+"#).unwrap(),
            iso: Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:[+-]\d\d:\d\d)?").unwrap(),
            group: Regex::new(r"\bbr-[0-9a-f]{6}\b").unwrap(),
            hash: Regex::new(r"\b[0-9a-f]{7,40}\b").unwrap(),
            port: Regex::new(r"localhost:\d{2,5}").unwrap(),
            today: chrono::Local::now().format("%Y-%m-%d").to_string(),
        }
    }

    fn text(&self, t: &str) -> String {
        let t = self.paths.replace_all(t, "<root>/");
        let t = self.iso.replace_all(&t, |m: &regex::Captures| {
            if m[0].starts_with("2020-") {
                m[0].to_string()
            } else {
                "<T>".to_string()
            }
        });
        let t = t.replace(&self.today, "<D>");
        let t = self.group.replace_all(&t, "<G>");
        let t = self.hash.replace_all(&t, "<H>");
        self.port.replace_all(&t, "localhost:<P>").into_owned()
    }
}

fn git_log(v: &Path) -> String {
    let o = Command::new("git")
        .current_dir(v)
        .args(["log", "-n", "4", "--format=%an <%ae> | %s"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n")
}

#[test]
fn the_combined_panel_and_the_smart_split_answer_what_the_python_hub_answers() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/split.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let base = std::env::temp_dir().join(format!("hub-http-split-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (root, data) = (base.join("vaults"), base.join("data"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let python = if cfg!(windows) { "python" } else { "python3" };
    let half = g["half_life"].as_u64().unwrap();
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
        let cfg = root.join(name).join("_brain").join("config.json");
        let text = std::fs::read_to_string(&cfg).unwrap();
        assert!(text.contains("\"half_life_days\": 30,"));
        std::fs::write(
            &cfg,
            text.replace(
                "\"half_life_days\": 30,",
                &format!("\"half_life_days\": {half},"),
            ),
        )
        .unwrap();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    let mut tel = String::new();
    for row in g["telemetry"].as_array().unwrap() {
        let (a, b) = (row[1].as_str().unwrap(), row[2].as_str().unwrap());
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        let t = ((now - row[0].as_f64().unwrap()) * 1000.0).round() / 1000.0;
        tel.push_str(&format!(
            "{}\n",
            serde_json::json!({"t": t, "a": a, "b": b, "w": row[3], "k": row[4], "by": row[5]})
        ));
    }
    std::fs::write(data.join("bridge_telemetry.jsonl"), tel).unwrap();
    for (name, events) in g["feeds"].as_object().unwrap() {
        let p = root
            .join(name)
            .join("_brain")
            .join("state")
            .join("activity.js");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            p,
            format!(
                "window.BRAIN_ACTIVITY = {};\n",
                serde_json::json!({"events": events})
            ),
        )
        .unwrap();
    }
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cortex-mcp"));
    cmd.env("CORTEX_STARTER_PACKS", "0");
    cmd.args(["serve", "--vaults"])
        .arg(&root)
        .args(["--port", "0", "--data"])
        .arg(&data)
        .args(["--domain", g["domain"].as_str().unwrap(), "--engine"])
        .arg(&repo)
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
    let host = format!("127.0.0.1:{port}");
    let page = ask(port, "GET", "/", &[("Host".into(), host.clone())], None);
    let csrf = Regex::new(r#"name="cortex-csrf" content="([^"]+)""#)
        .unwrap()
        .captures(&page.body)
        .expect("the page carries the token")[1]
        .to_string();
    let norm = Norm::new();
    let mut ids: Vec<(String, String)> = Vec::new();
    let mut bad = Vec::new();
    let steps = g["steps"].as_array().unwrap();
    for s in steps {
        let (name, method) = (s["name"].as_str().unwrap(), s["method"].as_str().unwrap());
        let extra = &s["extra"];
        let mut path = s["path"].as_str().unwrap().to_string();
        let mut headers: Vec<(String, String)> = vec![(
            "Host".into(),
            extra
                .get("host")
                .and_then(Value::as_str)
                .map_or(host.clone(), |h| format!("{h}:{port}")),
        )];
        if method == "POST" {
            if extra.get("csrf") != Some(&Value::Bool(false)) {
                headers.push(("X-Cortex-Csrf".into(), csrf.clone()));
            }
            headers.push(("Origin".into(), format!("http://{host}")));
        }
        let mut body = match &s["body"] {
            Value::Null => None,
            Value::String(t) => Some(t.clone()),
            other => Some(other.to_string()),
        };
        for (k, v) in &ids {
            path = path.replace(&format!("${k}"), v);
            body = body.map(|b| b.replace(&format!("${k}"), v));
        }
        if body.is_some() {
            headers.push(("Content-Type".into(), "application/json".into()));
        }
        let a = ask(port, method, &path, &headers, body.as_deref());
        if let Some(k) = extra.get("capture").and_then(Value::as_str) {
            let v: Value = serde_json::from_str(&a.body).unwrap();
            ids.push((k.to_string(), v["id"].as_str().unwrap().to_string()));
        }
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
    }
    // what the split left behind
    let mut left = std::collections::BTreeMap::new();
    for name in ["Fern Cortex", "Kitchen Cortex"] {
        let v = root.join(name);
        if let Ok(rd) = std::fs::read_dir(v.join("_inbox")) {
            for e in rd.flatten() {
                let text = std::fs::read_to_string(e.path())
                    .unwrap()
                    .replace("\r\n", "\n");
                left.insert(
                    norm.text(&format!(
                        "{name}/_inbox/{}",
                        e.file_name().to_string_lossy()
                    )),
                    norm.text(&text),
                );
            }
        }
        for rel in ["_brain/proposals.md", "_brain/config.json"] {
            if let Ok(t) = std::fs::read_to_string(v.join(rel)) {
                left.insert(format!("{name}/{rel}"), norm.text(&t.replace("\r\n", "\n")));
            }
        }
        left.insert(format!("{name}/git log"), norm.text(&git_log(&v)));
    }
    let want = g["after"].as_object().unwrap();
    for (k, v) in want {
        match left.get(k) {
            Some(got) if got == v.as_str().unwrap() => {}
            Some(got) => bad.push(format!("{k}\n  want: {v}\n  got:  {got:?}")),
            None => bad.push(format!("{k}: missing")),
        }
    }
    for k in left.keys().filter(|k| !want.contains_key(*k)) {
        bad.push(format!("{k}: not in the fixture"));
    }
    let _ = std::fs::remove_dir_all(&base);
    assert!(
        bad.is_empty(),
        "{} things differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
}
