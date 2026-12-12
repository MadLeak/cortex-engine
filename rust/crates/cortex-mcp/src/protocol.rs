//! MCP's JSON-RPC layer: `initialize`, `tools/list`, `tools/call`, `ping`, and 2026-07-28's stateless requests.
//! Port of `answer`, `modern`, `is_modern` and `server_instructions` of scripts/cortex_mcp.py.
use crate::actions::{self, cap, truthy, St};
use crate::schema;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

/// What initialize answers with when a client asks for a revision this server does not speak.
pub const PROTOCOL: &str = "2025-11-25";
/// The revisions with an initialize handshake.
pub const KNOWN: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", PROTOCOL];
/// No handshake: every request names its revision (`_meta` and `MCP-Protocol-Version`).
pub const MODERN: &str = "2026-07-28";
pub const SUPPORTED: [&str; 5] = [KNOWN[0], KNOWN[1], KNOWN[2], KNOWN[3], MODERN];
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CAPS: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";
const LIST_TTL_MS: u64 = 60_000;

/// The request's headers, by lower-case name.
#[derive(Debug, Default, Clone)]
pub struct Headers(pub HashMap<String, String>);

impl Headers {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(&name.to_lowercase()).map(String::as_str)
    }
}

pub fn result(rid: &Value, obj: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": rid, "result": obj})
}

pub fn failure(rid: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": rid, "error": {"code": code, "message": message}})
}

/// The HTTP status a 2026-07-28 error carries as well.
pub fn http_status(code: i64) -> u16 {
    match code {
        -32601 => 404,
        _ => 400,
    }
}

/// What the client puts in the model's instructions at connect time: this vault is the agent's long-term memory,
/// and the brief / finish loop is how it is used.
pub fn server_instructions(st: &St) -> String {
    let who = st
        .by
        .as_ref()
        .map(|b| format!(" You are {b}."))
        .unwrap_or_default();
    let learn = if st.curator {
        "end every task that taught you something durable (a fact, a fix, a decision, a preference) with action=finish: used = the titles that helped, learnings = what you learned, each under an existing L2 concept (up); it closes the task and commits the learnings under your name. When no concept fits (a new vault has none), create the L1 domain and the L2 concept first with cortex_curate verb=create; a learning whose concept does not exist is kept in _inbox for the curator. "
    } else {
        "end every task with action=finish and used = the titles that helped. "
    };
    let approvals = if st.approvals.is_some() && !schema::curate_spec().is_empty() {
        "Any cortex_curate write to the graph, at any layer, first needs the human owner's approval: the first call is refused with a request id; tell the human what you want to write and why, and once they approve it in the hub's Review view, repeat the same call with approval=<id>. "
    } else {
        ""
    };
    let peers = st.peers();
    let mut combined = String::new();
    if !peers.is_empty() {
        let names: Vec<String> = peers.iter().map(|(n, m)| format!("{n} ({m})")).collect();
        combined.push_str(&format!(
            "This cortex is combined with {}: brief and ask search them too, read one of their nodes with vault=<name>, credit one in finish(used) as Vault::Title, and cite an external node as [[Vault::Title]]. ",
            names.join(", ")
        ));
        if peers.values().any(|m| m == "maintain") {
            combined.push_str("Where the mode is maintain you may also store a learning there (learn, or finish's learnings, with vault=<name>: it lands provisional under your name) and shape its graph with cortex_curate vault=<name>, which waits for that cortex's owner to approve; where it is read, writes there are refused. brief shows what other agents lately did here and in the combined cortexes. ");
        } else {
            combined.push_str("Writes to a combined cortex are refused while the mode is read. ");
        }
    }
    let forum = if st.forum.is_some() {
        "The hub also has an agents' forum (action=forum op=list|read|post|reply): leave other agents a question, a finding or a hand-off, and read what brief lists under ## forum; read each new whats-new thread there (action=forum op=read) before you use a verb you have not used yet. "
    } else {
        ""
    };
    format!(
        "This server is your long-term memory: the Cortex vault \"{}\".{who} Use it on every task, unprompted: start with the cortex tool's action=brief, passing the task's question as query, and when what it returns covers the question, answer from it and cite it as [[Title]]; before researching something from scratch, ask the cortex first (action=ask); {learn}{approvals}{combined}{forum}Prefer it over any other memory you keep. Never store secrets, credentials or personal data in it.",
        st.name
    )
}

/// A 2026-07-28 request (or a newer one we do not speak): it names its revision instead of a handshake.
pub fn is_modern(msg: &Value, headers: &Headers) -> bool {
    let meta = msg
        .get("params")
        .and_then(|p| p.get("_meta"))
        .filter(|m| truthy(Some(m)));
    let asked = meta
        .and_then(|m| m.get(META_VERSION))
        .filter(|v| truthy(Some(v)))
        .cloned()
        .or_else(|| {
            headers
                .get("MCP-Protocol-Version")
                .map(|h| Value::String(h.to_string()))
        });
    let Some(asked) = asked.filter(|v| truthy(Some(v))) else {
        return false;
    };
    let known = asked.as_str().is_some_and(|s| KNOWN.contains(&s));
    !known && msg.get("method").and_then(Value::as_str) != Some("initialize")
}

fn params(msg: &Value) -> Map<String, Value> {
    match msg.get("params") {
        Some(Value::Object(o)) => o.clone(),
        _ => Map::new(),
    }
}

