//! OAuth for the MCP service, as scripts/hub_oauth.py's `OAuthRoutes` serves it to agents: discovery, registration and the
//! token endpoint, and the gate that takes an OAuth access token or the vault's static token. The store, PKCE and
//! limiters are `cortex_hub::oauth`. What needs the hub's signed-in owner (the approval page `/oauth/authorize`, the
//! sessions list and the revoke route) is the hub's and is not here: a code is issued by `Store::new_code`.
use cortex_hub::oauth::{
    self, client_address, limit_key, metadata, Limiter, OAuthError, Store, BLOCK_FOR, FAIL_LIMIT,
    FAIL_WINDOW, WELL_KNOWN_AS, WELL_KNOWN_PR,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

type Alert = Arc<dyn Fn(&str, Option<&str>, &str) + Send + Sync>;

/// Everything a hub with OAuth adds to the service.
pub struct Sessions {
    pub store: Arc<Store>,
    /// Where this hub says it is (the issuer and the resource of the metadata), such as `http://127.0.0.1:8765`.
    pub base: String,
    /// Unknown bearers per address.
    pub bearers: Limiter,
    /// Registrations per address.
    pub registrations: Limiter,
    pub trusted_proxies: Vec<(IpAddr, u8)>,
    pub alert: Alert,
}

impl std::fmt::Debug for Sessions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sessions")
            .field("base", &self.base)
            .finish()
    }
}

const MAX_HOOKS: usize = 4; // webhook posts in flight at once; more are dropped (the alert line is still written)
static HOOKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `CORTEX_ALERT_WEBHOOK`: POST the alert as JSON in the background, as hub_oauth.alert does (the hub speaks no TLS
/// client, so `curl` does it; a failure is one line, never the caller's problem).
fn post_hook(line: &serde_json::Value) {
    use std::sync::atomic::Ordering::SeqCst;
    let hook = std::env::var("CORTEX_ALERT_WEBHOOK").unwrap_or_default();
    let hook = hook.trim();
    if hook.is_empty() {
        return;
    }
    if HOOKS.fetch_add(1, SeqCst) >= MAX_HOOKS {
        HOOKS.fetch_sub(1, SeqCst);
        eprintln!("alert webhook skipped: too many in flight");
        return;
    }
    let (url, body) = (hook.to_string(), line.to_string());
    std::thread::spawn(move || {
        let sent = std::process::Command::new("curl")
            .args([
                "-fsS",
                "-m",
                "5",
                "-X",
                "POST",
                "-H",
                "Content-Type: application/json",
                "--data-binary",
                &body,
                &url,
            ])
            .output();
        if !sent.is_ok_and(|o| o.status.success()) {
            eprintln!("alert webhook failed");
        }
        HOOKS.fetch_sub(1, SeqCst);
    });
}

/// An alert as scripts/hub_oauth.py raises it: a line on stderr, and a JSON line in `<data>/alerts.jsonl`.
pub fn alert_to(data: Option<PathBuf>) -> Alert {
    Arc::new(move |kind, vault, detail| {
        eprintln!("alert {kind} {}: {detail}", vault.unwrap_or("-"));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        let line =
            json!({"t": oauth::stamp(Some(now)), "kind": kind, "vault": vault, "detail": detail});
        post_hook(&line);
        let Some(dir) = &data else { return };
        let _ = std::fs::create_dir_all(dir);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("alerts.jsonl"))
        {
            let _ = std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes());
        }
    })
}

impl Sessions {
    pub fn new(store: Arc<Store>, base: &str, data: Option<PathBuf>) -> Sessions {
        Sessions {
            store,
            base: base.trim_end_matches('/').to_string(),
            bearers: Limiter::new(FAIL_LIMIT, FAIL_WINDOW, BLOCK_FOR),
            registrations: Limiter::registrations(),
            trusted_proxies: Vec::new(),
            alert: alert_to(data),
        }
    }

    /// The socket peer, or the last X-Forwarded-For hop when the peer is a trusted proxy.
    pub fn peer(&self, socket: &str, forwarded: &[String]) -> String {
        client_address(socket, forwarded, &self.trusted_proxies)
    }

    pub fn key(&self, addr: &str) -> String {
        limit_key(addr)
    }

    /// The `WWW-Authenticate` challenge of a refused MCP call.
    pub fn challenge(&self, path: &str) -> String {
        let mut enc = String::new();
        for b in path.bytes() {
            if b.is_ascii_alphanumeric() || b"/%:@!$&'()*+,;=-._~".contains(&b) {
                enc.push(b as char);
            } else {
                enc.push_str(&format!("%{b:02X}"));
            }
        }
        format!(
            "Bearer resource_metadata=\"{}{}{enc}\"",
            self.base, WELL_KNOWN_PR
        )
    }

