//! The owner's approval of an agent's write to a cortex's layers. Port of `Store` of scripts/hub_approvals.py with its
//! file (`approvals.json`: `{id: request}`, `json.dumps(..., ensure_ascii=False, indent=1)`), its fingerprint (the
//! SHA-256 of `json.dumps({vault, verb, args}, sort_keys=True, ensure_ascii=False)`) and its ids (8 hex digits).
//!
//! On the hub every agent may shape its cortex at any layer through `cortex_curate`, but never on its own say: the first
//! call of a write is refused and becomes a request here, the vault's owner approves or denies it in the Review view,
//! and the agent repeats the very same call with `approval=<id>`. An approval is bound to that vault, that verb and
//! those exact arguments, works once, and lapses. Deciding is a signed-in owner's act, never an MCP call.
use crate::pyjson::dumps;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// A request nobody decided is dropped after a week.
pub const PENDING_LIFE: f64 = 7.0 * 86400.0;
/// An approval not used within a day lapses: the agent asks again.
pub const APPROVED_LIFE: f64 = 86400.0;
/// Decided requests stay listed (as history) this long.
pub const DECIDED_KEEP: f64 = 30.0 * 86400.0;
/// Asking again for a write the owner denied returns that denial this long, not a new request.
pub const DENIED_COOLDOWN: f64 = 24.0 * 3600.0;
/// Decisions in one bulk call.
pub const MAX_BATCH: usize = 200;
/// Per cortex: an agent cannot flood the owner's queue.
pub const MAX_PENDING: usize = 50;

/// What an approval is bound to: the cortex, the verb and its exact arguments.
pub fn fingerprint(vault: &str, verb: &str, args: &Value) -> String {
    let raw = dumps(
        &json!({"vault": vault, "verb": verb, "args": args}),
        true,
        None,
    );
    Sha256::digest(raw.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What a write to an existing node is bound to besides its arguments. Empty for a write that makes a new node.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bound {
    /// A hash of the node's text when the write was asked for: an approval holds only while it is unchanged.
    pub state: String,
    /// What the owner needs to see to decide: the node's layer, status, author and summary.
    pub node: Map<String, Value>,
}

/// One request as the store keeps it. Field order is the file's.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub id: String,
    pub vault: String,
    pub by: String,
    pub verb: String,
    pub args: Value,
    pub layer: String,
    pub fp: String,
    pub status: String,
    pub t: f64,
    pub origin: Option<String>,
    pub state: Option<String>,
    pub node: Option<Value>,
    pub decided_by: Option<String>,
    pub decided_t: Option<f64>,
    pub used_t: Option<f64>,
}

fn num(x: f64) -> Value {
    serde_json::Number::from_f64(x).map_or(Value::Null, Value::Number)
}

impl Request {
    /// The record as Python holds it (`with_fp` false: as the owner's listing shows it).
    pub fn to_value(&self, with_fp: bool) -> Value {
        let mut m = Map::new();
        m.insert("id".into(), self.id.clone().into());
        m.insert("vault".into(), self.vault.clone().into());
        m.insert("by".into(), self.by.clone().into());
        m.insert("verb".into(), self.verb.clone().into());
        m.insert("args".into(), self.args.clone());
        m.insert("layer".into(), self.layer.clone().into());
        if with_fp {
            m.insert("fp".into(), self.fp.clone().into());
        }
        m.insert("status".into(), self.status.clone().into());
        m.insert("t".into(), num(self.t));
        if let Some(o) = &self.origin {
            m.insert("origin".into(), o.clone().into());
        }
        if let Some(s) = &self.state {
            m.insert("state".into(), s.clone().into());
        }
        if let Some(n) = &self.node {
            m.insert("node".into(), n.clone());
        }
        if let Some(b) = &self.decided_by {
            m.insert("decided_by".into(), b.clone().into());
        }
        if let Some(t) = self.decided_t {
            m.insert("decided_t".into(), num(t));
        }
        if let Some(t) = self.used_t {
            m.insert("used_t".into(), num(t));
        }
        Value::Object(m)
    }

    fn from_value(v: &Value) -> Option<Request> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(String::from);
        Some(Request {
            id: s("id")?,
            vault: s("vault")?,
            by: s("by")?,
            verb: s("verb")?,
            args: v.get("args")?.clone(),
            layer: s("layer")?,
            fp: s("fp")?,
            status: s("status")?,
            t: v.get("t")?.as_f64()?,
            origin: s("origin"),
            state: s("state"),
            node: v.get("node").cloned(),
            decided_by: s("decided_by"),
            decided_t: v.get("decided_t").and_then(Value::as_f64),
            used_t: v.get("used_t").and_then(Value::as_f64),
        })
    }
}

