//! The LAN scope's addresses against what the Python hub answers: rust/fixtures/golden/lan.json, recorded from
//! scripts/cortex_hub.py by rust/tools/gen_golden_lan.py (lan_url, ip_url, CORTEX_LAN_NAMES and the trusted proxy, and where
//! agents and people are told to connect). Each case starts the binary as the Python run was set up; every request carries its
//! own Host (and X-Forwarded-For behind the proxy). Status, content type, Location, the session cookie's shape and the
//! normalised body are compared. TLS is the proxy's: the binary speaks plain HTTP (--public-https makes its links https).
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
    location: Option<String>,
    cookie: Option<String>,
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
    let header = |name: &str| {
        head.lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_string())
    };
    Answer {
        status,
        ctype,
        location: header("location"),
        cookie: header("set-cookie"),
        body: String::from_utf8_lossy(&raw[split + 4..]).into_owned(),
    }
}

struct Norm {
    root: Regex,
    iso: Regex,
    hash: Regex,
    run: Regex,
    session: Regex,
    ago: Regex,
}

impl Norm {
    fn new() -> Norm {
        Norm {
            root: Regex::new(r#"(?:[A-Za-z]:)?[^\s"']*?vaults[\\/]+"#).unwrap(),
            iso: Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:[+-]\d\d:\d\d)?").unwrap(),
            hash: Regex::new(r"\b[0-9a-f]{7,40}\b").unwrap(),
            run: Regex::new(r"[A-Za-z0-9_-]+").unwrap(),
            ago: Regex::new(r"\d+ (?:second|minute|hour|day)s? ago").unwrap(),
            session: Regex::new(r"cortex_hub=[^;]+").unwrap(),
        }
    }

