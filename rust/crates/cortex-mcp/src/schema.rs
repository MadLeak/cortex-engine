//! What the model reads: the `cortex` tool's schema and description, and the `cortex_curate` schema.
//! Port of `describe`, `ARGS`, `tool_schema` and `curate_schema` of scripts/cortex_mcp.py: the texts are copied, not
//! reworded, because the golden conversation compares them with the Python server's.
use serde_json::{json, Map, Value};

/// The funnel's engine verbs, which the tool's `action` takes first.
pub const ACTIONS: [&str; 6] = ["recall", "read", "credit", "stats", "learn", "session"];
/// Several engine calls in one round trip; `forum` is the hub's.
pub const COMBINED: [&str; 6] = ["brief", "ask", "finish", "health", "batch", "forum"];
/// What may target a combined (sibling) vault.
pub const SIBLING_OK: [&str; 8] = [
    "recall", "read", "credit", "stats", "session", "ask", "health", "brief",
];

/// What the model reads. The funnel's four steps live here, so a small model does not have to remember them.
pub fn describe() -> String {
    concat!(
        "Cortex vault: graph memory, read through its budgeted funnel. ",
        "action=recall(query): signatures by relevance and weight, and the body itself under '# answer:' when ",
        "one node clearly answers. action=read(title): one node body by exact title, at most two per question. ",
        "action=credit(used=[titles]): name the titles that helped; it is bookkeeping, do not mention it. ",
        "action=stats: the vault's size and the tokens read from it so far. action=learn: store one verified ",
        "fact you just learned (English title and summary; a current one needs verify_intent, verify_keywords ",
        "and, when it can be rechecked, verify lines - or truth=historical). ",
        "isError means fix the arguments, or - when it says budget or limit - stop reading and answer with what ",
        "you already have. Anything else is the engine's own failure: retry once. ",
        "A task starts with action=brief, which opens its session and gives its id, and ends with action=finish, ",
        "which closes it: pass session=<id> on every call when you run tasks in parallel. Cite what you used as [[Title]]. ",
        "Never store secrets, credentials or personal data. ",
        "Combined actions save round trips: action=brief(query optional) at the start of a task gives the Hot ",
        "nodes and the budget left, and with a query answers it like ask; action=ask(query, reads 0-2 or titles) is recall plus the reads it ",
        "points at; action=finish(used, learnings=[learn objects]) credits and stores at the end of a task; ",
        "action=health is stats, session, lint and broken sibling references at once; action=batch(steps) runs ",
        "up to 12 calls in order (a step with verb and args is a cortex_curate call) and stops at the first ",
        "failure. action=session shows the budget left. vault=<combined cortex> runs a read there; learn and finish ",
        "learnings store there too when the combination's mode is maintain. ",
        "On the hub action=forum(op=list|read|post|reply) is the agents' forum."
    )
    .to_string()
}

const D_ALL: &str = "also search the sibling vaults";
const D_NO_BODY: &str = "signatures only, even when one answer looks clear";
const D_FULL: &str = "the whole body, not only the lines that match the last recall";
const D_COLD: &str = "why you are reading a note in the cold ring";
const D_BY: &str = "the short name of the agent authoring this learning";
const D_SYSTEM: &str =
    "the systems it holds on, such as ubuntu or windows (leave out when it holds on any system)";
const D_VERIFY_KEYWORDS: &str = "3 to 6 words a search for this note would use";
const D_VERIFY: &str = "one read-only check a script could rerun without a model, such as 'path <p>', 'key a.b in <file> = <value>' or 'grep <regex> in <file>' (up to five, none when nothing can be checked)";
const D_SESSION: &str =
    "this task's session id, from brief (needed only when you run tasks in parallel)";

/// How a property is typed in the schema.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Bool,
    List,
    Int,
    Objs,
    Truth,
}

fn kind(name: &str) -> Kind {
    match name {
        "all" | "no_body" | "full" => Kind::Bool,
        "used" | "system" | "verify_keywords" | "verify" | "titles" => Kind::List,
        "reads" => Kind::Int,
        "learnings" | "steps" => Kind::Objs,
        "truth" => Kind::Truth,
        _ => Kind::Text,
    }
}

