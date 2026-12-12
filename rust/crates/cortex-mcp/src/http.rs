//! MCP's streamable HTTP on `/mcp/<vault>`: JSON replies, one path per vault, one gate per vault, a bearer token per
//! vault. Port of `McpRoutes` and `Hub` of scripts/cortex_mcp.py, hand-written on axum so the replies are the Python
//! server's byte for byte in meaning (plain JSON, 202 for notifications, the same status codes).
use crate::actions::{folder, St};
use crate::approvals::Approvals;
use crate::bridges;
use crate::combined::Gates;
use crate::protocol::{self, failure, Headers};
use crate::sessions::Sessions;
use crate::token;
use axum::body::{to_bytes, Body};
use axum::extract::{ConnectInfo, Request, State};
use axum::response::Response;
use axum::Router;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::net::TcpListener;

/// The largest request body.
pub const MAX_BODY: usize = 1 << 20;

/// Whether this listener serves a vault over MCP (the Cortex hub narrows it on its LAN listener: only the cortexes the
/// owner marked lan).
#[derive(Clone)]
pub struct Allows(Arc<dyn Fn(&str) -> bool + Send + Sync>);

impl Allows {
    pub fn new(f: impl Fn(&str) -> bool + Send + Sync + 'static) -> Allows {
        Allows(Arc::new(f))
    }

    /// Whether this listener serves the cortex named `name` (its folder name).
    pub fn serves(&self, name: &str) -> bool {
        (self.0)(name)
    }
}

impl std::fmt::Debug for Allows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Allows")
    }
}

/// A task's reads, per vault, agent and role.
type TaskReads = HashMap<(PathBuf, Option<String>, String), Arc<Mutex<Vec<String>>>>;

/// Where the vaults are.
#[derive(Debug, Clone)]
pub enum Source {
    /// Every vault under one folder.
    Root(PathBuf),
    /// These vault folders.
    List(Vec<PathBuf>),
}

/// Every vault served by one process. The gate is per vault and shared by every agent, so two agents reading the same
/// vault wait for each other instead of trampling its session and telemetry.
pub struct Hub {
    pub source: Source,
    pub timeout: Duration,
    /// The owner's approvals: where there is a store every agent curates, each graph write after the owner's yes.
    pub approvals: Option<Arc<dyn Approvals>>,
    /// The agents' forum: where there is one, `action=forum` works and brief lists what is new.
    pub forum: Option<Arc<cortex_hub::forum::Store>>,
    /// OAuth sessions: where there are, agents may present an access token as well as the vault's static token.
    pub sessions: Option<Arc<Sessions>>,
    /// The owner's combinations of cortexes: where there is a store, cortexes read each other and cross-cortex
    /// co-reads and joint credits are recorded; without one, a cortex reads the siblings its config declares.
    pub bridges: Option<Arc<bridges::Store>>,
    /// What this listener serves: a cortex it does not is answered as if it did not exist, and is no combined peer.
    pub allows: Option<Allows>,
    /// `finish` commits what the task learned (the Cortex hub sets it).
    pub commit: bool,
    gates: Arc<Gates>,
    reads: Mutex<TaskReads>,
}

fn is_vault(p: &std::path::Path) -> bool {
    let brain = p.join("_brain");
    brain.join("scripts").join("brain.py").is_file() || brain.join("config.json").is_file()
}

impl Hub {
    pub fn new(source: Source, timeout: Duration) -> Hub {
        Hub {
            source,
            timeout,
            approvals: None,
            forum: None,
            sessions: None,
            bridges: None,
            allows: None,
            commit: false,
            gates: Arc::default(),
            reads: Mutex::new(HashMap::new()),
        }
    }

    /// The same hub with a store of approvals (what the Cortex hub attaches).
    pub fn with_approvals(mut self, approvals: Arc<dyn Approvals>) -> Hub {
        self.approvals = Some(approvals);
        self
    }

