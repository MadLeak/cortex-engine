//! The owner's small pages and the text helpers they need, ported from scripts/cortex_hub.py (the sign-in page, the
//! invitation page, `login_next`) and scripts/hub_oauth.py (the agent approval page). The templates are Python's own,
//! written out by rust/tools/gen_golden_hub_pages.py into `assets/`; tests/pages.rs compares every rendering with what
//! Python makes of the same input.
use serde_json::Value;

const LOGIN: &str = include_str!("assets/login.html");
const PASSKEY_LOGIN: &str = include_str!("assets/passkey_login.html");
const APPROVE: &str = include_str!("assets/approve.html");
const CREDIT: &str = include_str!("assets/credit.html");

fn lf(s: &str) -> String {
    s.replace("\r\n", "\n")
}

/// `html.escape(s, quote=True)`.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            c => out.push(c),
        }
    }
    out
}

/// `urllib.parse.unquote`: `%XX` bytes, malformed ones left as they are, the bytes read as UTF-8 with replacement.
pub fn unquote(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if let Some(v) = s
                .get(i + 1..i + 3)
                .filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()))
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `parse_qsl(qs, keep_blank_values=True)`: every pair in order, '+' read as a space.
pub fn parse_qsl(qs: &str) -> Vec<(String, String)> {
    qs.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (unquote(&k.replace('+', " ")), unquote(&v.replace('+', " ")))
        })
        .collect()
}

/// `parse_qs(qs, keep_blank_values=True)`: each key's values in order.
pub fn parse_qs(qs: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for (k, v) in parse_qsl(qs) {
        match out.iter_mut().find(|(ek, _)| *ek == k) {
            Some(slot) => slot.1.push(v),
            None => out.push((k, vec![v])),
        }
    }
    out
}

/// `quote_plus`.
pub fn quote_plus(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `quote(s, safe=...)`: what a `Location` or a challenge header may carry unescaped is up to `safe`.
pub fn quote(s: &str, safe: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"_.-~".contains(&b) || safe.as_bytes().contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `urlencode(pairs)`.
pub fn urlencode(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", quote_plus(k), quote_plus(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Where a sign-in goes back to: only an agent's approval page, never another site, rebuilt from its parsed query so
/// nothing (no CR or LF) reaches the Location header unencoded.
pub fn login_next(n: &str) -> String {
    let (path, sep, query) = match n.split_once('?') {
        Some((p, q)) => (p, true, q),
        None => (n, false, ""),
    };
    if path != "/oauth/authorize" {
        return String::new();
    }
    if sep && !query.is_empty() {
        format!("{path}?{}", urlencode(&parse_qsl(query)))
    } else {
        path.to_string()
    }
}

/// The sign-in page; `back` is where it returns to (see `login_next`), `user` the name to show again.
pub fn login_page(back: &str, user: &str) -> String {
    let hidden = if back.is_empty() {
        String::new()
    } else {
        format!(r#"<input type="hidden" name="next" value="{}">"#, esc(back))
    };
    lf(LOGIN)
        .replace("__CREDIT__", &lf(CREDIT))
        .replace("__USER__", &esc(user))
        .replace("<!--next-->", &hidden)
        .replace("<!--passkey-->", &lf(PASSKEY_LOGIN))
}

fn text<'a>(inv: &'a Value, k: &str) -> Option<&'a str> {
    inv.get(k).and_then(Value::as_str)
}

/// The page an invitation link opens: a name (unless the invitation set one) and a password, twice.
pub fn invite_page(token: &str, inv: Option<&Value>) -> String {
    let min = cortex_hub::users::MIN_PASSWORD;
    let body = match inv {
        None => "<h1>Cortex hub</h1><p class=err>This invitation was used or has expired. Ask the hub's admin for a \
                 new one.</p><p><a href=\"/login\">Sign in</a></p>"
            .to_string(),
        Some(inv) => {
            let name = text(inv, "name").unwrap_or("");
            let truthy_reset = inv.get("reset").is_some_and(|r| match r {
                Value::Null => false,
                Value::Bool(b) => *b,
                Value::String(s) => !s.is_empty(),
                _ => true,
            });
            let what = if truthy_reset {
                format!("Set a new password for <b>{}</b>.", esc(name))
            } else {
                let by = text(inv, "by").filter(|b| !b.is_empty()).unwrap_or("The admin");
                format!(
                    "{} invited you to the Cortex hub. Pick a password to make your account.",
                    esc(by)
                )
            };
            let name_field = if !name.is_empty() {
                format!(
                    r#"<input type="hidden" name="name" value="{n}"><p>Name: <b>{n}</b></p>"#,
                    n = esc(name)
                )
            } else {
                r#"<label>Name <input name="name" autocomplete="username" required autofocus minlength="2" maxlength="40"></label>"#
                    .to_string()
            };
            format!(
                r#"<h1>Cortex hub</h1><p>{what}</p><!--err-->{name_field}<input type="hidden" name="t" value="{t}"><label>Password <input type="password" name="password" autocomplete="new-password" required minlength="{min}"></label><label>Again <input type="password" name="password2" autocomplete="new-password" required minlength="{min}"></label><p>At least {min} characters. A password manager can make and keep one.</p><button type="submit">{button}</button>"#,
                t = esc(token),
                button = if truthy_reset {
                    "Save the password"
                } else {
                    "Make my account"
                }
            )
        }
    };
    let login = lf(LOGIN);
    let start = login
        .find(r#"<form method="post" action="/login">"#)
        .expect("the sign-in page has its form");
    let end = login[start..].find("</form>").expect("and its end") + start + "</form>".len();
    format!(
        r#"{}<form method="post" action="/invite">{body}</form>{}"#,
        &login[..start],
        &login[end..]
    )
    .replace("__CREDIT__", &lf(CREDIT))
}

/// The page an agent's approval asks the owner for: who asks, for which cortex, and where it goes back to. `fields` is
/// the hidden inputs that carry the request through the form.
pub fn approve_page(client: &str, vault: &str, target: &str, fields: &str) -> String {
    lf(APPROVE)
        .replace("__CLIENT__", &esc(client))
        .replace("__VAULT__", &esc(vault))
        .replace("__TARGET__", &esc(target))
        .replace("__FIELDS__", fields)
}
