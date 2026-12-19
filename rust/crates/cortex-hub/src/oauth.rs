//! Agent sessions for the hub's MCP service: an OAuth 2.1 authorization server, as the MCP authorization spec defines
//! it. Port of the store, PKCE, redirect-URI checks, limiters and metadata of scripts/hub_oauth.py, with its file
//! (`oauth.json`: `{clients, codes, families}`, `json.dump(..., indent=1)`) and its rules:
//!
//! A session (a "family") is one client's grant on one vault. Its access token expires after 60 minutes without use and
//! 24 hours after it was issued in any case; each refresh returns a new pair and the presented refresh token stops
//! working. The previous refresh token presented again within 30 s gets the same pair back (a client retrying a lost
//! answer); later, or an older one, means it leaked: the whole session is revoked and an alert raised. Tokens are kept
//! only as SHA-256 hashes, never logged.
use crate::pyjson::dumps_ascii;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// An access token unused this long is dead.
pub const ACCESS_IDLE: f64 = 3600.0;
/// And any access token this old.
pub const ACCESS_CAP: f64 = 86400.0;
/// An authorization code, single use.
pub const CODE_LIFE: f64 = 60.0;
/// The just-rotated refresh token may be retried this long and gets the same pair.
pub const REFRESH_GRACE: f64 = 30.0;
/// A session not refreshed for this long ends.
pub const REFRESH_LIFE: f64 = 30.0 * 86400.0;
/// A revoked session stays listed (and its tokens recognised) this long.
pub const REVOKED_KEEP: f64 = 7.0 * 86400.0;
/// A client registered but never approved is forgotten after 10 minutes.
pub const CLIENT_UNUSED: f64 = 600.0;
/// When full, the oldest never-approved client makes room.
pub const MAX_CLIENTS: usize = 500;
/// The last-use stamps of accepted calls reach the disk at most this often.
pub const SAVE_EVERY: f64 = 60.0;
/// 5 unknown bearers in 10 minutes: 429 for 15 minutes.
pub const FAIL_LIMIT: usize = 5;
pub const FAIL_WINDOW: f64 = 600.0;
pub const BLOCK_FOR: f64 = 900.0;
/// 10 registrations in 10 minutes from one address: 429 for 10.
pub const REG_LIMIT: usize = 10;
pub const REG_WINDOW: f64 = 600.0;
pub const REG_BLOCK: f64 = 600.0;
/// At most one bad_bearer_block alert per address in this many seconds.
pub const ALERT_EVERY: f64 = 60.0;
/// Addresses a limiter keeps at most.
pub const MAX_TRACKED: usize = 10000;
pub const WELL_KNOWN_PR: &str = "/.well-known/oauth-protected-resource";
pub const WELL_KNOWN_AS: &str = "/.well-known/oauth-authorization-server";
const LOOPBACK: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