    /// The same hub with the agents' forum.
    pub fn with_forum(mut self, forum: Arc<cortex_hub::forum::Store>) -> Hub {
        self.forum = Some(forum);
        self
    }

    /// The same hub with the owner's combinations of cortexes.
    pub fn with_bridges(mut self, bridges: Arc<bridges::Store>) -> Hub {
        self.bridges = Some(bridges);
        self
    }

    /// The same hub committing what each finished task learned, as the owner when the hub knows who that is.
    pub fn with_commit(mut self, commit: bool) -> Hub {
        self.commit = commit;
        self
    }

    /// The same hub serving only the cortexes `allows` names (`mcp_allows`).
    pub fn with_allows(mut self, allows: Allows) -> Hub {
        self.allows = Some(allows);
        self
    }

    /// The same hub with OAuth sessions.
    pub fn with_sessions(mut self, sessions: Arc<Sessions>) -> Hub {
        self.sessions = Some(sessions);
        self
    }

    /// The folder name of the vault a slug names.
    pub fn vault_name(&self, slug: &str) -> Option<String> {
        self.vaults().get(slug).map(|v| folder(v))
    }

    /// slug -> vault: the folder name's first word in lower case (claude, hermes) and the full name both work.
    pub fn vaults(&self) -> HashMap<String, PathBuf> {
        let mut found: Vec<PathBuf> = match &self.source {
            Source::Root(root) => std::fs::read_dir(root)
                .map(|d| d.flatten().map(|e| e.path()).collect())
                .unwrap_or_default(),
            Source::List(l) => l.clone(),
        };
        found.sort();
        let mut out = HashMap::new();
        for v in found {
            let name = folder(&v);
            if !v.is_dir() || name.starts_with('.') || !is_vault(&v) {
                continue;
            }
            if let Some(first) = name.split_whitespace().next() {
                out.insert(first.to_lowercase(), v.clone());
            }
            out.insert(name, v);
        }
        out
    }

    /// The folder names served, sorted.
    pub fn names(&self) -> Vec<String> {
        self.vaults()
            .values()
            .map(|v| folder(v))
            .filter(|n| self.allows.as_ref().is_none_or(|a| a.serves(n)))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// Makes every vault's token (the service asks for them at start).
    pub fn ensure_tokens(&self) {
        for v in self.vaults().into_values().collect::<BTreeSet<_>>() {
            token::ensure_token(&v);
        }
    }

    fn gate(&self, vault: &std::path::Path) -> Arc<tokio::sync::Mutex<()>> {
        self.gates.get(vault)
    }

    /// The bodies one agent's task has read, kept between its calls (a server per vault, agent and role in Python).
    fn task_reads(
        &self,
        vault: &std::path::Path,
        by: Option<&str>,
        role: &str,
    ) -> Arc<Mutex<Vec<String>>> {
        let mut r = self.reads.lock().unwrap_or_else(|e| e.into_inner());
        r.entry((vault.to_path_buf(), by.map(String::from), role.to_string()))
            .or_default()
            .clone()
    }
}

fn send(code: u16, body: Option<Value>, extra: &[(&str, &str)]) -> Response {
    let mut b = Response::builder().status(code);
    if body.is_some() {
        b = b.header("Content-Type", "application/json");
    }
    for (k, v) in extra {
        b = b.header(*k, *v);
    }
    let data = body.map(|v| v.to_string()).unwrap_or_default();
    b.body(Body::from(data)).expect("a valid response")
}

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

/// `parse_qs`, last value of each key, blank values dropped.
fn query(q: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for pair in q.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (k, v) = (unquote(&k.replace('+', " ")), unquote(&v.replace('+', " ")));
        if !v.is_empty() {
            out.insert(k, v);
        }
    }
    out
}

fn local_origin(o: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^https?://(([a-z0-9-]+\.)*localhost|127\.0\.0\.1|\[::1\])(:\d+)?$")
            .expect("valid")
    })
    .is_match(&o.to_lowercase())
}

