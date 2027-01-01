//! The panel's writes of scripts/cortex_hub.py: one cortex's settings (`/api/cortex/<folder>/settings` and its actions),
//! "connect an agent" (`/api/connect`) and the review's decisions (`POST /api/review/apply`).
//!
//! What makes a vault (`cortex_index::new_vault`), applies a review decision (`apply_review_decisions`) or imports a
//! memory folder (`cortex_index::memory`) all run in process in Rust — no Python subprocesses.
use super::{json_object, text_of, truthy, Owner, Req, Resp};
use crate::pages::{quote, unquote};
use cortex_mcp::settings::{self, Failure};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

const KINDS: [&str; 6] = [
    "claude-code",
    "codex",
    "gemini",
    "opencode",
    "hermes",
    "custom",
];
const PYTHONS: [&str; 3] = ["python3", "python", "py"];

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("a valid pattern"))
}

fn vault_name() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^[A-Za-z0-9][A-Za-z0-9 ._-]{0,47}$")
}

fn agent_name() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^[A-Za-z0-9][A-Za-z0-9 ._-]{0,39}$")
}

/// `wire_agent.slug`.
pub fn slug(name: &str) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    let s = re(&R, r"[^a-z0-9]+")
        .replace_all(&name.to_lowercase(), "-")
        .into_owned();
    let s = s.trim_matches('-');
    if s.is_empty() {
        "cortex".into()
    } else {
        s.into()
    }
}

