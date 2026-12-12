//! Shared by the owner tests: a hub on a random port, a tiny HTTP/1.1 client with a Host of its own, a software
//! authenticator (a P-256 key generated for the run) and the pieces of CBOR it needs.
#![allow(dead_code)]
use cortex_hub::{approvals, forum, oauth, users};
use cortex_hub_http::owner::{Config, Owner};
use cortex_mcp::http::{Hub, Source};
use cortex_mcp::sessions::Sessions;
use p256::ecdsa::signature::hazmat::PrehashSigner;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const KEY: &str = "the-access-key";
pub const PW: &str = "correct horse battery";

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

    /// `name=value` of the Set-Cookie, as a Cookie header.
    pub fn cookie(&self) -> String {
        self.header("Set-Cookie")
            .expect("a Set-Cookie")
            .split(';')
            .next()
            .unwrap()
            .to_string()
    }
}

pub fn request(
    port: u16,
    method: &str,
    path: &str,
    host: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Resp {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).unwrap();
    if let Some(b) = body {
        s.write_all(b).unwrap();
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
    Resp {
        status,
        headers,
        body: String::from_utf8_lossy(&raw[split + 4..]).into_owned(),
    }
}

pub fn tmp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("hub-http-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

pub fn bare_vault(root: &Path, name: &str) {
    let v = root.join(name).join("_brain");
    std::fs::create_dir_all(v.join("scripts")).unwrap();
    std::fs::write(v.join("scripts").join("brain.py"), "").unwrap();
    std::fs::write(v.join("config.json"), "{}").unwrap();
    std::fs::create_dir_all(v.join("state")).unwrap();
    std::fs::write(v.join("state").join("mcp.token"), "test-token\n").unwrap();
}

pub struct Site {
    pub port: u16,
    pub host: String,
    pub origin: String,
    pub owner: Arc<Owner>,
    pub users: Arc<users::Store>,
    pub oauth: Arc<oauth::Store>,
    pub forum: Arc<forum::Store>,
    pub approvals: Arc<approvals::Store>,
    pub root: PathBuf,
}

/// Builds a hub on a random port; `edit` changes the config before it starts.
pub fn site(tag: &str, edit: impl FnOnce(&mut Config)) -> Site {
    let root = tmp(tag);
    for n in ["Fern Cortex", "Kale Cortex", "Mint Cortex"] {
        bare_vault(&root, n);
    }
    let data = root.join(".cortex-hub");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("scopes.json"),
        r#"{"Fern Cortex": "lan", "Kale Cortex": "lan"}"#,
    )
    .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut cfg = Config::localhost(&root);
    cfg.data = Some(data.clone());
    cfg.public_port = port;
    cfg.fail_delay = Duration::ZERO;
    edit(&mut cfg);
    let (host, origin) = if let Some(n) = cfg.lan_names.first() {
        (n.clone(), format!("https://{n}"))
    } else if cfg.allowed.contains("athena.cortex.home") {
        let h = format!("athena.cortex.home:{port}");
        (h.clone(), format!("http://{h}"))
    } else {
        let h = format!("127.0.0.1:{port}");
        (h.clone(), format!("http://{h}"))
    };
    let users = Arc::new(users::Store::open(data.join("users.json")));
    let oauth = Arc::new(oauth::Store::memory());
    let forum = Arc::new(forum::Store::memory());
    let approvals = Arc::new(approvals::Store::new());
    let bridges = Arc::new(cortex_mcp::bridges::Store::open(data.join("bridges.json")));
    let mcp = Arc::new(
        Hub::new(Source::Root(root.clone()), Duration::from_secs(30))
            .with_forum(forum.clone())
            .with_bridges(bridges.clone()),
    );
    let owner = Owner::new(cfg, users.clone())
        .with_oauth(oauth.clone())
        .with_forum(forum.clone())
        .with_approvals(approvals.clone());
    let base = owner.mcp_base();
    let mut plain =
        Hub::new(Source::Root(root.clone()), Duration::from_secs(30)).with_bridges(bridges.clone());
    if let Some(a) = cortex_hub_http::owner::mcp_filter(&owner.cfg) {
        plain = plain.with_allows(a);
    }
    let hub = Arc::new(
        plain
            .with_forum(forum.clone())
            .with_sessions(Arc::new(Sessions::new(
                oauth.clone(),
                &base,
                Some(data.clone()),
            ))),
    );
    let owner = Arc::new(owner.with_mcp(mcp));
    let (o, m) = (owner.clone(), cortex_mcp::http::router(hub));
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let l = tokio::net::TcpListener::from_std(listener).unwrap();
            let _ = cortex_hub_http::serve(l, o, Some(m)).await;
        });
    });
    Site {
        port,
        host,
        origin,
        owner,
        users,
        oauth,
        forum,
        approvals,
        root,
    }
}