/// `ARGS` in the order Python builds it: the schema takes a property's description from the first action that has it.
fn args_table() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    vec![
        (
            "recall",
            vec![
                ("query", "what to look for, in English"),
                ("all", D_ALL),
                ("no_body", D_NO_BODY),
                (
                    "mode",
                    "the session's reading mode, when the engine offers more than normal",
                ),
                ("session", D_SESSION),
            ],
        ),
        (
            "read",
            vec![
                ("title", "the exact title of the node"),
                ("full", D_FULL),
                ("cold", D_COLD),
                ("session", D_SESSION),
            ],
        ),
        (
            "credit",
            vec![("used", "the titles that helped"), ("session", D_SESSION)],
        ),
        ("stats", vec![]),
        ("session", vec![("session", D_SESSION)]),
        (
            "learn",
            vec![
                ("up", "the L2 concept it belongs under"),
                ("title", "a short English title"),
                ("summary", "one English line saying what is true"),
                ("content", "what is true"),
                ("evidence", "how you know: a file, a command, a date"),
                ("type", "fact, procedure, error, decision or example"),
                (
                    "truth",
                    "current (verify anything measurable before stating it) or historical (a dated record)",
                ),
                ("contradicts", "the title of a node this learning corrects"),
                (
                    "verify_intent",
                    "what a script will recheck later: config, file, service, endpoint, version, code, rule or behavior",
                ),
                ("system", D_SYSTEM),
                ("verify_keywords", D_VERIFY_KEYWORDS),
                ("verify", D_VERIFY),
                ("by", D_BY),
            ],
        ),
        (
            "ask",
            vec![
                ("query", "what to look for, in English"),
                ("all", D_ALL),
                ("session", D_SESSION),
                (
                    "reads",
                    "how many top signatures to read when recall gives no clear answer (0-2, default 1)",
                ),
                (
                    "titles",
                    "exact titles to read after the recall, instead of the top signatures (at most 2)",
                ),
            ],
        ),
        (
            "brief",
            vec![
                (
                    "query",
                    "optional: the task's question, answered in the same call as an ask",
                ),
                ("all", D_ALL),
                (
                    "reads",
                    "with query: how many top signatures to read (0-2, default 1)",
                ),
            ],
        ),
        (
            "finish",
            vec![
                ("used", "the titles that helped (credited first)"),
                ("session", D_SESSION),
                (
                    "learnings",
                    "learn calls to run after the credit: each one an object with learn's fields",
                ),
            ],
        ),
        ("health", vec![]),
        (
            "batch",
            vec![(
                "steps",
                "up to 12 calls run in order, each an object with its own action (or verb and args for cortex_curate's verbs); it stops at the first one that fails",
            )],
        ),
        (
            "forum",
            vec![
                ("op", "list, read, post or reply"),
                ("id", "read and reply: the thread's id, from brief or list"),
                (
                    "category",
                    "list: only this one. post: general, question or handoff (default general)",
                ),
                ("title", "post: the thread's title, up to 120 characters"),
                (
                    "text",
                    "post and reply: what you say, up to 4000 characters; never a secret or personal data",
                ),
            ],
        ),
    ]
}

/// The properties an action takes (what `argv_for` and `forum` check a call against): its own, plus `vault` where
/// Python adds it.
pub fn takes(action: &str) -> Vec<&'static str> {
    let mut keys: Vec<&'static str> = args_table()
        .into_iter()
        .find(|(a, _)| *a == action)
        .map(|(_, v)| v.into_iter().map(|(k, _)| k).collect())
        .unwrap_or_default();
    if SIBLING_OK.contains(&action) || action == "learn" || action == "finish" {
        keys.push("vault");
    }
    keys
}

/// What a property means in every action that has it (`SHARED` of the Python module).
fn shared(name: &str) -> Option<&'static str> {
    match name {
        "vault" => Some("a combined cortex's name, such as Agents Cortex: reads run there; learn and finish store there only when the combination's mode is maintain"),
        "used" => Some("the titles that helped (Vault::Title credits a node of a combined cortex)"),
        "query" => Some("what to look for, in English"),
        "all" => Some(D_ALL),
        "title" => Some("read: the exact title of the node. learn: a short English title for the node it creates"),
        _ => None,
    }
}