fn headers_of(req: &Request) -> Headers {
    Headers(
        req.headers()
            .iter()
            .filter_map(|(k, v)| Some((k.as_str().to_lowercase(), v.to_str().ok()?.to_string())))
            .collect(),
    )
}

async fn handle(State(hub): State<Arc<Hub>>, req: Request) -> Response {
    let target = req.uri().path().to_string();
    let parts: Vec<String> = target.trim_matches('/').split('/').map(unquote).collect();
    match req.method().as_str() {
        "GET" => {
            if parts == ["health"] || parts == ["mcp", "health"] {
                return send(200, Some(json!({"ok": true, "vaults": hub.names()})), &[]);
            }
            if let Some(s) = &hub.sessions {
                if let Some((code, body)) = s.well_known(&target, &|slug| hub.vault_name(slug)) {
                    return send(code, Some(body), &[("Pragma", "no-cache")]);
                }
            }
            if parts.len() == 2 && parts[0] == "mcp" {
                return send(405, None, &[("Allow", "POST")]);
            }
            send(404, Some(json!({"error": "not found"})), &[])
        }
        "DELETE" => send(405, None, &[("Allow", "POST")]),
        "POST" => post(hub, req, parts).await,
        _ => send(501, Some(json!({"error": "unsupported method"})), &[]),
    }
}

async fn post(hub: Arc<Hub>, req: Request, parts: Vec<String>) -> Response {
    let headers = headers_of(&req);
    let socket = req
        .extensions()
        .get::<ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip().to_string())
        .unwrap_or_default();
    let path = req.uri().path().to_string();
    if let Some(s) = hub
        .sessions
        .clone()
        .filter(|_| path == "/oauth/register" || path == "/oauth/token")
    {
        let ctype = headers.get("content-type").unwrap_or("").to_string();
        let forwarded: Vec<String> = headers
            .get("x-forwarded-for")
            .map(|v| vec![v.to_string()])
            .unwrap_or_default();
        let Ok(bytes) = to_bytes(req.into_body(), MAX_BODY + 1).await else {
            return send(
                413,
                Some(failure(&Value::Null, -32600, "request too large")),
                &[],
            );
        };
        let (code, body, extra) =
            s.post_public(&path, &ctype, &bytes, &socket, &forwarded, &|slug| {
                hub.vault_name(slug)
            });
        let mut hs: Vec<(&str, &str)> = vec![("Pragma", "no-cache")];
        hs.extend(extra.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        return send(code, Some(body), &hs);
    }
    if headers.get("origin").is_some_and(|o| !local_origin(o)) {
        return send(
            403,
            Some(failure(
                &Value::Null,
                -32600,
                "origin not allowed: this service is for local agents",
            )),
            &[],
        );
    }
    let q = query(req.uri().query().unwrap_or(""));
    if parts.len() != 2 || parts[0] != "mcp" {
        return send(
            404,
            Some(failure(
                &Value::Null,
                -32601,
                "post to /mcp/<vault>, such as /mcp/claude",
            )),
            &[],
        );
    }
    let role = q.get("role").map_or("curator", String::as_str);
    if role != "reader" && role != "curator" {
        return send(
            400,
            Some(failure(&Value::Null, -32602, "role is reader or curator")),
            &[],
        );
    }
    let Some(vault) = hub
        .vaults()
        .get(&parts[1])
        .filter(|v| hub.allows.as_ref().is_none_or(|a| a.serves(&folder(v))))
        .cloned()
    else {
        let msg = format!(
            "no vault {}; served here: {}",
            parts[1],
            hub.names().join(", ")
        );
        return send(404, Some(failure(&Value::Null, -32602, &msg)), &[]);
    };
    if let Some(refused) = gate(&hub, &vault, &headers, &path, &socket) {
        return refused;
    }
    let mut st = St::new(
        vault.clone(),
        q.get("by").cloned(),
        role == "curator",
        hub.timeout,
    );
    if let Some(a) = &hub.approvals {
        st = st.with_approvals(a.clone());
    }
    if let Some(f) = &hub.forum {
        st = st.with_forum(f.clone());
    }
    if let Some(b) = &hub.bridges {
        st = st.with_bridges(b.clone());
    }
    if let Some(a) = &hub.allows {
        st = st.with_allows(a.clone());
    }
    st.commit = hub.commit;
    st = st.with_gates(
        hub.gates.clone(),
        hub.task_reads(&vault, q.get("by").map(String::as_str), role),
    );
    if let Some(n) = headers.get("content-length") {
        match n.trim().parse::<i64>() {
            Ok(n) if n < 0 => return bad_length(),
            Ok(n) if n as usize > MAX_BODY => {
                return send(
                    413,
                    Some(failure(&Value::Null, -32600, "request too large")),
                    &[],
                )
            }
            Ok(_) => {}
            Err(_) => return bad_length(),
        }
    }
    let Ok(bytes) = to_bytes(req.into_body(), MAX_BODY + 1).await else {
        return send(
            413,
            Some(failure(&Value::Null, -32600, "request too large")),
            &[],
        );
    };
    let msg: Value = match std::str::from_utf8(&bytes)
        .ok()
        .and_then(|t| serde_json::from_str(t).ok())
    {
        Some(m) => m,
        None => {
            return send(
                400,
                Some(failure(&Value::Null, -32700, "that body is not json")),
                &[],
            )
        }
    };
    let is_list = msg.is_array();
    let msgs: Vec<Value> = match msg {
        Value::Array(l) => l,
        other => vec![other],
    };
    let (mut replies, mut status) = (Vec::new(), 200);
    for m in &msgs {
        if !m.is_object() {
            replies.push(failure(&Value::Null, -32600, "a message is an object"));
            continue;
        }
        let r = answer_gated(&hub, &st, m, &headers).await;
        if let Some(r) = r {
            if protocol::is_modern(m, &headers) && !is_list {
                if let Some(code) = r.get("error").and_then(|e| e["code"].as_i64()) {
                    status = protocol::http_status(code);
                }
            }
            replies.push(r);
        }
    }
    if replies.is_empty() {
        return send(202, None, &[]);
    }
    let body = if is_list {
        Value::Array(replies)
    } else {
        replies.remove(0)
    };
    send(status, Some(body), &[])
}