/// `hashlib.sha256(token).hexdigest()`.
pub fn sha(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn b64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// `secrets.token_urlsafe(n)`.
pub fn token_urlsafe(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("the operating system has a random source");
    b64url(&b)
}

/// `datetime.fromtimestamp(t, timezone.utc).isoformat(timespec="seconds")`, or None for a falsy stamp.
pub fn stamp(t: Option<f64>) -> Option<String> {
    let t = t.filter(|t| *t != 0.0)?;
    let secs = t.floor() as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    Some(format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}+00:00",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    ))
}

// ---- urlsplit, as Python's urllib reads a URI
struct Split {
    scheme: String,
    netloc: String,
    path: String,
    query: String,
    fragment: String,
}

fn urlsplit(url: &str) -> Result<Split, String> {
    let mut rest = url.to_string();
    let mut scheme = String::new();
    if let Some(i) = rest.find(':').filter(|i| *i > 0) {
        let head = &rest[..i];
        if head.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && head
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        {
            scheme = head.to_lowercase();
            rest = rest[i + 1..].to_string();
        }
    }
    let mut netloc = String::new();
    if rest.starts_with("//") {
        let end = rest[2..]
            .find(['/', '?', '#'])
            .map_or(rest.len(), |i| i + 2);
        netloc = rest[2..end].to_string();
        rest = rest[end..].to_string();
        if (netloc.contains('[') && !netloc.contains(']'))
            || (netloc.contains(']') && !netloc.contains('['))
        {
            return Err("Invalid IPv6 URL".into());
        }
        if let Some((_, after)) = netloc.split_once('[') {
            let host = after.split_once(']').map_or(after, |(h, _)| h);
            // an IPv6 address, with a scope id (`fe80::1%eth0`) as Python's ipaddress takes it
            let (addr, scope) = host
                .split_once('%')
                .map_or((host, None), |(a, z)| (a, Some(z)));
            if addr.parse::<Ipv6Addr>().is_err()
                || scope.is_some_and(|z| z.is_empty() || z.contains(['%', '/']))
            {
                return Err("Invalid IPv6 URL".into());
            }
        }
    }
    let mut fragment = String::new();
    if let Some((a, b)) = rest.clone().split_once('#') {
        rest = a.to_string();
        fragment = b.to_string();
    }
    let mut query = String::new();
    if let Some((a, b)) = rest.clone().split_once('?') {
        rest = a.to_string();
        query = b.to_string();
    }
    Ok(Split {
        scheme,
        netloc,
        path: rest,
        query,
        fragment,
    })
}

const USES_NETLOC: [&str; 25] = [
    "", "ftp", "http", "gopher", "nntp", "telnet", "imap", "wais", "file", "mms", "https", "shttp",
    "snews", "prospero", "rtsp", "rtspu", "rsync", "svn", "svn+ssh", "sftp", "nfs", "git",
    "git+ssh", "ws", "wss",
];

impl Split {
    fn unsplit(&self) -> String {
        let mut url = self.path.clone();
        if !self.netloc.is_empty()
            || (!self.scheme.is_empty()
                && USES_NETLOC.contains(&self.scheme.as_str())
                && !url.starts_with("//"))
        {
            if !url.is_empty() && !url.starts_with('/') {
                url = format!("/{url}");
            }
            url = format!("//{}{}", self.netloc, url);
        }
        if !self.scheme.is_empty() {
            url = format!("{}:{url}", self.scheme);
        }
        if !self.query.is_empty() {
            url = format!("{url}?{}", self.query);
        }
        if !self.fragment.is_empty() {
            url = format!("{url}#{}", self.fragment);
        }
        url
    }

    fn hostinfo(&self) -> (Option<String>, Option<String>) {
        let hostinfo = self
            .netloc
            .rsplit_once('@')
            .map_or(self.netloc.as_str(), |x| x.1);
        let (host, port) = match hostinfo.split_once('[') {
            Some((_, br)) => {
                let (h, after) = br.split_once(']').unwrap_or((br, ""));
                (h, after.split_once(':').map_or("", |x| x.1))
            }
            None => hostinfo.split_once(':').unwrap_or((hostinfo, "")),
        };
        (
            Some(host.to_lowercase()).filter(|h| !h.is_empty()),
            Some(port.to_string()).filter(|p| !p.is_empty()),
        )
    }

    /// `.port` raises ValueError on a port that is not 0..65535.
    fn port_ok(&self) -> bool {
        match self.hostinfo().1 {
            None => true,
            Some(p) => {
                p.chars().all(|c| c.is_ascii_digit()) && p.parse::<u32>().is_ok_and(|n| n <= 65535)
            }
        }
    }

    fn hostname(&self) -> Option<String> {
        self.hostinfo().0
    }
}

/// Printable ASCII only and written the way urlsplit reads it back, so what was checked is what is sent.
pub fn clean_uri(uri: &str) -> bool {
    if uri.is_empty()
        || uri.chars().count() > 2000
        || !uri.chars().all(|c| ('\x21'..='\x7e').contains(&c))
    {
        return false;
    }
    match urlsplit(uri) {
        Ok(s) => s.port_ok() && s.unsplit() == uri,
        Err(_) => false,
    }
}

pub fn loopback(uri: &str) -> bool {
    urlsplit(uri).is_ok_and(|s| {
        s.scheme == "http" && s.hostname().is_some_and(|h| LOOPBACK.contains(&h.as_str()))
    })
}

/// A redirect URI a public client may register: http on a loopback address, or https; no fragment.
pub fn redirect_ok(uri: &str) -> bool {
    if !clean_uri(uri) || uri.contains('#') {
        return false;
    }
    let Ok(s) = urlsplit(uri) else { return false };
    s.hostname().is_some() && (s.scheme == "https" || loopback(uri))
}

/// Exactly one of the registered URIs; on a loopback address any port (OAuth 2.1: the client picks it per run).
pub fn redirect_matches(registered: &[String], given: &str) -> bool {
    if !clean_uri(given) || given.contains('#') {
        return false;
    }
    if registered.iter().any(|r| r == given) {
        return true;
    }
    if !loopback(given) {
        return false;
    }
    let Ok(g) = urlsplit(given) else { return false };
    registered.iter().any(|r| {
        urlsplit(r).is_ok_and(|s| {
            s.scheme == "http"
                && s.hostname() == g.hostname()
                && s.path == g.path
                && s.query == g.query
        })
    })
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// The S256 challenge of a verifier: base64url(SHA-256(verifier)) without padding.
pub fn s256(verifier: &str) -> String {
    b64url(&Sha256::digest(verifier.as_bytes()))
}

/// A PKCE S256 verifier against its challenge.
pub fn pkce_ok(verifier: Option<&str>, challenge: &str) -> bool {
    let Some(v) = verifier else { return false };
    let n = v.chars().count();
    if !(43..=128).contains(&n)
        || !v
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._~-".contains(c))
    {
        return false;
    }
    let got = b64url(&Sha256::digest(v.as_bytes()));
    challenge.is_ascii() && ct_eq(got.as_bytes(), challenge.as_bytes())
}

fn quote_plus(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `uri + urlencode(params)`, with the `?` or `&` the uri needs.
pub fn with_query(uri: &str, params: &[(&str, &str)]) -> String {
    let has_query = urlsplit(uri).is_ok_and(|s| !s.query.is_empty());
    let sep = if has_query {
        "&"
    } else if uri.ends_with('?') {
        ""
    } else {
        "?"
    };
    let enc: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{}={}", quote_plus(k), quote_plus(v)))
        .collect();
    format!("{uri}{sep}{}", enc.join("&"))
}

/// RFC 8414: what an MCP client reads to find the endpoints.
pub fn metadata(base: &str) -> Value {
    json!({"issuer": base, "authorization_endpoint": format!("{base}/oauth/authorize"),
           "token_endpoint": format!("{base}/oauth/token"),
           "registration_endpoint": format!("{base}/oauth/register"), "response_types_supported": ["code"],
           "grant_types_supported": ["authorization_code", "refresh_token"],
           "code_challenge_methods_supported": ["S256"], "token_endpoint_auth_methods_supported": ["none"],
           "authorization_response_iss_parameter_supported": true})
}

// ---- client addresses, for the bad-bearer limit
fn parse_ip(s: &str) -> Option<IpAddr> {
    let s = s.trim();
    let ip = s.parse::<IpAddr>().ok().or_else(|| {
        if let Some(r) = s.strip_prefix('[') {
            let (h, tail) = r.split_once(']')?;
            let port_ok = tail.is_empty()
                || (tail.len() > 1
                    && tail.starts_with(':')
                    && tail[1..].chars().all(|c| c.is_ascii_digit()));
            if !port_ok {
                return None;
            }
            h.parse::<Ipv6Addr>().ok().map(IpAddr::V6)
        } else {
            let (h, p) = s.rsplit_once(':')?;
            if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            h.parse::<Ipv4Addr>().ok().map(IpAddr::V4)
        }
    })?;
    Some(match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    })
}

/// What a limiter counts: the address, an IPv6 one by its /64 (one host owns the whole block).
pub fn limit_key(addr: &str) -> String {
    match parse_ip(addr) {
        Some(IpAddr::V6(v6)) => {
            let mut o = v6.octets();
            o[8..].fill(0);
            format!("{}/64", Ipv6Addr::from(o))
        }
        Some(ip) => ip.to_string(),
        None => addr.to_string(),
    }
}

/// A network a trusted proxy may sit in: an address, or `address/bits`.
pub fn parse_proxy(item: &str) -> Option<(IpAddr, u8)> {
    let item = item.trim();
    let (a, bits) = match item.split_once('/') {
        Some((a, b)) => (a, Some(b.parse::<u8>().ok()?)),
        None => (item, None),
    };
    let ip = a.parse::<IpAddr>().ok()?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    let bits = bits.unwrap_or(max);
    (bits <= max).then_some((ip, bits))
}

fn in_net(ip: IpAddr, net: (IpAddr, u8)) -> bool {
    let (n, bits) = net;
    match (ip, n) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let mask = if bits == 0 {
                0
            } else {
                u32::MAX << (32 - bits)
            };
            u32::from(a) & mask == u32::from(b) & mask
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let mask = if bits == 0 {
                0
            } else {
                u128::MAX << (128 - bits)
            };
            u128::from(a) & mask == u128::from(b) & mask
        }
        _ => false,
    }
}

