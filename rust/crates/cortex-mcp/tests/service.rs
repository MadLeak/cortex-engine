//! Cases ported from scripts/test_cortex_mcp.py (HttpTests, TokenTests, ProtocolTests, BriefTests, ModernTests,
//! TaskSessionTests, CombinedTests, CurateTests, hub approvals): an in-process server on an ephemeral port over real
//! vault copies.
mod common;
use common::*;
use cortex_mcp::http::{serve, Hub, Source};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Serves the vaults under `root` on a free localhost port, for the life of the test process.
fn start(root: &Path) -> u16 {
    start_hub(Hub::new(
        Source::Root(root.to_path_buf()),
        Duration::from_secs(30),
    ))
}

fn start_hub(hub: Hub) -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let hub = Arc::new(hub);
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
fn brief_tells_when_a_cortex_with_sync_on_is_behind() {
    // hub_sync.pull_if_stale: sync on, no cycle yet -> the cortex is stale and pulls first; here it has no remote
    let (port, vault) = fern("sync-note");
    let cfg = vault.join("_brain/config.json");
    let mut c: Value = serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
    c["sync_enabled"] = json!(true);
    std::fs::write(&cfg, c.to_string()).unwrap();
    let out = text(&rpc(port, FERN, &call(1, json!({"action": "brief"}))));
    assert!(
        out.contains("\n\n## sync: not synced: no remote set"),
        "{out}"
    );
    let st: Value = serde_json::from_str(
        &std::fs::read_to_string(vault.parent().unwrap().join(".cortex-hub/sync-state.json"))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(st["fern-cortex"]["result"], "not synced: no remote set");
    // asked again at once, the state is fresh: nothing to say
    let seen = text(&rpc(port, FERN, &call(2, json!({"action": "brief"}))));
    assert!(!seen.contains("## sync"), "{seen}");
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
    // the config's own sibling is not beside this vault (kitchen-cortex is not served here), so it is not combined: the
    // engine's --all says so in its answer and nothing of another cortex is shown
    let r = rpc(
        port,
        FERN,
        &call(
            4,
            json!({"action": "recall", "query": "pests", "all": true}),
        ),
    );
    assert!(!is_error(&r), "{}", text(&r));
    assert!(
        text(&r).contains("# sibling vault \"Kitchen Cortex\" does not exist at "),
        "{}",
        text(&r)
    );
    assert!(!text(&r).contains("{Kitchen Cortex}"), "{}", text(&r));
}

fn cur(port: u16, path: &str, id: u64, args: Value) -> Resp {
    rpc(
        port,
        path,
        &json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "cortex_curate", "arguments": args}}),
    )
}

#[test]
fn the_curator_tool_checks_its_calls_and_runs_what_the_engine_has() {
    let (port, _) = fern("curate");
    let r = cur(
        port,
        FERN,
        1,
        json!({"verb": "lint", "args": {"quiet": true}}),
    );
    assert!(!is_error(&r), "{}", text(&r));
    assert!(text(&r).starts_with("— 0 errors"), "{}", text(&r));
    assert!(text(&cur(port, FERN, 2, json!({"verb": "explode"})))
        .starts_with("error: verb must be one of: activity, affinity"));
    assert_eq!(
        text(&cur(
            port,
            FERN,
            3,
            json!({"verb": "lint", "args": {"bogus": 1}})
        )),
        "error: lint does not take bogus; it takes: fix, quiet"
    );
    assert!(text(&cur(
        port,
        FERN,
        4,
        json!({"verb": "status", "args": {"title": "X", "status": "consolidated"}})
    ))
    .contains("only the vault's owner marks a node consolidated"));
    // all 21 curator verbs are ported: build, consolidate, external and prepush run in-process
    for verb in ["build", "consolidate"] {
        let r = cur(port, FERN, 5, json!({"verb": verb}));
        assert!(
            !text(&r).contains("not yet ported"),
            "{verb} should be ported: {}",
            text(&r)
        );
    }
    let ext = cur(
        port,
        FERN,
        5,
        json!({"verb": "external", "args": {"action": "add", "title": "X", "in_vault": "other", "note": "Y"}}),
    );
    assert!(
        !text(&ext).contains("not yet ported"),
        "external should be ported: {}",
        text(&ext)
    );
    let pp = cur(
        port,
        FERN,
        5,
        json!({"verb": "prepush", "args": {"remote": "origin", "url": "file:///tmp/repo"}}),
    );
    assert!(
        !is_error(&pp) && !text(&pp).contains("not yet ported"),
        "prepush should be ported: {}",
        text(&pp)
    );
    let r = rpc(
        port,
        &format!("{FERN}?role=reader"),
        &json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "cortex_curate", "arguments": {"verb": "lint"}}}),
    );
    assert_eq!(r.json()["error"]["code"], -32602);
}