impl Site {
    /// A call with this site's Host and Origin.
    pub fn call(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        raw: Option<&[u8]>,
    ) -> Resp {
        let mut h: Vec<(&str, &str)> = Vec::new();
        if !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("origin"))
        {
            h.push(("Origin", &self.origin));
        }
        h.extend_from_slice(headers);
        request(self.port, method, path, &self.host, &h, raw)
    }

    pub fn get(&self, path: &str, cookie: &str) -> Resp {
        let h: Vec<(&str, &str)> = if cookie.is_empty() {
            vec![]
        } else {
            vec![("Cookie", cookie)]
        };
        self.call("GET", path, &h, None)
    }

    pub fn form(&self, path: &str, form: &str, cookie: &str) -> Resp {
        let mut h = vec![("Content-Type", "application/x-www-form-urlencoded")];
        if !cookie.is_empty() {
            h.push(("Cookie", cookie));
        }
        self.call("POST", path, &h, Some(form.as_bytes()))
    }

    /// A JSON POST with the page's CSRF token.
    pub fn api(&self, path: &str, cookie: &str, body: &Value) -> Resp {
        let mut h = vec![
            ("Content-Type", "application/json"),
            ("X-Cortex-Csrf", &self.owner.csrf),
        ];
        if !cookie.is_empty() {
            h.push(("Cookie", cookie));
        }
        self.call("POST", path, &h, Some(body.to_string().as_bytes()))
    }

    pub fn sign_in_key(&self) -> String {
        let r = self.form("/login", &format!("key={KEY}"), "");
        assert_eq!(r.status, 302, "{}", r.body);
        r.cookie()
    }

    pub fn sign_in(&self, user: &str, password: &str) -> String {
        let r = self.form(
            "/login",
            &format!("user={user}&password={}", password.replace(' ', "+")),
            "",
        );
        assert_eq!(r.status, 302, "{}", r.body);
        r.cookie()
    }
}

pub fn lan(c: &mut Config) {
    c.lan = true;
    c.key = Some(KEY.into());
    c.domain = Some("athena.cortex.home".into());
    c.lan_domain = Some("athena.cortex.home".into());
    c.allowed = ["athena.cortex.home", "127.0.0.1"]
        .iter()
        .map(|s| s.to_string())
        .collect();
}

// -- the authenticator
pub fn cbor_head(major: u8, n: u64) -> Vec<u8> {
    if n < 24 {
        vec![major << 5 | n as u8]
    } else if n < 256 {
        vec![major << 5 | 24, n as u8]
    } else {
        vec![major << 5 | 25, (n >> 8) as u8, n as u8]
    }
}

pub fn cbor_bytes(b: &[u8]) -> Vec<u8> {
    let mut o = cbor_head(2, b.len() as u64);
    o.extend_from_slice(b);
    o
}

pub fn cbor_text(t: &str) -> Vec<u8> {
    let mut o = cbor_head(3, t.len() as u64);
    o.extend_from_slice(t.as_bytes());
    o
}

fn cbor_int(i: i64) -> Vec<u8> {
    if i >= 0 {
        cbor_head(0, i as u64)
    } else {
        cbor_head(1, (-1 - i) as u64)
    }
}

