//! The owner's approval of an agent's write to a cortex's layers. The store itself (its file `approvals.json`, its
//! fingerprint and ids, byte-compatible with scripts/hub_approvals.py) is `cortex_hub::approvals`; this module is what
//! the MCP server asks of it.
//!
//! On the Cortex hub every agent may shape its cortex at any layer through `cortex_curate`, but never on its own say:
//! the first call of a write is refused and becomes a request in a store, the vault's owner approves or denies it in the
//! hub's Review view, and the agent repeats the very same call with `approval=<id>`. An approval is bound to that vault,
//! that verb and those exact arguments, works once, and lapses.
//!
//! The standalone server has no store: `St::approvals` is `None`, which is what Python does when no hub approvals
//! object is attached, and every write runs at once. A hub that serves this crate supplies an [`Approvals`] (a
//! [`Store`], in memory or in its data folder) through `Hub::with_approvals`; deciding (`Store::decide`) stays outside
//! the MCP, a signed-in owner's act.
pub use cortex_hub::approvals::{
    fingerprint, ApprovalError, Bound, Request, Store, APPROVED_LIFE, DECIDED_KEEP, MAX_PENDING,
    PENDING_LIFE,
};
use serde_json::Value;

/// What `ask` answers: the request's id and where it stands (`pending`, `approved` or `denied`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub id: String,
    pub status: String,
}

/// What the MCP server asks of an approval store.
pub trait Approvals: Send + Sync + std::fmt::Debug {
    /// A pending request for this write; asking again for the same write returns the same request. `Err` is the
    /// queue being full (Python's `OverflowError`).
    #[allow(clippy::too_many_arguments)]
    fn ask(
        &self,
        vault: &str,
        by: Option<&str>,
        verb: &str,
        args: &Value,
        layer: &str,
        origin: Option<&str>,
        bound: &Bound,
    ) -> Result<Asked, String>;

    /// `Ok` and the approval is spent, or `Err(why)` and nothing is.
    fn use_up(
        &self,
        id: &str,
        vault: &str,
        verb: &str,
        args: &Value,
        state: &str,
    ) -> Result<(), String>;

    /// Gives back an approval spent on a write the engine then refused.
    fn refund(&self, id: &str);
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
        bound: &Bound,
    ) -> Result<Asked, String> {
        Store::ask(self, vault, by, verb, args, layer, origin, bound)
            .map(|r| Asked {
                id: r.id,
                status: r.status,
            })
            .map_err(|e| e.to_string())
    }

    fn use_up(
        &self,
        id: &str,
        vault: &str,
        verb: &str,
        args: &Value,
        state: &str,
    ) -> Result<(), String> {
        self.r#use(id, vault, verb, args, state)
    }

    fn refund(&self, id: &str) {
        Store::refund(self, id);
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
            .ask(
                "V",
                Some("hermes"),
                "new",
                &args,
                "L2",
                None,
                &Bound::default(),
            )
            .unwrap();
        let b = s
            .ask(
                "V",
                Some("hermes"),
                "new",
                &args,
                "L2",
                None,
                &Bound::default(),
            )
            .unwrap();
        assert_eq!(a, b);
        assert_eq!(s.listing(&["V"]).len(), 1);
        assert!(s
            .use_up(&a.id, "V", "new", &args, "")
            .unwrap_err()
            .contains("still waiting"));
        s.decide(&a.id, "approve", "owner").unwrap();
        assert!(s
            .use_up(&a.id, "V", "new", &json!({"layer": 3}), "")
            .unwrap_err()
            .contains("is for another write (new)"));
        assert!(s
            .use_up(&a.id, "Other", "new", &args, "")
            .unwrap_err()
            .contains("no write request"));
        s.use_up(&a.id, "V", "new", &args, "").unwrap();
        assert!(s
            .use_up(&a.id, "V", "new", &args, "")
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
            .ask(
                "V",
                None,
                "edit",
                &json!({"n": 0}),
                "L1",
                None,
                &Bound::default(),
            )
            .unwrap();
        s.decide(&r.id, "deny", "owner").unwrap();
        assert!(s
            .decide(&r.id, "approve", "owner")
            .unwrap_err()
            .to_string()
            .contains("already denied"));
        for n in 1..MAX_PENDING {
            s.ask(
                "V",
                None,
                "edit",
                &json!({ "n": n }),
                "L1",
                None,
                &Bound::default(),
            )
            .unwrap();
        }
        // one denied, 49 pending: one more fits, the next does not
        s.ask(
            "V",
            None,
            "edit",
            &json!({"n": 100}),
            "L1",
            None,
            &Bound::default(),
        )
        .unwrap();
        assert!(s
            .ask(
                "V",
                None,
                "edit",
                &json!({"n": 101}),
                "L1",
                None,
                &Bound::default()
            )
            .unwrap_err()
            .to_string()
            .contains("already has 50 write requests"));
    }
}