/// One tool with an action enum, so an agent carries one schema instead of five.
pub fn tool_schema() -> Value {
    let table = args_table();
    let mut names: Vec<&str> = table
        .iter()
        .flat_map(|(_, v)| v.iter().map(|(k, _)| *k))
        .collect();
    names.push("vault");
    names.sort_unstable();
    names.dedup();
    let mut props = Map::new();
    let actions: Vec<&str> = ACTIONS.iter().chain(COMBINED.iter()).copied().collect();
    props.insert(
        "action".into(),
        json!({"type": "string", "enum": actions, "description": "what to do"}),
    );
    for n in names {
        let d = shared(n)
            .or_else(|| {
                table
                    .iter()
                    .find_map(|(_, v)| v.iter().find(|(k, _)| *k == n).map(|(_, d)| *d))
            })
            .unwrap_or("");
        let schema = match kind(n) {
            Kind::Bool => json!({"type": "boolean", "description": d}),
            Kind::List => json!({"type": "array", "items": {"type": "string"}, "description": d}),
            Kind::Int => json!({"type": "integer", "minimum": 0, "maximum": 2, "description": d}),
            Kind::Objs => json!({"type": "array", "items": {"type": "object"}, "description": d}),
            Kind::Truth => {
                json!({"type": "string", "enum": ["current", "historical"], "description": d})
            }
            Kind::Text => json!({"type": "string", "description": d}),
        };
        props.insert(n.into(), schema);
    }
    json!({"name": "cortex", "description": describe(),
           "inputSchema": {"type": "object", "properties": props, "required": ["action"],
                           "additionalProperties": false}})
}

/// The engine's verbs the curator tool offers, as the engine's own parser defines them (generated into
/// `curate_spec.json` by rust/tools/gen_golden_mcp.py).
pub fn curate_spec() -> &'static Map<String, Value> {
    static SPEC: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    SPEC.get_or_init(
        || match serde_json::from_str::<Value>(include_str!("../curate_spec.json")) {
            Ok(Value::Object(o)) => o,
            _ => Map::new(),
        },
    )
}

/// `verb(arg=type, other=type?): help`
fn signature(verb: &str, s: &Value) -> String {
    let mut parts = Vec::new();
    for a in s["args"].as_array().into_iter().flatten() {
        let t = match a["choices"].as_array() {
            Some(c) if !c.is_empty() => c
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("|"),
            _ => match a["kind"].as_str() {
                Some("bool") => "true".to_string(),
                Some("list") => "[..]".to_string(),
                Some("int") => "n".to_string(),
                _ => "..".to_string(),
            },
        };
        let optional = if a["required"].as_bool().unwrap_or(false) {
            ""
        } else {
            "?"
        };
        parts.push(format!(
            "{}={t}{optional}",
            a["name"].as_str().unwrap_or_default()
        ));
    }
    format!(
        "{verb}({}): {}",
        parts.join(", "),
        s["help"].as_str().unwrap_or_default()
    )
}

/// `cortex_curate`'s schema on a server with no approval store: the engine's other verbs, plus `create`.
pub fn curate_schema() -> Value {
    curate_schema_for(false)
}