/// The socket peer, or the last X-Forwarded-For hop when the peer is a trusted proxy.
pub fn client_address(peer: &str, forwarded: &[String], trusted: &[(IpAddr, u8)]) -> String {
    let Some(ip) = parse_ip(peer) else {
        return peer.to_string();
    };
    if trusted.iter().any(|n| in_net(ip, *n)) {
        let hops: Vec<&str> = forwarded
            .iter()
            .flat_map(|x| x.split(','))
            .map(str::trim)
            .filter(|h| !h.is_empty())
            .collect();
        if let Some(last) = hops.last().and_then(|h| parse_ip(h)) {
            return last.to_string();
        }
    }
    ip.to_string()
}

type Clock = Box<dyn Fn() -> f64 + Send + Sync>;

fn system_clock() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

#[derive(Default)]
struct LimiterState {
    fails: Vec<(String, VecDeque<f64>)>,
    blocked: Vec<(String, f64)>,
    alerted: Vec<(String, f64)>,
}

/// Events per client address (an IPv6 one by its /64): `limit` of them within `window` seconds block it for `block`
/// seconds. By default the unknown bearers: FAIL_LIMIT in FAIL_WINDOW block for BLOCK_FOR.
pub struct Limiter {
    clock: Clock,
    limit: usize,
    window: f64,
    block: f64,
    st: Mutex<LimiterState>,
}