    /// RFC 8414 / RFC 9728 discovery: the document at a `/.well-known/...` path, or None when the path is not one.
    /// `vault_name` names the cortex a `/mcp/<vault>` suffix points at.
    pub fn well_known(
        &self,
        path: &str,
        vault_name: &dyn Fn(&str) -> Option<String>,
    ) -> Option<(u16, Value)> {
        if path == WELL_KNOWN_AS || path.starts_with(&format!("{WELL_KNOWN_AS}/")) {
            return Some((200, metadata(&self.base)));
        }
        if path == WELL_KNOWN_PR {
            return Some((
                200,
                json!({"resource": self.base, "authorization_servers": [self.base],
                       "bearer_methods_supported": ["header"]}),
            ));
        }
        let rest = path.strip_prefix(&format!("{WELL_KNOWN_PR}/"))?;
        let rest = format!("/{}", rest.trim_end_matches('/'));
        let parts: Vec<&str> = rest.trim_matches('/').split('/').collect();
        let name = (parts.len() == 2 && parts[0] == "mcp")
            .then(|| vault_name(&unquote(parts[1])))
            .flatten();
        Some(match name {
            None => (404, json!({"error": "no such cortex here"})),
            Some(n) => (
                200,
                json!({"resource": format!("{}{rest}", self.base), "authorization_servers": [self.base],
                       "bearer_methods_supported": ["header"], "resource_name": n}),
            ),
        })
    }

    /// The vault a resource indicator names: `<this hub>/mcp/<vault>`, as a folder name.
    pub fn vault_for(
        &self,
        resource: &str,
        vault_name: &dyn Fn(&str) -> Option<String>,
    ) -> Option<String> {
        if resource.contains('#') {
            return None;
        }
        let (scheme, rest) = resource.split_once("://")?;
        if scheme != "http" && scheme != "https" {
            return None;
        }
        let (netloc, path) = rest.split_once('/').map_or((rest, ""), |(n, p)| (n, p));
        let host = |n: &str| -> String {
            let n = n.rsplit_once('@').map_or(n, |x| x.1);
            let h = match n.strip_prefix('[') {
                Some(b) => b.split(']').next().unwrap_or("").to_string(),
                None => n.split(':').next().unwrap_or("").to_string(),
            };
            h.to_lowercase()
        };
        let mine = self.base.split_once("://").map_or("", |x| x.1);
        let ok = ["localhost", "127.0.0.1", "::1"];
        let h = host(netloc);
        if h != host(mine) && !ok.contains(&h.as_str()) {
            return None;
        }
        let path = path.split(['?', '#']).next().unwrap_or("");
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        if parts.len() != 2 || parts[0] != "mcp" {
            return None;
        }
        vault_name(parts[1])
    }

    /// POST /oauth/register and /oauth/token: agents, no browser, no sign-in. -> (status, body, extra headers).
    pub fn post_public(
        &self,
        path: &str,
        content_type: &str,
        raw: &[u8],
        socket: &str,
        forwarded: &[String],
        vault_name: &dyn Fn(&str) -> Option<String>,
    ) -> (u16, Value, Vec<(String, String)>) {
        let unreadable = || {
            (
                400,
                json!({"error": "invalid_request", "error_description": "an unreadable body"}),
                vec![],
            )
        };
        let Ok(text) = std::str::from_utf8(raw) else {
            return unreadable();
        };
        let ctype = content_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let form: Value = if path == "/oauth/register" || ctype == "application/json" {
            match serde_json::from_str(if text.is_empty() { "{}" } else { text }) {
                Ok(v) => v,
                Err(_) => return unreadable(),
            }
        } else {
            let mut m = serde_json::Map::new();
            for pair in text.split('&').filter(|p| !p.is_empty()) {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                m.insert(unquote_plus(k), Value::String(unquote_plus(v)));
            }
            Value::Object(m)
        };
        let fail = |e: OAuthError| (e.status, e.body(), vec![]);
        if path == "/oauth/register" {
            let addr = self.peer(socket, forwarded);
            let wait = self.registrations.wait(&addr);
            if wait > 0 {
                return (
                    429,
                    json!({"error": "slow_down", "error_description": "too many registrations from this address: wait"}),
                    vec![("Retry-After".into(), wait.to_string())],
                );
            }
            return match self.store.register(&form) {
                Ok(out) => {
                    self.registrations.fail(&addr); // counts every registration, not only failures
                    (201, out, vec![])
                }
                Err(e) => fail(e),
            };
        }
        let Value::Object(o) = &form else {
            return fail(OAuthError::new(
                "invalid_request",
                "form fields, each a string",
                400,
            ));
        };
        let mut fields: BTreeMap<String, String> = BTreeMap::new();
        for (k, v) in o {
            match v {
                Value::String(s) => {
                    fields.insert(k.clone(), s.clone());
                }
                _ => {
                    return fail(OAuthError::new(
                        "invalid_request",
                        "form fields, each a string",
                        400,
                    ))
                }
            }
        }
        let by_resource = |r: &str| self.vault_for(r, vault_name);
        let out = match fields.get("grant_type").map(String::as_str) {
            Some("authorization_code") => self.store.exchange(&fields, &by_resource),
            Some("refresh_token") => self.store.refresh(&fields, &by_resource),
            _ => Err(OAuthError::new(
                "unsupported_grant_type",
                "grant_type: authorization_code or refresh_token",
                400,
            )),
        };
        match out {
            Ok(pair) => (200, pair, vec![]),
            Err(e) => fail(e),
        }
    }
}

fn unquote_plus(s: &str) -> String {
    unquote(&s.replace('+', " "))
}

/// `urllib.parse.unquote`.
fn unquote(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