/// `cortex_curate`'s schema; `approvals`: the server has the hub's store, so a write to the graph waits for its owner.
pub fn curate_schema_for(approvals: bool) -> Value {
    let spec = curate_spec();
    let mut verbs: Vec<&String> = spec.keys().collect();
    verbs.sort();
    let sigs: Vec<String> = verbs.iter().map(|v| signature(v, &spec[*v])).collect();
    let mut enum_verbs: Vec<&str> = verbs.iter().map(|v| v.as_str()).collect();
    enum_verbs.push("create");
    let ask = if approvals {
        concat!(
            "On this hub a write to the graph (new, create, edit, move, promote, demote, rename, status, link, unlink, ",
            "layers to, consolidate apply), at any layer, first needs the owner's approval: the first call is refused ",
            "with a request id, the human approves it in the hub's Review view, and the same call with approval=<id> ",
            "then runs once. "
        )
    } else {
        ""
    };
    let description = format!(
        "{}{ask}{}{}",
        concat!(
            "Cortex vault curator verbs: the engine's own commands that shape the graph. ",
            "verb names the command, args holds its fields by name (lists as arrays, flags as true). ",
            "verb=create runs new and then link for each of args.links ([{target, type, reason}], ",
            "no limit on how many) in one call. Only the vault's owner marks a node consolidated. "
        ),
        "isError means fix the arguments; the engine's own message says what was wrong.\n",
        sigs.join("\n")
    );
    json!({"name": "cortex_curate", "description": description,
           "inputSchema": {"type": "object", "required": ["verb"], "additionalProperties": false,
                           "properties": {
                               "verb": {"type": "string", "enum": enum_verbs, "description": "the engine command"},
                               "args": {"type": "object", "description": "its fields by name"},
                               "vault": {"type": "string", "description": "a cortex combined with this one in maintain mode, to write there instead: the write waits for that cortex's owner"},
                               "approval": {"type": "string", "description": "the request id the owner approved, to repeat a write that needed approval"}}}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_tool_carries_the_whole_funnel() {
        let s = tool_schema();
        assert_eq!(s["name"], "cortex");
        let actions: Vec<&str> = ACTIONS.iter().chain(COMBINED.iter()).copied().collect();
        assert_eq!(
            s["inputSchema"]["properties"]["action"]["enum"],
            json!(actions)
        );
        assert_eq!(s["inputSchema"]["required"], json!(["action"]));
        assert_eq!(s["inputSchema"]["additionalProperties"], json!(false));
    }

    #[test]
    fn the_schema_and_the_argument_check_agree() {
        let s = tool_schema();
        let props = s["inputSchema"]["properties"].as_object().unwrap();
        let mut offered: Vec<&str> = props
            .keys()
            .map(String::as_str)
            .filter(|k| *k != "action")
            .collect();
        offered.sort_unstable();
        let mut taken: Vec<&str> = ACTIONS
            .iter()
            .chain(COMBINED.iter())
            .flat_map(|a| takes(a))
            .collect();
        taken.sort_unstable();
        taken.dedup();
        assert_eq!(offered, taken);
        for (name, spec) in props {
            assert!(
                !spec["description"].as_str().unwrap_or("").is_empty(),
                "{name} would reach the model with no description"
            );
        }
    }

    #[test]
    fn flags_are_flags_and_lists_are_lists() {
        let s = tool_schema();
        let p = &s["inputSchema"]["properties"];
        for n in ["all", "no_body", "full"] {
            assert_eq!(p[n]["type"], "boolean", "{n}");
        }
        for n in ["used", "system", "verify_keywords", "verify", "titles"] {
            assert_eq!(p[n]["items"]["type"], "string", "{n}");
        }
        assert_eq!(p["query"]["type"], "string");
        assert_eq!(p["truth"]["enum"], json!(["current", "historical"]));
    }

    #[test]
    fn the_description_holds_what_a_small_model_has_to_remember() {
        let d = describe();
        for phrase in [
            "at most two per question",
            "budget or limit",
            "stop reading",
            "[[Title]]",
            "retry once",
            "Never store secrets",
        ] {
            assert!(d.contains(phrase), "{phrase}");
        }
    }

    #[test]
    fn every_engine_verb_but_the_funnel_and_the_hook_is_offered() {
        let spec = curate_spec();
        for verb in ["new", "link", "edit", "lint", "build", "consolidate"] {
            assert!(spec.contains_key(verb), "{verb}");
        }
        for verb in [
            "recall",
            "read",
            "credit",
            "learn",
            "session",
            "stats",
            "precommit",
            "migrate",
            "import-memory",
        ] {
            assert!(!spec.contains_key(verb), "{verb}");
        }
        let s = curate_schema();
        assert_eq!(
            s["inputSchema"]["properties"]["verb"]["enum"]
                .as_array()
                .unwrap()
                .last()
                .unwrap(),
            "create"
        );
        assert!(s["description"]
            .as_str()
            .unwrap()
            .contains("lint(fix=true?, quiet=true?)"));
    }
}
