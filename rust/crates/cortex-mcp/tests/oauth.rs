//! OAuth sessions at the service level, ported from scripts/test_hub_oauth.py (DiscoveryTest, FlowTest, RefreshTest,
//! StaticTokenTest, LimiterTest, RegistrationLimitTest). The owner's approval page is the hub's, so a code is issued
//! straight from the store (`Store::new_code`), which is what the page does after the owner's yes.
mod common;
use common::*;
use cortex_mcp::http::{serve, Hub, Source};
use cortex_mcp::sessions::Sessions;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const REDIRECT: &str = "http://localhost:33418/callback";

fn tmp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("cortex-mcp-oauth-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn bare_vault(root: &Path, name: &str) -> PathBuf {
    let v = root.join(name);
    std::fs::create_dir_all(v.join("_brain").join("state")).unwrap();
    std::fs::write(v.join("_brain").join("config.json"), "{}").unwrap();
    std::fs::write(
        v.join("_brain").join("state").join("mcp.token"),
        format!("{TOKEN}\n"),
    )
    .unwrap();
    v
}

/// Two bare vaults, OAuth on; returns the port, the store and the folder.
fn oauth_hub(tag: &str) -> (u16, Arc<cortex_hub::oauth::Store>, PathBuf) {
    let root = tmp(tag);
    bare_vault(&root, "Fern Cortex");
    bare_vault(&root, "Kale Cortex");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let store = Arc::new(cortex_hub::oauth::Store::memory());
    let sessions = Sessions::new(store.clone(), &format!("http://127.0.0.1:{port}"), None);
    let hub = Arc::new(
        Hub::new(Source::Root(root.clone()), Duration::from_secs(30))
            .with_sessions(Arc::new(sessions)),
    );
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let l = tokio::net::TcpListener::from_std(listener).unwrap();
            let _ = serve(l, hub).await;
        });
    });
    (port, store, root)
}

fn post(port: u16, path: &str, ctype: &str, body: &str) -> Resp {
    http(
        port,
        "POST",
        path,
        &[("Content-Type".into(), ctype.into())],
        Some(body),
    )
}

fn form_post(port: u16, form: &str) -> Resp {
    post(
        port,
        "/oauth/token",
        "application/x-www-form-urlencoded",
        form,
    )
}

fn json_post(port: u16, path: &str, v: &Value) -> Resp {
    post(port, path, "application/json", &v.to_string())
}

fn ping(port: u16, vault: &str, bearer: &str) -> Resp {
    http(
        port,
        "POST",
        &format!("/mcp/{vault}"),
        &[
            ("Authorization".into(), format!("Bearer {bearer}")),
            ("Content-Type".into(), "application/json".into()),
        ],
        Some(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string()),
    )
}

fn register(port: u16) -> String {
    let r = json_post(
        port,
        "/oauth/register",
        &json!({"redirect_uris": [REDIRECT], "client_name": "Claude Code"}),
    );
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.header("Pragma"), Some("no-cache"));
    r.json()["client_id"].as_str().unwrap().to_string()
}

fn enc(s: &str) -> String {
    s.replace(':', "%3A").replace('/', "%2F")
}

#[test]
fn discovery_says_where_the_endpoints_are() {
    let (port, _, _) = oauth_hub("discovery");
    let base = format!("http://127.0.0.1:{port}");
    let get = |p: &str| http(port, "GET", p, &[], None);
    let md = get("/.well-known/oauth-authorization-server").json();
    assert_eq!(md["issuer"], base);
    assert_eq!(md["token_endpoint"], format!("{base}/oauth/token"));
    assert_eq!(
        md["registration_endpoint"],
        format!("{base}/oauth/register")
    );
    assert_eq!(md["code_challenge_methods_supported"], json!(["S256"]));
    let pr = get("/.well-known/oauth-protected-resource").json();
    assert_eq!(pr["resource"], base);
    assert_eq!(pr["authorization_servers"], json!([base]));
    let one = get("/.well-known/oauth-protected-resource/mcp/fern").json();
    assert_eq!(one["resource"], format!("{base}/mcp/fern"));
    assert_eq!(one["resource_name"], "Fern Cortex");
    let none = get("/.well-known/oauth-protected-resource/mcp/nope");
    assert_eq!(
        (none.status, none.json()["error"].clone()),
        (404, json!("no such cortex here"))
    );
    // an unauthenticated call is told where to find the metadata
    let r = post(port, "/mcp/fern", "application/json", "{}");
    assert_eq!(r.status, 401);
    assert_eq!(
        r.header("WWW-Authenticate").unwrap(),
        format!(
            "Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource/mcp/fern\""
        )
    );
    assert!(r.json()["error"]["message"]
        .as_str()
        .unwrap()
        .contains("session (OAuth) or its token"));
    // and one with a token nobody knows is told the token is invalid
    let r = ping(port, "fern", "nope");
    assert!(r
        .header("WWW-Authenticate")
        .unwrap()
        .ends_with(", error=\"invalid_token\""));
}

