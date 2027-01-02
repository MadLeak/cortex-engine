//! The owner's HTTP surface, ported from scripts/test_hub_webauthn.py (HubPasskeyTest), test_hub_users.py (LanPeopleTest),
//! test_hub_oauth.py (FlowTest, OwnerTest, LanOwnerTest, OpenRedirectTest, HardeningTest), test_hub_approvals.py
//! (HubRouteTests) and test_hub_forum.py (HubRouteTests). Every credential is generated for the run.
mod common;
use common::*;
use cortex_hub::oauth::s256;
use cortex_hub::webauthn::{b64u, unb64u_str};
use cortex_hub_http::pages::{parse_qs, quote, urlencode};
use serde_json::{json, Value};

fn enc(pairs: &[(&str, &str)]) -> String {
    urlencode(
        &pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<Vec<_>>(),
    )
}

fn query_of(location: &str) -> Vec<(String, Vec<String>)> {
    parse_qs(location.split_once('?').map_or("", |x| x.1))
}

fn q1(q: &[(String, Vec<String>)], k: &str) -> Option<String> {
    q.iter()
        .find(|(ek, _)| ek == k)
        .and_then(|(_, v)| v.first().cloned())
}

// ---- HubPasskeyTest
fn add_passkey(s: &Site, auth: &Authenticator, cookie: &str, uid: &str) {
    let r = s.api("/api/me/passkeys/options", cookie, &json!({}));
    assert_eq!(r.status, 200, "{}", r.body);
    let o = r.json();
    assert_eq!(o["rp"]["id"], "athena.cortex.home");
    assert_eq!(o["authenticatorSelection"]["userVerification"], "required");
    assert_eq!(
        unb64u_str(o["user"]["id"].as_str().unwrap()).unwrap(),
        uid.as_bytes()
    );
    let cred = auth.create(
        o["challenge"].as_str().unwrap(),
        &s.origin,
        "athena.cortex.home",
    );
    let r = s.api(
        "/api/me/passkeys",
        cookie,
        &json!({"name": "Test key", "credential": cred}),
    );
    assert_eq!(r.status, 200, "{}", r.body);
}

fn passkey_sign_in(s: &Site, auth: &mut Authenticator, uid: &str, origin: &str) -> (Resp, Value) {
    let o = s
        .call("POST", "/login/passkey/options", &[], Some(b""))
        .json();
    let cred = auth.get(
        o["challenge"].as_str().unwrap(),
        origin,
        "athena.cortex.home",
        &b64u(uid.as_bytes()),
    );
    let r = s.call(
        "POST",
        "/login/passkey",
        &[("Content-Type", "application/json")],
        Some(json!({"credential": cred}).to_string().as_bytes()),
    );
    (r, cred)
}

#[test]
fn a_person_adds_a_passkey_signs_in_with_it_sees_devices_and_removes_it() {
    let s = site("passkey", lan);
    let ana = s
        .users
        .accept(
            &s.users
                .invite("Ana", false, Default::default(), "Owner", None)
                .unwrap(),
            "",
            PW,
        )
        .unwrap();
    let mut auth = Authenticator::new();
    let cookie = s.sign_in("Ana", PW);
    add_passkey(&s, &auth, &cookie, &ana.id);
    let me = s.get("/api/me", &cookie).json();
    assert_eq!(me["passkeys"][0]["name"], "Test key");
    assert!(
        me["passkeys"][0].get("key").is_none(),
        "the public key stays on the hub"
    );

    let (r, cred) = passkey_sign_in(&s, &mut auth, &ana.id, &s.origin.clone());
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["go"], "/");
    let pk = r.cookie();
    assert_eq!(s.get("/api/me", &pk).json()["name"], "Ana");

    let replay = s.call(
        "POST",
        "/login/passkey",
        &[("Content-Type", "application/json")],
        Some(json!({"credential": cred}).to_string().as_bytes()),
    );
    assert_eq!(replay.status, 401, "a challenge answers once");
    assert_eq!(
        passkey_sign_in(&s, &mut auth, &ana.id, "https://evil.example")
            .0
            .status,
        401
    );

    // the devices: two sessions, the other one signed out from this one
    let sessions = s.get("/api/me", &pk).json()["sessions"].clone();
    assert_eq!(sessions.as_array().unwrap().len(), 2);
    let other = sessions
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["current"] == false)
        .unwrap();
    let end = format!("/api/me/sessions/{}/end", other["id"].as_str().unwrap());
    assert_eq!(s.api(&end, &pk, &json!({})).status, 200);
    assert_eq!(s.get("/api/me", &cookie).status, 401);

    // removed, it no longer signs in
    let kid = s.get("/api/me", &pk).json()["passkeys"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        s.api(&format!("/api/me/passkeys/{kid}/delete"), &pk, &json!({}))
            .status,
        200
    );
    assert_eq!(
        passkey_sign_in(&s, &mut auth, &ana.id, &s.origin.clone())
            .0
            .status,
        401
    );
}