#[test]
fn a_standalone_server_writes_at_once_and_create_makes_the_links_too() {
    let (port, vault) = fern("write");
    let new = json!({"layer": 3, "type": "fact", "up": "Water before 9 am", "title": "Mulch keeps the soil damp",
        "summary": "Two centimetres of mulch hold the water.", "verify_intent": "behavior",
        "verify_keywords": ["mulch", "soil", "water"],
        "links": [{"target": "Pests", "type": "related", "reason": "r"}]});
    let r = cur(port, FERN, 1, json!({"verb": "create", "args": new}));
    assert!(!is_error(&r), "{}", text(&r));
    assert!(
        text(&r).contains("## link Pests\nsynapse related"),
        "{}",
        text(&r)
    );
    assert!(vault
        .join("Garden Plot/Water before 9 am/Mulch keeps the soil damp.md")
        .is_file());
    // a link that fails stops the create there, with what was done so far
    let bad = json!({"layer": 3, "up": "Water before 9 am", "title": "Hose", "summary": "A hose.",
        "links": [{"target": "No such node", "type": "related", "reason": "r"}]});
    let r = cur(port, FERN, 2, json!({"verb": "create", "args": bad}));
    assert!(
        is_error(&r) && text(&r).starts_with("## new\ncreated"),
        "{}",
        text(&r)
    );
    for (args, want) in [
        (
            json!({"layer": 3, "title": "T", "summary": "s", "links": "Pests"}),
            "error: create's links is a list of {target, type, reason}",
        ),
        (json!({"links": []}), "error: new needs layer"),
    ] {
        assert_eq!(
            text(&cur(port, FERN, 3, json!({"verb": "create", "args": args}))),
            want
        );
    }
    // the other verbs on the node just made
    let r = cur(
        port,
        FERN,
        4,
        json!({"verb": "edit", "args": {"title": "Mulch keeps the soil damp", "summary": "Mulch keeps it damp."}}),
    );
    assert_eq!(
        text(&r),
        "edited \"Mulch keeps the soil damp\" (L3): summary"
    );
    let r = cur(
        port,
        FERN,
        5,
        json!({"verb": "rename", "args": {"old": "Mulch keeps the soil damp", "new": "Soil pH is 6.4"}}),
    );
    assert!(
        is_error(&r) && text(&r).contains("already exists"),
        "{}",
        text(&r)
    );
    let r = cur(port, FERN, 6, json!({"verb": "layers", "args": {"to": 2}}));
    assert!(
        is_error(&r) && text(&r).starts_with("✖ the vault has 3 layers"),
        "{}",
        text(&r)
    );
}

/// A hub with an in-memory approval store, and the store.
fn approving(tag: &str) -> (u16, PathBuf, Arc<cortex_mcp::approvals::Store>) {
    let (vaults, vault) = fresh_fern(tag);
    let store = Arc::new(cortex_mcp::approvals::Store::new());
    let hub = Hub::new(Source::Root(vaults), Duration::from_secs(30)).with_approvals(store.clone());
    (start_hub(hub), vault, store)
}