#[test]
fn a_session_goes_from_code_to_access_to_refresh_and_a_leaked_token_ends_it() {
    let (port, store, _) = oauth_hub("flow");
    let cid = register(port);
    let verifier = "v".repeat(40) + "-._~ABC";
    let challenge = cortex_hub::oauth::s256(&verifier);
    let resource = format!("http://127.0.0.1:{port}/mcp/fern");
    let code = store.new_code(&cid, REDIRECT, &challenge, "Fern Cortex", &resource);
    let body = |code: &str| {
        format!(
            "grant_type=authorization_code&client_id={cid}&code={code}&redirect_uri={}&code_verifier={verifier}&resource={}",
            enc(REDIRECT),
            enc(&resource)
        )
    };
    let r = form_post(port, &body(&code));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("Pragma"), Some("no-cache"));
    let pair = r.json();
    let access = pair["access_token"].as_str().unwrap().to_string();
    assert_eq!(
        (pair["token_type"].clone(), pair["expires_in"].clone()),
        (json!("Bearer"), json!(3600))
    );
    // the access token opens its own cortex; the static token still works
    assert_eq!(ping(port, "fern", &access).status, 200);
    assert_eq!(ping(port, "fern", TOKEN).status, 200);
    // a code works once; presenting it again revokes the session it gave
    let again = form_post(port, &body(&code));
    assert_eq!(
        (again.status, again.json()["error"].clone()),
        (400, json!("invalid_grant"))
    );
    assert_eq!(ping(port, "fern", &access).status, 401);
    // a new session: refresh rotates, the retry within the grace gets the same pair
    let code = store.new_code(&cid, REDIRECT, &challenge, "Fern Cortex", &resource);
    let pair = form_post(port, &body(&code)).json();
    let refresh1 = pair["refresh_token"].as_str().unwrap().to_string();
    let rf = |t: &str| format!("grant_type=refresh_token&client_id={cid}&refresh_token={t}");
    let p2 = form_post(port, &rf(&refresh1));
    assert_eq!(p2.status, 200, "{}", p2.body);
    let p2 = p2.json();
    assert_ne!(p2["refresh_token"], json!(refresh1));
    assert_eq!(
        form_post(port, &rf(&refresh1)).json(),
        p2,
        "a retry gets the same pair back"
    );
    let access2 = p2["access_token"].as_str().unwrap();
    assert_eq!(ping(port, "fern", access2).status, 200);
    // the access token of fern, presented at kale, revokes the session
    assert_eq!(ping(port, "kale", access2).status, 401);
    assert_eq!(ping(port, "fern", access2).status, 401);
    // the sessions the owner would list: the first ended by the reuse, the second by the wrong cortex
    let states: Vec<String> = store
        .sessions()
        .iter()
        .map(|s| s["state"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(states, ["revoked", "revoked"]);
}

#[test]
fn a_form_that_is_wrong_is_an_oauth_error() {
    let (port, _, _) = oauth_hub("errors");
    let r = form_post(port, "grant_type=password");
    assert_eq!(
        (r.status, r.json()["error"].clone()),
        (400, json!("unsupported_grant_type"))
    );
    let r = form_post(port, "grant_type=authorization_code&client_id=nope&code=x");
    assert_eq!(
        (r.status, r.json()["error"].clone()),
        (401, json!("invalid_client"))
    );
    let r = json_post(
        port,
        "/oauth/register",
        &json!({"redirect_uris": ["http://example.com/cb"]}),
    );
    assert_eq!(
        (r.status, r.json()["error"].clone()),
        (400, json!("invalid_redirect_uri"))
    );
    let r = post(port, "/oauth/register", "application/json", "{nope");
    assert_eq!(r.status, 400);
}

#[test]
fn unknown_bearers_are_counted_and_a_good_token_always_works() {
    let (port, _, _) = oauth_hub("limiter");
    for _ in 0..5 {
        assert_eq!(ping(port, "fern", "nope").status, 401);
    }
    let blocked = ping(port, "fern", "nope");
    assert_eq!(blocked.status, 429);
    assert!(blocked.header("Retry-After").is_some());
    // an address that is blocked still reaches its cortex with a good token
    assert_eq!(ping(port, "fern", TOKEN).status, 200);
}

#[test]
fn a_static_token_of_another_cortex_is_rotated() {
    let (port, _, root) = oauth_hub("misuse");
    let kale = "kale-secret-token";
    let file = root.join("Kale Cortex/_brain/state/mcp.token");
    std::fs::write(&file, format!("{kale}\n")).unwrap();
    assert_eq!(ping(port, "fern", kale).status, 401);
    let now = std::fs::read_to_string(&file).unwrap();
    assert_ne!(now.trim(), kale, "the leaked static token was rotated");
    assert_eq!(ping(port, "kale", kale).status, 401);
}

#[test]
fn registrations_from_one_address_are_limited() {
    let (port, _, _) = oauth_hub("reglimit");
    for _ in 0..10 {
        register(port);
    }
    let r = json_post(
        port,
        "/oauth/register",
        &json!({"redirect_uris": [REDIRECT]}),
    );
    assert_eq!(
        (r.status, r.json()["error"].clone()),
        (429, json!("slow_down"))
    );
    assert!(r.header("Retry-After").is_some());
}