impl Limiter {
    pub fn new(limit: usize, window: f64, block: f64) -> Limiter {
        Limiter::with_clock(limit, window, block, Box::new(system_clock))
    }

    pub fn with_clock(limit: usize, window: f64, block: f64, clock: Clock) -> Limiter {
        Limiter {
            clock,
            limit,
            window,
            block,
            st: Mutex::new(LimiterState::default()),
        }
    }

    /// The unknown-bearer limiter.
    pub fn bearers() -> Limiter {
        Limiter::new(FAIL_LIMIT, FAIL_WINDOW, BLOCK_FOR)
    }

    /// The registration limiter.
    pub fn registrations() -> Limiter {
        Limiter::new(REG_LIMIT, REG_WINDOW, REG_BLOCK)
    }

    /// Seconds this address must still wait; 0 when it may go on.
    pub fn wait(&self, addr: &str) -> u64 {
        let key = limit_key(addr);
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        let Some(i) = st.blocked.iter().position(|(k, _)| *k == key) else {
            return 0;
        };
        let left = st.blocked[i].1 - (self.clock)();
        if left <= 0.0 {
            st.blocked.remove(i);
            return 0;
        }
        left as u64 + 1
    }

    fn prune(&self, st: &mut LimiterState, now: f64) {
        let w = self.window;
        st.fails
            .retain(|(_, q)| q.back().is_some_and(|l| now - l <= w));
        st.blocked.retain(|(_, until)| *until > now);
        st.alerted.retain(|(_, t)| now - t < ALERT_EVERY);
        while st.fails.len() > MAX_TRACKED {
            st.fails.remove(0);
        }
        while st.blocked.len() > MAX_TRACKED {
            st.blocked.remove(0);
        }
        while st.alerted.len() > MAX_TRACKED {
            st.alerted.remove(0);
        }
    }

    /// Counts one event; true when that blocks the address and no alert was raised for it in the last minute.
    pub fn fail(&self, addr: &str) -> bool {
        let key = limit_key(addr);
        let mut guard = self.st.lock().unwrap_or_else(|e| e.into_inner());
        let st = &mut *guard;
        let now = (self.clock)();
        if st.fails.len() + st.blocked.len() + st.alerted.len() > MAX_TRACKED {
            let mut taken = std::mem::take(st);
            self.prune(&mut taken, now);
            *st = taken;
        }
        let at = match st.fails.iter().position(|(k, _)| *k == key) {
            Some(i) => i,
            None => {
                st.fails.push((key.clone(), VecDeque::new()));
                st.fails.len() - 1
            }
        };
        let q = &mut st.fails[at].1;
        q.push_back(now);
        while q.front().is_some_and(|f| now - f > self.window) {
            q.pop_front();
        }
        if q.len() < self.limit {
            return false;
        }
        let until = now + self.block;
        match st.blocked.iter_mut().find(|(k, _)| *k == key) {
            Some(b) => b.1 = until,
            None => st.blocked.push((key.clone(), until)),
        }
        st.fails.retain(|(k, _)| *k != key);
        let last = st
            .alerted
            .iter()
            .find(|(k, _)| *k == key)
            .map_or(-ALERT_EVERY, |x| x.1);
        if now - last < ALERT_EVERY {
            return false;
        }
        match st.alerted.iter_mut().find(|(k, _)| *k == key) {
            Some(a) => a.1 = now,
            None => st.alerted.push((key, now)),
        }
        true
    }
}

/// Why a request was refused: `error`, `error_description` and the HTTP status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthError {
    pub error: String,
    pub description: String,
    pub status: u16,
}

impl OAuthError {
    pub fn new(error: &str, description: &str, status: u16) -> OAuthError {
        OAuthError {
            error: error.into(),
            description: description.into(),
            status,
        }
    }

    pub fn body(&self) -> Value {
        json!({"error": self.error, "error_description": self.description})
    }
}

type Alert = Box<dyn Fn(&str, Option<&str>, &str) + Send + Sync>;
type Tokens = Box<dyn Fn(usize) -> String + Send + Sync>;
/// resource indicator -> the vault's name it names, or None.
pub type VaultFor<'a> = &'a dyn Fn(&str) -> Option<String>;

struct Inner {
    db: Value,
    /// family -> (previous refresh hash, the pair, until)
    grace: BTreeMap<String, (String, Value, f64)>,
    saved_at: f64,
}

/// `oauth.json`: clients, codes and sessions, hashes only. Every change under one lock and written atomically; the pair
/// a refresh just issued stays in memory for the retry grace only. No path keeps everything in memory.
pub struct Store {
    path: Option<PathBuf>,
    inner: Mutex<Inner>,
    clock: Clock,
    tokens: Tokens,
    alert: Alert,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").field("path", &self.path).finish()
    }
}

fn fnum(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0)
}