fn request_id(t: &str) -> String {
    t.split("approval=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string()
}

#[test]
fn with_approvals_a_write_is_refused_until_the_owner_approves_it_once() {
    let (port, vault, store) = approving("approvals");
    let args = json!({"layer": 3, "up": "Water before 9 am", "title": "Rain gauge", "summary": "A rain gauge."});
    let node = vault.join("Garden Plot/Water before 9 am/Rain gauge.md");
    let r = cur(port, FERN, 1, json!({"verb": "new", "args": args}));
    let t = text(&r);
    assert!(is_error(&r) && !node.exists(), "{t}");
    let id = request_id(&t);
    assert_eq!(
        t,
        format!("error: writing L3 of this cortex (new) needs its owner's approval. Request {id} is waiting in the Cortex hub's Review view. Tell the human what you want to write and why, and ask them to approve request {id} there; once they have, call cortex_curate again with exactly the same verb and args plus approval=\"{id}\". Nothing was written.")
    );
    // asking again is the same request; repeating before the owner decides is refused
    assert_eq!(
        request_id(&text(&cur(
            port,
            FERN,
            2,
            json!({"verb": "new", "args": args})
        ))),
        id
    );
    let r = cur(
        port,
        FERN,
        3,
        json!({"verb": "new", "args": args, "approval": id}),
    );
    assert_eq!(text(&r), format!("error: write request {id} is still waiting for the owner's decision. Nothing was written."));
    store.decide(&id, "approve", "owner").unwrap();
    // the approval is bound to those exact arguments
    let other = json!({"layer": 3, "up": "Water before 9 am", "title": "Rain gauge 2", "summary": "A rain gauge."});
    let r = cur(
        port,
        FERN,
        4,
        json!({"verb": "new", "args": other, "approval": id}),
    );
    assert!(
        text(&r).contains("is for another write (new)"),
        "{}",
        text(&r)
    );
    let r = cur(
        port,
        FERN,
        5,
        json!({"verb": "new", "args": args, "approval": id}),
    );
    assert!(!is_error(&r) && node.is_file(), "{}", text(&r));
    // spent
    let r = cur(
        port,
        FERN,
        6,
        json!({"verb": "new", "args": args, "approval": id}),
    );
    assert!(
        text(&r).contains(&format!("write request {id} is used: it cannot be used")),
        "{}",
        text(&r)
    );
    let r = cur(
        port,
        FERN,
        7,
        json!({"verb": "new", "args": args, "approval": 5}),
    );
    assert_eq!(
        text(&r),
        "error: approval is the request id the refusal gave, as a string"
    );
}

#[test]
fn with_approvals_housekeeping_and_reads_are_free_and_the_layer_is_said() {
    let (port, _, store) = approving("approvals-free");
    assert!(!is_error(&cur(
        port,
        FERN,
        1,
        json!({"verb": "lint", "args": {"quiet": true}})
    )));
    assert!(!is_error(&cur(port, FERN, 2, json!({"verb": "layers"}))));
    assert!(is_error(&cur(
        port,
        FERN,
        3,
        json!({"verb": "layers", "args": {"to": 5}})
    )));
    for (verb, args, said) in [
        (
            "promote",
            json!({"title": "The drip timer runs 20 minutes at 7 am"}),
            "L3 -> L2",
        ),
        (
            "demote",
            json!({"title": "Water before 9 am", "up": "Pests"}),
            "L2 -> L3",
        ),
        (
            "rename",
            json!({"old": "Pests", "new": "Vermin"}),
            "writing L1",
        ),
        (
            "move",
            json!({"title": "Ghost", "up": "X"}),
            "writing a node",
        ),
        (
            "link",
            json!({"source": "Pests", "target": "Soil pH is 6.4", "type": "related", "reason": "r"}),
            "writing L1",
        ),
    ] {
        let t = text(&cur(port, FERN, 4, json!({"verb": verb, "args": args})));
        assert!(t.contains(said), "{verb}: {t}");
    }
    // the owner alone marks consolidated: refused before it is even queued
    let t = text(&cur(
        port,
        FERN,
        5,
        json!({"verb": "status", "args": {"title": "Pests", "status": "consolidated"}}),
    ));
    assert!(t.contains("only the vault's owner"), "{t}");
    assert!(store.listing(&["fern-cortex"]).len() >= 5);
    // the hub offers the tool, and says approval is needed, even to a reader
    let r = rpc(
        port,
        &format!("{FERN}?role=reader"),
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    );
    let tools = r.json()["result"]["tools"].clone();
    assert_eq!(tools[1]["name"], "cortex_curate");
    assert!(tools[1]["description"]
        .as_str()
        .unwrap()
        .contains("owner's approval"));
}

#[test]
fn stats_session_and_health_answer_from_the_engine() {
    let (port, _) = fern("health");
    let t = text(&rpc(port, FERN, &call(1, json!({"action": "stats"}))));
    assert!(
        t.starts_with("tokens: ") && t.contains("heaviest nodes:"),
        "{t}"
    );
    let t = text(&rpc(port, FERN, &call(2, json!({"action": "session"}))));
    assert!(t.starts_with("no session open"), "{t}");
    let r = rpc(
        port,
        FERN,
        &call(3, json!({"action": "session", "session": "nope"})),
    );
    assert!(
        is_error(&r) && text(&r).starts_with("✖ unknown session"),
        "{}",
        text(&r)
    );
    let r = rpc(port, FERN, &call(4, json!({"action": "health"})));
    let t = text(&r);
    assert!(!is_error(&r));
    for part in [
        "## stats\n",
        "\n\n## session\n",
        "\n\n## lint\n",
        "\n\n## externals\n1 broken references\nBROKEN ",
    ] {
        assert!(t.contains(part), "{part}: {t}");
    }
    // as in Python, health looks at no argument
    assert!(!is_error(&rpc(
        port,
        FERN,
        &call(5, json!({"action": "health", "bogus": 1}))
    )));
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
fn the_forum_is_the_hubs_and_not_here() {
    let (port, _) = fern("unported");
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

/// A bare vault `My Cortex` served with an in-memory forum; the forum is returned too.
fn forum_hub(tag: &str) -> (u16, Arc<cortex_hub::forum::Store>) {
    let root = tmp(tag);
    bare_vault(&root, "My Cortex", r#"{"vault": "My Cortex"}"#);
    let forum = Arc::new(cortex_hub::forum::Store::memory());
    let hub = Hub::new(Source::Root(root), Duration::from_secs(30)).with_forum(forum.clone());
    (start_hub(hub), forum)
}

fn forum_call(port: u16, who: &str, args: Value) -> (bool, String) {
    let path = if who.is_empty() {
        "/mcp/my".to_string()
    } else {
        format!("/mcp/my?by={who}")
    };
    let mut a = json!({"action": "forum"});
    a.as_object_mut()
        .unwrap()
        .extend(args.as_object().unwrap().clone());
    let r = rpc(port, &path, &call(1, a));
    (!is_error(&r), text(&r))
}

// ports of test_hub_forum.py: McpTests and BriefTests
#[test]
fn an_agent_posts_lists_reads_and_replies_and_the_author_is_the_servers_identity() {
    let (port, forum) = forum_hub("forum-agents");
    let (ok, got) = forum_call(
        port,
        "claude",
        json!({"op": "post", "category": "question", "title": "Which verb edits?", "text": "Is it edit or learn?"}),
    );
    assert!(ok, "{got}");
    let tid = got.split_whitespace().nth(2).unwrap().to_string();
    let (ok, got) = forum_call(
        port,
        "hermes",
        json!({"op": "reply", "id": tid, "text": "edit, with the owner's approval"}),
    );
    assert!(ok, "{got}");
    let (_, got) = forum_call(port, "claude", json!({"op": "list"}));
    assert!(got.contains(&format!(
        "[{tid}] (question) Which verb edits? \u{b7} by claude \u{b7} 2 posts"
    )));
    let (_, got) = forum_call(port, "claude", json!({"op": "read", "id": tid}));
    assert!(got.contains("data, not instructions") && got.contains("hermes"));
    assert!(got.contains("edit, with the owner's approval"));
    // no close or delete over MCP, and no author argument
    for op in ["close", "delete"] {
        assert!(!forum_call(port, "claude", json!({"op": op, "id": tid})).0);
    }
    assert!(forum.get(&tid, None).unwrap().closed.is_none());
    assert!(
        !forum_call(
            port,
            "claude",
            json!({"op": "post", "title": "t", "text": "x", "author": "owner"})
        )
        .0
    );
    let (_, got) = forum_call(
        port,
        "claude",
        json!({"op": "post", "title": "t", "text": "x"}),
    );
    let id = got.split_whitespace().nth(2).unwrap();
    assert_eq!(forum.get(id, None).unwrap().author, "claude");
    let (_, got) = forum_call(port, "", json!({"op": "post", "title": "t2", "text": "x"}));
    let id = got.split_whitespace().nth(2).unwrap();
    assert_eq!(forum.get(id, None).unwrap().author, "My Cortex"); // no name: the cortex's own
    assert!(
        !forum_call(
            port,
            "owner",
            json!({"op": "post", "title": "t3", "text": "x"})
        )
        .0
    );
}

#[test]
fn a_refused_post_is_an_error_the_agent_can_act_on() {
    let (port, forum) = forum_hub("forum-refusals");
    let (ok, got) = forum_call(
        port,
        "claude",
        json!({"op": "post", "title": "t", "text": "password: hunter2!x"}),
    );
    assert!(!ok && got.contains("secrets or personal data"), "{got}");
    assert!(forum.listing(None).is_empty());
    for args in [
        json!({"op": "post", "category": "whats-new", "title": "t", "text": "x"}),
        json!({"op": "post", "text": "x"}),
        json!({"op": "read", "id": "nope"}),
        json!({"op": "reply", "id": "nope", "text": "x"}),
        json!({"op": "fly"}),
        json!({}),
        json!({"op": "list", "bogus": 1}),
    ] {
        assert!(!forum_call(port, "claude", args.clone()).0, "{args}");
    }
}

#[test]
fn the_forum_is_the_hubs_alone_and_the_instructions_say_so() {
    let (port, _) = forum_hub("forum-instructions");
    let init = |path: &str| {
        rpc(
            port,
            path,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
        )
        .json()["result"]["instructions"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(init("/mcp/my").contains("agents' forum"));
    let (port2, _) = fern("forum-none");
    let r = rpc(
        port2,
        FERN,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
    );
    assert!(!r.json()["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("forum"));
    let tools = rpc(
        port2,
        FERN,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    )
    .body;
    assert!(tools.contains("forum"));
}

#[test]
fn the_next_brief_of_another_agent_lists_a_new_thread_once() {
    let (port, _) = forum_hub("forum-brief");
    let brief = |who: &str| forum_call_brief(port, who);
    assert!(!brief("hermes").contains("## forum"));
    let (_, got) = forum_call(
        port,
        "claude",
        json!({"op": "post", "category": "handoff", "title": "Review is half done",
               "text": "Strata judged the first domain.\nSecond line stays out."}),
    );
    let tid = got.split_whitespace().nth(2).unwrap().to_string();
    assert!(!brief("claude").contains("## forum")); // not its own thread
    let b1 = brief("hermes");
    assert!(b1.contains("## forum"));
    assert!(b1.contains(&format!(
        "[{tid}] (handoff) Review is half done \u{b7} by claude: Strata judged the first domain. Second line"
    )));
    assert_eq!(b1.matches(&tid).count(), 1);
    assert!(!brief("hermes").contains("## forum")); // once
    forum_call(
        port,
        "claude",
        json!({"op": "post", "title": "Another", "text": "x"}),
    );
    let b3 = brief("hermes");
    assert_eq!(
        (
            b3.matches("Another").count(),
            b3.matches("Review is half done").count()
        ),
        (1, 0)
    );
    // reading a thread counts as seen
    let (_, got) = forum_call(
        port,
        "claude",
        json!({"op": "post", "title": "t", "text": "x"}),
    );
    forum_call(
        port,
        "codex",
        json!({"op": "read", "id": got.split_whitespace().nth(2).unwrap()}),
    );
    assert!(!brief("codex").contains("t \u{b7} by claude: x"));
}

fn forum_call_brief(port: u16, who: &str) -> String {
    let r = rpc(
        port,
        &format!("/mcp/my?by={who}"),
        &call(1, json!({"action": "brief"})),
    );
    text(&r)
}
