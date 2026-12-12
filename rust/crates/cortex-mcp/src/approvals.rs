//! The owner's approval of an agent's write to a cortex's layers. Port of `Store` of scripts/hub_approvals.py, kept in
//! memory (`Store(None)` there).
//!
//! On the Cortex hub every agent may shape its cortex at any layer through `cortex_curate`, but never on its own say:
//! the first call of a write is refused and becomes a request in a store, the vault's owner approves or denies it in
//! the hub's Review view, and the agent repeats the very same call with `approval=<id>`. An approval is bound to that
//! vault, that verb and those exact arguments, works once, and lapses.
//!
//! The standalone server has no store: `St::approvals` is `None`, which is what Python does when no hub approvals
//! object is attached, and every write runs at once. A hub that serves this crate supplies an [`Approvals`] (this
//! in-memory [`Store`], or one backed by its own data folder and Review view) through `Hub::with_approvals`; deciding
//! (`Store::decide`) stays outside the MCP, a signed-in owner's act.
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// A request nobody decided is dropped after a week.
pub const PENDING_LIFE: f64 = 7.0 * 86400.0;
/// An approval not used within a day lapses: the agent asks again.
pub const APPROVED_LIFE: f64 = 86400.0;
/// Decided requests stay listed (as history) this long.
pub const DECIDED_KEEP: f64 = 30.0 * 86400.0;
/// Per cortex: an agent cannot flood the owner's queue.
pub const MAX_PENDING: usize = 50;

/// What `ask` answers: the request's id and where it stands (`pending` or `approved`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub id: String,
    pub status: String,
}

/// The two things the MCP server asks of an approval store.
pub trait Approvals: Send + Sync + std::fmt::Debug {
    /// A pending request for this write; asking again for the same write returns the same request. `Err` is the
    /// queue being full (Python's `OverflowError`).
    fn ask(
        &self,
        vault: &str,
        by: Option<&str>,
        verb: &str,
        args: &Value,
        layer: &str,
        origin: Option<&str>,
    ) -> Result<Asked, String>;

    /// `Ok` and the approval is spent, or `Err(why)` and nothing is.
    fn use_up(&self, id: &str, vault: &str, verb: &str, args: &Value) -> Result<(), String>;
}

/// One request as the store keeps it.
#[derive(Debug, Clone)]
pub struct Request {
    pub id: String,
    pub vault: String,
    pub by: String,
    pub verb: String,
    pub args: Value,
    pub layer: String,
    pub origin: Option<String>,
    fp: String,
    pub status: String,
    pub t: f64,
    pub decided_by: Option<String>,
    pub decided_t: Option<f64>,
    pub used_t: Option<f64>,
}