/// Why a call failed: Python's `ValueError`, `KeyError` or `OverflowError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalError {
    Value(String),
    Key(String),
    Overflow(String),
}

impl std::fmt::Display for ApprovalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApprovalError::Value(m) | ApprovalError::Key(m) | ApprovalError::Overflow(m) => {
                f.write_str(m)
            }
        }
    }
}

type Clock = Box<dyn Fn() -> f64 + Send + Sync>;
type Ids = Box<dyn Fn() -> String + Send + Sync>;

/// Requests in a file (`approvals.json`), or in memory.
pub struct Store {
    path: Option<PathBuf>,
    items: Mutex<Vec<Request>>,
    clock: Clock,
    ids: Ids,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").field("path", &self.path).finish()
    }
}

impl Default for Store {
    fn default() -> Store {
        Store::new()
    }
}

fn system_clock() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn token_hex4() -> String {
    let mut b = [0u8; 4];
    getrandom::fill(&mut b).expect("the operating system has a random source");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn prune(items: &mut Vec<Request>, now: f64) {
    items.retain_mut(|r| match r.status.as_str() {
        "pending" if now - r.t > PENDING_LIFE => false,
        "approved" if now - r.decided_t.unwrap_or(0.0) > APPROVED_LIFE => {
            r.status = "lapsed".into();
            true
        }
        "denied" | "used" | "lapsed" if now - r.decided_t.unwrap_or(r.t) > DECIDED_KEEP => false,
        _ => true,
    });
}

impl Store {
    /// In memory.
    pub fn new() -> Store {
        Store::with(None, Box::new(system_clock), Box::new(token_hex4))
    }

    /// Kept in `path` (read now if it is there).
    pub fn open(path: impl Into<PathBuf>) -> Store {
        Store::with(
            Some(path.into()),
            Box::new(system_clock),
            Box::new(token_hex4),
        )
    }

    /// With a clock and an id source of one's own (the golden test fixes both).
    pub fn with(path: Option<PathBuf>, clock: Clock, ids: Ids) -> Store {
        let items = path
            .as_ref()
            .filter(|p| p.is_file())
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| match v {
                Value::Object(o) => Some(o.values().filter_map(Request::from_value).collect()),
                _ => None,
            })
            .unwrap_or_default();
        Store {
            path,
            items: Mutex::new(items),
            clock,
            ids,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Request>> {
        self.items.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn pruned(&self) -> std::sync::MutexGuard<'_, Vec<Request>> {
        let mut g = self.lock();
        prune(&mut g, (self.clock)());
        g
    }

    fn file_text(items: &[Request]) -> String {
        let mut m = Map::new();
        for r in items {
            m.insert(r.id.clone(), r.to_value(true));
        }
        dumps(&Value::Object(m), false, Some(1))
    }

    fn save(&self, items: &[Request]) {
        let Some(path) = &self.path else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("tmp");
        // Python's write_text writes text-mode: a newline is the platform's own
        let text = if cfg!(windows) {
            Store::file_text(items).replace('\n', "\r\n")
        } else {
            Store::file_text(items)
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

    /// A pending request for this write; asking again for the same write returns the same request, and one the owner
    /// denied less than a day ago returns that denial. `origin`: the asking agent's own cortex when it writes to
    /// another one. `bound`: the node it writes, as it is now.
    #[allow(clippy::too_many_arguments)]
    pub fn ask(
        &self,
        vault: &str,
        by: Option<&str>,
        verb: &str,
        args: &Value,
        layer: &str,
        origin: Option<&str>,
        bound: &Bound,
    ) -> Result<Request, ApprovalError> {
        let fp = fingerprint(vault, verb, args);
        let mut g = self.pruned();
        let now = (self.clock)();
        let same = |r: &&Request| {
            r.fp == fp
                && r.state.as_deref().unwrap_or("") == bound.state
                && match r.status.as_str() {
                    "pending" | "approved" => true,
                    // the owner already said no to exactly this: no new request to decide again
                    "denied" => now - r.decided_t.unwrap_or(0.0) < DENIED_COOLDOWN,
                    _ => false,
                }
        };
        if let Some(r) = g.iter().find(same) {
            return Ok(r.clone());
        }
        let waiting = g
            .iter()
            .filter(|r| r.vault == vault && r.status == "pending")
            .count();
        if waiting >= MAX_PENDING {
            return Err(ApprovalError::Overflow(format!(
                "{vault} already has {MAX_PENDING} write requests waiting for its owner"
            )));
        }
        let mut id = (self.ids)();
        while g.iter().any(|r| r.id == id) {
            id = (self.ids)();
        }
        let r = Request {
            id,
            vault: vault.to_string(),
            by: by.filter(|b| !b.is_empty()).unwrap_or("agent").to_string(),
            verb: verb.to_string(),
            args: args.clone(),
            layer: layer.to_string(),
            fp,
            status: "pending".into(),
            t: now,
            origin: origin.filter(|o| !o.is_empty()).map(String::from),
            state: Some(bound.state.clone()).filter(|s| !s.is_empty()),
            node: (!bound.node.is_empty()).then(|| Value::Object(bound.node.clone())),
            decided_by: None,
            decided_t: None,
            used_t: None,
        };
        g.push(r.clone());
        self.save(&g);
        Ok(r)
    }

    /// The request, as it stands.
    pub fn get(&self, id: &str) -> Option<Request> {
        self.pruned().iter().find(|r| r.id == id).cloned()
    }

    /// `Ok` and the approval is spent, or `Err(why)` and nothing is. `state`: the node's text hash now (see [`Bound`]).
    pub fn r#use(
        &self,
        id: &str,
        vault: &str,
        verb: &str,
        args: &Value,
        state: &str,
    ) -> Result<(), String> {
        let mut g = self.pruned();
        let Some(r) = g.iter_mut().find(|r| r.id == id && r.vault == vault) else {
            return Err(format!("there is no write request {id} for this cortex"));
        };
        if r.fp != fingerprint(vault, verb, args) {
            return Err(format!(
                "approval {id} is for another write ({}): repeat exactly the verb and args that were approved, or leave approval out to ask for this one",
                r.verb
            ));
        }
        // requests made before this field existed skip the check
        if r.state.as_deref().is_some_and(|s| s != state) {
            return Err(format!(
                "the node changed after the owner approved request {id}: ask again with the same verb and args and no approval, so the owner decides on what it says now"
            ));
        }
        if r.status == "pending" {
            return Err(format!(
                "write request {id} is still waiting for the owner's decision"
            ));
        }
        match r.status.as_str() {
            "approved" => {}
            "denied" => {
                return Err(format!(
                    "write request {id} was denied by the owner: it cannot be used; do not ask for it again unchanged"
                ))
            }
            other => {
                let again = if other == "lapsed" {
                    "; ask for it again"
                } else {
                    ""
                };
                return Err(format!(
                    "write request {id} is {other}: it cannot be used{again}"
                ));
            }
        }
        r.status = "used".into();
        r.used_t = Some((self.clock)());
        self.save(&g);
        Ok(())
    }

    /// Gives back an approval spent on a write the engine then refused, so the owner does not decide twice.
    pub fn refund(&self, id: &str) {
        let mut g = self.lock();
        let Some(r) = g.iter_mut().find(|r| r.id == id && r.status == "used") else {
            return;
        };
        r.status = "approved".into();
        r.used_t = None;
        self.save(&g);
    }

    /// The owner's decision: `approve` or `deny`. Not an MCP call: the hub's signed-in Review view makes it.
    pub fn decide(&self, id: &str, decision: &str, who: &str) -> Result<Request, ApprovalError> {
        if decision != "approve" && decision != "deny" {
            return Err(ApprovalError::Value("decision is approve or deny".into()));
        }
        let mut g = self.pruned();
        let Some(r) = g.iter_mut().find(|r| r.id == id) else {
            return Err(ApprovalError::Key(id.to_string()));
        };
        if r.status != "pending" {
            return Err(ApprovalError::Value(format!(
                "request {id} is already {}",
                r.status
            )));
        }
        r.status = if decision == "approve" {
            "approved"
        } else {
            "denied"
        }
        .into();
        r.decided_by = Some(who.to_string());
        r.decided_t = Some((self.clock)());
        let out = r.clone();
        self.save(&g);
        Ok(out)
    }

    /// Each `{id, decision}` on its own through `decide`: one `{id, decision, result, ...}` per item, in order, where
    /// result is applied, already_decided, lapsed (gone, or an approval that ran out), forbidden (`allow` said no) or
    /// error. One failing item never stops the others.
    pub fn decide_many(
        &self,
        decisions: &[Value],
        who: &str,
        allow: Option<&dyn Fn(&str) -> bool>,
    ) -> Vec<Value> {
        let mut out = Vec::new();
        for d in decisions {
            let rid = d.get("id").filter(|_| d.is_object()).cloned();
            let dec = d.get("decision").filter(|_| d.is_object()).cloned();
            let base = |extra: Value| {
                let mut m = Map::new();
                m.insert("id".into(), rid.clone().unwrap_or(Value::Null));
                m.insert("decision".into(), dec.clone().unwrap_or(Value::Null));
                if let Value::Object(e) = extra {
                    m.extend(e);
                }
                Value::Object(m)
            };
            let (Some(Value::String(id)), Some(Value::String(dc))) = (&rid, &dec) else {
                out.push(base(json!({"result": "error", "detail": "each decision needs an id and approve or deny"})));
                continue;
            };
            if dc != "approve" && dc != "deny" {
                out.push(base(json!({"result": "error", "detail": "each decision needs an id and approve or deny"})));
                continue;
            }
            let Some(cur) = self.get(id) else {
                out.push(base(json!({"result": "lapsed", "detail": "no such request: decided long ago or dropped"})));
                continue;
            };
            if allow.is_some_and(|f| !f(&cur.vault)) {
                out.push(base(json!({"result": "forbidden", "detail": "only the cortex's owner approves its writes"})));
                continue;
            }
            match self.decide(id, dc, who) {
                Ok(done) => out.push(base(
                    json!({"result": "applied", "status": done.status, "vault": done.vault}),
                )),
                Err(ApprovalError::Key(_)) => out.push(base(
                    json!({"result": "lapsed", "detail": "the request is gone"}),
                )),
                Err(e) => {
                    let st = self.get(id).map(|r| r.status);
                    let result = if st.as_deref() == Some("lapsed") {
                        "lapsed"
                    } else {
                        "already_decided"
                    };
                    out.push(base(
                        json!({"result": result, "detail": e.to_string(), "status": st}),
                    ));
                }
            }
        }
        out
    }

    /// The requests of these cortexes, newest first.
    pub fn listing(&self, vaults: &[&str]) -> Vec<Request> {
        let mut out: Vec<Request> = self
            .pruned()
            .iter()
            .filter(|r| vaults.contains(&r.vault.as_str()))
            .cloned()
            .collect();
        out.sort_by(|a, b| b.t.total_cmp(&a.t));
        out
    }

    /// The file's own text as it would be saved now.
    pub fn dump(&self) -> String {
        Store::file_text(&self.lock())
    }
}
