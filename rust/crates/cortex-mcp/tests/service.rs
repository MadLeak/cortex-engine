//! Cases ported from scripts/test_cortex_mcp.py (HttpTests, TokenTests, ProtocolTests, BriefTests, ModernTests,
//! TaskSessionTests, CombinedTests, CurateTests): an in-process server on an ephemeral port over real vault copies.
mod common;
use common::*;
use cortex_mcp::http::{serve, Hub, Source};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Serves the vaults under `root` on a free localhost port, for the life of the test process.
fn start(root: &Path) -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let hub = Arc::new(Hub::new(
        Source::Root(root.to_path_buf()),
        Duration::from_secs(30),
    ));
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let l = tokio::net::TcpListener::from_std(listener).unwrap();
            let _ = serve(l, hub).await;
        });
    });
    port
}

/// A vault with only a config, named `name`, token `TOKEN`.
fn bare_vault(root: &Path, name: &str, cfg: &str) -> PathBuf {
    let v = root.join(name);
    std::fs::create_dir_all(v.join("_brain").join("state")).unwrap();
    std::fs::write(v.join("_brain").join("config.json"), cfg).unwrap();
    std::fs::write(
        v.join("_brain").join("state").join("mcp.token"),
        format!("{TOKEN}\n"),
    )
    .unwrap();
    v
}

fn tmp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("cortex-mcp-svc-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn call(id: u64, args: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "cortex", "arguments": args}})
}

fn text(r: &Resp) -> String {
    let j = r.json();
    j["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no text in {}", r.body))
        .to_string()
}

fn is_error(r: &Resp) -> bool {
    r.json()["result"]["isError"].as_bool().unwrap()
}

/// A fern copy served, and the port.
fn fern(tag: &str) -> (u16, PathBuf) {
    let (vaults, vault) = fresh_fern(tag);
    (start(&vaults), vault)
}

const FERN: &str = "/mcp/fern-cortex";