#[test]
fn a_passkey_needs_an_account_and_is_added_once() {
    let s = site("passkey2", lan);
    let key_admin = s.sign_in_key();
    assert_eq!(
        s.api("/api/me/passkeys/options", &key_admin, &json!({}))
            .status,
        403
    );
    assert_eq!(
        s.api("/api/me/passkeys/options", "", &json!({})).status,
        401
    );
    let ana = s
        .users
        .accept(
            &s.users
                .invite("Ana", false, Default::default(), "Owner", None)
                .unwrap(),
            "",
            PW,
        )
        .unwrap();
    let auth = Authenticator::new();
    let cookie = s.sign_in("Ana", PW);
    add_passkey(&s, &auth, &cookie, &ana.id);
    let o = s
        .api("/api/me/passkeys/options", &cookie, &json!({}))
        .json();
    assert_eq!(o["excludeCredentials"][0]["id"], b64u(&auth.cred_id));
    let cred = auth.create(
        o["challenge"].as_str().unwrap(),
        &s.origin,
        "athena.cortex.home",
    );
    let r = s.api("/api/me/passkeys", &cookie, &json!({"credential": cred}));
    assert_eq!(r.status, 400, "{}", r.body);
}

#[test]
fn the_sign_in_page_offers_a_passkey() {
    let s = site("passkey3", lan);
    let page = s.get("/login", "").body;
    assert!(page.contains("Sign in with a passkey") && page.contains("webauthn"));
}