fn bad_length() -> Response {
    send(
        400,
        Some(failure(&Value::Null, -32600, "bad Content-Length")),
        &[],
    )
}

/// One message: a tool call holds the vault's gate (one engine call at a time per vault), the rest does not.
async fn answer_gated(hub: &Arc<Hub>, st: &St, m: &Value, headers: &Headers) -> Option<Value> {
    let is_call = m.get("method").and_then(Value::as_str) == Some("tools/call");
    let name = m
        .get("params")
        .and_then(|p| p.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut guard = None;
    let mut busy = false;
    if is_call && (name == "cortex" || name == "cortex_curate") {
        let args = m.get("params").and_then(|p| p.get("arguments"));
        let what = args
            .and_then(|a| a.get("verb").filter(|v| !v.is_null()).or(a.get("action")))
            .and_then(Value::as_str)
            .unwrap_or("None");
        eprintln!(
            "call {} by={} {name} {what}",
            folder(&st.vault),
            st.by.as_deref().unwrap_or("-")
        );
        let wait = st.timeout.max(Duration::from_secs(1));
        match tokio::time::timeout(wait, hub.gate(&st.vault).lock_owned()).await {
            Ok(g) => guard = Some(g),
            Err(_) => busy = true,
        }
    }
    let (m, st, headers) = (m.clone(), st.clone(), headers.clone());
    let r = tokio::task::spawn_blocking(move || protocol::answer(&m, &st, &headers, busy))
        .await
        .unwrap_or_else(|_| {
            Some(failure(
                &Value::Null,
                -32603,
                "the engine crashed: retry once",
            ))
        });
    drop(guard);
    r
}

/// The service as a router, for a hub that serves more on the same listener (the owner's pages).
pub fn router(hub: Arc<Hub>) -> Router {
    Router::new().fallback(handle).with_state(hub)
}

/// Serves `/mcp/<vault>` on this listener until it is dropped.
pub async fn serve(listener: TcpListener, hub: Arc<Hub>) -> std::io::Result<()> {
    let app = router(hub);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await
}

/// The static token, as before, when there are no OAuth sessions; with them an OAuth access token for this vault works
/// too. A token of another vault is abuse: an OAuth session is revoked, a static token rotated, both with an alert;
/// unknown bearers count towards the address's limit. A valid token is checked first and always works.
fn gate(
    hub: &Hub,
    vault: &std::path::Path,
    headers: &Headers,
    path: &str,
    socket: &str,
) -> Option<Response> {
    let auth = headers.get("authorization");
    let Some(s) = hub.sessions.clone() else {
        if token::token_ok(vault, auth) {
            return None;
        }
        let msg = format!(
            "this cortex needs its token: Authorization: Bearer <the line in {}/{}>",
            folder(vault),
            token::TOKEN_IGNORE
        );
        return Some(send(
            401,
            Some(failure(&Value::Null, -32001, &msg)),
            &[("WWW-Authenticate", "Bearer realm=\"cortex\"")],
        ));
    };
    let name = folder(vault);
    let challenge = s.challenge(path);
    let refuse = |challenge: &str| {
        let msg = format!(
            "this cortex needs a session (OAuth) or its token: Authorization: Bearer <the line in {name}/{}>",
            token::TOKEN_IGNORE
        );
        Some(send(
            401,
            Some(failure(&Value::Null, -32001, &msg)),
            &[("WWW-Authenticate", challenge)],
        ))
    };
    let auth = auth.unwrap_or("").trim();
    let bearer = auth
        .get(..7)
        .filter(|h| h.eq_ignore_ascii_case("bearer "))
        .map(|_| auth[7..].trim())
        .filter(|t| !t.is_empty());
    let Some(tok) = bearer else {
        return refuse(&challenge);
    };
    if token::token_ok(vault, Some(auth)) {
        return None;
    }
    match s.store.check_access(tok, &name) {
        Some("ok") => return None,
        None => {
            let mut others: Vec<PathBuf> =
                hub.vaults().into_values().filter(|x| x != vault).collect();
            others.sort();
            others.dedup();
            if let Some(owner) = others.into_iter().find(|x| token::token_ok(x, Some(auth))) {
                token::rotate_token(&owner);
                (s.alert)(
                    "static_token_misuse",
                    Some(&folder(&owner)),
                    &format!(
                        "its static MCP token was presented at {name}: rotated, the agents that use it need the new one"
                    ),
                );
            } else {
                let forwarded: Vec<String> = headers
                    .get("x-forwarded-for")
                    .map(|v| vec![v.to_string()])
                    .unwrap_or_default();
                let addr = s.peer(socket, &forwarded);
                let wait = s.bearers.wait(&addr);
                if wait > 0 {
                    return Some(send(
                        429,
                        Some(failure(
                            &Value::Null,
                            -32001,
                            "too many unknown tokens from this address: wait",
                        )),
                        &[("Retry-After", &wait.to_string())],
                    ));
                }
                if s.bearers.fail(&addr) {
                    (s.alert)(
                        "bad_bearer_block",
                        None,
                        &format!(
                            "{}: {} unknown tokens within {} minutes, refused for {} minutes",
                            s.key(&addr),
                            cortex_hub::oauth::FAIL_LIMIT,
                            cortex_hub::oauth::FAIL_WINDOW as u64 / 60,
                            cortex_hub::oauth::BLOCK_FOR as u64 / 60
                        ),
                    );
                }
            }
        }
        Some(_) => {}
    }
    refuse(&format!("{challenge}, error=\"invalid_token\""))
}
