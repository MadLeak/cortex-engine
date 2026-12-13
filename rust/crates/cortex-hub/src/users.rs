//! People on the hub: accounts, a role on each cortex, invitations and browser sessions that survive a restart. Ported
//! from scripts/hub_users.py; rust/tests/users.rs replays what Python answered and the users.json it left on disk
//! (rust/tools/gen_golden_users.py), so the two read and write the very same file.
//!
//! Sign-in is a passkey (its public key, counter and name are kept with the account) or a name and a password (scrypt,
//! N=2^14, r=8, p=1, in the `scrypt$n$r$p$salt$hash` form Python writes). An invitation is a one-use link valid for
//! `INVITE_HOURS`. Session, invitation and password secrets are kept only as hashes in users.json, which is re-read when
//! another process changed it.
use crate::pyjson::dumps_ascii;
use crate::webauthn::{b64u, py_repr, unb64u_str};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Mutex;
use subtle::ConstantTimeEq;

pub const ROLES: [&str; 4] = ["viewer", "reviewer", "editor", "admin"];
/// The lowest role that has each right.
pub const RIGHTS: [(&str, usize); 4] = [("view", 0), ("review", 1), ("settings", 2), ("manage", 3)];
pub const SESSION_LIFE: f64 = 30.0 * 86400.0;
pub const SESSION_IDLE: f64 = 14.0 * 86400.0;
pub const INVITE_HOURS: f64 = 48.0;
pub const SAVE_EVERY: f64 = 60.0;
pub const MIN_PASSWORD: usize = 10;
pub const MAX_PASSWORD: usize = 256;
pub const MAX_PASSKEYS: usize = 10;
pub const KEY_ID: &str = "key";
const SCRYPT: (u8, u32, u32) = (14, 8, 1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserError(pub String);

impl std::fmt::Display for UserError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UserError {}

type Res<T> = Result<T, UserError>;

fn err<T>(m: impl Into<String>) -> Res<T> {
    Err(UserError(m.into()))
}

pub type Clock = Box<dyn Fn() -> f64 + Send + Sync>;

/// Where the store gets its randomness: `token_urlsafe(n)`, `token_hex(n)` and `token_bytes(n)` of Python's `secrets`.
pub struct Source {
    pub urlsafe: Box<dyn Fn(usize) -> String + Send + Sync>,
    pub hex: Box<dyn Fn(usize) -> String + Send + Sync>,
    pub bytes: Box<dyn Fn(usize) -> Vec<u8> + Send + Sync>,
}

fn random(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("the operating system has a random source");
    b
}

impl Source {
    pub fn system() -> Source {
        Source {
            urlsafe: Box::new(|n| b64u(&random(n))),
            hex: Box::new(|n| random(n).iter().map(|b| format!("{b:02x}")).collect()),
            bytes: Box::new(random),
        }
    }
}

fn now_system() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn sha(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn scrypt_of(pw: &str, salt: &[u8], (log_n, r, p): (u8, u32, u32), len: usize) -> Option<Vec<u8>> {
    // hashlib.scrypt refuses what needs more than 32 MiB (OpenSSL's default): so does this
    if len == 0 || log_n > 40 || 128u128 * r as u128 * (1u128 << log_n) > 32 * 1024 * 1024 {
        return None;
    }
    let params = scrypt::Params::new(log_n, r, p).ok()?;
    let mut out = vec![0u8; len];
    scrypt::scrypt(pw.as_bytes(), salt, &params, &mut out).ok()?;
    Some(out)
}

/// `scrypt$n$r$p$salt$hash`, as Python writes it.
pub fn hash_password(pw: &str, salt: &[u8]) -> String {
    let dk = scrypt_of(pw, salt, SCRYPT, 32).expect("scrypt of the standard cost");
    format!(
        "scrypt${}${}${}${}${}",
        1u64 << SCRYPT.0,
        SCRYPT.1,
        SCRYPT.2,
        b64u(salt),
        b64u(&dk)
    )
}

pub fn check_password(pw: &str, stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    let [kind, n, r, p, salt, dk] = parts[..] else {
        return false;
    };
    if kind != "scrypt" {
        return false;
    }
    let (Ok(n), Ok(r), Ok(p)) = (n.parse::<u64>(), r.parse::<u32>(), p.parse::<u32>()) else {
        return false;
    };
    if n < 2 || !n.is_power_of_two() {
        return false;
    }
    let (Ok(salt), Ok(dk)) = (unb64u_str(salt), unb64u_str(dk)) else {
        return false;
    };
    match scrypt_of(pw, &salt, (n.trailing_zeros() as u8, r, p), dk.len()) {
        Some(got) => got.ct_eq(&dk).into(),
        None => false,
    }
}

pub fn password_ok(pw: &str) -> Res<&str> {
    let n = pw.chars().count();
    if !(MIN_PASSWORD..=MAX_PASSWORD).contains(&n) {
        return err(format!(
            "a password of {MIN_PASSWORD} to {MAX_PASSWORD} characters"
        ));
    }
    Ok(pw)
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// `{cortex: role}`, every role one of `ROLES`; with `vaults`, every cortex one of them.
pub fn clean_roles(roles: &Value, vaults: Option<&BTreeSet<String>>) -> Res<Map<String, Value>> {
    let Value::Object(roles) = roles else {
        return err("roles: an object of cortex: role");
    };
    let mut out = Map::new();
    for (v, role) in roles {
        if !truthy(Some(role)) {
            continue;
        }
        if !role.as_str().is_some_and(|r| ROLES.contains(&r)) {
            return err(format!(
                "role {}: one of {}",
                py_repr(role),
                ROLES.join(", ")
            ));
        }
        if vaults.is_some_and(|names| !names.contains(v)) {
            return err(format!("no cortex {}", py_repr(&Value::String(v.clone()))));
        }
        out.insert(v.clone(), role.clone());
    }
    Ok(out)
}

/// A signed-in person: who they are and what they may do.
#[derive(Debug, Clone, PartialEq)]
pub struct Principal {
    pub id: String,
    pub name: String,
    pub admin: bool,
    pub roles: Map<String, Value>,
}

impl Principal {
    pub fn to_value(&self) -> Value {
        json!({"id": self.id, "name": self.name, "admin": self.admin, "roles": self.roles})
    }
}

/// Whether a signed-in person has `right` on `vault`; with no vault, only a hub admin does.
pub fn allows(who: Option<&Principal>, right: &str, vault: Option<&str>) -> bool {
    let Some(who) = who else { return false };
    if who.admin {
        return true;
    }
    let Some(vault) = vault else { return false };
    let need = RIGHTS.iter().find(|(r, _)| *r == right).map(|(_, n)| *n);
    let role = who
        .roles
        .get(vault)
        .and_then(Value::as_str)
        .and_then(|r| ROLES.iter().position(|x| *x == r));
    matches!((role, need), (Some(have), Some(need)) if have >= need)
}

fn principal(user: &Value, uid: &str) -> Principal {
    Principal {
        id: uid.to_string(),
        name: user["name"].as_str().unwrap_or("").to_string(),
        admin: truthy(user.get("admin")),
        roles: match user.get("roles") {
            Some(Value::Object(r)) => r.clone(),
            _ => Map::new(),
        },
    }
}

fn num(v: Option<&Value>) -> f64 {
    v.and_then(Value::as_f64).unwrap_or(0.0)
}

fn last_of(s: &Value) -> f64 {
    s.get("last")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| num(s.get("created")))
}

fn or_empty_object(v: Option<&Value>) -> Value {
    match v {
        Some(r) if truthy(Some(r)) => r.clone(),
        _ => json!({}),
    }
}

/// Python's `NAME.fullmatch`: `[A-Za-z0-9][A-Za-z0-9 ._@-]{1,39}`.
pub fn name_ok(n: &str) -> bool {
    let c: Vec<char> = n.chars().collect();
    (2..=40).contains(&c.len())
        && c[0].is_ascii_alphanumeric()
        && c[1..]
            .iter()
            .all(|x| x.is_ascii_alphanumeric() || " ._@-".contains(*x))
}

const NAME_RULE: &str = "a name of 2 to 40 letters, digits, spaces or . _ @ -";

#[derive(Default)]
struct Inner {
    users: Map<String, Value>,
    invites: Map<String, Value>,
    sessions: Map<String, Value>,
    stamp: Option<(u128, u64)>,
    saved_at: f64,
}

/// users.json: `{"users": {id: user}, "invites": {sha(token): invite}, "sessions": {sha(token): session}}`. A store with
/// no path keeps everything in memory.
pub struct Store {
    path: Option<PathBuf>,
    clock: Clock,
    source: Source,
    inner: Mutex<Inner>,
    dummy: String,
}

impl Store {
    pub fn memory() -> Store {
        Store::with(None, Box::new(now_system), Source::system())
    }

    pub fn open(path: impl Into<PathBuf>) -> Store {
        Store::with(Some(path.into()), Box::new(now_system), Source::system())
    }

    pub fn with(path: Option<PathBuf>, clock: Clock, source: Source) -> Store {
        // an unknown name costs as long as a wrong password; drawn apart from `source`, which a test may count
        let dummy = hash_password(&b64u(&random(12)), &random(16));
        let s = Store {
            path,
            clock,
            source,
            inner: Mutex::new(Inner::default()),
            dummy,
        };
        {
            let mut g = s.lock();
            s.reload(&mut g);
        }
        s
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stamp_of(&self) -> Option<(u128, u64)> {
        let m = std::fs::metadata(self.path.as_ref()?).ok()?;
        let t = m
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        Some((t.as_nanos(), m.len()))
    }

    fn reload(&self, g: &mut Inner) {
        let Some(path) = &self.path else { return };
        let stamp = self.stamp_of();
        if stamp.is_none() || stamp == g.stamp {
            return;
        }
        let Some(Value::Object(d)) = std::fs::read(path)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        else {
            return;
        };
        let part = |k: &str| match d.get(k) {
            Some(Value::Object(m)) => m.clone(),
            _ => Map::new(),
        };
        (g.users, g.invites, g.sessions) = (part("users"), part("invites"), part("sessions"));
        g.stamp = stamp;
    }

    fn text(g: &Inner) -> String {
        let doc = json!({"users": g.users, "invites": g.invites, "sessions": g.sessions});
        let mut text = dumps_ascii(&doc, false, Some(1));
        text.push('\n');
        text
    }

    fn save(&self, g: &mut Inner) {
        g.saved_at = (self.clock)();
        let Some(path) = &self.path else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".tmp");
        let tmp = path.with_file_name(name);
        let mut text = Store::text(g);
        // Python writes text-mode: a newline is the platform's own
        if cfg!(windows) {
            text = text.replace('\n', "\r\n");
        }
        if std::fs::write(&tmp, text).is_err() {
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        if std::fs::rename(&tmp, path).is_ok() {
            g.stamp = self.stamp_of();
        }
    }

    fn prune(g: &mut Inner, now: f64) -> bool {
        let gone: Vec<String> = g
            .sessions
            .iter()
            .filter(|(_, s)| {
                num(s.get("expires")) <= now
                    || now - last_of(s) > SESSION_IDLE
                    || (s["user"].as_str() != Some(KEY_ID)
                        && !s["user"].as_str().is_some_and(|u| g.users.contains_key(u)))
            })
            .map(|(k, _)| k.clone())
            .collect();
        let gone_inv: Vec<String> = g
            .invites
            .iter()
            .filter(|(_, i)| num(i.get("expires")) <= now)
            .map(|(k, _)| k.clone())
            .collect();
        for k in &gone {
            g.sessions.shift_remove(k);
        }
        for k in &gone_inv {
            g.invites.shift_remove(k);
        }
        !gone.is_empty() || !gone_inv.is_empty()
    }

    fn by_name(g: &Inner, name: &str) -> Option<(String, Value)> {
        let low = name.trim().to_lowercase();
        g.users
            .iter()
            .find(|(_, u)| u["name"].as_str().is_some_and(|n| n.to_lowercase() == low))
            .map(|(k, u)| (k.clone(), u.clone()))
    }

    // -- people
    pub fn authenticate(&self, name: &str, pw: &str) -> Option<Principal> {
        let found = {
            let mut g = self.lock();
            self.reload(&mut g);
            Store::by_name(&g, name)
        };
        match found {
            None => {
                check_password(pw, &self.dummy);
                None
            }
            Some((uid, u)) => check_password(pw, u["password"].as_str().unwrap_or(""))
                .then(|| principal(&u, &uid)),
        }
    }

    pub fn list_users(&self) -> Vec<Value> {
        let mut g = self.lock();
        self.reload(&mut g);
        let now = (self.clock)();
        let mut users: Vec<(&String, &Value)> = g.users.iter().collect();
        users.sort_by_key(|(_, u)| u["name"].as_str().unwrap_or("").to_lowercase());
        users
            .into_iter()
            .map(|(uid, u)| {
                let mine: Vec<&Value> = g
                    .sessions
                    .values()
                    .filter(|s| s["user"].as_str() == Some(uid) && num(s.get("expires")) > now)
                    .collect();
                let last_seen = mine
                    .iter()
                    .map(|s| last_of(s))
                    .reduce(f64::max)
                    .map_or(Value::Null, |t| json!(t));
                json!({"id": uid, "name": u["name"], "admin": truthy(u.get("admin")),
                    "roles": or_empty_object(u.get("roles")),
                    "created": u.get("created").cloned().unwrap_or(Value::Null), "sessions": mine.len(),
                    "passkeys": u.get("passkeys").and_then(Value::as_array).map_or(0, Vec::len),
                    "last_seen": last_seen})
            })
            .collect()
    }

    pub fn list_invites(&self) -> Vec<Value> {
        let mut g = self.lock();
        self.reload(&mut g);
        let now = (self.clock)();
        g.invites
            .iter()
            .filter(|(_, i)| num(i.get("expires")) > now)
            .map(|(k, i)| {
                json!({"id": &k[..12.min(k.len())],
                    "name": match i.get("name") { Some(n) if truthy(Some(n)) => n.clone(), _ => json!("") },
                    "admin": i.get("admin").cloned().unwrap_or(json!(false)),
                    "roles": or_empty_object(i.get("roles")),
                    "reset": truthy(i.get("reset")), "by": i.get("by").cloned().unwrap_or(Value::Null),
                    "expires": i["expires"]})
            })
            .collect()
    }

    pub fn set_access(&self, uid: &str, admin: bool, roles: Map<String, Value>) -> Res<Principal> {
        let mut g = self.lock();
        self.reload(&mut g);
        let Some(u) = g.users.get_mut(uid) else {
            return err("no such person");
        };
        u["admin"] = json!(admin);
        u["roles"] = Value::Object(roles);
        let p = principal(u, uid);
        self.save(&mut g);
        Ok(p)
    }

    pub fn delete_user(&self, uid: &str) -> Res<()> {
        let mut g = self.lock();
        self.reload(&mut g);
        if g.users.shift_remove(uid).is_none() {
            return err("no such person");
        }
        g.sessions.retain(|_, s| s["user"].as_str() != Some(uid));
        g.invites.retain(|_, i| i["reset"].as_str() != Some(uid));
        self.save(&mut g);
        Ok(())
    }

    /// A person's own change: the current password, then every other session of theirs ends (`keep`: this one).
    pub fn change_password(
        &self,
        uid: &str,
        current: &str,
        new: &str,
        keep: Option<&str>,
    ) -> Res<()> {
        password_ok(new)?;
        let mut g = self.lock();
        self.reload(&mut g);
        let ok = g
            .users
            .get(uid)
            .is_some_and(|u| check_password(current, u["password"].as_str().unwrap_or("")));
        if !ok {
            return err("the current password is wrong");
        }
        let hashed = hash_password(new, &(self.source.bytes)(16));
        g.users[uid]["password"] = Value::String(hashed);
        let keep_h = keep.filter(|k| !k.is_empty()).map(sha);
        g.sessions
            .retain(|k, s| s["user"].as_str() != Some(uid) || Some(k) == keep_h.as_ref());
        self.save(&mut g);
        Ok(())
    }

    // -- passkeys
    pub fn passkeys_of(&self, uid: &str) -> Vec<Value> {
        let mut g = self.lock();
        self.reload(&mut g);
        g.users
            .get(uid)
            .and_then(|u| u.get("passkeys"))
            .and_then(Value::as_array)
            .map(|keys| {
                keys.iter()
                    .map(|pk| {
                        let mut o = Map::new();
                        for k in ["id", "name", "created", "last_used", "transports"] {
                            o.insert(k.into(), pk.get(k).cloned().unwrap_or(Value::Null));
                        }
                        Value::Object(o)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn credential_ids(&self, uid: &str) -> Vec<String> {
        let mut g = self.lock();
        self.reload(&mut g);
        g.users
            .get(uid)
            .and_then(|u| u.get("passkeys"))
            .and_then(Value::as_array)
            .map(|keys| {
                keys.iter()
                    .filter_map(|pk| pk["id"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn find_in(g: &Inner, cred_id: &str) -> Option<(String, Value)> {
        for (uid, u) in &g.users {
            for pk in u
                .get("passkeys")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if pk["id"]
                    .as_str()
                    .is_some_and(|id| bool::from(id.as_bytes().ct_eq(cred_id.as_bytes())))
                {
                    return Some((uid.clone(), pk.clone()));
                }
            }
        }
        None
    }

    /// `new` is `{"id", "key", "count", "transports"}` (what `verify_registration` returns).
    pub fn add_passkey(&self, uid: &str, new: &Value, name: &str) -> Res<()> {
        let name: String = name.trim().chars().take(60).collect();
        let name = if name.is_empty() {
            "Passkey".to_string()
        } else {
            name
        };
        let mut g = self.lock();
        self.reload(&mut g);
        if !g.users.contains_key(uid) {
            return err("no such person");
        }
        if Store::find_in(&g, new["id"].as_str().unwrap_or("")).is_some() {
            return err("this passkey is already registered");
        }
        let now = (self.clock)();
        let u = g.users.get_mut(uid).expect("checked above");
        let keys = u
            .as_object_mut()
            .expect("a user is an object")
            .entry("passkeys")
            .or_insert_with(|| json!([]));
        let Value::Array(keys) = keys else {
            return err("the account's passkeys are unreadable");
        };
        if keys.len() >= MAX_PASSKEYS {
            return err(format!("at most {MAX_PASSKEYS} passkeys: remove one first"));
        }
        let transports = match new.get("transports") {
            Some(t) if truthy(Some(t)) => t.clone(),
            _ => json!([]),
        };
        keys.push(json!({"id": new["id"], "key": new["key"], "count": new["count"], "transports": transports,
            "name": name, "created": now, "last_used": null}));
        self.save(&mut g);
        Ok(())
    }

    /// (the account, the stored passkey) a credential id belongs to.
    pub fn find_passkey(&self, cred_id: &str) -> Option<(String, Value)> {
        let mut g = self.lock();
        self.reload(&mut g);
        Store::find_in(&g, cred_id)
    }

    /// Records a sign-in with that passkey (its counter and the time); the account as a principal.
    pub fn used_passkey(&self, uid: &str, cred_id: &str, count: u32) -> Res<Principal> {
        let mut g = self.lock();
        self.reload(&mut g);
        let now = (self.clock)();
        let Some(u) = g.users.get_mut(uid) else {
            return err("no such person");
        };
        if let Some(Value::Array(keys)) = u.get_mut("passkeys") {
            for pk in keys
                .iter_mut()
                .filter(|pk| pk["id"].as_str() == Some(cred_id))
            {
                pk["count"] = json!(count);
                pk["last_used"] = json!(now);
            }
        }
        let p = principal(u, uid);
        self.save(&mut g);
        Ok(p)
    }

    pub fn remove_passkey(&self, uid: &str, cred_id: &str) -> Res<()> {
        let mut g = self.lock();
        self.reload(&mut g);
        let Some(Value::Array(keys)) = g.users.get_mut(uid).and_then(|u| u.get_mut("passkeys"))
        else {
            return err("no such passkey");
        };
        let before = keys.len();
        keys.retain(|pk| pk["id"].as_str() != Some(cred_id));
        if keys.len() == before {
            return err("no such passkey");
        }
        self.save(&mut g);
        Ok(())
    }

    // -- a person's own devices
    pub fn sessions_of(&self, uid: &str, current: &str) -> Vec<Value> {
        let mut g = self.lock();
        self.reload(&mut g);
        let now = (self.clock)();
        let cur = if current.is_empty() {
            String::new()
        } else {
            sha(current)
        };
        let mut mine: Vec<(f64, Value)> = g
            .sessions
            .iter()
            .filter(|(_, s)| s["user"].as_str() == Some(uid) && num(s.get("expires")) > now)
            .map(|(k, s)| {
                let last = last_of(s);
                (
                    last,
                    json!({"id": &k[..12.min(k.len())],
                        "agent": match s.get("agent") { Some(a) if truthy(Some(a)) => a.clone(), _ => json!("") },
                        "created": s["created"], "last": last, "current": *k == cur}),
                )
            })
            .collect();
        mine.sort_by(|a, b| b.0.total_cmp(&a.0));
        mine.into_iter().map(|(_, v)| v).collect()
    }

    pub fn end_session_id(&self, uid: &str, prefix: &str) -> Res<()> {
        let mut g = self.lock();
        self.reload(&mut g);
        let key = g
            .sessions
            .iter()
            .find(|(k, s)| s["user"].as_str() == Some(uid) && k.get(..12) == Some(prefix))
            .map(|(k, _)| k.clone());
        let Some(k) = key else {
            return err("no such session");
        };
        g.sessions.shift_remove(&k);
        self.save(&mut g);
        Ok(())
    }

    // -- invitations
    /// A one-use token: the account it creates (or, with `reset`, the account whose password it sets).
    pub fn invite(
        &self,
        name: &str,
        admin: bool,
        roles: Map<String, Value>,
        by: &str,
        reset: Option<&str>,
    ) -> Res<String> {
        let mut name = name.trim().to_string();
        if !name.is_empty() && !name_ok(&name) {
            return err(NAME_RULE);
        }
        let token = (self.source.urlsafe)(32);
        let mut g = self.lock();
        self.reload(&mut g);
        let (mut admin, mut roles) = (admin, roles);
        if let Some(r) = reset {
            let Some(u) = g.users.get(r) else {
                return err("no such person");
            };
            name = u["name"].as_str().unwrap_or("").to_string();
            (admin, roles) = (false, Map::new());
        } else if !name.is_empty() && Store::by_name(&g, &name).is_some() {
            return err(format!("{name} already has an account"));
        }
        let now = (self.clock)();
        Store::prune(&mut g, now);
        g.invites.insert(
            sha(&token),
            json!({"name": name, "admin": admin, "roles": roles, "by": by, "reset": reset,
                "created": (self.clock)(), "expires": (self.clock)() + INVITE_HOURS * 3600.0}),
        );
        self.save(&mut g);
        Ok(token)
    }

    pub fn pending(&self, token: &str) -> Option<Value> {
        let mut g = self.lock();
        self.reload(&mut g);
        let i = g.invites.get(&sha(token))?;
        (num(i.get("expires")) > (self.clock)()).then(|| i.clone())
    }

    pub fn cancel_invite(&self, prefix: &str) -> Res<()> {
        let mut g = self.lock();
        self.reload(&mut g);
        let key = g
            .invites
            .keys()
            .find(|k| k.get(..12) == Some(prefix))
            .cloned();
        let Some(k) = key else {
            return err("no such invitation");
        };
        g.invites.shift_remove(&k);
        self.save(&mut g);
        Ok(())
    }

    /// Uses the invitation: the account it makes (or resets), as a principal.
    pub fn accept(&self, token: &str, name: &str, pw: &str) -> Res<Principal> {
        password_ok(pw)?;
        let mut g = self.lock();
        self.reload(&mut g);
        let k = sha(token);
        let gone = || err("this invitation was used or has expired: ask for a new one");
        let Some(i) = g.invites.get(&k).cloned() else {
            return gone();
        };
        if num(i.get("expires")) <= (self.clock)() {
            return gone();
        }
        let hashed = hash_password(pw, &(self.source.bytes)(16));
        let p;
        if truthy(i.get("reset")) {
            let uid = i["reset"].as_str().unwrap_or("").to_string();
            let Some(u) = g.users.get_mut(&uid) else {
                return err("the account of this invitation is gone");
            };
            u["password"] = Value::String(hashed);
            p = principal(u, &uid);
            g.sessions.retain(|_, x| x["user"].as_str() != Some(&uid));
        } else {
            let from_invite = i["name"].as_str().filter(|n| !n.is_empty());
            let name = from_invite.unwrap_or(name).trim().to_string();
            if !name_ok(&name) {
                return err(NAME_RULE);
            }
            if Store::by_name(&g, &name).is_some() {
                return err(format!("{name} is taken: pick another name"));
            }
            let uid = (self.source.hex)(8);
            let user = json!({"name": name, "password": hashed, "admin": truthy(i.get("admin")),
                "roles": or_empty_object(i.get("roles")), "created": (self.clock)(),
                "invited_by": i.get("by").cloned().unwrap_or(Value::Null)});
            p = principal(&user, &uid);
            g.users.insert(uid, user);
        }
        g.invites.shift_remove(&k);
        self.save(&mut g);
        Ok(p)
    }

    // -- browser sessions
    /// A browser session; `key`, for the access key's sessions, is that key: a new key ends them.
    pub fn new_session(&self, uid: &str, agent: &str, key: Option<&str>) -> String {
        let token = (self.source.urlsafe)(32);
        let mut g = self.lock();
        self.reload(&mut g);
        let now = (self.clock)();
        Store::prune(&mut g, now);
        let mut s = json!({"user": uid, "created": now, "last": now, "expires": now + SESSION_LIFE,
            "agent": agent.chars().take(120).collect::<String>()});
        if let Some(k) = key.filter(|k| !k.is_empty()) {
            s["key"] = json!(sha(k)[..16]);
        }
        g.sessions.insert(sha(&token), s);
        self.save(&mut g);
        token
    }

    /// The principal a session cookie belongs to, or None. `key_admin` is the principal of the access key's sessions
    /// and `key` the access key now: a session made with another key (or with none left) is dead.
    pub fn session(
        &self,
        token: &str,
        key_admin: Option<&Principal>,
        key: Option<&str>,
    ) -> Option<Principal> {
        if token.is_empty() {
            return None;
        }
        let mut g = self.lock();
        self.reload(&mut g);
        let k = sha(token);
        let now = (self.clock)();
        let s = g.sessions.get(&k)?.clone();
        if num(s.get("expires")) <= now || now - last_of(&s) > SESSION_IDLE {
            return None;
        }
        let who = if s["user"].as_str() == Some(KEY_ID) {
            match key.filter(|k| !k.is_empty()) {
                Some(key) if s.get("key").and_then(Value::as_str) == Some(&sha(key)[..16]) => {
                    key_admin.cloned()
                }
                _ => None,
            }
        } else {
            s["user"]
                .as_str()
                .and_then(|u| g.users.get(u).map(|user| principal(user, u)))
        }?;
        g.sessions.get_mut(&k)?["last"] = json!(now);
        if now - g.saved_at > SAVE_EVERY {
            Store::prune(&mut g, now);
            self.save(&mut g);
        }
        Some(who)
    }

    pub fn end_session(&self, token: &str) {
        let mut g = self.lock();
        self.reload(&mut g);
        if g.sessions.shift_remove(&sha(token)).is_some() {
            self.save(&mut g);
        }
    }

    pub fn end_sessions_of(&self, uid: &str) -> usize {
        let mut g = self.lock();
        self.reload(&mut g);
        let before = g.sessions.len();
        g.sessions.retain(|_, s| s["user"].as_str() != Some(uid));
        let gone = before - g.sessions.len();
        if gone > 0 {
            self.save(&mut g);
        }
        gone
    }

    /// users.json as the store holds it now (newline `\n`), for tests.
    pub fn dump(&self) -> String {
        Store::text(&self.lock())
    }
}