// ---- LanPeopleTest
#[test]
fn names_and_passwords_sign_in_and_out_and_an_admin_invites() {
    let s = site("people", lan);
    s.users
        .accept(
            &s.users
                .invite("Ben", true, Default::default(), "Owner", None)
                .unwrap(),
            "",
            PW,
        )
        .unwrap();
    assert_eq!(
        s.form("/login", "user=Ben&password=nope+nope+nope", "")
            .status,
        401
    );
    let ben = s.sign_in("Ben", PW);
    assert_eq!(
        s.get("/api/users", &ben).status,
        200,
        "a person made hub admin"
    );
    assert_eq!(
        s.call("POST", "/logout", &[("Cookie", &ben)], Some(b""))
            .status,
        302
    );
    assert_eq!(s.get("/api/me", &ben).status, 401);

    // the access key invites; the link opens without signing in and works once
    let admin = s.sign_in_key();
    let r = s.api(
        "/api/users/invite",
        &admin,
        &json!({"name": "Ana", "roles": {"Kale Cortex": "reviewer"}}),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let link = r.json()["link"].as_str().unwrap().to_string();
    assert!(
        link.starts_with("http://athena.cortex.home:"),
        "{link}: the LAN listener"
    );
    let (path, token) = link
        .split_once("/invite?t=")
        .map(|(_, t)| ("/invite?t=".to_string() + t, t.to_string()))
        .unwrap();
    assert_eq!(s.get(&path, "").status, 200);
    let r = s.form(
        "/invite",
        &enc(&[("t", &token), ("password", PW), ("password2", PW)]),
        "",
    );
    assert_eq!(r.status, 302, "{}", r.body);
    let ana = r.cookie();
    assert_eq!(s.get(&path, "").status, 404, "used once");
    // a reviewer is no admin
    assert_eq!(s.get("/api/users", &ana).status, 403);
    assert_eq!(
        s.api(
            "/api/users/invite",
            &ana,
            &json!({"name": "Eve", "admin": true})
        )
        .status,
        403
    );
    // deleting the account ends its sessions
    let uid = s.get("/api/users", &admin).json()["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["name"] == "Ana")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        s.api(&format!("/api/users/{uid}/delete"), &admin, &json!({}))
            .status,
        200
    );
    assert_eq!(s.get("/api/me", &ana).status, 401);
}

#[test]
fn signing_out_is_a_same_origin_post_and_a_null_origin_is_refused() {
    let s = site("logout", lan);
    let admin = s.sign_in_key();
    let r = s.call(
        "POST",
        "/logout",
        &[("Cookie", &admin), ("Origin", "null")],
        Some(b""),
    );
    assert_eq!(r.status, 403, "an Origin of null is refused");
    assert_eq!(
        s.call("POST", "/logout", &[("Cookie", &admin)], Some(b""))
            .status,
        302
    );
    assert_eq!(s.get("/api/users", &admin).status, 401);
}

#[test]
fn changing_ones_password_ends_the_other_sessions() {
    let s = site("password", lan);
    s.users
        .accept(
            &s.users
                .invite("Cy", false, Default::default(), "Owner", None)
                .unwrap(),
            "",
            PW,
        )
        .unwrap();
    let (cy, other) = (s.sign_in("Cy", PW), s.sign_in("Cy", PW));
    let wrong = json!({"current": "wrong", "new": "x".repeat(12)});
    assert_eq!(s.api("/api/me/password", &cy, &wrong).status, 400);
    let ok = json!({"current": PW, "new": "a new long password"});
    assert_eq!(s.api("/api/me/password", &cy, &ok).status, 200);
    assert_eq!(s.get("/api/me", &cy).status, 200, "this session stays");
    assert_eq!(s.get("/api/me", &other).status, 401, "the others end");
    s.sign_in("Cy", "a new long password");
}

#[test]
fn repeated_failures_block_the_address() {
    let s = site("limit", lan);
    for _ in 0..5 {
        s.form("/login", "user=x&password=y", "");
    }
    let r = s.form("/login", &format!("key={KEY}"), "");
    assert_eq!(r.status, 429);
    assert!(r.header("Retry-After").is_some());
}

#[test]
fn the_gate_refuses_foreign_hosts_strangers_and_cross_site_posts() {
    let s = site("gate", lan);
    let r = request(s.port, "GET", "/login", "evil.example", &[], None);
    assert_eq!(r.status, 421);
    assert_eq!(s.get("/api/me", "").status, 401, "sign in first");
    let r = s.get("/", "");
    assert_eq!((r.status, r.header("Location")), (302, Some("/login")));
    let cookie = s.sign_in_key();
    let r = s.call(
        "POST",
        "/api/forum/post",
        &[("Cookie", &cookie), ("Origin", "http://evil.example")],
        Some(b"{}"),
    );
    assert_eq!(r.status, 403, "cross-site request refused");
    assert_eq!(
        s.call("DELETE", "/api/me", &[("Cookie", &cookie)], None)
            .status,
        405
    );
    // a negative or unreadable Content-Length is refused
    for len in ["-1", "abc"] {
        let r = s.call("POST", "/login", &[("Content-Length", len)], None);
        assert_eq!(r.status, 400, "{len}");
    }
    let big = "a".repeat(9000);
    assert_eq!(s.form("/login", &format!("user={big}"), "").status, 413);
}

#[test]
fn the_sign_in_never_sends_back_a_cr_or_lf() {
    let s = site("crlf", lan);
    let evil = "/oauth/authorize?a=1\r\nSet-Cookie: pwned=1";
    let r = s.form("/login", &enc(&[("key", KEY), ("next", evil)]), "");
    assert_eq!(r.status, 302);
    let blob: String = r
        .headers
        .iter()
        .filter(|(k, _)| !k.eq_ignore_ascii_case("location"))
        .map(|(k, v)| format!("{k}{v}"))
        .collect();
    assert!(!blob.contains("pwned"));
    assert!(!r.header("Location").unwrap().contains('\n'));
    let page = s.get(&format!("/login?next={}", quote(evil, "")), "").body;
    assert!(!page.contains("\r\nSet-Cookie"));
}

// ---- OAuth
const REDIRECT: &str = "http://localhost:33418/callback";

struct Flow {
    cid: String,
    challenge: String,
}

fn flow(s: &Site) -> Flow {
    let reg = s
        .oauth
        .register(&json!({"client_name": "Claude Code", "redirect_uris": [REDIRECT]}))
        .unwrap();
    Flow {
        cid: reg["client_id"].as_str().unwrap().to_string(),
        challenge: s256(&"v".repeat(43)),
    }
}

fn params(s: &Site, f: &Flow, vault: &str) -> Vec<(String, String)> {
    let base = s.owner.mcp_base();
    [
        ("client_id", f.cid.clone()),
        ("redirect_uri", REDIRECT.to_string()),
        ("response_type", "code".to_string()),
        ("code_challenge", f.challenge.clone()),
        ("code_challenge_method", "S256".to_string()),
        ("resource", format!("{base}/mcp/{vault}")),
        ("state", "st-1".to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn approve(
    s: &Site,
    p: &[(String, String)],
    decision: &str,
    cookie: &str,
    origin: Option<&str>,
) -> Resp {
    let mut all = p.to_vec();
    all.push(("csrf".into(), s.owner.csrf.clone()));
    all.push(("decision".into(), decision.into()));
    let mut h = vec![("Content-Type", "application/x-www-form-urlencoded")];
    if !cookie.is_empty() {
        h.push(("Cookie", cookie));
    }
    if let Some(o) = origin {
        h.retain(|_| true);
        h.push(("Origin", o));
        return request(
            s.port,
            "POST",
            "/oauth/authorize",
            &s.host,
            &h,
            Some(urlencode(&all).as_bytes()),
        );
    }
    s.call(
        "POST",
        "/oauth/authorize",
        &h,
        Some(urlencode(&all).as_bytes()),
    )
}

fn replace(p: &[(String, String)], k: &str, v: Option<&str>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = p.iter().filter(|(ek, _)| ek != k).cloned().collect();
    if let Some(v) = v {
        out.push((k.to_string(), v.to_string()));
    }
    out
}

#[test]
fn authorize_refuses_bad_requests_and_the_approval_needs_its_token_and_origin() {
    let s = site("authorize", |_| {});
    let f = flow(&s);
    let base = params(&s, &f, "fern");
    let cases: Vec<(Vec<(String, String)>, &str)> = vec![
        (
            replace(
                &replace(&base, "code_challenge", None),
                "code_challenge_method",
                None,
            ),
            "invalid_request",
        ),
        (
            replace(&base, "code_challenge_method", Some("plain")),
            "invalid_request",
        ),
        (
            replace(&base, "code_challenge_method", None),
            "invalid_request",
        ),
        (replace(&base, "resource", None), "invalid_target"),
        (
            replace(
                &base,
                "resource",
                Some(&format!("{}/mcp", s.owner.mcp_base())),
            ),
            "invalid_target",
        ),
        (
            replace(&base, "resource", Some("https://evil.example/mcp/fern")),
            "invalid_target",
        ),
    ];
    for (p, error) in &cases {
        let r = s.get(&format!("/oauth/authorize?{}", urlencode(p)), "");
        assert_eq!(r.status, 302, "{error}");
        let q = query_of(r.header("Location").unwrap());
        assert_eq!(
            (q1(&q, "error").as_deref(), q1(&q, "state").as_deref()),
            (Some(*error), Some("st-1"))
        );
        assert!(q1(&q, "code").is_none());
        let r = approve(&s, p, "approve", "", None);
        assert!(q1(&query_of(r.header("Location").unwrap_or("")), "code").is_none());
    }
    let unknown = replace(&base, "client_id", Some("nobody"));
    assert_eq!(
        s.get(&format!("/oauth/authorize?{}", urlencode(&unknown)), "")
            .status,
        400
    );
    let evil = replace(&base, "redirect_uri", Some("https://evil.example/cb"));
    assert_eq!(
        s.get(&format!("/oauth/authorize?{}", urlencode(&evil)), "")
            .status,
        400,
        "never redirect elsewhere"
    );
    let other_port = replace(
        &base,
        "redirect_uri",
        Some("http://localhost:50111/callback"),
    );
    let r = s.get(&format!("/oauth/authorize?{}", urlencode(&other_port)), "");
    assert_eq!(r.status, 200, "a loopback redirect on any port");
    assert!(
        r.body.contains("Claude Code") && r.body.contains("Fern Cortex"),
        "{}",
        r.body
    );

    // the page's token, the same origin, and a deny that says so
    let mut stale = base.clone();
    stale.push(("csrf".into(), "stale".into()));
    stale.push(("decision".into(), "approve".into()));
    let h = [("Content-Type", "application/x-www-form-urlencoded")];
    assert_eq!(
        s.call(
            "POST",
            "/oauth/authorize",
            &h,
            Some(urlencode(&stale).as_bytes())
        )
        .status,
        403
    );
    assert_eq!(
        approve(&s, &base, "approve", "", Some("http://evil.example")).status,
        403
    );
    let r = approve(&s, &base, "deny", "", None);
    assert_eq!(r.status, 302);
    assert_eq!(
        q1(&query_of(r.header("Location").unwrap()), "error").as_deref(),
        Some("access_denied")
    );
    let r = approve(&s, &base, "approve", "", None);
    let q = query_of(r.header("Location").unwrap());
    assert!(q1(&q, "code").is_some() && q1(&q, "state").as_deref() == Some("st-1"));
}

#[test]
fn the_owner_lists_and_revokes_sessions() {
    let s = site("sessions", |_| {});
    let f = flow(&s);
    let code = s.oauth.new_code(
        &f.cid,
        REDIRECT,
        &f.challenge,
        "Fern Cortex",
        &format!("{}/mcp/fern", s.owner.mcp_base()),
    );
    let pair = s
        .oauth
        .exchange(
            &[
                ("grant_type", "authorization_code".to_string()),
                ("code", code),
                ("client_id", f.cid.clone()),
                ("redirect_uri", REDIRECT.to_string()),
                ("code_verifier", "v".repeat(43)),
                ("resource", format!("{}/mcp/fern", s.owner.mcp_base())),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
            &|_| Some("Fern Cortex".to_string()),
        )
        .unwrap();
    let r = s.get("/api/oauth", "");
    assert_eq!(r.status, 200);
    let list = r.json()["sessions"].clone();
    let one = &list[0];
    assert_eq!(
        (
            one["client"].as_str(),
            one["vault"].as_str(),
            one["state"].as_str()
        ),
        (Some("Claude Code"), Some("Fern Cortex"), Some("active"))
    );
    assert!(!r.body.contains(pair["access_token"].as_str().unwrap()));
    let revoke = format!("/api/oauth/{}/revoke", one["id"].as_str().unwrap());
    assert_eq!(
        s.call("POST", &revoke, &[], Some(b"{}")).status,
        403,
        "the page's token"
    );
    assert_eq!(s.api(&revoke, "", &json!({})).status, 200);
    assert_eq!(
        s.get("/api/oauth", "").json()["sessions"][0]["state"],
        "revoked"
    );
    assert_eq!(s.api("/api/oauth/nope/revoke", "", &json!({})).status, 404);
}

#[test]
fn on_the_lan_authorize_is_for_the_signed_in_owner_and_comes_back_after_signing_in() {
    let s = site("lanowner", |c| {
        lan(c);
        c.lan_names = vec!["cortex.example.com".into()];
        c.allowed.insert("cortex.example.com".into());
    });
    assert_eq!(s.owner.mcp_base(), "https://cortex.example.com");
    let f = flow(&s);
    let p = params(&s, &f, "kale");
    let path = format!("/oauth/authorize?{}", urlencode(&p));
    let r = s.get(&path, "");
    assert_eq!(
        (r.status, r.header("Location")),
        (
            302,
            Some(format!("/login?next={}", quote(&path, "")).as_str())
        )
    );
    assert_eq!(
        approve(&s, &p, "approve", "", None).status,
        401,
        "not signed in: no approval"
    );
    let page = s.get(&format!("/login?next={}", quote(&path, "")), "").body;
    assert!(page.contains(r#"name="next""#));
    let r = s.form("/login", &enc(&[("key", KEY), ("next", &path)]), "");
    assert_eq!(
        (r.status, r.header("Location")),
        (302, Some(path.as_str())),
        "back to the approval"
    );
    let cookie = r.cookie();
    let r = s.form(
        "/login",
        &enc(&[("key", KEY), ("next", "https://evil.example/")]),
        "",
    );
    assert_eq!(
        r.header("Location"),
        Some("/"),
        "never back to another site"
    );
    assert_eq!(s.get(&path, &cookie).status, 200);
    let fern = params(&s, &f, "mint");
    let r = s.get(&format!("/oauth/authorize?{}", urlencode(&fern)), &cookie);
    assert!(
        r.header("Location")
            .unwrap_or("")
            .contains("invalid_target"),
        "a cortex not on this listener"
    );
    let r = approve(&s, &p, "approve", &cookie, None);
    assert!(r.header("Location").unwrap().contains("code="));
}

#[test]
fn errors_go_back_only_to_a_loopback_redirect_or_after_the_owner_acted() {
    let s = site("redirect", |_| {});
    let reg = s
        .oauth
        .register(&json!({"client_name": "Agent", "redirect_uris": ["https://agent.example/cb"]}))
        .unwrap();
    let f = Flow {
        cid: reg["client_id"].as_str().unwrap().into(),
        challenge: s256(&"v".repeat(43)),
    };
    let p = replace(
        &replace(
            &params(&s, &f, "fern"),
            "redirect_uri",
            Some("https://agent.example/cb"),
        ),
        "code_challenge_method",
        Some("plain"),
    );
    let r = s.get(&format!("/oauth/authorize?{}", urlencode(&p)), "");
    assert_eq!(
        r.status, 400,
        "an error page, not a redirect to whatever https URI was registered"
    );
    assert!(r.header("Location").is_none());
    assert_eq!(approve(&s, &p, "approve", "", None).status, 400);
    let p = replace(&p, "code_challenge_method", Some("S256"));
    let r = approve(&s, &p, "deny", "", None);
    assert_eq!(r.status, 302, "the owner denied it: the client is told");
    assert!(r
        .header("Location")
        .unwrap()
        .starts_with("https://agent.example/cb?error=access_denied"));
}

#[test]
fn without_an_access_key_nobody_is_the_lan_owner() {
    let s = site("nokey", |c| {
        lan(c);
        c.key = None;
    });
    let f = flow(&s);
    let p = params(&s, &f, "kale");
    assert_eq!(
        s.get(&format!("/oauth/authorize?{}", urlencode(&p)), "")
            .status,
        403
    );
}

// ---- approvals and the forum
#[test]
fn the_owner_lists_approves_and_batches_decisions() {
    let s = site("approvals", |_| {});
    let ask = |n: i64| {
        s.approvals
            .ask(
                "Fern Cortex",
                Some("claude"),
                "edit",
                &json!({"title": format!("N{n}")}),
                "L2",
                None,
                &Default::default(),
            )
            .unwrap()
            .id
    };
    let (a, b, c) = (ask(1), ask(2), ask(3));
    let items = s.get("/api/approvals", "").json()["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 3);
    assert!(items[0].get("fp").is_none());
    // a decision needs the page's token
    let h = [("Content-Type", "application/json")];
    let body = json!({"id": a, "decision": "approve"}).to_string();
    assert_eq!(
        s.call("POST", "/api/approvals/decide", &h, Some(body.as_bytes()))
            .status,
        403
    );
    let r = s.api(
        "/api/approvals/decide",
        "",
        &json!({"id": a, "decision": "approve"}),
    );
    assert_eq!(
        (r.status, r.json()["status"].as_str()),
        (200, Some("approved"))
    );
    assert_eq!(
        s.api(
            "/api/approvals/decide",
            "",
            &json!({"id": a, "decision": "deny"})
        )
        .status,
        400,
        "decided once"
    );
    assert_eq!(
        s.api(
            "/api/approvals/decide",
            "",
            &json!({"id": "nope", "decision": "deny"})
        )
        .status,
        404
    );
    assert_eq!(
        s.api("/api/approvals/decide", "", &json!({"decision": "deny"}))
            .status,
        400
    );
    assert_eq!(
        s.api(
            "/api/approvals/decide",
            "",
            &json!({"id": b, "decision": "maybe"})
        )
        .status,
        400
    );
    let r = s.api(
        "/api/approvals/decide-batch",
        "",
        &json!({"decisions": [{"id": b, "decision": "deny"}, {"id": a, "decision": "approve"}, {"id": "nope", "decision": "deny"},
            {"id": c, "decision": "bogus"}]}),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let out = r.json();
    let results: Vec<&str> = out["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["result"].as_str().unwrap())
        .collect();
    assert_eq!(results, ["applied", "already_decided", "lapsed", "error"]);
    assert_eq!(
        out["counts"],
        json!({"applied": 1, "already_decided": 1, "lapsed": 1, "error": 1})
    );
    assert_eq!(
        s.api("/api/approvals/decide-batch", "", &json!({"decisions": []}))
            .status,
        400
    );
    assert_eq!(
        s.api(
            "/api/approvals/decide-batch",
            "",
            &json!({"decisions": "x"})
        )
        .status,
        400
    );
    let many: Vec<Value> = (0..201)
        .map(|_| json!({"id": a, "decision": "deny"}))
        .collect();
    assert_eq!(
        s.api(
            "/api/approvals/decide-batch",
            "",
            &json!({"decisions": many})
        )
        .status,
        400
    );
}

#[test]
fn a_reviewer_on_the_lan_may_not_approve_what_only_an_admin_may() {
    let s = site("approvals2", lan);
    let id = s
        .approvals
        .ask(
            "Kale Cortex",
            Some("claude"),
            "edit",
            &json!({"title": "N"}),
            "L2",
            None,
            &Default::default(),
        )
        .unwrap()
        .id;
    let mut roles = serde_json::Map::new();
    roles.insert("Kale Cortex".into(), json!("reviewer"));
    s.users
        .accept(
            &s.users.invite("Rae", false, roles, "Owner", None).unwrap(),
            "",
            PW,
        )
        .unwrap();
    let rae = s.sign_in("Rae", PW);
    assert_eq!(s.get("/api/approvals", &rae).json()["items"], json!([]));
    assert_eq!(
        s.api(
            "/api/approvals/decide",
            &rae,
            &json!({"id": id, "decision": "approve"})
        )
        .status,
        403
    );
    let admin = s.sign_in_key();
    assert_eq!(
        s.api(
            "/api/approvals/decide",
            &admin,
            &json!({"id": id, "decision": "approve"})
        )
        .status,
        200
    );
}

#[test]
fn the_owner_posts_replies_closes_and_deletes_in_the_forum() {
    let s = site("forum", |_| {});
    let r = s.api(
        "/api/forum/post",
        "",
        &json!({"category": "general", "title": "Hello", "text": "<b>markup</b> stays data"}),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let t = r.json();
    assert_eq!(t["author"], "owner");
    let id = t["id"].as_str().unwrap().to_string();
    let r = s.api(
        "/api/forum/reply",
        "",
        &json!({"id": id, "text": "a reply"}),
    );
    assert_eq!(r.json()["posts"].as_array().unwrap().len(), 2);
    let list = s.get("/api/forum", "").json();
    assert_eq!(list["threads"][0]["posts"], 2);
    assert_eq!(
        list["categories"],
        json!(["general", "question", "handoff", "whats-new"])
    );
    assert_eq!(
        s.get(&format!("/api/forum/thread?id={id}"), "").json()["title"],
        "Hello"
    );
    assert_eq!(s.get("/api/forum/thread?id=nope", "").status, 404);
    assert!(s.api("/api/forum/close", "", &json!({"id": id})).json()["closed"].is_number());
    assert_eq!(
        s.api("/api/forum/reply", "", &json!({"id": id, "text": "x"}))
            .status,
        400,
        "closed"
    );
    assert_eq!(
        s.api("/api/forum/delete", "", &json!({"id": id, "post": 2}))
            .status,
        200
    );
    assert_eq!(
        s.api("/api/forum/delete", "", &json!({"id": id})).status,
        200
    );
    assert_eq!(
        s.api("/api/forum/delete", "", &json!({"id": id})).status,
        404
    );
    assert_eq!(s.api("/api/forum/nothing", "", &json!({})).status, 404);
    // a refused text is a 400 with the reason; writes need the page's token
    let r = s.api(
        "/api/forum/post",
        "",
        &json!({"title": "t", "text": "password: hunter2hunter2hunter2"}),
    );
    assert_eq!(r.status, 400);
    assert!(r.json()["error"].as_str().unwrap().contains("password"));
    let h = [("Content-Type", "application/json")];
    assert_eq!(
        s.call("POST", "/api/forum/post", &h, Some(b"{}")).status,
        403
    );
}

#[test]
fn the_forum_is_the_owners_alone() {
    let s = site("forum2", lan);
    s.users
        .accept(
            &s.users
                .invite("Vic", false, Default::default(), "Owner", None)
                .unwrap(),
            "",
            PW,
        )
        .unwrap();
    let vic = s.sign_in("Vic", PW);
    assert_eq!(s.get("/api/forum", &vic).status, 403);
    assert_eq!(
        s.api("/api/forum/post", &vic, &json!({"title": "t", "text": "x"}))
            .status,
        403
    );
}

// ---- the LAN listener serves the cortexes marked lan over MCP too (`mcp_allows`)
#[test]
fn the_lan_listener_serves_only_the_lan_cortexes_over_mcp() {
    let ping = |s: &Site, vault: &str| {
        request(
            s.port,
            "POST",
            &format!("/mcp/{vault}"),
            &s.host,
            &[
                ("Authorization", "Bearer test-token"),
                ("Content-Type", "application/json"),
            ],
            Some(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
        )
    };
    let s = site("lan-mcp", lan);
    let r = ping(&s, "Fern%20Cortex");
    assert_eq!(r.status, 200, "{}", r.body);
    let r = ping(&s, "Mint%20Cortex");
    assert_eq!(r.status, 404, "{}", r.body);
    assert!(
        r.body.contains("served here: Fern Cortex, Kale Cortex"),
        "{}",
        r.body
    );
    // this machine's listener serves every cortex
    let local = site("local-mcp", |_| {});
    let r = ping(&local, "Mint%20Cortex");
    assert_eq!(r.status, 200, "{}", r.body);
}

// ---- the owner's combinations of cortexes (`/api/bridges`, scripts/cortex_hub.py bridges_post)
#[test]
fn the_owner_combines_cortexes_and_their_configs_follow() {
    let s = site("bridges", |_| {});
    let r = s.get("/api/bridges", "");
    assert_eq!(r.status, 200, "{}", r.body);
    let j = r.json();
    assert_eq!(j["groups"], json!([]));
    assert_eq!(j["available"], true);
    assert_eq!(
        j["vaults"],
        json!(["Fern Cortex", "Kale Cortex", "Mint Cortex"])
    );
    // a write needs the page's token and a same-origin request
    let r = s.call(
        "POST",
        "/api/bridges/create",
        &[("Content-Type", "application/json")],
        Some(br#"{"vaults":["Fern Cortex","Kale Cortex"]}"#),
    );
    assert_eq!((r.status, r.body.as_str()), (403, "stale page: reload it"));
    let r = request(
        s.port,
        "POST",
        "/api/bridges/create",
        &s.host,
        &[
            ("Origin", "http://evil.example"),
            ("X-Cortex-Csrf", &s.owner.csrf),
        ],
        Some(b"{}"),
    );
    assert_eq!(r.status, 403, "{}", r.body);
    // bad input is a 400 with the reason, as Python's ValueError
    let r = s.api(
        "/api/bridges/create",
        "",
        &json!({"vaults": ["Fern Cortex"]}),
    );
    assert_eq!(r.status, 400);
    assert_eq!(
        r.json()["error"],
        "a combination takes at least two different cortexes"
    );
    let r = s.api(
        "/api/bridges/create",
        "",
        &json!({"vaults": ["Fern Cortex", "Ghost"]}),
    );
    assert_eq!(r.json()["error"], "no such cortex in the list");
    let r = s.api(
        "/api/bridges/create",
        "",
        &json!({"vaults": ["Fern Cortex", "Kale Cortex"], "name": "Garden"}),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let g = r.json();
    assert_eq!(
        (g["mode"].as_str(), g["enabled"].as_bool()),
        (Some("read"), Some(false))
    );
    let id = g["id"].as_str().unwrap().to_string();
    let cfg = |v: &str| {
        std::fs::read_to_string(s.root.join(v).join("_brain").join("config.json")).unwrap()
    };
    assert_eq!(cfg("Fern Cortex"), "{}");
    let r = s.api(
        "/api/bridges/enabled",
        "",
        &json!({"id": id, "enabled": true}),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        cfg("Fern Cortex"),
        "{\n  \"siblings\": {\n    \"Kale Cortex\": \"../Kale Cortex\"\n  }\n}\n"
    );
    let r = s.api(
        "/api/bridges/mode",
        "",
        &json!({"id": id, "mode": "maintain"}),
    );
    assert_eq!(r.json()["mode"], "maintain");
    assert_eq!(
        s.get("/api/bridges", "").json()["groups"][0]["mode"],
        "maintain"
    );
    // the MCP hub's store is the same one: the agents obey it
    assert_eq!(
        s.owner
            .mcp
            .as_ref()
            .unwrap()
            .bridges
            .as_ref()
            .unwrap()
            .peers("Fern Cortex")["Kale Cortex"],
        "maintain"
    );
    let r = s.api(
        "/api/bridges/enabled",
        "",
        &json!({"id": id, "enabled": "yes"}),
    );
    assert_eq!(
        (r.status, r.json()["error"].as_str()),
        (400, Some("enabled is true or false"))
    );
    let r = s.api(
        "/api/bridges/enabled",
        "",
        &json!({"id": "br-nope", "enabled": true}),
    );
    assert_eq!(
        (r.status, r.json()["error"].as_str()),
        (404, Some("no such combination"))
    );
    let r = s.api("/api/bridges/frobnicate", "", &json!({"id": id}));
    assert_eq!(r.status, 400);
    // Smart Split is real (tests/split.rs replays it against Python): with no telemetry there is nothing to settle
    let r = s.api("/api/bridges/split-preview", "", &json!({"id": id}));
    assert_eq!((r.status, r.json()["items"].clone()), (200, json!([])));
    let r = s.api("/api/bridges/delete", "", &json!({"id": id}));
    assert_eq!(r.json(), json!({"deleted": id}));
    // what the store added is taken away again (an empty map stays, as Python leaves it)
    assert_eq!(cfg("Fern Cortex"), "{\n  \"siblings\": {}\n}\n");
}

#[test]
fn only_a_hub_admin_combines_cortexes() {
    let s = site("bridges-lan", lan);
    // not signed in on the LAN: the gate answers first
    assert_eq!(s.get("/api/bridges", "").status, 401);
    let cookie = s.sign_in_key();
    let r = s.get("/api/bridges", &cookie);
    assert_eq!(r.status, 200, "{}", r.body);
    // only the vaults marked lan are shown there
    assert_eq!(r.json()["vaults"], json!(["Fern Cortex", "Kale Cortex"]));
}

#[test]
fn nothing_is_said_to_somebody_not_signed_in() {
    let s = site("events-gate", lan);
    assert_eq!(s.get("/api/events", "").status, 401);
}