/// Requests in memory.
#[derive(Debug, Default)]
pub struct Store {
    items: Mutex<BTreeMap<String, Request>>,
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// The value with every object's keys in order, as `json.dumps(sort_keys=True)` writes it.
fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(o) => {
            let ordered: BTreeMap<&String, Value> = o.iter().map(|(k, x)| (k, sorted(x))).collect();
            Value::Object(
                ordered
                    .into_iter()
                    .map(|(k, x)| (k.clone(), x))
                    .collect::<Map<_, _>>(),
            )
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

/// What an approval is bound to: the cortex, the verb and its exact arguments.
pub fn fingerprint(vault: &str, verb: &str, args: &Value) -> String {
    let mut m = Map::new();
    m.insert("vault".into(), vault.into());
    m.insert("verb".into(), verb.into());
    m.insert("args".into(), sorted(args));
    Value::Object(m).to_string()
}

fn token_hex4() -> String {
    let mut b = [0u8; 4];
    getrandom::fill(&mut b).expect("the operating system has a random source");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Store {
    pub fn new() -> Store {
        Store::default()
    }

    fn items(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Request>> {
        let mut g = self.items.lock().unwrap_or_else(|e| e.into_inner());
        prune(&mut g, now());
        g
    }

    /// The request, as it stands.
    pub fn get(&self, id: &str) -> Option<Request> {
        self.items().get(id).cloned()
    }

    /// The owner's decision: `approve` or `deny`. Not an MCP call: the hub's signed-in Review view makes it.
    pub fn decide(&self, id: &str, decision: &str, who: &str) -> Result<Request, String> {
        if decision != "approve" && decision != "deny" {
            return Err("decision is approve or deny".to_string());
        }
        let mut g = self.items();
        let r = g.get_mut(id).ok_or_else(|| id.to_string())?;
        if r.status != "pending" {
            return Err(format!("request {id} is already {}", r.status));
        }
        r.status = if decision == "approve" {
            "approved"
        } else {
            "denied"
        }
        .to_string();
        r.decided_by = Some(who.to_string());
        r.decided_t = Some(now());
        Ok(r.clone())
    }

    /// The requests of these cortexes, newest first.
    pub fn listing(&self, vaults: &[&str]) -> Vec<Request> {
        let mut out: Vec<Request> = self
            .items()
            .values()
            .filter(|r| vaults.contains(&r.vault.as_str()))
            .cloned()
            .collect();
        out.sort_by(|a, b| b.t.total_cmp(&a.t));
        out
    }
}

fn prune(items: &mut BTreeMap<String, Request>, now: f64) {
    let keys: Vec<String> = items.keys().cloned().collect();
    for k in keys {
        let r = &items[&k];
        match r.status.as_str() {
            "pending" if now - r.t > PENDING_LIFE => {
                items.remove(&k);
            }
            "approved" if now - r.decided_t.unwrap_or(0.0) > APPROVED_LIFE => {
                if let Some(r) = items.get_mut(&k) {
                    r.status = "lapsed".into();
                }
            }
            "denied" | "used" | "lapsed" if now - r.decided_t.unwrap_or(r.t) > DECIDED_KEEP => {
                items.remove(&k);
            }
            _ => {}
        }
    }
}

impl Approvals for Store {
    fn ask(
        &self,
        vault: &str,
        by: Option<&str>,
        verb: &str,
        args: &Value,
        layer: &str,
        origin: Option<&str>,
    ) -> Result<Asked, String> {
        let fp = fingerprint(vault, verb, args);
        let mut g = self.items();
        if let Some(r) = g
            .values()
            .find(|r| r.fp == fp && (r.status == "pending" || r.status == "approved"))
        {
            return Ok(Asked {
                id: r.id.clone(),
                status: r.status.clone(),
            });
        }
        let waiting = g
            .values()
            .filter(|r| r.vault == vault && r.status == "pending")
            .count();
        if waiting >= MAX_PENDING {
            return Err(format!(
                "{vault} already has {MAX_PENDING} write requests waiting for its owner"
            ));
        }
        let mut id = token_hex4();
        while g.contains_key(&id) {
            id = token_hex4();
        }
        g.insert(
            id.clone(),
            Request {
                id: id.clone(),
                vault: vault.to_string(),
                by: by.filter(|b| !b.is_empty()).unwrap_or("agent").to_string(),
                verb: verb.to_string(),
                args: args.clone(),
                layer: layer.to_string(),
                origin: origin.filter(|o| !o.is_empty()).map(String::from),
                fp,
                status: "pending".into(),
                t: now(),
                decided_by: None,
                decided_t: None,
                used_t: None,
            },
        );
        Ok(Asked {
            id,
            status: "pending".into(),
        })
    }

    fn use_up(&self, id: &str, vault: &str, verb: &str, args: &Value) -> Result<(), String> {
        let mut g = self.items();
        let Some(r) = g.get_mut(id).filter(|r| r.vault == vault) else {
            return Err(format!("there is no write request {id} for this cortex"));
        };
        if r.fp != fingerprint(vault, verb, args) {
            return Err(format!(
                "approval {id} is for another write ({}): repeat exactly the verb and args that were approved, or leave approval out to ask for this one",
                r.verb
            ));
        }
        if r.status == "pending" {
            return Err(format!(
                "write request {id} is still waiting for the owner's decision"
            ));
        }
        if r.status != "approved" {
            return Err(format!(
                "write request {id} is {}: it cannot be used",
                r.status
            ));
        }
        r.status = "used".into();
        r.used_t = Some(now());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn asking_twice_is_one_request_and_an_approval_works_once() {
        let s = Store::new();
        let args = json!({"layer": 2, "title": "T", "summary": "s"});
        let a = s
            .ask("V", Some("hermes"), "new", &args, "L2", None)
            .unwrap();
        let b = s
            .ask("V", Some("hermes"), "new", &args, "L2", None)
            .unwrap();
        assert_eq!(a, b);
        assert_eq!(s.listing(&["V"]).len(), 1);
        assert!(s
            .use_up(&a.id, "V", "new", &args)
            .unwrap_err()
            .contains("still waiting"));
        s.decide(&a.id, "approve", "owner").unwrap();
        assert!(s
            .use_up(&a.id, "V", "new", &json!({"layer": 3}))
            .unwrap_err()
            .contains("is for another write (new)"));
        assert!(s
            .use_up(&a.id, "Other", "new", &args)
            .unwrap_err()
            .contains("no write request"));
        s.use_up(&a.id, "V", "new", &args).unwrap();
        assert!(s
            .use_up(&a.id, "V", "new", &args)
            .unwrap_err()
            .contains("is used: it cannot be used"));
    }

    #[test]
    fn the_fingerprint_ignores_the_order_of_keys_and_nothing_else() {
        let a = fingerprint("V", "new", &json!({"a": 1, "b": {"y": 1, "x": 2}}));
        let b = fingerprint("V", "new", &json!({"b": {"x": 2, "y": 1}, "a": 1}));
        assert_eq!(a, b);
        assert_ne!(
            a,
            fingerprint("V", "new", &json!({"a": 2, "b": {"x": 2, "y": 1}}))
        );
    }

    #[test]
    fn a_denied_request_cannot_be_decided_again_and_the_queue_is_bounded() {
        let s = Store::new();
        let r = s
            .ask("V", None, "edit", &json!({"n": 0}), "L1", None)
            .unwrap();
        s.decide(&r.id, "deny", "owner").unwrap();
        assert!(s
            .decide(&r.id, "approve", "owner")
            .unwrap_err()
            .contains("already denied"));
        for n in 1..MAX_PENDING {
            s.ask("V", None, "edit", &json!({ "n": n }), "L1", None)
                .unwrap();
        }
        // one denied, 49 pending: one more fits, the next does not
        s.ask("V", None, "edit", &json!({"n": 100}), "L1", None)
            .unwrap();
        assert!(s
            .ask("V", None, "edit", &json!({"n": 101}), "L1", None)
            .unwrap_err()
            .contains("already has 50 write requests"));
    }
}