#[test]
fn a_vault_is_reached_by_its_slug_and_its_name() {
    let root = tmp("slug");
    bare_vault(&root, "My Cortex", r#"{"vault": "My Cortex"}"#);
    let port = start(&root);
    for path in ["/mcp/my", "/mcp/My%20Cortex"] {
        let r = rpc(port, path, &call(1, json!({"action": "brief"})));
        assert_eq!(r.status, 200, "{path}");
        assert!(text(&r).contains("no MAP.md yet"), "{path}");
    }
    assert_eq!(
        http(port, "GET", "/health", &[], None).json(),
        json!({"ok": true, "vaults": ["My Cortex"]})
    );
}

#[test]
fn by_and_role_come_from_the_query() {
    let root = tmp("role");
    bare_vault(&root, "My Cortex", r#"{"vault": "My Cortex"}"#);
    let port = start(&root);
    let names = |path: &str| -> Vec<String> {
        rpc(
            port,
            path,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        )
        .json()["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(names("/mcp/my?by=codex&role=reader"), ["cortex"]);
    assert_eq!(names("/mcp/my?by=codex"), ["cortex", "cortex_curate"]);
    let init = rpc(
        port,
        "/mcp/my?by=codex",
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
    );
    assert!(init.json()["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("You are codex."));
}

#[test]
fn notifications_are_accepted_with_no_body() {
    let root = tmp("notify");
    bare_vault(&root, "My Cortex", "{}");
    let port = start(&root);
    let r = rpc(
        port,
        "/mcp/my",
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    assert_eq!((r.status, r.body.as_str()), (202, ""));
    let r = rpc(
        port,
        "/mcp/my",
        &json!([{"jsonrpc": "2.0", "method": "notifications/initialized"}]),
    );
    assert_eq!(r.status, 202);
}

#[test]
fn unknown_vault_and_foreign_origin_are_refused_and_a_cortex_localhost_origin_is_local() {
    let root = tmp("origin");
    bare_vault(&root, "My Cortex", "{}");
    let port = start(&root);
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    assert_eq!(rpc(port, "/mcp/nope", &ping).status, 404);
    let with_origin = |o: &str| {
        http(
            port,
            "POST",
            "/mcp/my",
            &[
                ("Authorization".into(), format!("Bearer {TOKEN}")),
                ("Origin".into(), o.into()),
            ],
            Some(&ping.to_string()),
        )
    };
    assert_eq!(with_origin("http://evil.example").status, 403);
    assert_eq!(
        with_origin("http://claude.cortex.localhost:8790").status,
        200
    );
    assert_eq!(with_origin("http://127.0.0.1:1").status, 200);
    assert_eq!(with_origin("https://[::1]:3000").status, 200);
}

#[test]
fn get_is_405_on_a_vault_path_and_404_elsewhere() {
    let root = tmp("get");
    bare_vault(&root, "My Cortex", "{}");
    let port = start(&root);
    let r = http(port, "GET", "/mcp/my", &[], None);
    assert_eq!((r.status, r.header("allow")), (405, Some("POST")));
    assert_eq!(
        http(
            port,
            "GET",
            "/.well-known/oauth-protected-resource",
            &[],
            None
        )
        .status,
        404
    );
    assert_eq!(http(port, "DELETE", "/mcp/my", &[], None).status, 405);
}

#[test]
fn no_token_or_a_wrong_one_is_refused_and_a_new_token_on_disk_replaces_the_old() {
    let root = tmp("token");
    let v = bare_vault(&root, "My Cortex", "{}");
    let port = start(&root);
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string();
    let with = |auth: Option<&str>| {
        let h: Vec<(String, String)> = auth
            .map(|a| vec![("Authorization".to_string(), a.to_string())])
            .unwrap_or_default();
        http(port, "POST", "/mcp/my", &h, Some(&ping))
    };
    assert_eq!(with(None).status, 401);
    assert_eq!(with(Some("Bearer guess")).status, 401);
    assert_eq!(with(Some(TOKEN)).status, 401, "Bearer only");
    let refused = with(None);
    assert_eq!(
        refused.header("www-authenticate"),
        Some("Bearer realm=\"cortex\"")
    );
    assert_eq!(refused.json()["error"]["code"], -32001);
    assert_eq!(with(Some(&format!("Bearer {TOKEN}"))).status, 200);
    std::fs::write(
        v.join("_brain").join("state").join("mcp.token"),
        "rotated-token\n",
    )
    .unwrap();
    assert_eq!(with(Some(&format!("Bearer {TOKEN}"))).status, 401);
    assert_eq!(with(Some("Bearer rotated-token")).status, 200);
}

#[test]
fn the_service_makes_a_token_per_vault_and_keeps_it_out_of_git() {
    let root = tmp("ensure");
    let v = root.join("Fresh Cortex");
    std::fs::create_dir_all(v.join("_brain")).unwrap();
    std::fs::write(v.join("_brain").join("config.json"), "{}").unwrap();
    std::fs::write(v.join(".gitignore"), "_brain/state/sessions/\n").unwrap();
    Hub::new(Source::Root(root.clone()), Duration::from_secs(5)).ensure_tokens();
    let tok = std::fs::read_to_string(v.join("_brain").join("state").join("mcp.token")).unwrap();
    assert!(tok.trim().len() >= 40);
    let gi = std::fs::read_to_string(v.join(".gitignore")).unwrap();
    assert_eq!(
        gi.lines()
            .filter(|l| *l == "_brain/state/mcp.token")
            .count(),
        1
    );
    assert!(gi.lines().any(|l| l == "_brain/state/sessions/"));
}

#[test]
fn protocol_answers() {
    let (port, _) = fern("protocol");
    let msg = |method: &str, params: Value| json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});
    let got = rpc(
        port,
        FERN,
        &msg("initialize", json!({"protocolVersion": "2024-11-05"})),
    )
    .json();
    assert_eq!(got["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(got["result"]["capabilities"], json!({"tools": {}}));
    assert_eq!(got["result"]["serverInfo"]["name"], "cortex");
    let by = rpc(
        port,
        &format!("{FERN}?by=claude-code"),
        &msg("initialize", json!({"protocolVersion": "2025-06-18"})),
    )
    .json();
    let t = by["result"]["instructions"].as_str().unwrap();
    assert!(t.contains("long-term memory: the Cortex vault \"Fern Cortex\""));
    assert!(t.contains("You are claude-code."));
    for step in [
        "action=brief",
        "action=ask",
        "action=finish",
        "commits the learnings under your name",
    ] {
        assert!(t.contains(step), "{step}");
    }
    let reader = rpc(
        port,
        &format!("{FERN}?role=reader"),
        &msg("initialize", json!({"protocolVersion": "2025-06-18"})),
    )
    .json();
    let t = reader["result"]["instructions"].as_str().unwrap();
    assert!(!t.contains("learnings =") && t.contains("action=finish"));
    let unknown = rpc(
        port,
        FERN,
        &msg("initialize", json!({"protocolVersion": "3141-15-92"})),
    )
    .json();
    assert_eq!(unknown["result"]["protocolVersion"], "2025-11-25");
    let e = rpc(port, FERN, &msg("prompts/list", json!({}))).json();
    assert_eq!(e["error"]["code"], -32601);
    assert!(e.get("result").is_none());
    let e = rpc(
        port,
        FERN,
        &json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "vault_read", "arguments": {}}}),
    )
    .json();
    assert_eq!(e["error"]["code"], -32602);
    assert!(e["error"]["message"].as_str().unwrap().contains("cortex"));
    assert_eq!(
        rpc(port, FERN, &msg("ping", json!({}))).json()["result"],
        json!({})
    );
}

#[test]
fn modern_requests_have_no_handshake_and_carry_their_http_status() {
    let (port, _) = fern("modern");
    let meta = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": {}});
    let body =
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {"_meta": meta}});
    let hdr = |extra: &[(&str, &str)]| -> Vec<(String, String)> {
        let mut h = vec![("Authorization".to_string(), format!("Bearer {TOKEN}"))];
        h.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        h
    };
    let r = http(
        port,
        "POST",
        FERN,
        &hdr(&[
            ("MCP-Protocol-Version", "2026-07-28"),
            ("Mcp-Method", "tools/list"),
        ]),
        Some(&body.to_string()),
    );
    assert_eq!(r.status, 200);
    let j = r.json();
    assert_eq!(
        (
            j["result"]["resultType"].as_str(),
            j["result"]["cacheScope"].as_str()
        ),
        (Some("complete"), Some("private"))
    );
    assert!(j["result"]["ttlMs"].as_u64().unwrap() > 0);
    assert_eq!(
        j["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "cortex"
    );
    let r = http(
        port,
        "POST",
        FERN,
        &hdr(&[("MCP-Protocol-Version", "2025-06-18")]),
        Some(&body.to_string()),
    );
    assert_eq!(
        (r.status, r.json()["error"]["code"].as_i64()),
        (400, Some(-32020))
    );
    let unknown =
        json!({"jsonrpc": "2.0", "id": 1, "method": "nope/nothing", "params": {"_meta": meta}});
    let r = http(
        port,
        "POST",
        FERN,
        &hdr(&[("MCP-Protocol-Version", "2026-07-28")]),
        Some(&unknown.to_string()),
    );
    assert_eq!(r.status, 404);
    let discover =
        json!({"jsonrpc": "2.0", "id": 2, "method": "server/discover", "params": {"_meta": meta}});
    let r = http(port, "POST", FERN, &hdr(&[]), Some(&discover.to_string())).json();
    assert!(r["result"]["supportedVersions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "2026-07-28"));
    assert!(r["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("Fern Cortex"));
    // older clients keep their handshake
    let old = rpc(
        port,
        FERN,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
    )
    .json();
    assert!(old["result"].get("resultType").is_none());
}

#[test]
fn brief_gives_the_hot_nodes_and_the_session_and_with_a_query_the_ask() {
    let (port, vault) = fern("brief");
    std::fs::write(
        vault.join("MAP.md"),
        "# MAP\n\n## Hot\nWhat was needed.\n- [[A]] — first\n- [[B]] — second\n\n## How to read\n- [[C]] — not hot\n",
    )
    .unwrap();
    let out = text(&rpc(port, FERN, &call(1, json!({"action": "brief"}))));
    assert!(out.contains("- [[A]] — first\n- [[B]] — second"), "{out}");
    assert!(!out.contains("[[C]]") && !out.contains("## recall"));
    assert!(out.contains("no session open"), "{out}");
    let out = text(&rpc(
        port,
        FERN,
        &call(
            2,
            json!({"action": "brief", "query": "water the ferns", "reads": 0}),
        ),
    ));
    assert!(
        out.contains("## recall\n# recall \"water the ferns\""),
        "{out}"
    );
    assert!(!out.contains("## read "), "reads=0 reads nothing");
    std::fs::remove_file(vault.join("MAP.md")).unwrap();
    assert!(text(&rpc(port, FERN, &call(3, json!({"action": "brief"})))).contains("no MAP.md yet"));
}

#[test]
fn brief_opens_the_task_session_and_finish_closes_it() {
    let (port, vault) = fern("task");
    let path = format!("{FERN}?by=claude-code");
    let got = text(&rpc(
        port,
        &path,
        &call(
            1,
            json!({"action": "brief", "query": "when are the beds watered"}),
        ),
    ));
    let sid = regex::Regex::new(r"This task's session is (s[\w-]+)")
        .unwrap()
        .captures(&got)
        .expect(&got)[1]
        .to_string();
    let task = vault.join("_brain/state/sessions/task-claude-code.json");
    let ptr: Value = serde_json::from_str(&std::fs::read_to_string(&task).unwrap()).unwrap();
    assert_eq!(ptr["sid"], sid.as_str());
    let learning = json!({"up": "Water before 9 am", "title": "Compost is turned weekly",
        "summary": "Compost is turned every week to keep it warm.", "content": "Turn the compost every Sunday.",
        "evidence": "the owner said so on 2026-11-18", "truth": "historical"});
    let r = rpc(
        port,
        &path,
        &call(
            2,
            json!({"action": "finish", "used": ["Water before 9 am"], "learnings": [learning]}),
        ),
    );
    let t = text(&r);
    assert!(!is_error(&r), "{t}");
    assert!(t.contains(&format!("session {sid} closed")), "{t}");
    assert!(!task.exists(), "the pointer goes with the session");
    assert!(
        vault
            .join("Garden Plot/Water before 9 am/Compost is turned weekly.md")
            .is_file(),
        "{t}"
    );
}

#[test]
fn a_forbidden_title_fails_the_whole_finish_before_anything_is_written() {
    let (port, vault) = fern("forbidden");
    let l = |title: &str| json!({"up": "Water before 9 am", "title": title, "summary": "One line.", "content": "C.", "evidence": "E", "truth": "historical"});
    let r = rpc(
        port,
        FERN,
        &call(
            1,
            json!({"action": "finish", "used": ["Water before 9 am"], "learnings": [l("Good title"), l("Bad/title")]}),
        ),
    );
    assert!(is_error(&r));
    let t = text(&r);
    assert!(
        t.contains("learning 2") && t.contains("nothing was stored"),
        "{t}"
    );
    assert!(!vault
        .join("Garden Plot/Water before 9 am/Good title.md")
        .exists());
    assert!(
        !vault.join("_brain/state/usage.jsonl").exists(),
        "nothing was credited either"
    );
}

#[test]
fn a_learning_with_no_concept_is_kept_in_the_inbox() {
    let (port, vault) = fern("inbox");
    let r = rpc(
        port,
        FERN,
        &call(
            1,
            json!({"action": "finish", "learnings": [
        {"up": "Preferences", "title": "The owner prefers VS Code", "summary": "One line.", "content": "C.", "evidence": "E", "truth": "historical"}]}),
        ),
    );
    let t = text(&r);
    assert!(!is_error(&r) && t.contains("captured _inbox/"), "{t}");
    assert!(std::fs::read_dir(vault.join("_inbox"))
        .unwrap()
        .flatten()
        .any(|e| e
            .file_name()
            .to_string_lossy()
            .contains("The owner prefers VS Code")));
}

#[test]
fn ask_is_a_recall_then_the_titles_it_names() {
    let (port, _) = fern("ask");
    let t = text(&rpc(
        port,
        FERN,
        &call(1, json!({"action": "ask", "query": "copper tape slugs"})),
    ));
    assert!(
        t.starts_with("## recall\n# recall \"copper tape slugs\""),
        "{t}"
    );
    assert!(
        t.contains("## read Copper tape kept slugs off bed B\n"),
        "{t}"
    );
    let two = text(&rpc(
        port,
        FERN,
        &call(
            2,
            json!({"action": "ask", "query": "frost", "titles": ["Pests", "Garden Plot"]}),
        ),
    ));
    assert!(
        two.contains("## read Pests") && two.contains("## read Garden Plot"),
        "{two}"
    );
}

#[test]
fn a_batch_runs_in_order_and_stops_at_the_first_failure() {
    let (port, _) = fern("batch");
    let t = text(&rpc(
        port,
        FERN,
        &call(
            1,
            json!({"action": "batch", "steps": [{"action": "recall", "query": "pests"}, {"action": "read", "title": "Pests"}]}),
        ),
    ));
    assert!(
        t.contains("## step 1: recall\n") && t.contains("## step 2: read\n"),
        "{t}"
    );
    let r = rpc(
        port,
        FERN,
        &call(
            2,
            json!({"action": "batch", "steps": [{"action": "read", "title": "No such node"}, {"action": "recall", "query": "pests"}]}),
        ),
    );
    let t = text(&r);
    assert!(
        is_error(&r)
            && t.contains("## step 1: read (failed: the batch stopped here)")
            && !t.contains("## step 2"),
        "{t}"
    );
}

#[test]
fn a_batch_refuses_a_batch_inside_it_and_too_many_steps() {
    let (port, _) = fern("batch2");
    let r = rpc(
        port,
        FERN,
        &call(
            1,
            json!({"action": "batch", "steps": [{"action": "batch", "steps": []}]}),
        ),
    );
    assert!(is_error(&r) && text(&r).contains("never a batch"));
    let many: Vec<Value> = (0..13)
        .map(|_| json!({"action": "recall", "query": "x"}))
        .collect();
    let r = rpc(
        port,
        FERN,
        &call(2, json!({"action": "batch", "steps": many})),
    );
    assert!(
        is_error(&r) && text(&r).contains("at most 12 steps"),
        "{}",
        text(&r)
    );
    let r = rpc(port, FERN, &call(3, json!({"action": "batch"})));
    assert!(text(&r).contains("batch needs steps as a list of objects"));
}

#[test]
fn a_sibling_is_refused_without_an_enabled_group() {
    let (port, _) = fern("sibling");
    for args in [
        json!({"action": "recall", "query": "x", "vault": "Agents Cortex"}),
        json!({"action": "recall", "query": "x", "vault": "../etc"}),
        json!({"action": "recall", "query": "x", "vault": ".hidden"}),
    ] {
        let r = rpc(port, FERN, &call(1, args));
        assert!(is_error(&r), "{}", text(&r));
    }
    let r = rpc(
        port,
        FERN,
        &call(
            2,
            json!({"action": "finish", "used": ["Agents Cortex::Water"]}),
        ),
    );
    assert!(
        text(&r).contains("no vault named Agents Cortex is combined"),
        "{}",
        text(&r)
    );
    // naming its own folder is naming itself
    let r = rpc(
        port,
        FERN,
        &call(
            3,
            json!({"action": "recall", "query": "pests", "vault": "fern-cortex"}),
        ),
    );
    assert!(!is_error(&r), "{}", text(&r));
    // the config's own siblings are not combined here: recall --all is not ported
    let r = rpc(
        port,
        FERN,
        &call(
            4,
            json!({"action": "recall", "query": "pests", "all": true}),
        ),
    );
    assert!(is_error(&r) && text(&r).starts_with("not yet ported in the Rust engine"));
}

#[test]
fn the_curator_tool_checks_its_calls_and_refuses_what_is_not_ported() {
    let (port, _) = fern("curate");
    let cur = |id: u64, args: Value| {
        rpc(
            port,
            FERN,
            &json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "cortex_curate", "arguments": args}}),
        )
    };
    let r = cur(1, json!({"verb": "lint"}));
    assert!(
        is_error(&r) && text(&r) == "not yet ported in the Rust engine: lint",
        "{}",
        text(&r)
    );
    assert!(text(&cur(2, json!({"verb": "explode"})))
        .starts_with("error: verb must be one of: activity, affinity"));
    assert_eq!(
        text(&cur(3, json!({"verb": "lint", "args": {"bogus": 1}}))),
        "error: lint does not take bogus; it takes: fix, quiet"
    );
    assert!(text(&cur(
        4,
        json!({"verb": "status", "args": {"title": "X", "status": "consolidated"}})
    ))
    .contains("only the vault's owner marks a node consolidated"));
    let r = rpc(
        port,
        &format!("{FERN}?role=reader"),
        &json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "cortex_curate", "arguments": {"verb": "lint"}}}),
    );
    assert_eq!(r.json()["error"]["code"], -32602);
}

#[test]
fn the_funnel_works_end_to_end_and_a_spent_budget_says_stop() {
    let (port, vault) = fern("funnel");
    let t = text(&rpc(
        port,
        FERN,
        &call(1, json!({"action": "recall", "query": "slugs in bed B"})),
    ));
    assert!(
        t.starts_with("# recall \"slugs in bed B\" · vault Fern Cortex"),
        "{t}"
    );
    let r = rpc(
        port,
        FERN,
        &call(2, json!({"action": "read", "title": "Soil pH is 6.4"})),
    );
    assert!(!is_error(&r), "{}", text(&r));
    assert!(text(&r).contains("# budget: 1/5 query"), "{}", text(&r));
    let again = rpc(
        port,
        FERN,
        &call(3, json!({"action": "read", "title": "Soil pH is 6.4"})),
    );
    assert!(
        is_error(&again)
            && text(&again).contains("Budget or limit spent: stop reading and answer now.")
    );
    // the read left its bookkeeping where the engine keeps it
    assert!(vault.join("_brain/state/tokens_read.json").is_file());
    let c = text(&rpc(
        port,
        FERN,
        &call(4, json!({"action": "credit", "used": ["Soil pH is 6.4"]})),
    ));
    assert_eq!(c, "credited 1 nodes");
}

#[test]
fn a_verb_the_rust_engine_lacks_answers_not_yet_ported() {
    let (port, _) = fern("unported");
    for (args, what) in [
        (json!({"action": "stats"}), "stats"),
        (json!({"action": "session"}), "session"),
        (json!({"action": "health"}), "health"),
    ] {
        let r = rpc(port, FERN, &call(1, args));
        assert!(
            is_error(&r) && text(&r) == format!("not yet ported in the Rust engine: {what}"),
            "{}",
            text(&r)
        );
    }
    let r = rpc(
        port,
        FERN,
        &call(2, json!({"action": "forum", "op": "list"})),
    );
    assert_eq!(
        text(&r),
        "error: the forum lives on the Cortex hub: this server has none"
    );
}

#[test]
fn two_calls_at_once_each_get_their_one_answer() {
    let (port, _) = fern("threads");
    let handles: Vec<_> = (0..8u64)
        .map(|i| {
            std::thread::spawn(move || {
                (
                    i,
                    rpc(
                        port,
                        FERN,
                        &call(
                            i,
                            json!({"action": "recall", "query": "pests", "no_body": true}),
                        ),
                    ),
                )
            })
        })
        .collect();
    let mut ids = Vec::new();
    for h in handles {
        let (i, r) = h.join().unwrap();
        assert_eq!(r.status, 200);
        assert!(!is_error(&r), "{}", text(&r));
        assert_eq!(r.json()["id"], i, "a reply goes to its own call");
        ids.push(i);
    }
    ids.sort_unstable();
    assert_eq!(ids, (0..8).collect::<Vec<_>>());
}

#[test]
fn a_bad_body_and_a_huge_length_are_400_and_413() {
    let (port, _) = fern("body");
    let h = vec![("Authorization".to_string(), format!("Bearer {TOKEN}"))];
    assert_eq!(http(port, "POST", FERN, &h, Some("{nope")).status, 400);
    let mut h2 = h.clone();
    h2.push(("Content-Length".into(), "99999999".into()));
    let r = http(port, "POST", FERN, &h2, None);
    assert_eq!(r.status, 413, "{}", r.body);
}
