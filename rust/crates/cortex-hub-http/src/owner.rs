//! The hub owner's HTTP surface, ported from scripts/cortex_hub.py (`Hub`: sign-in, the session cookie, the CSRF token,
//! the LAN scope, the people and their passkeys), scripts/hub_oauth.py (`OAuthRoutes`: the agents' approval page, the
//! sessions list and revoke), `Hub.approvals_decide*` and scripts/hub_forum.py (`route`).
//!
//! `Owner` is the state (what the Python `Hub` class carries as class attributes) and `Owner::handle` answers one request
//! the way `Hub.do_GET`, `do_POST` and `do_DELETE` do. The MCP service, discovery and the token endpoint stay
//! cortex-mcp's: `lib.rs` hands them over after the same gate.
use crate::pages::{
    approve_page, esc, invite_page, login_next, login_page, parse_qs, parse_qsl, quote, unquote,
};
use cortex_hub::oauth::{
    self, Limiter, BLOCK_FOR, FAIL_LIMIT, FAIL_WINDOW, WELL_KNOWN_AS, WELL_KNOWN_PR,
};
use cortex_hub::pyjson::{dumps, dumps_ascii};
use cortex_hub::users::{self, Principal, KEY_ID};
use cortex_hub::webauthn::{self, b64u, unb64u, WebAuthnError};
use cortex_hub::{approvals, forum};
use serde_json::{json, Map, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use subtle::ConstantTimeEq;

pub type Alert = Arc<dyn Fn(&str, Option<&str>, &str) + Send + Sync>;

mod ops;
mod panel;

const TEXT: &str = "text/plain; charset=utf-8";
const HTML: &str = "text/html; charset=utf-8";
const JSON: &str = "application/json";
/// What the sign-in does not ask for: the page itself, the invitation, the passkey exchange and the installable app.
const PUBLIC: [&str; 10] = [
    "/login",
    "/ca.crt",
    "/invite",
    "/login/passkey",
    "/login/passkey/options",
    "/manifest.webmanifest",
    "/sw.js",
    "/icon.svg",
    "/icon-192.png",
    "/icon-512.png",
];
const AUTHORIZE_FIELDS: [&str; 8] = [
    "client_id",
    "redirect_uri",
    "response_type",
    "code_challenge",
    "code_challenge_method",
    "resource",
    "state",
    "scope",
];

/// What the Python `Hub` class carries as attributes.
#[derive(Clone)]
pub struct Config {
    /// The folder of the vaults.
    pub root: PathBuf,
    /// The hub's data folder: scopes.json and alerts.jsonl.
    pub data: Option<PathBuf>,
    /// This listener is the LAN's: the vaults marked lan, and people sign in. False: this machine's, everyone is the owner.
    pub lan: bool,
    /// Host header names the hub answers to.
    pub allowed: BTreeSet<String>,
    pub domain: Option<String>,
    /// LAN scope: the access key browsers sign in with.
    pub key: Option<String>,
    /// Whether this listener speaks HTTPS (the origin a passkey is bound to).
    pub tls: bool,
    /// The port browsers use, for the links between hosts.
    pub public_port: u16,
    /// The names a reverse proxy forwards to the LAN listener.
    pub lan_names: Vec<String>,
    pub lan_domain: Option<String>,
    /// The LAN listener's address, for the by-IP links (`/v/<agent>/`).
    pub lan_ip: Option<String>,
    /// The folder with ca.crt when the hub speaks HTTPS: `/ca.crt` serves it.
    pub tls_dir: Option<PathBuf>,
    /// The engine repository (scripts/new_vault.py): where "connect an agent" can make a vault; None: it cannot.
    pub engine: Option<PathBuf>,
    pub lan_tls: bool,
    pub lan_public_port: u16,
    pub owner: String,
    pub trusted_proxies: Vec<(IpAddr, u8)>,
    /// How long a failed sign-in waits before it answers (it slows guessing).
    pub fail_delay: Duration,
}

impl Config {
    /// A hub on this machine only: every browser is the owner.
    pub fn localhost(root: impl Into<PathBuf>) -> Config {
        Config {
            root: root.into(),
            data: None,
            lan: false,
            allowed: ["localhost", "127.0.0.1", "::1"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            domain: None,
            key: None,
            tls: false,
            public_port: 8790,
            lan_names: Vec::new(),
            lan_domain: None,
            lan_ip: None,
            tls_dir: None,
            engine: None,
            lan_tls: true,
            lan_public_port: 443,
            owner: "the owner".into(),
            trusted_proxies: Vec::new(),
            fail_delay: Duration::from_secs(1),
        }
    }
}

impl Config {
    /// A link to this listener, or with `lan` to the LAN listener: the two may differ in scheme and port.
    pub fn url(&self, host: &str, lan: bool) -> String {
        let (tls, port) = if lan {
            (self.lan_tls, self.lan_public_port)
        } else {
            (self.tls, self.public_port)
        };
        if tls {
            format!(
                "https://{host}{}",
                if port == 443 {
                    String::new()
                } else {
                    format!(":{port}")
                }
            )
        } else {
            format!("http://{host}:{port}")
        }
    }
}

/// The name agents reach this hub at: the first proxied name on the LAN, else the hub's own domain.
pub fn mcp_base_of(cfg: &Config) -> String {
    if cfg.lan && !cfg.lan_names.is_empty() {
        return format!("https://{}", cfg.lan_names[0]);
    }
    let domain = cfg.domain.as_deref().filter(|d| d.contains('.'));
    cfg.url(domain.unwrap_or("localhost"), false)
}

/// What `mcp_allows` gives the MCP service of a LAN listener: only the cortexes the owner marked lan (re-read on every
/// call, as Python does). None on this machine's listener, which serves every cortex.
pub fn mcp_filter(cfg: &Config) -> Option<cortex_mcp::http::Allows> {
    if !cfg.lan {
        return None;
    }
    let (root, data) = (cfg.root.clone(), cfg.data.clone());
    Some(cortex_mcp::http::Allows::new(move |name| {
        let lan = data
            .as_ref()
            .and_then(|d| std::fs::read(d.join("scopes.json")).ok())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .is_some_and(|s| s.get(name).and_then(Value::as_str) == Some("lan"));
        lan && root
            .join(name)
            .join("_brain")
            .join("scripts")
            .join("brain.py")
            .is_file()
    }))
}

struct Challenge {
    purpose: String,
    uid: Option<String>,
    expires: f64,
}

pub struct Owner {
    pub cfg: Config,
    /// The page's CSRF token: what every browser write carries in `X-Cortex-Csrf`.
    pub csrf: String,
    pub users: Arc<users::Store>,
    pub oauth: Option<Arc<oauth::Store>>,
    pub forum: Option<Arc<forum::Store>>,
    pub approvals: Option<Arc<approvals::Store>>,
    /// The MCP service's hub, for the vaults agents may be sent to; None: this hub serves no MCP.
    pub mcp: Option<Arc<cortex_mcp::http::Hub>>,
    pub login_limiter: Limiter,
    pub challenge_limiter: Limiter,
    pub alert: Alert,
    challenges: Mutex<HashMap<String, Challenge>>,
    /// One change to the cortexes at a time.
    creating: Mutex<()>,
    /// REM dreaming for the cortexes that turned it on (Settings), on a schedule or on demand.
    pub rem: Arc<cortex_mcp::rem::Scheduler>,
    /// Sync with the remote for the cortexes that turned it on, at start and every few minutes.
    pub sync: Arc<cortex_mcp::sync::Scheduler>,
    /// Cached rendered HTML for Nebula (`false`) and Tend (`true`), keyed by `(vault_dir, is_growth)` and fingerprint.
    nebula_cache: Mutex<HashMap<(PathBuf, bool), (u64, String)>>,
}

/// One response before the hub's standard headers.
pub struct Resp {
    pub code: u16,
    pub body: Vec<u8>,
    pub ctype: &'static str,
    pub headers: Vec<(String, String)>,
}

impl Resp {
    fn new(code: u16, body: impl Into<Vec<u8>>, ctype: &'static str) -> Resp {
        Resp {
            code,
            body: body.into(),
            ctype,
            headers: Vec::new(),
        }
    }

    fn text(code: u16, body: &str) -> Resp {
        Resp::new(code, body, TEXT)
    }

    /// A plain-text answer.
    pub fn text_pub(code: u16, body: &str) -> Resp {
        Resp::text(code, body)
    }

    fn html(code: u16, body: String) -> Resp {
        Resp::new(code, body, HTML)
    }

    /// `json.dumps(v)`.
    fn json(code: u16, v: &Value) -> Resp {
        Resp::new(code, dumps_ascii(v, false, None), JSON)
    }

    /// `json.dumps(v, ensure_ascii=False)`.
    fn json_utf8(code: u16, v: &Value) -> Resp {
        Resp::new(code, dumps(v, false, None), JSON)
    }

    fn with(mut self, k: &str, v: impl Into<String>) -> Resp {
        self.headers.push((k.into(), v.into()));
        self
    }

    fn redirect(to: &str) -> Resp {
        Resp::new(302, "", TEXT).with("Location", to)
    }

    /// Never a header injection: a value with a line break turns the whole answer into a 500.
    pub fn sanitized(self) -> Resp {
        if self
            .headers
            .iter()
            .any(|(_, v)| v.contains('\r') || v.contains('\n'))
        {
            return Resp::text(500, "refused: a bad header value");
        }
        self
    }
}

/// One request, as the routes see it.
pub struct Req<'a> {
    pub method: &'a str,
    /// The request target as sent: path and query.
    pub target: &'a str,
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
    /// The socket's peer address.
    pub socket: &'a str,
}

impl Req<'_> {
    fn path(&self) -> &str {
        self.target.split(['?', '#']).next().unwrap_or("")
    }

    fn query(&self) -> &str {
        let t = self.target.split('#').next().unwrap_or("");
        t.split_once('?').map_or("", |x| x.1)
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn headers_all(&self, name: &str) -> Vec<String> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .collect()
    }

    fn hostname(&self) -> String {
        let h = self.header("Host").unwrap_or("").trim().to_lowercase();
        if let Some(rest) = h.strip_prefix('[') {
            return rest.split(']').next().unwrap_or("").to_string();
        }
        if h.matches(':').count() == 1 {
            h.rsplit_once(':').map_or(h.clone(), |x| x.0.to_string())
        } else {
            h
        }
    }

    fn cookie_token(&self) -> String {
        for c in self.headers_all("Cookie") {
            for part in c.split(';') {
                if let Some((k, v)) = part.split_once('=') {
                    if k.trim() == "cortex_hub" {
                        return v.trim().trim_matches('"').to_string();
                    }
                }
            }
        }
        String::new()
    }

    fn csrf_ok(&self, o: &Owner) -> bool {
        let given = self.header("X-Cortex-Csrf").unwrap_or("");
        bool::from(given.as_bytes().ct_eq(o.csrf.as_bytes()))
    }
}