fn fstr<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn num(x: f64) -> Value {
    serde_json::Number::from_f64(x).map_or(Value::Null, Value::Number)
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

impl Store {
    /// In memory, alerts unheard.
    pub fn memory() -> Store {
        Store::with(
            None,
            Box::new(system_clock),
            Box::new(token_urlsafe),
            Box::new(|_, _, _| {}),
        )
    }

    /// Kept in `path` (read now if it is there). `alert` hears of the abuse the store detects.
    pub fn open(path: impl Into<PathBuf>, alert: Alert) -> Store {
        Store::with(
            Some(path.into()),
            Box::new(system_clock),
            Box::new(token_urlsafe),
            alert,
        )
    }

    pub fn with(path: Option<PathBuf>, clock: Clock, tokens: Tokens, alert: Alert) -> Store {
        let mut db = json!({"clients": {}, "codes": {}, "families": {}});
        if let Some(Value::Object(d)) = path
            .as_ref()
            .filter(|p| p.is_file())
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        {
            for k in ["clients", "codes", "families"] {
                if let Some(v @ Value::Object(_)) = d.get(k) {
                    db[k] = v.clone();
                }
            }
        }
        Store {
            path,
            inner: Mutex::new(Inner {
                db,
                grace: BTreeMap::new(),
                saved_at: 0.0,
            }),
            clock,
            tokens,
            alert,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, g: &mut Inner) {
        g.saved_at = (self.clock)();
        let Some(path) = &self.path else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".tmp");
        let tmp = path.with_file_name(name);
        let text = dumps_ascii(&g.db, false, Some(1));
        // Python writes text-mode: a newline is the platform's own
        let text = if cfg!(windows) {
            text.replace('\n', "\r\n")
        } else {
            text
        };
        if std::fs::write(&tmp, text).is_err() {
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        let _ = std::fs::rename(&tmp, path);
    }

    /// The clients the owner approved: with a session or a code not yet exchanged.
    fn approved(db: &Value) -> Vec<String> {
        let mut out = Vec::new();
        for sect in ["families", "codes"] {
            if let Some(o) = db[sect].as_object() {
                out.extend(
                    o.values()
                        .filter_map(|f| f.get("client").and_then(Value::as_str))
                        .map(String::from),
                );
            }
        }
        out
    }

    fn prune(g: &mut Inner, now: f64) {
        let db = &mut g.db;
        if let Some(codes) = db["codes"].as_object_mut() {
            codes.retain(|_, c| fnum(c, "expires") >= now);
        }
        if let Some(fams) = db["families"].as_object_mut() {
            fams.retain(|_, f| {
                let revoked = f.get("state").and_then(Value::as_str) == Some("revoked")
                    && fnum(f, "revoked") + REVOKED_KEEP < now;
                !(revoked || fnum(f, "rotated") + REFRESH_LIFE < now)
            });
            for f in fams.values_mut() {
                if let Some(acc) = f.get_mut("access").and_then(Value::as_object_mut) {
                    acc.retain(|_, a| fnum(a, "issued") + ACCESS_CAP >= now);
                }
            }
        }
        let used = Store::approved(db);
        if let Some(cl) = db["clients"].as_object_mut() {
            cl.retain(|c, x| used.contains(c) || fnum(x, "created") + CLIENT_UNUSED >= now);
        }
        g.grace.retain(|_, v| v.2 >= now);
    }

    /// The client's record.
    pub fn client(&self, cid: Option<&str>) -> Option<Value> {
        self.lock().db["clients"].get(cid.unwrap_or("")).cloned()
    }

    /// RFC 7591 registration, public clients only.
    pub fn register(&self, meta: &Value) -> Result<Value, OAuthError> {
        let e = |c: &str, d: &str| OAuthError::new(c, d, 400);
        let Value::Object(meta) = meta else {
            return Err(e(
                "invalid_client_metadata",
                "the registration is a JSON object",
            ));
        };
        let uris =
            match meta.get("redirect_uris") {
                Some(Value::Array(u))
                    if !u.is_empty()
                        && u.len() <= 10
                        && u.iter().all(|x| x.as_str().is_some_and(redirect_ok)) =>
                {
                    u.clone()
                }
                _ => return Err(e(
                    "invalid_redirect_uri",
                    "redirect_uris: http on localhost, 127.0.0.1 or [::1], or https; no fragment",
                )),
            };
        let grants = if truthy(meta.get("grant_types")) {
            meta["grant_types"].clone()
        } else {
            json!(["authorization_code", "refresh_token"])
        };
        let grants_ok = grants.as_array().is_some_and(|g| {
            g.iter().any(|x| x == "authorization_code")
                && g.iter()
                    .all(|x| x == "authorization_code" || x == "refresh_token")
        });
        if !grants_ok {
            return Err(e(
                "invalid_client_metadata",
                "grant_types: authorization_code and refresh_token",
            ));
        }
        let rt = if truthy(meta.get("response_types")) {
            meta["response_types"].clone()
        } else {
            json!(["code"])
        };
        if rt != json!(["code"]) {
            return Err(e("invalid_client_metadata", "response_types: code"));
        }
        let raw_name = match meta.get("client_name") {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            Some(Value::Bool(true)) => "True".into(),
            v if truthy(v) => v.unwrap().to_string(),
            _ => "an agent".to_string(),
        };
        let stripped: String = raw_name
            .chars()
            .filter(|c| !('\u{0}'..='\u{1f}').contains(c) && *c != '\u{7f}')
            .collect();
        let name: String = stripped
            .trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
            .chars()
            .take(80)
            .collect();
        let name = if name.is_empty() {
            "an agent".to_string()
        } else {
            name
        };
        let mut g = self.lock();
        let now = (self.clock)();
        Store::prune(&mut g, now);
        if g.db["clients"].as_object().map_or(0, |c| c.len()) >= MAX_CLIENTS {
            let used = Store::approved(&g.db);
            let mut waiting: Vec<(f64, String)> = g.db["clients"]
                .as_object()
                .unwrap()
                .iter()
                .filter(|(c, _)| !used.contains(c))
                .map(|(c, x)| (fnum(x, "created"), c.clone()))
                .collect();
            waiting.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let Some(first) = waiting.first() else {
                return Err(e(
                    "invalid_client_metadata",
                    "too many approved clients: revoke some first",
                ));
            };
            g.db["clients"]
                .as_object_mut()
                .unwrap()
                .shift_remove(&first.1);
        }
        let cid = (self.tokens)(16);
        g.db["clients"][&cid] = json!({"name": name, "redirect_uris": uris, "grant_types": grants, "created": num(now)});
        self.save(&mut g);
        Ok(
            json!({"client_id": cid, "client_id_issued_at": now as i64, "client_name": name,
                  "redirect_uris": uris, "grant_types": grants, "response_types": ["code"],
                  "token_endpoint_auth_method": "none"}),
        )
    }

    /// An authorization code the owner approved, single use.
    pub fn new_code(
        &self,
        cid: &str,
        redirect_uri: &str,
        challenge: &str,
        vault: &str,
        resource: &str,
    ) -> String {
        let code = (self.tokens)(32);
        let mut g = self.lock();
        let now = (self.clock)();
        Store::prune(&mut g, now);
        g.db["codes"][sha(&code)] = json!({"client": cid, "redirect_uri": redirect_uri, "challenge": challenge,
            "vault": vault, "resource": resource, "expires": num(now + CODE_LIFE), "used": null});
        self.save(&mut g);
        code
    }

    fn issue(&self, fam: &mut Value, now: f64) -> Value {
        let (access, refresh) = ((self.tokens)(32), (self.tokens)(32));
        fam["access"] = json!({ sha(&access): {"issued": num(now), "used": num(now)} });
        fam["refresh"] = sha(&refresh).into();
        fam["rotated"] = num(now);
        json!({"access_token": access, "token_type": "Bearer", "expires_in": ACCESS_IDLE as i64, "refresh_token": refresh})
    }

    fn revoke_in(g: &mut Inner, fid: &str, now: f64) -> Option<Value> {
        let fam = g.db["families"].get_mut(fid)?;
        if fam.get("state").and_then(Value::as_str) == Some("active") {
            fam["state"] = "revoked".into();
            fam["revoked"] = num(now);
            g.grace.remove(fid);
        }
        Some(g.db["families"][fid].clone())
    }

    /// The owner revokes a session: false when there is none.
    pub fn revoke(&self, fid: &str) -> bool {
        let mut g = self.lock();
        let now = (self.clock)();
        if Store::revoke_in(&mut g, fid, now).is_none() {
            return false;
        }
        self.save(&mut g);
        true
    }

    /// grant_type=authorization_code: the code once, its PKCE verifier, the same client and redirect_uri.
    pub fn exchange(
        &self,
        form: &BTreeMap<String, String>,
        vault_for: VaultFor,
    ) -> Result<Value, OAuthError> {
        let (cid, code) = (
            form.get("client_id").map(String::as_str),
            form.get("code").map(String::as_str),
        );
        let mut g = self.lock();
        let now = (self.clock)();
        Store::prune(&mut g, now);
        if g.db["clients"].get(cid.unwrap_or("")).is_none() {
            return Err(OAuthError::new(
                "invalid_client",
                "unknown client_id: register first",
                401,
            ));
        }
        let cid = cid.unwrap_or("");
        let Some(code) = code.filter(|c| !c.is_empty()) else {
            return Err(OAuthError::new("invalid_request", "code is required", 400));
        };
        let h = sha(code);
        let Some(rec) = g.db["codes"].get(&h).cloned() else {
            return Err(OAuthError::new(
                "invalid_grant",
                "unknown or expired code",
                400,
            ));
        };
        if fnum(&rec, "expires") < now {
            return Err(OAuthError::new(
                "invalid_grant",
                "unknown or expired code",
                400,
            ));
        }
        if let Some(used) = rec
            .get("used")
            .and_then(Value::as_str)
            .filter(|u| !u.is_empty())
        {
            let fam = Store::revoke_in(&mut g, used, now);
            self.save(&mut g);
            if let Some(f) = fam {
                (self.alert)(
                    "code_reuse",
                    Some(fstr(&f, "vault")),
                    &format!(
                        "an authorization code of {} was presented twice; its session was revoked",
                        fstr(&f, "client_name")
                    ),
                );
            }
            return Err(OAuthError::new(
                "invalid_grant",
                "this code was already used",
                400,
            ));
        }
        let same = ct_eq(fstr(&rec, "client").as_bytes(), cid.as_bytes())
            && Some(fstr(&rec, "redirect_uri")) == form.get("redirect_uri").map(String::as_str);
        if !same {
            g.db["codes"].as_object_mut().unwrap().shift_remove(&h);
            self.save(&mut g);
            return Err(OAuthError::new(
                "invalid_grant",
                "the code was issued to another client or redirect_uri",
                400,
            ));
        }
        if !pkce_ok(
            form.get("code_verifier").map(String::as_str),
            fstr(&rec, "challenge"),
        ) {
            g.db["codes"].as_object_mut().unwrap().shift_remove(&h);
            self.save(&mut g);
            return Err(OAuthError::new(
                "invalid_grant",
                "code_verifier does not match the code_challenge",
                400,
            ));
        }
        if let Some(res) = form.get("resource").filter(|r| !r.is_empty()) {
            if vault_for(res).as_deref() != Some(fstr(&rec, "vault")) {
                return Err(OAuthError::new(
                    "invalid_target",
                    "resource is not the cortex this code was approved for",
                    400,
                ));
            }
        }
        let fid = (self.tokens)(12);
        let mut fam = json!({"client": cid, "client_name": g.db["clients"][cid]["name"].clone(),
            "vault": fstr(&rec, "vault"), "created": num(now), "used": num(now), "state": "active",
            "previous": null, "old": []});
        let pair = self.issue(&mut fam, now);
        g.db["families"][&fid] = fam;
        g.db["codes"][&h]["used"] = fid.into();
        self.save(&mut g);
        Ok(pair)
    }

    /// grant_type=refresh_token: rotation, the retry grace and reuse detection.
    pub fn refresh(
        &self,
        form: &BTreeMap<String, String>,
        vault_for: VaultFor,
    ) -> Result<Value, OAuthError> {
        let (cid, tok) = (
            form.get("client_id").map(String::as_str),
            form.get("refresh_token"),
        );
        let Some(tok) = tok.filter(|t| !t.is_empty()) else {
            return Err(OAuthError::new(
                "invalid_request",
                "refresh_token is required",
                400,
            ));
        };
        let h = sha(tok);
        let mut g = self.lock();
        let now = (self.clock)();
        Store::prune(&mut g, now);
        let mut found: Option<(String, &'static str)> = None;
        for (fid, fam) in g.db["families"].as_object().unwrap() {
            if fam.get("refresh").and_then(Value::as_str) == Some(&h) {
                found = Some((fid.clone(), "current"));
            } else if fam.get("previous").and_then(Value::as_str) == Some(&h) {
                found = Some((fid.clone(), "previous"));
            } else if fam
                .get("old")
                .and_then(Value::as_array)
                .is_some_and(|o| o.iter().any(|x| x == h.as_str()))
            {
                found = Some((fid.clone(), "old"));
            }
            if found.is_some() {
                break;
            }
        }
        let Some((fid, which)) = found else {
            return Err(OAuthError::new(
                "invalid_grant",
                "unknown refresh token",
                400,
            ));
        };
        let fam = g.db["families"][&fid].clone();
        if let Some(c) = cid.filter(|c| !c.is_empty()) {
            if !ct_eq(c.as_bytes(), fstr(&fam, "client").as_bytes()) {
                return Err(OAuthError::new(
                    "invalid_grant",
                    "this refresh token belongs to another client",
                    400,
                ));
            }
        }
        if fam.get("state").and_then(Value::as_str) != Some("active") {
            return Err(OAuthError::new(
                "invalid_grant",
                "this session was revoked: authorize again",
                400,
            ));
        }
        if let Some(res) = form.get("resource").filter(|r| !r.is_empty()) {
            if vault_for(res).as_deref() != Some(fstr(&fam, "vault")) {
                return Err(OAuthError::new(
                    "invalid_target",
                    "resource is not this session's cortex",
                    400,
                ));
            }
        }
        if which == "current" {
            let mut fam = fam;
            if let Some(prev) = fam["previous"].as_str().map(String::from) {
                let mut old: Vec<Value> = fam["old"].as_array().cloned().unwrap_or_default();
                old.push(prev.into());
                let skip = old.len().saturating_sub(500);
                fam["old"] = Value::Array(old.split_off(skip));
            }
            fam["previous"] = h.clone().into();
            let pair = self.issue(&mut fam, now);
            fam["used"] = num(now);
            g.db["families"][&fid] = fam;
            g.grace.insert(fid, (h, pair.clone(), now + REFRESH_GRACE));
            self.save(&mut g);
            return Ok(pair);
        }
        if which == "previous" && now - fnum(&fam, "rotated") <= REFRESH_GRACE {
            if let Some(gr) = g.grace.get(&fid) {
                if ct_eq(gr.0.as_bytes(), h.as_bytes()) {
                    return Ok(gr.1.clone()); // a retry of a refresh whose answer was lost: the same pair
                }
            }
            return Err(OAuthError::new(
                "invalid_grant",
                "this refresh token was just rotated: authorize again",
                400,
            ));
        }
        Store::revoke_in(&mut g, &fid, now);
        self.save(&mut g);
        (self.alert)(
            "refresh_reuse",
            Some(fstr(&fam, "vault")),
            &format!(
                "a used refresh token of {} was presented again; its session was revoked",
                fstr(&fam, "client_name")
            ),
        );
        Err(OAuthError::new(
            "invalid_grant",
            "this refresh token was already used: the session is revoked",
            400,
        ))
    }

    /// ok (and the idle timeout slides), expired, revoked, wrong_vault (the session is revoked), or None when the token
    /// is no access token at all.
    pub fn check_access(&self, token: &str, vault: &str) -> Option<&'static str> {
        let h = sha(token);
        let mut g = self.lock();
        let now = (self.clock)();
        let hit = g.db["families"]
            .as_object()
            .unwrap()
            .iter()
            .find_map(|(fid, fam)| {
                fam.get("access")
                    .and_then(|a| a.get(&h))
                    .map(|a| (fid.clone(), fam.clone(), a.clone()))
            });
        let (fid, fam, a) = hit?;
        if fstr(&fam, "vault") != vault {
            if fam.get("state").and_then(Value::as_str) == Some("active") {
                Store::revoke_in(&mut g, &fid, now);
                self.save(&mut g);
                (self.alert)(
                    "oauth_wrong_vault",
                    Some(fstr(&fam, "vault")),
                    &format!(
                        "an access token of {} for {} was presented at {vault}; its session was revoked",
                        fstr(&fam, "client_name"),
                        fstr(&fam, "vault")
                    ),
                );
            }
            return Some("wrong_vault");
        }
        if fam.get("state").and_then(Value::as_str) != Some("active") {
            return Some("revoked");
        }
        if now - fnum(&a, "used") > ACCESS_IDLE || now - fnum(&a, "issued") > ACCESS_CAP {
            return Some("expired");
        }
        g.db["families"][&fid]["access"][&h]["used"] = num(now);
        g.db["families"][&fid]["used"] = num(now);
        if now - g.saved_at >= SAVE_EVERY {
            self.save(&mut g);
        }
        Some("ok")
    }

    /// The owner's list of sessions, by vault then creation.
    pub fn sessions(&self) -> Vec<Value> {
        let g = self.lock();
        let now = (self.clock)();
        let mut out: Vec<Value> = Vec::new();
        for (fid, fam) in g.db["families"].as_object().unwrap() {
            let mut state = fam
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("active")
                .to_string();
            if state == "active" && fnum(fam, "rotated") + REFRESH_LIFE < now {
                state = "expired".into();
            } else if state == "active"
                && !fam
                    .get("access")
                    .and_then(Value::as_object)
                    .is_some_and(|a| {
                        a.values().any(|x| {
                            now - fnum(x, "used") <= ACCESS_IDLE
                                && now - fnum(x, "issued") <= ACCESS_CAP
                        })
                    })
            {
                state = "idle".into();
            }
            let mut m = Map::new();
            m.insert("id".into(), fid.clone().into());
            m.insert("vault".into(), fam["vault"].clone());
            m.insert(
                "client".into(),
                fam.get("client_name").cloned().unwrap_or(Value::Null),
            );
            m.insert(
                "created".into(),
                json!(stamp(fam.get("created").and_then(Value::as_f64))),
            );
            m.insert(
                "last_used".into(),
                json!(stamp(fam.get("used").and_then(Value::as_f64))),
            );
            m.insert("state".into(), state.into());
            out.push(Value::Object(m));
        }
        out.sort_by(|a, b| {
            (
                a["vault"].as_str().unwrap_or(""),
                a["created"].as_str().unwrap_or(""),
            )
                .cmp(&(
                    b["vault"].as_str().unwrap_or(""),
                    b["created"].as_str().unwrap_or(""),
                ))
        });
        out
    }

    /// The file's own text as it would be saved now.
    pub fn dump(&self) -> String {
        dumps_ascii(&self.lock().db, false, Some(1))
    }
}