    fn text(&self, t: &str, port: u16) -> String {
        let t = self.root.replace_all(t, "<root>/");
        let t = self.iso.replace_all(&t, "<T>");
        let t = Regex::new(r"\d{4}-\d\d-\d\d")
            .unwrap()
            .replace_all(&t, "<D>")
            .into_owned();
        let t = self.hash.replace_all(&t, "<H>");
        let t = self.ago.replace_all(&t, "<ago>");
        let t = self.run.replace_all(&t, |m: &regex::Captures| {
            if m[0].len() == 43 {
                "<TOKEN>".to_string()
            } else {
                m[0].to_string()
            }
        });
        Regex::new(&format!(r":{port}\b"))
            .unwrap()
            .replace_all(&t, ":<P>")
            .into_owned()
    }
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn run_case(g: &Value, case: &Value, n: usize, repo: &Path) -> Vec<String> {
    let base = std::env::temp_dir().join(format!("hub-http-lan-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (root, data) = (base.join("vaults"), base.join("data"));
    std::fs::create_dir_all(&root).unwrap();
    let python = if cfg!(windows) { "python" } else { "python3" };
    for v in g["vaults"].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        let out = Command::new(python)
            .arg(repo.join("scripts/new_vault.py"))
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
            .env("CORTEX_STARTER_PACKS", "0")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    for (rel, text) in g["data"].as_object().unwrap() {
        write(&data.join(rel), text.as_str().unwrap());
    }
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cortex-mcp"));
    cmd.env("CORTEX_STARTER_PACKS", "0");
    cmd.args(["serve", "--vaults"])
        .arg(&root)
        .args(["--port", "0", "--data"])
        .arg(&data)
        .arg("--oauth")
        .arg(data.join("oauth.json"))
        .arg("--engine")
        .arg(repo)
        .args(
            case["rust"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap()),
        )
        .env("CORTEX_MEMORY_ROOT", base.join("claude-projects"))
        .env_remove("CORTEX_LAN_NAMES")
        .env_remove("CORTEX_TRUSTED_PROXIES")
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
    let norm = Norm::new();
    let (mut cookie, mut csrf) = (None::<String>, None::<String>);
    let token = Regex::new(r#"name="cortex-csrf" content="([^"]+)""#).unwrap();
    let mut bad = Vec::new();
    for s in case["steps"].as_array().unwrap() {
        let (name, method, path) = (
            s["name"].as_str().unwrap(),
            s["method"].as_str().unwrap(),
            s["path"].as_str().unwrap(),
        );
        let extra = &s["extra"];
        let host = extra["host"]
            .as_str()
            .unwrap()
            .replace("{port}", &port.to_string());
        let flag = |k: &str| extra.get(k) == Some(&Value::Bool(true));
        let mut headers: Vec<(String, String)> = vec![("Host".into(), host.clone())];
        if let Some(x) = extra.get("xff").and_then(Value::as_str) {
            headers.push(("X-Forwarded-For".into(), x.into()));
        }
        if let Some(c) = &cookie {
            headers.push(("Cookie".into(), c.clone()));
        }
        if method == "POST" && !flag("login") && !flag("mcp") {
            if let Some(c) = &csrf {
                headers.push(("X-Cortex-Csrf".into(), c.clone()));
            }
            let scheme = if case["listener"] == "lan" {
                "https"
            } else {
                "http"
            };
            headers.push(("Origin".into(), format!("{scheme}://{host}")));
        }
        let body = match &s["body"] {
            Value::Null => None,
            Value::String(t) => Some(t.clone()),
            other => Some(other.to_string()),
        };
        if body.is_some() {
            let t = if flag("form") {
                "application/x-www-form-urlencoded"
            } else {
                "application/json"
            };
            headers.push(("Content-Type".into(), t.into()));
        }
        let a = ask(port, method, path, &headers, body.as_deref());
        let fetch_csrf = |cookie: &Option<String>| {
            let mut h = vec![("Host".to_string(), host.clone())];
            if let Some(c) = cookie {
                h.push(("Cookie".into(), c.clone()));
            }
            if let Some(x) = extra.get("xff").and_then(Value::as_str) {
                h.push(("X-Forwarded-For".into(), x.into()));
            }
            let page = ask(port, "GET", "/", &h, None);
            token.captures(&page.body).map(|c| c[1].to_string())
        };
        if flag("login") && a.cookie.is_some() {
            cookie = a
                .cookie
                .as_ref()
                .map(|c| c.split(';').next().unwrap().to_string());
            csrf = fetch_csrf(&cookie).or(csrf);
        } else if csrf.is_none() && case["listener"] == "main" {
            csrf = fetch_csrf(&None);
        }
        let got = norm.text(&a.body, port);
        let shape = a
            .cookie
            .as_deref()
            .map(|c| norm.session.replace(c, "cortex_hub=<S>").into_owned());
        let mut diffs = Vec::new();
        if u64::from(a.status) != s["status"].as_u64().unwrap() {
            diffs.push(format!("status {} != {}", a.status, s["status"]));
        }
        if a.status == 401 && s["status"] == 401 && flag("mcp") {
            // the refusal's text is the MCP service's own (its tests compare it); the status is the address's concern
        } else {
            if Some(a.ctype.as_str()) != s["type"].as_str()
                && !(a.ctype.is_empty() && s["type"].is_null())
            {
                diffs.push(format!("type {:?} != {}", a.ctype, s["type"]));
            }
            let want = s["text"].as_str().unwrap();
            // the OAuth documents are the MCP service's JSON: the same values, its own spacing
            let same_json = matches!((serde_json::from_str::<Value>(&got), serde_json::from_str::<Value>(want)), (Ok(a), Ok(b)) if a == b);
            if got != want && !same_json {
                diffs.push(format!(
                    "body\n  want: {}\n  got:  {got}",
                    s["text"].as_str().unwrap()
                ));
            }
        }
        if a.location.as_deref() != s["location"].as_str() {
            diffs.push(format!("location {:?} != {}", a.location, s["location"]));
        }
        if shape.as_deref() != s["cookie"].as_str() {
            diffs.push(format!("cookie {:?} != {}", shape, s["cookie"]));
        }
        if !diffs.is_empty() {
            bad.push(format!(
                "{}/{name}: {}",
                case["name"].as_str().unwrap(),
                diffs.join("; ")
            ));
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    bad
}

#[test]
fn the_lan_scopes_addresses_are_what_the_python_hub_hands_out() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/lan.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut bad = Vec::new();
    let mut total = 0;
    for (n, case) in g["cases"].as_array().unwrap().iter().enumerate() {
        total += case["steps"].as_array().unwrap().len();
        bad.extend(run_case(&g, case, n, &repo));
    }
    assert!(
        bad.is_empty(),
        "{} of {total} steps differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
}