pub struct Authenticator {
    key: SigningKey,
    pub cred_id: Vec<u8>,
    pub count: u32,
}

fn der_int(v: &[u8]) -> Vec<u8> {
    let mut v: Vec<u8> = v.iter().copied().skip_while(|b| *b == 0).collect();
    if v.is_empty() || v[0] & 0x80 != 0 {
        v.insert(0, 0);
    }
    let mut o = vec![2, v.len() as u8];
    o.extend(v);
    o
}

impl Authenticator {
    pub fn new() -> Authenticator {
        loop {
            let mut k = [0u8; 32];
            getrandom::fill(&mut k).unwrap();
            if let Ok(key) = SigningKey::from_bytes((&k).into()) {
                let mut id = [0u8; 16];
                getrandom::fill(&mut id).unwrap();
                return Authenticator {
                    key,
                    cred_id: id.to_vec(),
                    count: 0,
                };
            }
        }
    }

    fn sign(&self, msg: &[u8]) -> Vec<u8> {
        let sig: Signature = self.key.sign_prehash(&Sha256::digest(msg)).unwrap();
        let (r, s) = sig.split_bytes();
        let mut body = der_int(&r);
        body.extend(der_int(&s));
        let mut o = vec![0x30, body.len() as u8];
        o.extend(body);
        o
    }

    fn cose(&self) -> Vec<u8> {
        let pt = self.key.verifying_key().to_sec1_point(false);
        let mut o = vec![0xa5];
        for (k, v) in [(1, 2), (3, -7), (-1, 1)] {
            o.extend(cbor_int(k));
            o.extend(cbor_int(v));
        }
        o.extend(cbor_int(-2));
        o.extend(cbor_bytes(pt.x().unwrap()));
        o.extend(cbor_int(-3));
        o.extend(cbor_bytes(pt.y().unwrap()));
        o
    }

    pub fn auth_data(&self, rp_id: &str, flags: u8, attested: bool) -> Vec<u8> {
        let mut ad = Sha256::digest(rp_id.as_bytes()).to_vec();
        ad.push(flags | if attested { 0x40 } else { 0 });
        ad.extend(self.count.to_be_bytes());
        if attested {
            ad.extend([0u8; 16]);
            ad.extend((self.cred_id.len() as u16).to_be_bytes());
            ad.extend(&self.cred_id);
            ad.extend(self.cose());
        }
        ad
    }

    pub fn create(&self, challenge: &str, origin: &str, rp_id: &str) -> Value {
        let cdj = json!({"type": "webauthn.create", "challenge": challenge, "origin": origin})
            .to_string();
        let mut att = vec![0xa3];
        att.extend(cbor_text("fmt"));
        att.extend(cbor_text("none"));
        att.extend(cbor_text("attStmt"));
        att.push(0xa0);
        att.extend(cbor_text("authData"));
        att.extend(cbor_bytes(&self.auth_data(rp_id, 5, true)));
        let b64 = cortex_hub::webauthn::b64u;
        json!({"id": b64(&self.cred_id), "type": "public-key", "response": {
            "clientDataJSON": b64(cdj.as_bytes()), "attestationObject": b64(&att), "transports": ["internal"]}})
    }

    pub fn get(&mut self, challenge: &str, origin: &str, rp_id: &str, handle: &str) -> Value {
        self.count += 1;
        let cdj =
            json!({"type": "webauthn.get", "challenge": challenge, "origin": origin}).to_string();
        let ad = self.auth_data(rp_id, 5, false);
        let mut signed = ad.clone();
        signed.extend(Sha256::digest(cdj.as_bytes()));
        let b64 = cortex_hub::webauthn::b64u;
        json!({"id": b64(&self.cred_id), "type": "public-key", "response": {
            "clientDataJSON": b64(cdj.as_bytes()), "authenticatorData": b64(&ad), "signature": b64(&self.sign(&signed)),
            "userHandle": handle}})
    }
}