/// Python's `repr` of a string.
fn py_repr(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

fn dumps2(v: &Value) -> String {
    cortex_hub::pyjson::dumps_ascii(v, false, Some(2))
}

/// What the person runs or pastes so the agent reaches its cortex over MCP: one line for its own client, nothing
/// installed on the machine, nothing written to the agent's instruction files.
pub fn mcp_setup(
    name: &str,
    folder: &str,
    kind: &str,
    role: &str,
    by: &str,
    base: &str,
    token: &str,
) -> String {
    let server = slug(name);
    let server = if server.contains("cortex") {
        server
    } else {
        format!("cortex-{server}")
    };
    let reader = if role == "reader" { "&role=reader" } else { "" };
    let url = format!(
        "{base}/mcp/{}?by={}{reader}",
        quote(folder, "/"),
        quote(by, "/")
    );
    let auth = format!("Bearer {token}");
    let line = match kind {
        "claude-code" => Some(format!(
            "claude mcp add --transport http --scope user {server} \"{url}\" --header \"Authorization: {auth}\""
        )),
        "codex" => Some(format!(
            "# ~/.codex/config.toml\n[mcp_servers.{server}]\nurl = \"{url}\"\nhttp_headers = {{ Authorization = \"{auth}\" }}"
        )),
        "gemini" => Some(format!(
            "# ~/.gemini/settings.json, inside \"mcpServers\"\n{}",
            dumps2(&json!({server.clone(): {"httpUrl": url, "headers": {"Authorization": auth}}}))
        )),
        "opencode" => Some(format!(
            "# opencode.json, inside \"mcp\"\n{}",
            dumps2(&json!({server.clone(): {"type": "remote", "url": url, "headers": {"Authorization": auth}}}))
        )),
        _ => None,
    };
    let generic = dumps2(
        &json!({"mcpServers": {server.clone(): {"type": "http", "url": url, "headers": {"Authorization": auth}}}}),
    );
    let container = std::env::var("CORTEX_CONTAINER").unwrap_or_else(|_| "cortex-hub-1".into());
    let stdio = format!(
        "docker exec -i {container} cortex-mcp stdio --vault \"/vaults/{folder}\" --by {by}{}",
        if role == "reader" {
            " --role reader"
        } else {
            ""
        }
    );
    let mut text = format!(
        "Connect {by} to its long-term memory, the Cortex vault \"{name}\", over MCP. It is the {role}.\nNothing to install: the vault and its engine live in the Cortex container. The token below is this vault's key: keep it private (a new one: ./cortex.sh token <vault> --rotate).\n\n"
    );
    if let Some(l) = line {
        text.push_str(&format!("===== {kind} =====\n{l}\n\n"));
    }
    text.push_str(&format!(
        "===== any other MCP client (streamable HTTP) =====\n{generic}\n\n===== a client that only speaks stdio =====\n{stdio}\n\nThen open a new session: the server tells the agent, as part of its instructions, that this cortex is its long-term memory, to start each task with action=brief and to end it with action=finish, which commits what it learned under its name ({by}).\n"
    ));
    text
}

/// A failure of the work behind a request: the request was wrong (400) or the work failed (500).
enum Fail {
    Bad(String),
    Broke(String),
}

fn answer(r: Result<Value, Fail>) -> Resp {
    match r {
        Ok(v) => Resp::json(200, &v),
        Err(Fail::Bad(e)) => Resp::json(400, &json!({"error": e})),
        Err(Fail::Broke(e)) => Resp::json(500, &json!({"error": e})),
    }
}

impl Owner {
    /// `/api/cortex/<folder>/<action>`: the vault (of every one under the root) and the action; None for another shape.
    fn cortex_target(&self, path: &str) -> (Option<(String, PathBuf)>, String) {
        let parts: Vec<&str> = path.split('/').collect();
        if parts.len() != 5 {
            return (None, String::new());
        }
        let name = unquote(parts[3]);
        (
            self.vaults().into_iter().find(|(n, _)| *n == name),
            parts[4].to_string(),
        )
    }

    /// `GET /api/cortex/<folder>/settings`.
    pub(super) fn cortex_settings_get(&self, r: &Req, path: &str) -> Resp {
        let (v, _) = self.cortex_target(path);
        let allowed = v.as_ref().is_some_and(|(n, _)| self.may(r, "settings", n));
        let Some((name, dir)) = v.filter(|_| allowed) else {
            let code = if self.is_owner(r) { 404 } else { 403 };
            return Resp::text(code, "no such cortex, or not yours to change");
        };
        let scope = self
            .scopes()
            .get(&name)
            .and_then(Value::as_str)
            .unwrap_or("local")
            .to_string();
        let mut out = settings::read(&dir, &scope);
        out["lan"] = json!(self.cfg.lan_domain.is_some());
        out["rem"] = self.rem.status(&name, &dir);
        out["sync"] = self.sync.status(&name, &dir);
        Resp::json_utf8(200, &out)
    }

    fn save_scope(&self, name: &str, scope: &str) -> std::io::Result<()> {
        let Some(data) = &self.cfg.data else {
            return Ok(());
        };
        let mut scopes = self.scopes();
        scopes.insert(name.to_string(), json!(scope));
        self.write_scopes(data, &scopes)
    }

    fn write_scopes(&self, data: &Path, scopes: &Map<String, Value>) -> std::io::Result<()> {
        std::fs::create_dir_all(data)?;
        let text = format!(
            "{}\n",
            cortex_hub::pyjson::dumps_ascii(&Value::Object(scopes.clone()), false, Some(1))
        );
        let tmp = data.join("scopes.json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, data.join("scopes.json"))
    }

    /// `POST /api/cortex/<folder>/<action>`: one cortex's settings (its editors; a token or deleting: its admins).
    pub(super) fn cortex_post(&self, r: &Req, path: &str) -> Resp {
        let (v, action) = self.cortex_target(path);
        let right = if action == "rotate-token" || action == "delete" {
            "manage"
        } else {
            "settings"
        };
        let refused = match &v {
            Some((n, _)) => !self.may(r, right, n),
            None => !self.is_owner(r),
        };
        if refused {
            return Resp::text(403, "you may not change this cortex");
        }
        if !r.csrf_ok(self) {
            return Resp::text(403, "stale page: reload it");
        }
        let Some((name, dir)) = v else {
            return Resp::json(404, &json!({"error": "no such cortex"}));
        };
        let body = match json_object(r.body) {
            Ok(b) => b,
            Err(e) => return Resp::json(400, &json!({"error": e})),
        };
        let _one_change = self.creating.lock().unwrap_or_else(|e| e.into_inner());
        let bad = |e: String| Fail::Bad(e);
        let work = |x: Result<String, String>| x.map_err(bad);
        let out: Result<Value, Fail> = match action.as_str() {
            "settings" => self.settings_action(r, &name, &dir, &body),
            "remote" => work(settings::set_remote(&dir, &text_of(&body, "url")))
                .map(|m| json!({"message": m})),
            "push-token" => work(settings::set_push_token(&dir, &text_of(&body, "token")))
                .map(|m| json!({"message": m})),
            "push" => settings::push(&dir)
                .map(|m| json!({"message": m}))
                .map_err(|f| match f {
                    Failure::Bad(e) => Fail::Bad(e),
                    Failure::Failed(e) => Fail::Broke(e),
                }),
            "rotate-token" => {
                let token = cortex_mcp::token::rotate_token(&dir);
                let learner = settings::read_config(&dir)
                    .get("learner")
                    .filter(|l| truthy(Some(l)))
                    .map_or_else(|| "agent".to_string(), |l| super::py_str(Some(l)));
                Ok(
                    json!({"message": "new MCP token: the old one no longer works", "token": token,
                    "url": format!("{}/mcp/{}?by={}", self.mcp_base(), quote(&name, "/"), quote(&learner, "/"))}),
                )
            }
            "ideas" => work(settings::find_ideas(&dir)).map(|m| json!({"message": m})),
            "rem-run" => {
                if self.rem.start_now(&name, &dir) {
                    Ok(json!({"message": "dreaming started: the result shows here when it ends"}))
                } else {
                    Err(Fail::Bad("this cortex is already dreaming".into()))
                }
            }
            "sync-run" => {
                if self.sync.start_now(&name, &dir) {
                    Ok(json!({"message": "sync started: the result shows here when it ends"}))
                } else {
                    Err(Fail::Bad("this cortex is already syncing".into()))
                }
            }
            "delete" => settings::delete(&dir, &text_of(&body, "confirm"))
                .map_err(|f| match f {
                    Failure::Bad(e) => Fail::Bad(e),
                    Failure::Failed(e) => Fail::Broke(e),
                })
                .map(|m| {
                    if let Some(data) = &self.cfg.data {
                        let mut scopes = self.scopes();
                        if scopes.remove(&name).is_some() {
                            let _ = self.write_scopes(data, &scopes);
                        }
                    }
                    json!({"message": m})
                }),
            other => return Resp::json(404, &json!({"error": format!("no action {other}")})),
        };
        answer(out)
    }

    fn settings_action(
        &self,
        r: &Req,
        name: &str,
        dir: &Path,
        body: &Map<String, Value>,
    ) -> Result<Value, Fail> {
        let config = match body.get("config") {
            Some(c) if truthy(Some(c)) => c.clone(),
            _ => json!({}),
        };
        let Value::Object(config) = config else {
            return Err(Fail::Broke("'list' object has no attribute 'items'".into()));
        };
        let mut msgs = vec![settings::save(dir, &config).map_err(Fail::Bad)?];
        let want = body.get("scope").filter(|s| truthy(Some(s)));
        if let Some(scope) = want {
            let have = self
                .scopes()
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or("local")
                .to_string();
            if *scope != json!(have) {
                if !self.is_owner(r) {
                    return Err(Fail::Bad(
                        "only a hub admin changes where a cortex is reachable".into(),
                    ));
                }
                let s = scope.as_str().unwrap_or("");
                if (s != "local" && s != "lan") || (s == "lan" && self.cfg.lan_domain.is_none()) {
                    return Err(Fail::Bad(
                        "scope: local, or lan when the hub has a LAN address".into(),
                    ));
                }
                if self.cfg.data.is_some() {
                    self.save_scope(name, s)
                        .map_err(|e| Fail::Broke(e.to_string()))?;
                    msgs.push(format!("scope {s}"));
                }
            }
        }
        Ok(json!({"message": msgs.join("; ")}))
    }

    /// `POST /api/connect`: validates the form, makes the vault when asked and returns the agent's prompt.
    pub(super) fn connect_post(&self, r: &Req) -> Resp {
        if !self.is_owner(r) {
            return Resp::text(403, "connect agents as the hub's owner");
        }
        if !r.csrf_ok(self) {
            return Resp::text(403, "stale page: reload it");
        }
        let mut req = match json_object(r.body) {
            Ok(o) => o,
            Err(e) => return Resp::json(400, &json!({"error": e})),
        };
        if self.cfg.lan {
            req.insert("scope".into(), json!("lan")); // made from the LAN listener: it must stay visible there
        }
        match self.connect(&req) {
            Ok(mut out) => {
                let url = self.vault_url(
                    out["folder"].as_str().unwrap_or(""),
                    out["scope"].as_str().unwrap_or("local"),
                );
                out["url"] = url.map_or(Value::Null, Value::from);
                Resp::json(200, &out)
            }
            Err(f) => answer(Err(f)),
        }
    }

    fn connect(&self, form: &Map<String, Value>) -> Result<Value, Fail> {
        let Some(engine) = self
            .cfg
            .engine
            .as_ref()
            .filter(|e| e.join("template-vault").is_dir())
        else {
            return Err(Fail::Bad(
                "this hub runs outside the engine repository: connect agents with installers/wire_agent.py".into(),
            ));
        };
        let get = |k: &str, d: &str| {
            let t = text_of(form, k);
            let t = t.trim();
            if t.is_empty() {
                d.to_string()
            } else {
                t.to_string()
            }
        };
        let (label, kind, role, py, pick) = (
            get("agent", ""),
            get("kind", ""),
            get("role", "curator"),
            get("python", "python3"),
            get("vault", ""),
        );
        if !agent_name().is_match(&label) {
            return Err(Fail::Bad(
                "agent name: letters, digits, spaces, dots, dashes or underscores, up to 40".into(),
            ));
        }
        if !KINDS.contains(&kind.as_str())
            || (role != "curator" && role != "reader")
            || !PYTHONS.contains(&py.as_str())
        {
            return Err(Fail::Bad("unknown agent, role or Python command".into()));
        }
        let scope = get("scope", "local");
        if (scope != "local" && scope != "lan") || (scope == "lan" && self.cfg.lan_domain.is_none())
        {
            return Err(Fail::Bad(
                "scope: local, or lan when the hub has a LAN address".into(),
            ));
        }
        let by = slug(&label);
        let (mut log, mut created) = (String::new(), false);
        let folder;
        let dir;
        {
            let _one_change = self.creating.lock().unwrap_or_else(|e| e.into_inner());
            if !pick.is_empty() {
                let Some(v) = self.vaults().get(&pick).cloned() else {
                    return Err(Fail::Bad(format!("no vault named {}", py_repr(&pick))));
                };
                folder = pick.clone();
                dir = v;
            } else {
                folder = {
                    let n = get("name", "");
                    if n.is_empty() {
                        format!("{label} Cortex")
                    } else {
                        n
                    }
                };
                if !vault_name().is_match(&folder) || folder.contains("..") {
                    return Err(Fail::Bad("cortex name: letters, digits, spaces, dots, dashes or underscores, up to 48".into()));
                }
                dir = self.cfg.root.join(&folder);
                if dir.exists() {
                    return Err(Fail::Bad(format!(
                        "{} already exists: pick it from the list instead",
                        py_repr(&folder)
                    )));
                }
                let args = cortex_index::new_vault::NewVaultArgs {
                    dest: dir.clone(),
                    name: Some(folder.clone()),
                    agent: label.clone(),
                    owner: self.cfg.owner.clone(),
                    curator: "the curator agent".into(),
                    learner: Some(by.clone()),
                    siblings: Vec::new(),
                    from: None,
                    git_name: std::env::var("CORTEX_GIT_NAME")
                        .ok()
                        .filter(|v| !v.is_empty()),
                    git_email: std::env::var("CORTEX_GIT_EMAIL")
                        .ok()
                        .filter(|v| !v.is_empty()),
                    no_git: false,
                    no_packs: false,
                };
                match cortex_index::new_vault::create_vault(engine, &args) {
                    Ok(text) => log = text.trim().to_string(),
                    Err(e) => {
                        return Err(Fail::Broke(format!(
                            "new_vault failed:\n{}",
                            settings::tail(&e.msg, 2000)
                        )));
                    }
                }
                created = true;
            }
            if self.cfg.data.is_some() {
                self.save_scope(&folder, &scope)
                    .map_err(|e| Fail::Broke(e.to_string()))?;
            }
        }
        let name = settings::read_config(&dir)
            .get("vault")
            .filter(|v| truthy(Some(v)))
            .map_or_else(|| folder.clone(), |v| super::py_str(Some(v)));
        let memories: Vec<String> = match form.get("memories") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) if a.iter().all(Value::is_string) => a
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
            Some(Value::Array(a)) if a.is_empty() => Vec::new(),
            Some(v) if !truthy(Some(v)) => Vec::new(),
            _ => return Err(Fail::Bad("memories: a list of memory folders".into())),
        };
        let imported = if memories.is_empty() {
            String::new()
        } else {
            self.import_memories(&dir, &memories)?
        };
        if !imported.is_empty() {
            log = format!("{log}\n{imported}").trim().to_string();
        }
        if self.mcp.is_none() {
            return Err(Fail::Bad(
                "this hub serves no MCP: connect agents with installers/wire_agent.py".into(),
            ));
        }
        let _ = engine;
        let mut prompt = mcp_setup(
            &name,
            &folder,
            &kind,
            &role,
            &by,
            &self.mcp_base(),
            &cortex_mcp::token::ensure_token(&dir),
        );
        if !imported.is_empty() {
            let summary = imported
                .lines()
                .rev()
                .find(|x| x.starts_with("imported "))
                .unwrap_or(&imported);
            prompt = format!("Memory imported into this cortex: {summary}.\n\n{prompt}");
        }
        Ok(
            json!({"vault": name, "folder": folder, "scope": scope, "created": created, "log": log,
            "prompt": prompt, "mcp": true}),
        )
    }

    /// The chosen memory folders into the vault, by the engine's import-memory (by rule, no model), committed as the owner.
    fn import_memories(&self, v: &Path, ids: &[String]) -> Result<String, Fail> {
        let base =
            std::env::var("CORTEX_MEMORY_ROOT").unwrap_or_else(|_| "/claude-projects".into());
        let known: Vec<String> = cortex_index::memory::memory_folders(Path::new(&base))
            .iter()
            .filter_map(|m| m["id"].as_str().map(String::from))
            .collect();
        if let Some(bad) = ids.iter().find(|i| !known.contains(i)) {
            return Err(Fail::Bad(format!("no memory folder {}", py_repr(bad))));
        }
        let folders: Vec<String> = ids
            .iter()
            .map(|i| {
                Path::new(&base)
                    .join(i)
                    .join("memory")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let env = settings::owner_env().unwrap_or_default();
        let refs = settings::env_refs(&env);
        let mut lines = Vec::new();
        let res = cortex_index::memory::cmd_import_memory_with_env(
            v,
            &cortex_index::memory::ImportArgs {
                folders,
                label: None,
                by: Some(self.cfg.owner.clone()),
                commit: true,
            },
            &refs,
            &mut lines,
        );
        match res {
            Ok(0) => Ok(lines.join("\n").trim().to_string()),
            Ok(_) => Err(Fail::Broke(format!(
                "import-memory failed:\n{}",
                settings::tail(&lines.join("\n"), 2000)
            ))),
            Err(e) => Err(Fail::Broke(format!(
                "import-memory failed:\n{}",
                settings::tail(&e.msg, 2000)
            ))),
        }
    }

    /// `POST /api/review/apply {vault, decisions}`: a reviewer of that cortex's decisions, applied by the engine.
    pub(super) fn review_apply(&self, r: &Req) -> Resp {
        if !r.csrf_ok(self) {
            return Resp::text(403, "stale page: reload it");
        }
        let bad = |m: &str| Resp::json(400, &json!({"error": m}));
        let req = match json_object(r.body) {
            Ok(o) => o,
            Err(e) => return bad(&e),
        };
        let wanted = text_of(&req, "vault");
        let v = self.vaults().into_iter().find(|(n, _)| *n == wanted);
        if let Some((n, _)) = &v {
            if !self.may(r, "review", n) {
                return Resp::text(403, "you may not review this cortex");
            }
        }
        let decisions = req.get("decisions").filter(|d| d.is_object());
        let (Some((_, dir)), Some(decisions)) = (v, decisions) else {
            return bad("pick a cortex and some decisions");
        };
        let signer = self
            .who(r)
            .map(|w| w.name)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| self.cfg.owner.clone());
        let dec_map = decisions.as_object().cloned().unwrap_or_default();
        match apply_review_decisions(&dir, &dec_map, &self.review_dir(), &signer) {
            Ok(parsed) => Resp::json(200, &parsed),
            Err(e) => Resp::json(500, &json!({"error": e})),
        }
    }
}

/// Pure-Rust port of `scripts/review_apply.py`.
fn apply_review_decisions(
    vault: &Path,
    decisions: &Map<String, Value>,
    out_dir: &Path,
    owner: &str,
) -> Result<Value, String> {
    let mut bad = std::collections::BTreeSet::new();
    for v in decisions.values() {
        let d = v.as_str().unwrap_or("");
        if !matches!(d, "consolidated" | "obsolete" | "fix" | "skip") {
            bad.insert(d.to_string());
        }
    }
    if !bad.is_empty() {
        let list: Vec<String> = bad.into_iter().map(|s| py_repr(&s)).collect();
        return Err(format!("unknown decisions: [{}]", list.join(", ")));
    }
    let v = cortex_index::maint::MVault::load(vault).map_err(|e| e.msg)?;
    let by_key = v.by_key();
    let mut changed: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for (key, dv) in decisions {
        let d = dv.as_str().unwrap_or("");
        let Some(n) = by_key.get(key) else {
            missing.push(key.clone());
            continue;
        };
        let target_status = match d {
            "consolidated" => Some("consolidated"),
            "obsolete" => Some("obsolete"),
            _ => None,
        };
        if let Some(st) = target_status {
            if n.status() != st {
                cortex_index::curate::status(vault, &n.n.title, st).map_err(|e| e.msg)?;
                changed.push(n.n.rel.clone());
            }
        }
    }
    let vault_name = vault
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let store = out_dir.join(format!("{vault_name}.jsonl"));
    let t = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    if store.is_file() {
        let raw = std::fs::read_to_string(&store).unwrap_or_default();
        let mut out_lines = Vec::new();
        for line in raw.lines() {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(mut obj) = serde_json::from_str::<Value>(line) {
                let k = obj["key"]
                    .as_str()
                    .or_else(|| obj["id"].as_str())
                    .unwrap_or("");
                if let Some(dv) = decisions.get(k) {
                    if !missing.iter().any(|m| m == k) {
                        if let Some(m) = obj.as_object_mut() {
                            m.insert("decided".into(), dv.clone());
                            m.insert("decided_t".into(), json!(t));
                        }
                    }
                }
                out_lines.push(serde_json::to_string(&obj).unwrap_or_else(|_| line.to_string()));
            } else {
                out_lines.push(line.to_string());
            }
        }
        let body = if out_lines.is_empty() {
            String::new()
        } else {
            format!("{}\n", out_lines.join("\n"))
        };
        let _ = std::fs::write(&store, body);
    }
    let mut commit: Option<String> = None;
    if !changed.is_empty() {
        let mut base = Command::new("git");
        base.arg("-C").arg(vault);
        for (k, env_name) in [
            ("user.name", "CORTEX_GIT_NAME"),
            ("user.email", "CORTEX_GIT_EMAIL"),
        ] {
            if let Ok(val) = std::env::var(env_name) {
                if !val.trim().is_empty() {
                    base.args(["-c", &format!("{k}={val}")]);
                }
            }
        }
        let mut add = Command::new("git");
        add.arg("-C").arg(vault);
        for (k, env_name) in [
            ("user.name", "CORTEX_GIT_NAME"),
            ("user.email", "CORTEX_GIT_EMAIL"),
        ] {
            if let Ok(val) = std::env::var(env_name) {
                if !val.trim().is_empty() {
                    add.args(["-c", &format!("{k}={val}")]);
                }
            }
        }
        add.args(["add", "--"]);
        for rel in &changed {
            add.arg(rel);
        }
        let add_out = add.output().map_err(|e| e.to_string())?;
        if !add_out.status.success() {
            return Err(format!(
                "git add failed:\n{}",
                settings::tail(&String::from_utf8_lossy(&add_out.stderr), 1500)
            ));
        }
        let n_ok = decisions
            .values()
            .filter(|v| v.as_str() == Some("consolidated"))
            .count();
        let n_ob = decisions
            .values()
            .filter(|v| v.as_str() == Some("obsolete"))
            .count();
        let node_lbl = |n: usize| format!("{n} node{}", if n != 1 { "s" } else { "" });
        let mut parts = Vec::new();
        if n_ok > 0 {
            parts.push(format!("{} validated", node_lbl(n_ok)));
        }
        if n_ob > 0 {
            parts.push(format!("{} marked obsolete", node_lbl(n_ob)));
        }
        let msg = format!("consolidation: {} by {owner} (review)", parts.join(" and "));
        base.args(["commit", "-q", "-m", &msg]);
        let r = base.output().map_err(|e| e.to_string())?;
        if !r.status.success() {
            let combined = format!(
                "{}{}",
                String::from_utf8_lossy(&r.stdout),
                String::from_utf8_lossy(&r.stderr)
            );
            return Err(format!(
                "git commit failed:\n{}",
                settings::tail(&combined, 1500)
            ));
        }
        let rev = Command::new("git")
            .arg("-C")
            .arg(vault)
            .args(["rev-parse", "--short", "HEAD"])
            .output()
            .map_err(|e| e.to_string())?;
        if rev.status.success() {
            commit = Some(String::from_utf8_lossy(&rev.stdout).trim().to_string());
        }
    }
    Ok(json!({
        "vault": vault_name,
        "decided": decisions.len().saturating_sub(missing.len()),
        "changed": changed.len(),
        "missing": missing,
        "commit": commit,
    }))
}