fn is_ip(host: &str) -> bool {
    host.parse::<IpAddr>().is_ok()
}

fn py_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => "None".into(),
        Some(Value::Bool(true)) => "True".into(),
        Some(Value::Bool(false)) => "False".into(),
        Some(other) => other.to_string(),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// `str(body.get(k) or "")`.
fn text_of(body: &Map<String, Value>, k: &str) -> String {
    if truthy(body.get(k)) {
        py_str(body.get(k))
    } else {
        String::new()
    }
}

/// `json.loads(raw or b"{}")` read as an object.
fn json_object(raw: &[u8]) -> Result<Map<String, Value>, String> {
    let text = if raw.is_empty() {
        "{}".to_string()
    } else {
        String::from_utf8(raw.to_vec()).map_err(|_| "the body is not UTF-8 text".to_string())?
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(o)) => Ok(o),
        Ok(_) => Err("a JSON object".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// A refused authorize request: back to the client when its redirect_uri is known, else a page.
struct Refusal {
    redirect: Option<String>,
    error: &'static str,
    description: String,
    state: Option<String>,
}

fn refusal(
    redirect: Option<&str>,
    error: &'static str,
    description: &str,
    state: Option<&str>,
) -> Refusal {
    Refusal {
        redirect: redirect.map(String::from),
        error,
        description: description.into(),
        state: state.map(String::from),
    }
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// What each part of the pages looked like, by name.
pub type Stamps = std::collections::BTreeMap<&'static str, u64>;

/// Feeds a file's size and time of change into a fingerprint; a file that is not there adds nothing.
fn stamp(path: &std::path::Path, into: &mut DefaultHasher) {
    if let Ok(meta) = std::fs::metadata(path) {
        meta.len().hash(into);
        meta.modified().ok().hash(into);
    }
}

/// Every vault under the root (`_brain/scripts/brain.py` makes a folder one).
fn list_vaults(root: &std::path::Path) -> std::collections::BTreeMap<String, PathBuf> {
    let mut out = std::collections::BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(root) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        let brain = p.join("_brain");
        if brain.join("scripts").join("brain.py").is_file() || brain.join("config.json").is_file() {
            out.insert(e.file_name().to_string_lossy().into_owned(), p);
        }
    }
    out
}

impl Owner {
    pub fn new(cfg: Config, users: Arc<users::Store>) -> Owner {
        let mut c = [0u8; 18];
        getrandom::fill(&mut c).expect("the operating system has a random source");
        let alert: Alert = cortex_mcp::sessions::alert_to(cfg.data.clone());
        let listing = {
            let root = cfg.root.clone();
            Arc::new(move || list_vaults(&root).into_iter().collect::<Vec<_>>())
        };
        let rem = Arc::new(cortex_mcp::rem::Scheduler::new(
            cfg.root.clone(),
            listing.clone(),
        ));
        let sync = Arc::new(cortex_mcp::sync::Scheduler::new(cfg.root.clone(), listing));
        Owner {
            cfg,
            csrf: b64u(&c),
            users,
            oauth: None,
            forum: None,
            approvals: None,
            mcp: None,
            login_limiter: Limiter::new(FAIL_LIMIT, FAIL_WINDOW, BLOCK_FOR),
            challenge_limiter: Limiter::new(30, 60.0, 60.0),
            alert,
            challenges: Mutex::new(HashMap::new()),
            creating: Mutex::new(()),
            rem,
            sync,
            nebula_cache: Mutex::new(HashMap::new()),
        }
    }

    /// Starts the schedules of REM dreaming and of sync (once per process: the Python hub starts them at start).
    pub fn start_schedulers(&self) {
        self.rem.start();
        self.sync.start();
    }

    pub fn with_oauth(mut self, store: Arc<oauth::Store>) -> Owner {
        self.oauth = Some(store);
        self
    }

    pub fn with_forum(mut self, store: Arc<forum::Store>) -> Owner {
        self.forum = Some(store);
        self
    }

    pub fn with_approvals(mut self, store: Arc<approvals::Store>) -> Owner {
        self.approvals = Some(store);
        self
    }

    pub fn with_mcp(mut self, hub: Arc<cortex_mcp::http::Hub>) -> Owner {
        self.mcp = Some(hub);
        self
    }

    // -- who
    fn key_admin(&self) -> Option<Principal> {
        self.cfg.key.as_ref().map(|_| Principal {
            id: KEY_ID.into(),
            name: self.cfg.owner.clone(),
            admin: true,
            roles: Map::new(),
        })
    }

    fn session_who(&self, r: &Req) -> Option<Principal> {
        self.users.session(
            &r.cookie_token(),
            self.key_admin().as_ref(),
            self.cfg.key.as_deref(),
        )
    }

    fn signed_in(&self, r: &Req) -> bool {
        self.session_who(r).is_some()
    }

    /// The person behind this request: on this machine's listener the owner, on the LAN whoever signed in.
    fn who(&self, r: &Req) -> Option<Principal> {
        if !self.cfg.lan {
            return Some(Principal {
                id: "owner".into(),
                name: self.cfg.owner.clone(),
                admin: true,
                roles: Map::new(),
            });
        }
        if self.cfg.key.is_some() {
            self.session_who(r)
        } else {
            None
        }
    }

    fn is_owner(&self, r: &Req) -> bool {
        self.who(r).is_some_and(|w| w.admin)
    }

    /// `right` on a cortex this listener shows: a hub admin on any, anyone else on theirs (on the LAN, marked lan).
    fn may(&self, r: &Req, right: &str, vault: &str) -> bool {
        self.is_owner(r)
            || (users::allows(self.who(r).as_ref(), right, Some(vault))
                && self.shown(r).contains_key(vault))
    }

    // -- live updates
    /// A fingerprint of each thing the pages show, as far as this person may see it; `None` once they are not signed in.
    /// Reading the files also catches what other processes and the git sync change.
    pub fn stamps(&self, r: &Req) -> Option<Stamps> {
        let who = self.who(r)?;
        let (mut graph, mut activity) = (DefaultHasher::new(), DefaultHasher::new());
        let mut managed = Vec::new();
        for (name, path) in self.visible() {
            if !self.may(r, "view", &name) {
                continue;
            }
            name.hash(&mut graph);
            stamp(&path.join(".git/logs/HEAD"), &mut graph);
            stamp(&path.join("_inbox"), &mut graph);
            stamp(&path.join("_brain/state/activity.js"), &mut activity);
            if self.may(r, "manage", &name) {
                managed.push(name);
            }
        }
        let mut review = DefaultHasher::new();
        if let Some(store) = &self.approvals {
            let names: Vec<&str> = managed.iter().map(String::as_str).collect();
            for request in store.listing(&names) {
                request.to_value(false).to_string().hash(&mut review);
            }
        }
        let mut forum = DefaultHasher::new();
        if let Some(store) = self.forum.as_ref().filter(|_| who.admin) {
            json!(store.listing(None)).to_string().hash(&mut forum);
        }
        Some(Stamps::from([
            ("graph", graph.finish()),
            ("activity", activity.finish()),
            ("review", review.finish()),
            ("forum", forum.finish()),
        ]))
    }

    // -- vaults
    /// Every vault under the root (`_brain/scripts/brain.py` makes a folder one).
    pub fn vaults(&self) -> std::collections::BTreeMap<String, PathBuf> {
        list_vaults(&self.cfg.root)
    }

    fn scopes(&self) -> Map<String, Value> {
        self.cfg
            .data
            .as_ref()
            .and_then(|d| std::fs::read(d.join("scopes.json")).ok())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| match v {
                Value::Object(o) => Some(o),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// The vaults this listener serves: all of them on localhost, only those marked lan on the LAN.
    fn visible(&self) -> std::collections::BTreeMap<String, PathBuf> {
        let vs = self.vaults();
        if !self.cfg.lan {
            return vs;
        }
        let scopes = self.scopes();
        vs.into_iter()
            .filter(|(n, _)| scopes.get(n).and_then(Value::as_str) == Some("lan"))
            .collect()
    }

    /// The vaults the person behind this browser may see.
    fn shown(&self, r: &Req) -> std::collections::BTreeMap<String, PathBuf> {
        let vs = self.visible();
        if !self.cfg.lan || self.cfg.key.is_none() {
            return vs;
        }
        let w = self.who(r);
        vs.into_iter()
            .filter(|(n, _)| users::allows(w.as_ref(), "view", Some(n)))
            .collect()
    }

    fn mcp_allows(&self, name: &str) -> bool {
        !self.cfg.lan || self.visible().contains_key(name)
    }

    // -- addresses
    fn url(&self, host: &str, lan: bool) -> String {
        self.cfg.url(host, lan)
    }

    fn domain(&self) -> Option<&str> {
        self.cfg.domain.as_deref().filter(|d| d.contains('.'))
    }

    /// The name agents reach this hub at.
    pub fn mcp_base(&self) -> String {
        mcp_base_of(&self.cfg)
    }

    /// Where invited people open their link: the LAN listener (by its proxied name first), or None without one.
    fn people_base(&self, r: &Req) -> Option<String> {
        if !self.cfg.lan_names.is_empty() {
            return Some(format!("https://{}", self.cfg.lan_names[0]));
        }
        if self.cfg.lan {
            let host = self.domain().map_or_else(|| r.hostname(), String::from);
            return Some(self.url(&host, false));
        }
        self.cfg.lan_domain.as_ref().map(|d| self.url(d, true))
    }

    /// (RP ID, origin) of this request: the name the browser shows, which a passkey is bound to.
    fn rp(&self, r: &Req) -> (String, String) {
        let raw = r.header("Host").unwrap_or("").trim().to_lowercase();
        let https = self.cfg.tls || self.cfg.lan_names.contains(&r.hostname());
        (
            r.hostname(),
            format!("{}://{raw}", if https { "https" } else { "http" }),
        )
    }

    fn peer(&self, r: &Req) -> String {
        oauth::client_address(
            r.socket,
            &r.headers_all("X-Forwarded-For"),
            &self.cfg.trusted_proxies,
        )
    }

    fn alert(&self, kind: &str, vault: Option<&str>, detail: &str) {
        (self.alert)(kind, vault, detail)
    }

    // -- the gate
    pub fn is_mcp(&self, path: &str) -> bool {
        self.mcp.is_some() && path.starts_with("/mcp/")
    }

    fn oauth_on(&self) -> bool {
        self.oauth.is_some() && self.mcp.is_some()
    }

    /// What agents reach without signing in: discovery, registration and the token endpoint.
    pub fn oauth_public(&self, path: &str) -> bool {
        self.oauth_on()
            && (path.starts_with(WELL_KNOWN_PR)
                || path.starts_with(WELL_KNOWN_AS)
                || path == "/oauth/register"
                || path == "/oauth/token")
    }

    /// Refuses foreign Host names and, in the LAN scope, anyone not signed in. Some(answer) when it answered.
    pub fn gate(&self, r: &Req) -> Option<Resp> {
        let path = r.path();
        if !self.cfg.allowed.contains(&r.hostname()) && self.vault_host(r).is_none() {
            return Some(Resp::text(
                421,
                "this hub does not answer to that host name",
            ));
        }
        if self.cfg.key.is_some()
            && !PUBLIC.contains(&path)
            && !self.is_mcp(path)
            && !self.oauth_public(path)
            && !self.signed_in(r)
        {
            return Some(if path.starts_with("/api/") || r.method == "POST" {
                Resp::text(401, "sign in first")
            } else if path == "/oauth/authorize" {
                Resp::redirect(&format!("/login?next={}", quote(r.target, "")))
            } else {
                Resp::redirect("/login")
            });
        }
        None
    }

    /// The request body's limit for a path.
    pub fn body_limit(path: &str) -> usize {
        if path == "/api/review/apply" {
            262144
        } else if path.starts_with("/api/forum/") {
            32768
        } else {
            8192
        }
    }

    fn same_origin(&self, r: &Req) -> bool {
        let Some(o) = r.header("Origin") else {
            return false;
        };
        let rest = o.split_once("://").map_or("", |x| x.1);
        let netloc = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host = netloc.rsplit_once('@').map_or(netloc, |x| x.1);
        let host = match host.strip_prefix('[') {
            Some(b) => b.split(']').next().unwrap_or("").to_string(),
            None => host.split(':').next().unwrap_or("").to_string(),
        };
        self.cfg.allowed.contains(&host.to_lowercase())
    }

    // -- sessions
    fn session_cookie(&self, r: &Req, who: &Principal) -> String {
        let key = if who.id == KEY_ID {
            self.cfg.key.as_deref()
        } else {
            None
        };
        let tok = self
            .users
            .new_session(&who.id, r.header("User-Agent").unwrap_or(""), key);
        let host = r.hostname();
        let shared = match self.domain() {
            Some(d) if host.ends_with(d) && !is_ip(&host) => format!("Domain={d}; "),
            _ => String::new(),
        };
        format!(
            "cortex_hub={tok}; {shared}Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={}",
            users::SESSION_LIFE as i64
        )
    }

    fn set_session(&self, r: &Req, who: &Principal, back: &str) -> Resp {
        Resp::redirect(if back.is_empty() { "/" } else { back })
            .with("Set-Cookie", self.session_cookie(r, who))
    }

    // -- the entry points
    /// Answers a request the way `do_GET`, `do_POST` and `do_DELETE` do, once the gate let it by and it is none of the
    /// MCP service's. `Req::body` is already read within `body_limit`.
    pub fn handle(&self, r: &Req) -> Resp {
        match r.method {
            "GET" | "HEAD" => self.get(r),
            "POST" => self.post(r),
            "DELETE" => Resp::text(405, "not allowed"),
            _ => Resp::json(501, &json!({"error": "unsupported method"})),
        }
        .sanitized()
    }

    fn get(&self, r: &Req) -> Resp {
        let path = r.path();
        match path {
            "/oauth/authorize" if self.oauth_on() => return self.authorize_page(r),
            "/api/oauth" if self.oauth_on() => return self.oauth_sessions(r),
            _ => {}
        }
        if path.starts_with("/api/cortex/") && path.ends_with("/settings") {
            return self.cortex_settings_get(r, path);
        }
        if let Some(out) = self.panel_get(r, path) {
            return out;
        }
        match path {
            "/login" => {
                let q = parse_qs(r.query());
                let next = first(&q, "next");
                let back = login_next(&next);
                if self.cfg.key.is_some() {
                    Resp::html(200, login_page(&back, ""))
                } else {
                    Resp::redirect(if back.is_empty() { "/" } else { &back })
                }
            }
            "/invite" => {
                let token = first(&parse_qs(r.query()), "t");
                let inv = self
                    .cfg
                    .key
                    .as_ref()
                    .and_then(|_| self.users.pending(&token));
                match inv {
                    None => Resp::html(404, invite_page(&token, None)),
                    Some(i) => Resp::html(200, invite_page(&token, Some(&i))),
                }
            }
            "/api/me" => match self.account(r) {
                None => Resp::text(403, "sign in with your own account first"),
                Some(w) => Resp::json(
                    200,
                    &json!({"name": w.name, "passkeys": self.users.passkeys_of(&w.id),
                        "sessions": self.users.sessions_of(&w.id, &r.cookie_token())}),
                ),
            },
            "/api/users" => {
                if !self.is_owner(r) {
                    return Resp::text(403, "a hub admin only");
                }
                Resp::json(
                    200,
                    &json!({"users": self.users.list_users(), "invites": self.users.list_invites(),
                        "vaults": self.vaults().keys().collect::<Vec<_>>(), "roles": users::ROLES,
                        "base": self.people_base(r)}),
                )
            }
            "/api/forum" | "/api/forum/thread" => self.forum_route(r, path, b""),
            "/api/approvals" => {
                let mine: Vec<String> = self
                    .vaults()
                    .into_keys()
                    .filter(|n| self.may(r, "manage", n))
                    .collect();
                match &self.approvals {
                    Some(store) if !mine.is_empty() => {
                        let names: Vec<&str> = mine.iter().map(String::as_str).collect();
                        let items: Vec<Value> = store
                            .listing(&names)
                            .iter()
                            .map(|q| q.to_value(false))
                            .collect();
                        Resp::json_utf8(200, &json!({"items": items}))
                    }
                    _ => Resp::json(200, &json!({"items": []})),
                }
            }
            _ => Resp::text(404, "not found"),
        }
    }

    /// The signed-in person with an account of their own (not the owner of this machine, not the access key).
    fn account(&self, r: &Req) -> Option<Principal> {
        self.who(r).filter(|w| w.id != "owner" && w.id != KEY_ID)
    }

    fn post(&self, r: &Req) -> Resp {
        let path = r.path();
        if path != "/login" && path != "/invite" && !self.same_origin(r) {
            return Resp::text(403, "cross-site request refused");
        }
        if self.oauth_on() {
            if let Some(out) = self.oauth_post_owner(r) {
                return out;
            }
        }
        match path {
            "/login" => return self.login_post(r),
            "/login/passkey" | "/login/passkey/options" => return self.passkey_login(r, path),
            "/invite" => return self.invite_post(r),
            "/logout" => {
                self.users.end_session(&r.cookie_token());
                return Resp::redirect(if self.cfg.key.is_some() {
                    "/login"
                } else {
                    "/"
                })
                .with(
                    "Set-Cookie",
                    "cortex_hub=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0",
                );
            }
            _ => {}
        }
        if path.starts_with("/api/users") || path.starts_with("/api/me/") {
            if !r.csrf_ok(self) {
                return Resp::text(403, "stale page: reload it");
            }
            return self.people_post(r, path);
        }
        if path == "/api/review/apply" {
            return self.review_apply(r);
        }
        if path.starts_with("/api/forum/") {
            return self.forum_route(r, path, r.body);
        }
        if path == "/api/approvals/decide" || path == "/api/approvals/decide-batch" {
            if !r.csrf_ok(self) {
                return Resp::text(403, "stale page: reload it");
            }
            return if path.ends_with("-batch") {
                self.approvals_decide_batch(r)
            } else {
                self.approvals_decide(r)
            };
        }
        if path.starts_with("/api/bridges/") {
            return self.bridges_post(r, path);
        }
        if path.starts_with("/api/cortex/") {
            return self.cortex_post(r, path);
        }
        if path == "/api/connect" {
            return self.connect_post(r);
        }
        Resp::text(404, "not found")
    }

    // -- sign-in
    fn login_post(&self, r: &Req) -> Resp {
        let raw = String::from_utf8_lossy(r.body).into_owned();
        let form = parse_qs_blank_dropped(&raw);
        let get = |k: &str| first(&form, k);
        let back = login_next(&get("next"));
        let peer = self.peer(r);
        let wait = self.login_limiter.wait(&peer);
        if wait > 0 {
            let page = login_page(&back, &get("user")).replace(
                "<!--err-->",
                &format!(
                    "<p class=err>Too many tries: wait {} minutes.</p>",
                    wait.div_ceil(60)
                ),
            );
            return Resp::html(429, page).with("Retry-After", wait.to_string());
        }
        let name = get("user").trim().to_string();
        let secret = {
            let p = get("password");
            if p.is_empty() {
                get("key")
            } else {
                p
            }
        };
        let who = match (&self.cfg.key, name.is_empty()) {
            (Some(key), true) => bool::from(secret.trim().as_bytes().ct_eq(key.as_bytes()))
                .then(|| self.key_admin())
                .flatten(),
            (Some(_), false) => self.users.authenticate(&name, &secret),
            (None, _) => None,
        };
        if let Some(who) = who {
            return self.set_session(r, &who, &back);
        }
        if self.login_limiter.fail(&peer) {
            self.alert(
                "login_block",
                None,
                &format!("{peer} failed to sign in {FAIL_LIMIT} times"),
            );
        }
        std::thread::sleep(self.cfg.fail_delay);
        let msg = if name.is_empty() {
            "Wrong key."
        } else {
            "Wrong name or password."
        };
        Resp::html(
            401,
            login_page(&back, &name).replace("<!--err-->", &format!("<p class=err>{msg}</p>")),
        )
    }

    fn invite_post(&self, r: &Req) -> Resp {
        let raw = String::from_utf8_lossy(r.body).into_owned();
        let form = parse_qs_blank_dropped(&raw);
        let get = |k: &str| first(&form, k);
        let token = get("t");
        let inv = self
            .cfg
            .key
            .as_ref()
            .and_then(|_| self.users.pending(&token));
        if inv.is_none() {
            return Resp::html(404, invite_page(&token, None));
        }
        let err = if get("password") != get("password2") {
            "the two passwords differ".to_string()
        } else {
            match self.users.accept(&token, &get("name"), &get("password")) {
                Ok(who) => return self.set_session(r, &who, ""),
                Err(e) => e.0,
            }
        };
        let page = invite_page(&token, self.users.pending(&token).as_ref())
            .replace("<!--err-->", &format!("<p class=err>{}.</p>", esc(&err)));
        Resp::html(400, page)
    }

    // -- passkeys
    fn new_challenge(&self, purpose: &str, uid: Option<&str>) -> Result<String, String> {
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw).expect("the operating system has a random source");
        let c = b64u(&raw);
        let t = now();
        let mut g = self.challenges.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|_, v| v.expires >= t);
        if g.len() > 2000 {
            return Err("too many passkey requests at once: try again in a minute".into());
        }
        g.insert(
            c.clone(),
            Challenge {
                purpose: purpose.into(),
                uid: uid.map(String::from),
                expires: t + 300.0,
            },
        );
        Ok(c)
    }

    /// The challenge this credential answers, used up: it was issued here, for this purpose and person, in time.
    fn take_challenge(
        &self,
        cred: &Value,
        purpose: &str,
        uid: Option<&str>,
    ) -> Result<String, WebAuthnError> {
        let unreadable = || WebAuthnError("unreadable client data".into());
        let raw = unb64u(cred.get("response").and_then(|r| r.get("clientDataJSON")))
            .map_err(|_| unreadable())?;
        let cd: Value = serde_json::from_slice(&raw).map_err(|_| unreadable())?;
        let c = match cd.get("challenge") {
            None => return Err(unreadable()),
            Some(v) => py_str(Some(v)),
        };
        let ch = self
            .challenges
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&c);
        match ch {
            Some(ch)
                if ch.expires >= now() && ch.purpose == purpose && ch.uid.as_deref() == uid =>
            {
                Ok(c)
            }
            _ => Err(WebAuthnError("this request expired: try again".into())),
        }
    }

    /// POST /login/passkey/options (a challenge for any passkey of this site) and /login/passkey (the answer).
    fn passkey_login(&self, r: &Req, path: &str) -> Resp {
        let peer = self.peer(r);
        if self.cfg.key.is_none() {
            return Resp::text(404, "not found");
        }
        if path == "/login/passkey/options" {
            let wait = self.challenge_limiter.wait(&peer);
            if wait > 0 {
                return Resp::json(429, &json!({"error": "too many tries: wait a minute"}))
                    .with("Retry-After", wait.to_string());
            }
            self.challenge_limiter.fail(&peer);
            return match self.new_challenge("login", None) {
                Err(e) => Resp::json(503, &json!({"error": e})),
                Ok(ch) => Resp::json(
                    200,
                    &json!({"challenge": ch, "rpId": self.rp(r).0, "timeout": 120000,
                        "userVerification": "required", "allowCredentials": []}),
                ),
            };
        }
        let wait = self.login_limiter.wait(&peer);
        if wait > 0 {
            return Resp::json(
                429,
                &json!({"error": format!("too many tries: wait {} minutes", wait.div_ceil(60))}),
            )
            .with("Retry-After", wait.to_string());
        }
        let body = json_object(r.body);
        let outcome = (|| -> Result<Principal, String> {
            let body = body.as_ref().map_err(|e| e.clone())?;
            let cred = body
                .get("credential")
                .filter(|c| c.is_object())
                .ok_or("a credential")?;
            let ch = self.take_challenge(cred, "login", None).map_err(|e| e.0)?;
            let id = text_of(cred.as_object().expect("an object"), "id");
            let Some((uid, stored)) = self.users.find_passkey(&id) else {
                return Err(
                    "this passkey is not registered here (it may have been removed)".into(),
                );
            };
            let handle = cred.get("response").and_then(|x| x.get("userHandle"));
            if truthy(handle) && unb64u(handle).map_err(|e| e.0)? != uid.as_bytes() {
                return Err("the passkey names another account".into());
            }
            let (rp_id, origin) = self.rp(r);
            let count =
                webauthn::verify_assertion(cred, &stored, &ch, &origin, &rp_id).map_err(|e| e.0)?;
            self.users
                .used_passkey(&uid, stored["id"].as_str().unwrap_or(""), count)
                .map_err(|e| e.0)
        })();
        match outcome {
            Err(e) => {
                if self.login_limiter.fail(&peer) {
                    self.alert(
                        "login_block",
                        None,
                        &format!("{peer} failed to sign in {FAIL_LIMIT} times"),
                    );
                }
                if e.contains("cloned") {
                    self.alert("passkey_counter", None, &format!("{peer}: {e}"));
                }
                Resp::json(401, &json!({"error": e}))
            }
            Ok(who) => {
                let next = body
                    .as_ref()
                    .map(|b| text_of(b, "next"))
                    .unwrap_or_default();
                let back = login_next(&next);
                Resp::json(
                    200,
                    &json!({"go": if back.is_empty() { "/".to_string() } else { back }}),
                )
                .with("Set-Cookie", self.session_cookie(r, &who))
            }
        }
    }

    /// A person's own account: /api/me/password, /api/me/passkeys/options, /api/me/passkeys,
    /// /api/me/passkeys/<id>/delete, /api/me/sessions/<id>/end. Err(None) is a route that is none of these.
    fn me_post(
        &self,
        r: &Req,
        w: &Principal,
        path: &str,
        body: &Map<String, Value>,
    ) -> Result<Value, Option<String>> {
        let uid = &w.id;
        let bad = |e: String| Some(e);
        if path == "/api/me/password" {
            let keep = r.cookie_token();
            self.users
                .change_password(
                    uid,
                    &text_of(body, "current"),
                    &text_of(body, "new"),
                    Some(&keep),
                )
                .map_err(|e| bad(e.0))?;
            return Ok(json!({"message": "password changed: your other sessions were signed out"}));
        }
        if path == "/api/me/passkeys/options" {
            let (rp_id, _) = self.rp(r);
            let ch = self.new_challenge("register", Some(uid)).map_err(bad)?;
            return Ok(json!({"challenge": ch,
                "rp": {"id": rp_id, "name": "Cortex hub"},
                "user": {"id": b64u(uid.as_bytes()), "name": w.name, "displayName": w.name},
                "pubKeyCredParams": webauthn::ALGS.iter().map(|a| json!({"type": "public-key", "alg": a})).collect::<Vec<_>>(),
                "excludeCredentials": self.users.credential_ids(uid).iter().map(|c| json!({"type": "public-key", "id": c})).collect::<Vec<_>>(),
                "authenticatorSelection": {"residentKey": "required", "requireResidentKey": true, "userVerification": "required"},
                "attestation": "none", "timeout": 120000}));
        }
        if path == "/api/me/passkeys" {
            let cred = body.get("credential").cloned().unwrap_or(Value::Null);
            let ch = self
                .take_challenge(&cred, "register", Some(uid))
                .map_err(|e| bad(e.0))?;
            let (rp_id, origin) = self.rp(r);
            let new =
                webauthn::verify_registration(&cred, &ch, &origin, &rp_id).map_err(|e| bad(e.0))?;
            self.users
                .add_passkey(uid, &new.to_value(), &text_of(body, "name"))
                .map_err(|e| bad(e.0))?;
            return Ok(json!({"message": "passkey added: next time, sign in with it"}));
        }
        let parts: Vec<&str> = path.split('/').collect();
        if parts.len() == 6 && parts[3] == "passkeys" && parts[5] == "delete" {
            self.users
                .remove_passkey(uid, parts[4])
                .map_err(|e| bad(e.0))?;
            return Ok(json!({"message": "passkey removed"}));
        }
        if parts.len() == 6 && parts[3] == "sessions" && parts[5] == "end" {
            self.users
                .end_session_id(uid, parts[4])
                .map_err(|e| bad(e.0))?;
            return Ok(json!({"message": "that device was signed out"}));
        }
        Err(None)
    }

    /// POST /api/me/... (anyone signed in with an account) and the hub admin's /api/users/...: invite,
    /// <id>/access, <id>/signout, <id>/delete, <id>/reset, invites/<id>/cancel.
    fn people_post(&self, r: &Req, path: &str) -> Resp {
        let bad = |e: String| Resp::json(400, &json!({"error": e}));
        let body = match json_object(r.body) {
            Ok(b) => b,
            Err(e) => return bad(e),
        };
        let w = self.who(r);
        if path.starts_with("/api/me/") {
            let Some(w) = w.filter(|w| w.id != "owner" && w.id != KEY_ID) else {
                return Resp::text(403, "sign in with your own account first");
            };
            return match self.me_post(r, &w, path, &body) {
                Ok(out) => Resp::json(200, &out),
                Err(None) => Resp::text(404, "not found"),
                Err(Some(e)) => bad(e),
            };
        }
        if !self.is_owner(r) {
            return Resp::text(403, "a hub admin only");
        }
        let base = self.people_base(r);
        let by = w
            .as_ref()
            .map(|w| w.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| self.cfg.owner.clone());
        let names: BTreeSet<String> = self.vaults().into_keys().collect();
        let roles_of = |body: &Map<String, Value>| -> Result<Map<String, Value>, String> {
            let given = match body.get("roles") {
                Some(v) if truthy(Some(v)) => v.clone(),
                _ => json!({}),
            };
            users::clean_roles(&given, Some(&names)).map_err(|e| e.0)
        };
        let no_lan = "people sign in on the LAN listener, and this hub has none";
        let parts: Vec<&str> = path.split('/').collect();
        let out = (|| -> Result<Result<Value, Resp>, String> {
            if path == "/api/users/invite" {
                let Some(base) = &base else {
                    return Err(no_lan.into());
                };
                let token = self
                    .users
                    .invite(
                        &text_of(&body, "name"),
                        truthy(body.get("admin")),
                        roles_of(&body)?,
                        &by,
                        None,
                    )
                    .map_err(|e| e.0)?;
                return Ok(Ok(json!({"message": format!(
                    "invitation made: send the link, it works once within {} hours", users::INVITE_HOURS as i64),
                    "link": format!("{base}/invite?t={token}")})));
            }
            if parts.len() == 6 && parts[3] == "invites" && parts[5] == "cancel" {
                self.users.cancel_invite(parts[4]).map_err(|e| e.0)?;
                return Ok(Ok(json!({"message": "invitation cancelled"})));
            }
            if parts.len() == 5 {
                let (uid, action) = (parts[3], parts[4]);
                return Ok(match action {
                    "access" => {
                        self.users
                            .set_access(uid, truthy(body.get("admin")), roles_of(&body)?)
                            .map_err(|e| e.0)?;
                        Ok(json!({"message": "access saved"}))
                    }
                    "signout" => Ok(
                        json!({"message": format!("{} sessions ended", self.users.end_sessions_of(uid))}),
                    ),
                    "delete" => {
                        self.users.delete_user(uid).map_err(|e| e.0)?;
                        Ok(json!({"message": "account deleted"}))
                    }
                    "reset" => {
                        let Some(base) = &base else {
                            return Err(no_lan.into());
                        };
                        let token = self
                            .users
                            .invite("", false, Map::new(), &by, Some(uid))
                            .map_err(|e| e.0)?;
                        Ok(json!({"message": format!(
                            "a link to set a new password: it works once within {} hours", users::INVITE_HOURS as i64),
                            "link": format!("{base}/invite?t={token}")}))
                    }
                    _ => Err(Resp::json(
                        404,
                        &json!({"error": format!("no action {action}")}),
                    )),
                });
            }
            Ok(Err(Resp::text(404, "not found")))
        })();
        match out {
            Err(e) => bad(e),
            Ok(Err(resp)) => resp,
            Ok(Ok(v)) => Resp::json(200, &v),
        }
    }

    // -- OAuth: the agents' approval and the owner's sessions
    fn oauth_json(&self, code: u16, v: &Value) -> Resp {
        Resp::json_utf8(code, v).with("Pragma", "no-cache")
    }

    /// The vault a resource indicator names: `<this hub>/mcp/<vault>`, served on this listener, as a folder name.
    fn vault_for(&self, resource: &str) -> Option<String> {
        let mcp = self.mcp.as_ref()?;
        if resource.contains('#') {
            return None;
        }
        let (scheme, rest) = resource.split_once("://")?;
        if scheme != "http" && scheme != "https" {
            return None;
        }
        let (netloc, path) = rest.split_once('/').map_or((rest, ""), |(n, p)| (n, p));
        let host_of = |n: &str| -> String {
            let n = n.rsplit_once('@').map_or(n, |x| x.1);
            let h = match n.strip_prefix('[') {
                Some(b) => b.split(']').next().unwrap_or("").to_string(),
                None => n.split(':').next().unwrap_or("").to_string(),
            };
            h.to_lowercase()
        };
        let base = self.mcp_base();
        let mine = host_of(base.split_once("://").map_or("", |x| x.1));
        let host = host_of(netloc);
        let known =
            self.cfg.allowed.contains(&host) || self.cfg.lan_names.contains(&host) || host == mine;
        if !known {
            return None;
        }
        let path = path.split(['?', '#']).next().unwrap_or("");
        let parts: Vec<String> = path.trim_matches('/').split('/').map(unquote).collect();
        if parts.len() != 2 || parts[0] != "mcp" {
            return None;
        }
        let name = mcp.vault_name(&parts[1])?;
        self.mcp_allows(&name).then_some(name)
    }

    fn authorize_check(&self, q: &HashMap<String, String>) -> Result<(Value, String), Refusal> {
        let get = |k: &str| q.get(k).map(String::as_str);
        let (cid, ruri, state) = (
            get("client_id").unwrap_or(""),
            get("redirect_uri").unwrap_or(""),
            get("state"),
        );
        let client = self
            .oauth
            .as_ref()
            .and_then(|o| o.client(Some(cid)))
            .ok_or_else(|| {
                refusal(
                    None,
                    "invalid_client",
                    "unknown client_id: the agent registers first (POST /oauth/register)",
                    None,
                )
            })?;
        let registered: Vec<String> = client["redirect_uris"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|u| u.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        if !oauth::redirect_matches(&registered, ruri) {
            return Err(refusal(
                None,
                "invalid_request",
                "redirect_uri is not one this client registered",
                None,
            ));
        }
        if get("response_type") != Some("code") {
            return Err(refusal(
                Some(ruri),
                "unsupported_response_type",
                "response_type=code",
                state,
            ));
        }
        let challenge = get("code_challenge").unwrap_or("");
        let pkce = get("code_challenge_method") == Some("S256")
            && challenge.len() == 43
            && challenge
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !pkce {
            return Err(refusal(
                Some(ruri),
                "invalid_request",
                "PKCE is required: code_challenge with code_challenge_method=S256",
                state,
            ));
        }
        let Some(v) = self.vault_for(get("resource").unwrap_or("")) else {
            return Err(refusal(
                Some(ruri),
                "invalid_target",
                &format!(
                    "resource: one cortex's MCP URL, such as {}/mcp/<vault>",
                    self.mcp_base()
                ),
                state,
            ));
        };
        Ok((client, v))
    }

    /// An error goes back to the client only on a loopback redirect_uri, or once the owner acted (deny): an https
    /// redirect_uri anyone registered must not make the hub an open redirector.
    fn refuse(&self, f: Refusal, owner_acted: bool) -> Resp {
        match &f.redirect {
            Some(to) if owner_acted || oauth::loopback(to) => {
                let base = self.mcp_base();
                let mut params: Vec<(&str, &str)> = vec![
                    ("error", f.error),
                    ("error_description", &f.description),
                    ("iss", &base),
                ];
                if let Some(s) = &f.state {
                    params.push(("state", s));
                }
                Resp::redirect(&oauth::with_query(to, &params))
            }
            _ => Resp::text(
                400,
                &format!("Cannot connect this agent: {}.", f.description),
            ),
        }
    }

    fn owner_or_refuse(&self, r: &Req) -> Option<Resp> {
        if self.is_owner(r) {
            return None;
        }
        Some(
            if self.cfg.lan && self.cfg.key.is_some() && !self.signed_in(r) {
                Resp::redirect(&format!("/login?next={}", quote(r.target, "")))
            } else {
                Resp::text(403, "only the hub's owner approves agents")
            },
        )
    }

    fn authorize_page(&self, r: &Req) -> Resp {
        if let Some(out) = self.owner_or_refuse(r) {
            return out;
        }
        let q = last_values(r.query());
        let (client, v) = match self.authorize_check(&q) {
            Ok(x) => x,
            Err(f) => return self.refuse(f, false),
        };
        let mut fields = String::new();
        for k in AUTHORIZE_FIELDS {
            if let Some(val) = q.get(k) {
                fields.push_str(&format!(
                    r#"<input type="hidden" name="{k}" value="{}">"#,
                    esc(val)
                ));
            }
        }
        fields.push_str(&format!(
            r#"<input type="hidden" name="csrf" value="{}">"#,
            esc(&self.csrf)
        ));
        let ruri = &q["redirect_uri"];
        let (scheme, rest) = ruri.split_once("://").unwrap_or(("", ruri));
        let netloc = rest.split(['/', '?', '#']).next().unwrap_or("");
        Resp::html(
            200,
            approve_page(
                client["name"].as_str().unwrap_or(""),
                &v,
                &format!("{scheme}://{netloc}"),
                &fields,
            ),
        )
    }

    fn oauth_sessions(&self, r: &Req) -> Resp {
        if !self.is_owner(r) {
            return Resp::text(403, "the hub's owner only");
        }
        let Some(store) = &self.oauth else {
            return Resp::text(404, "not found");
        };
        let shown: BTreeSet<String> = self
            .mcp
            .as_ref()
            .map(|m| m.names())
            .unwrap_or_default()
            .into_iter()
            .filter(|n| self.mcp_allows(n))
            .collect();
        let sessions: Vec<Value> = store
            .sessions()
            .into_iter()
            .filter(|s| s["vault"].as_str().is_some_and(|v| shown.contains(v)))
            .collect();
        self.oauth_json(200, &json!({"sessions": sessions}))
    }

    /// The owner's POSTs (same origin already checked): the approval and a revoke. None when not one of them.
    fn oauth_post_owner(&self, r: &Req) -> Option<Resp> {
        let path = r.path();
        let revoke_id = path
            .strip_prefix("/api/oauth/")
            .and_then(|p| p.strip_suffix("/revoke"))
            .filter(|id| {
                (1..=64).contains(&id.len())
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            });
        if path != "/oauth/authorize" && revoke_id.is_none() {
            return None;
        }
        let form = if path == "/oauth/authorize" {
            last_values(&String::from_utf8_lossy(r.body))
        } else {
            HashMap::new()
        };
        if let Some(out) = self.owner_or_refuse(r) {
            return Some(out);
        }
        let given = form
            .get("csrf")
            .filter(|c| !c.is_empty())
            .map(String::as_str)
            .or(r.header("X-Cortex-Csrf"))
            .unwrap_or("");
        if !bool::from(given.as_bytes().ct_eq(self.csrf.as_bytes())) {
            return Some(Resp::text(403, "stale page: reload it"));
        }
        let store = self.oauth.as_ref()?;
        if let Some(id) = revoke_id {
            return Some(if store.revoke(id) {
                self.oauth_json(
                    200,
                    &json!({"message": "revoked: the agent must be approved again"}),
                )
            } else {
                self.oauth_json(404, &json!({"error": "no such session"}))
            });
        }
        let (_, vault) = match self.authorize_check(&form) {
            Ok(x) => x,
            Err(f) => return Some(self.refuse(f, false)),
        };
        let (ruri, state) = (form["redirect_uri"].clone(), form.get("state").cloned());
        if form.get("decision").map(String::as_str) != Some("approve") {
            return Some(self.refuse(
                refusal(
                    Some(&ruri),
                    "access_denied",
                    "the hub's owner denied this agent",
                    state.as_deref(),
                ),
                true,
            ));
        }
        let code = store.new_code(
            &form["client_id"],
            &ruri,
            &form["code_challenge"],
            &vault,
            &form["resource"],
        );
        let base = self.mcp_base();
        let mut params: Vec<(&str, &str)> = vec![("code", &code), ("iss", &base)];
        if let Some(s) = &state {
            params.push(("state", s));
        }
        Some(Resp::redirect(&oauth::with_query(&ruri, &params)))
    }

    // -- approvals
    fn signer(&self, r: &Req) -> String {
        self.who(r)
            .map(|w| w.name)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| self.cfg.owner.clone())
    }

    /// POST /api/approvals/decide {id, decision: approve|deny}: only a hub admin or the cortex's admins (manage).
    fn approvals_decide(&self, r: &Req) -> Resp {
        let bad = |e: String| Resp::json(400, &json!({"error": e}));
        let req = match json_object(r.body) {
            Ok(o) => o,
            Err(e) => return bad(e),
        };
        let Some(id) = req.get("id").and_then(Value::as_str) else {
            return bad("name a request and a decision".into());
        };
        let item = self.approvals.as_ref().and_then(|s| s.get(id));
        let Some(item) = item else {
            return Resp::text(404, "no such request");
        };
        if !self.may(r, "manage", &item.vault) {
            return Resp::text(403, "only the cortex's owner approves its writes");
        }
        let store = self.approvals.as_ref().expect("an item came from it");
        match store.decide(id, &text_of(&req, "decision"), &self.signer(r)) {
            Ok(done) => Resp::json_utf8(200, &done.to_value(false)),
            Err(approvals::ApprovalError::Key(_)) => Resp::text(404, "no such request"),
            Err(e) => bad(e.to_string()),
        }
    }

    /// POST /api/approvals/decide-batch {decisions:[{id, decision}]}: each applied on its own, with the permission
    /// /decide asks (hub admin or the cortex's managers); a request the caller may not decide is reported, not applied.
    fn approvals_decide_batch(&self, r: &Req) -> Resp {
        let bad = |e: String| Resp::json(400, &json!({"error": e}));
        let req = match json_object(r.body) {
            Ok(o) => o,
            Err(e) => return bad(e),
        };
        let ds = match req.get("decisions") {
            Some(Value::Array(a)) if !a.is_empty() => a.clone(),
            _ => return bad("send decisions: a list of {id, decision}".into()),
        };
        if ds.len() > approvals::MAX_BATCH {
            return bad(format!(
                "at most {} decisions per call",
                approvals::MAX_BATCH
            ));
        }
        let signer = self.signer(r);
        let results: Vec<Value> = match &self.approvals {
            Some(store) => store.decide_many(
                &ds,
                &signer,
                Some(&|vault: &str| self.may(r, "manage", vault)),
            ),
            None => ds
                .iter()
                .map(|d| {
                    json!({"id": d.get("id").cloned().unwrap_or(Value::Null), "result": "error",
                        "detail": "this hub serves no approvals"})
                })
                .collect(),
        };
        let mut counts = Map::new();
        for x in &results {
            let k = x["result"].as_str().unwrap_or("").to_string();
            let n = counts.get(&k).and_then(Value::as_i64).unwrap_or(0) + 1;
            counts.insert(k, json!(n));
        }
        Resp::json_utf8(200, &json!({"results": results, "counts": counts}))
    }

    // -- the forum
    /// /api/forum*: the owner's own view of the forum. Reading and writing are the hub admin's alone, writing also needs
    /// the page's CSRF token; the owner signs "owner", whatever the page sends.
    fn forum_route(&self, r: &Req, path: &str, raw: &[u8]) -> Resp {
        let out = |code: u16, v: &Value| Resp::json_utf8(code, v);
        if !self.is_owner(r) {
            return Resp::text(403, "the hub's owner only");
        }
        let Some(store) = &self.forum else {
            return out(
                404,
                &json!({"error": "this hub serves no MCP, so it has no forum"}),
            );
        };
        if r.method != "POST" {
            let q = parse_qs_blank_dropped(r.query());
            return match path {
                "/api/forum" => out(
                    200,
                    &json!({"threads": store.listing(Some(&first(&q, "category"))),
                        "categories": forum::CATEGORIES}),
                ),
                "/api/forum/thread" => match store.get(&first(&q, "id"), None) {
                    Some(th) => out(200, &serde_json::to_value(th).unwrap_or(Value::Null)),
                    None => out(404, &json!({"error": "no such thread"})),
                },
                _ => out(404, &json!({"error": "no such route"})),
            };
        }
        if !r.csrf_ok(self) {
            return Resp::text(403, "stale page: reload it");
        }
        let req = match json_object(raw) {
            Ok(o) => o,
            Err(e) => return out(400, &json!({"error": e})),
        };
        let tid = py_str(req.get("id"));
        let to_json = |t: forum::Thread| serde_json::to_value(t).unwrap_or(Value::Null);
        let result: Result<Value, forum::ForumError> = match path {
            "/api/forum/post" => {
                let category = if truthy(req.get("category")) {
                    Value::String(py_str(req.get("category")))
                } else {
                    Value::String("general".into())
                };
                let null = Value::Null;
                store
                    .create(
                        forum::OWNER,
                        &category,
                        req.get("title").unwrap_or(&null),
                        req.get("text").unwrap_or(&null),
                        "",
                        &forum::Opening::default(),
                    )
                    .map(|t| t.map_or(Value::Null, to_json))
            }
            "/api/forum/reply" => store
                .reply(
                    &tid,
                    forum::OWNER,
                    req.get("text").unwrap_or(&Value::Null),
                    false,
                    None,
                )
                .map(to_json),
            "/api/forum/close" => store
                .close(
                    &tid,
                    forum::OWNER,
                    req.get("closed").is_none_or(|c| truthy(Some(c))),
                )
                .map(to_json),
            "/api/forum/delete" => {
                let post = req.get("post").and_then(Value::as_i64);
                store
                    .delete(&tid, forum::OWNER, post)
                    .map(|_| json!({"deleted": req.get("id").cloned().unwrap_or(Value::Null)}))
            }
            _ => return out(404, &json!({"error": "no such route"})),
        };
        match result {
            Ok(v) => out(200, &v),
            Err(forum::ForumError::NotFound(_)) => {
                out(404, &json!({"error": "no such thread or post"}))
            }
            Err(e) => out(400, &json!({"error": e.to_string()})),
        }
    }
}

/// The first value of a key (`(form.get(k) or [""])[0]`).
fn first(q: &[(String, Vec<String>)], k: &str) -> String {
    q.iter()
        .find(|(ek, _)| ek == k)
        .and_then(|(_, v)| v.first().cloned())
        .unwrap_or_default()
}

/// `parse_qs(qs)`: a key whose value is blank is not there.
fn parse_qs_blank_dropped(qs: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for (k, v) in parse_qsl(qs) {
        if v.is_empty() {
            continue;
        }
        match out.iter_mut().find(|(ek, _)| *ek == k) {
            Some(slot) => slot.1.push(v),
            None => out.push((k, vec![v])),
        }
    }
    out
}

/// `{k: v[-1] for k, v in parse_qs(qs, keep_blank_values=True).items()}`.
fn last_values(qs: &str) -> HashMap<String, String> {
    parse_qs(qs)
        .into_iter()
        .filter_map(|(k, v)| v.last().cloned().map(|l| (k, l)))
        .collect()
}