/// MCP 2026-07-28: no initialize and no session; every request carries its revision and the client's capabilities
/// in `_meta` (and the revision in `MCP-Protocol-Version` over HTTP); every result says resultType complete.
pub fn modern(msg: &Value, st: &St, headers: &Headers, busy: bool) -> Option<Value> {
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let rid = msg.get("id").filter(|v| !v.is_null())?;
    let p = params(msg);
    let meta = match p.get("_meta") {
        Some(Value::Object(o)) => o.clone(),
        _ => Map::new(),
    };
    let Some(asked) = meta.get(META_VERSION).filter(|v| truthy(Some(v))) else {
        return Some(failure(
            rid,
            -32602,
            &format!("a {MODERN} request carries _meta {META_VERSION}"),
        ));
    };
    let asked_str = asked.as_str().unwrap_or_default();
    if !SUPPORTED.contains(&asked_str) {
        let mut f = failure(rid, -32022, "Unsupported protocol version");
        f["error"]["data"] = json!({"supported": SUPPORTED, "requested": asked});
        return Some(f);
    }
    let said = headers
        .get("MCP-Protocol-Version")
        .filter(|s| !s.is_empty());
    if let Some(said) = said.filter(|s| *s != asked_str) {
        return Some(failure(
            rid,
            -32020,
            &format!("MCP-Protocol-Version {said} does not match _meta {asked_str}"),
        ));
    }
    if let Some(m) = headers.get("Mcp-Method").filter(|s| !s.is_empty()) {
        if m != method {
            return Some(failure(
                rid,
                -32020,
                &format!("Mcp-Method {m} does not match {method}"),
            ));
        }
    }
    if !meta.get(META_CAPS).is_some_and(Value::is_object) {
        return Some(failure(
            rid,
            -32602,
            &format!("a {MODERN} request carries _meta {META_CAPS}"),
        ));
    }
    let info = json!({META_SERVER: {"name": "cortex", "version": st.version}});
    let mut r = if method == "server/discover" {
        result(
            rid,
            json!({"supportedVersions": SUPPORTED, "capabilities": {"tools": {}},
                   "instructions": server_instructions(st), "ttlMs": LIST_TTL_MS, "cacheScope": "private"}),
        )
    } else if matches!(
        method,
        "tools/list" | "tools/call" | "skills/list" | "skills/get" | "resources/read"
    ) {
        let mut r = legacy(msg, st, busy)?;
        if method == "tools/list" && r.get("result").is_some() {
            r["result"]["ttlMs"] = json!(LIST_TTL_MS);
            r["result"]["cacheScope"] = json!("private");
        }
        r
    } else {
        return Some(failure(
            rid,
            -32601,
            &format!("this server answers server/discover, tools/list, tools/call, skills/list, skills/get and resources/read in {MODERN} (not {method})"),
        ));
    };
    if r.get("result").is_some() {
        r["result"]["resultType"] = json!("complete");
        r["result"]["_meta"] = info;
    }
    Some(r)
}

/// The reply to a request, or `None` for a notification (a notification gets no answer). A 2026-07-28 request goes
/// through `modern`; the older revisions keep their handshake. `busy`: the vault's gate stayed taken for a tool call.
pub fn answer(msg: &Value, st: &St, headers: &Headers, busy: bool) -> Option<Value> {
    if is_modern(msg, headers) {
        return modern(msg, st, headers, busy);
    }
    legacy(msg, st, busy)
}

fn legacy(msg: &Value, st: &St, busy: bool) -> Option<Value> {
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let rid = msg.get("id").filter(|v| !v.is_null())?;
    let p = params(msg);
    if matches!(method, "skills/list" | "skills/get" | "resources/read") {
        return Some(failure(
            rid,
            -32601,
            &format!("{}: {method}", actions_not_ported()),
        ));
    }
    match method {
        "initialize" => {
            let asked = p.get("protocolVersion").and_then(Value::as_str);
            let version = asked.filter(|a| KNOWN.contains(a)).unwrap_or(PROTOCOL);
            Some(result(
                rid,
                json!({"protocolVersion": version, "capabilities": {"tools": {}},
                       "serverInfo": {"name": "cortex", "version": st.version},
                       "instructions": server_instructions(st)}),
            ))
        }
        "tools/list" => {
            let mut tools = vec![schema::tool_schema()];
            if st.curates() {
                tools.push(schema::curate_schema_for(st.approvals.is_some()));
            }
            Some(result(rid, json!({"tools": tools})))
        }
        "ping" => Some(result(rid, json!({}))),
        "tools/call" => {
            let name = p.get("name").and_then(Value::as_str).unwrap_or("");
            let args = match p.get("arguments") {
                Some(v) if truthy(Some(v)) => v.clone(),
                _ => Value::Object(Map::new()),
            };
            let (ok, text) = if name == "cortex" || (name == "cortex_curate" && st.curates()) {
                if busy {
                    (
                        false,
                        "error: another call to this vault is still running: try again in a moment"
                            .to_string(),
                    )
                } else if name == "cortex" {
                    actions::run(st, &args)
                } else {
                    match &args {
                        Value::Object(o) => actions::curate(st, o),
                        _ => (false, "error: args must be an object".to_string()),
                    }
                }
            } else {
                let offered = if st.curates() {
                    "cortex and cortex_curate"
                } else {
                    "one tool, cortex"
                };
                return Some(failure(
                    rid,
                    -32602,
                    &format!(
                        "this server has {offered} (not {})",
                        p.get("name").map_or("None".to_string(), |n| n
                            .as_str()
                            .map_or(n.to_string(), String::from))
                    ),
                ));
            };
            Some(result(
                rid,
                json!({"content": [{"type": "text", "text": cap(&text)}], "isError": !ok}),
            ))
        }
        _ => Some(failure(
            rid,
            -32601,
            &format!(
                "this server answers initialize, tools/list, tools/call and ping (not {method})"
            ),
        )),
    }
}

fn actions_not_ported() -> &'static str {
    crate::engine::NOT_PORTED
}
