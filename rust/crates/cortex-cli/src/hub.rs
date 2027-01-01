// Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
//! `cortex hub <command>`: the command line of a hub and its vaults (`./cortex.sh`, `.\cortex.ps1`).

use cortex_index::maint;
use cortex_mcp::{gitcommit, rem, settings, token, update};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const USAGE: &str = "cortex hub list
cortex hub new <folder> [--agent A] [--from EXAMPLE] [--name N] [--memory PROJECT...]
cortex hub brain <vault> <engine command> [args...]      such as: brain kitchen recall \"what do we preserve\"
cortex hub doctor [<vault>]
cortex hub upgrade
cortex hub token <vault> [--rotate]
cortex hub commit <vault> -m MESSAGE
cortex hub precommit <vault>
cortex hub pack list | status|install|update|seal <vault> [pack...] [--dry-run]
cortex hub skill list|check <vault> [<skill>] · skill build <vault> <skill> --target T · skill export <pack> --target T
cortex hub ideas <vault> [--min-count N]
cortex hub rem <vault> [--minutes N]
cortex hub memories
cortex hub import <vault> <project>...
cortex hub people
cortex hub invite [--name N] [--admin] [--role VAULT=ROLE]... [--reset NAME] [--base URL]";

type R = Result<u8, String>;

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn root() -> PathBuf {
    PathBuf::from(env_or("CORTEX_ROOT", "/vaults"))
}

fn engine() -> Result<PathBuf, String> {
    update::engine_root().ok_or_else(|| "no engine folder: set CORTEX_ENGINE".into())
}

/// The vaults under the root, each under its folder name.
fn vaults() -> BTreeMap<String, PathBuf> {
    let Ok(rd) = std::fs::read_dir(root()) else {
        return BTreeMap::new();
    };
    rd.flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(n, p)| !n.starts_with('.') && p.join("_brain/config.json").is_file())
        .collect()
}

/// A vault by its folder or by the folder's first word (kitchen-cortex or kitchen).
fn vault(name: &str) -> Result<PathBuf, String> {
    let all = vaults();
    let first = |n: &str| {
        n.split(['-', ' '])
            .next()
            .unwrap_or_default()
            .to_lowercase()
    };
    if let Some(v) = all.get(name).or_else(|| {
        all.iter()
            .find(|(n, _)| first(n) == name.to_lowercase())
            .map(|(_, p)| p)
    }) {
        return Ok(v.clone());
    }
    let have: Vec<&str> = all.keys().map(String::as_str).collect();
    Err(format!(
        "no vault {name} under {}; there are: {}",
        root().display(),
        if have.is_empty() {
            "none yet".into()
        } else {
            have.join(", ")
        }
    ))
}

fn name_of(v: &Path) -> String {
    v.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// The human's identity: the commits made here on their behalf carry their name.
fn owner_env() -> Result<Vec<(String, String)>, String> {
    settings::owner_env().ok_or_else(|| {
        "set CORTEX_GIT_NAME and CORTEX_GIT_EMAIL in .env: commits made here carry your name".into()
    })
}

/// `--name value` options and `--flag`s out of the words; the rest stays in order.
struct Words {
    pos: Vec<String>,
    opts: Vec<(String, String)>,
    flags: Vec<String>,
}

impl Words {
    fn parse(args: &[String], one: &[&str], flags: &[&str]) -> Result<Words, String> {
        let mut w = Words {
            pos: Vec::new(),
            opts: Vec::new(),
            flags: Vec::new(),
        };
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if one.contains(&a.as_str()) {
                let v = it
                    .next()
                    .ok_or_else(|| format!("{a}: expected one argument"))?;
                w.opts.push((a.clone(), v.clone()));
            } else if flags.contains(&a.as_str()) {
                w.flags.push(a.clone());
            } else if a.starts_with('-') && a.len() > 1 {
                return Err(format!("unrecognized argument: {a}\n{USAGE}"));
            } else {
                w.pos.push(a.clone());
            }
        }
        Ok(w)
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.opts
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f == flag)
    }

    fn at(&self, i: usize, what: &str) -> Result<&str, String> {
        self.pos
            .get(i)
            .map(String::as_str)
            .ok_or_else(|| format!("missing {what}\n{USAGE}"))
    }
}

fn print(lines: &[String]) {
    for l in lines {
        println!("{l}");
    }
}

fn import_into(v: &Path, projects: &[String]) -> R {
    let base = env_or("CORTEX_MEMORY_ROOT", "/claude-projects");
    let found = cortex_index::memory::memory_folders(Path::new(&base));
    let mut folders = Vec::new();
    for p in projects {
        let hits: Vec<&str> = found
            .iter()
            .filter(|m| {
                m["id"].as_str() == Some(p)
                    || m["label"]
                        .as_str()
                        .is_some_and(|l| l.to_lowercase() == p.to_lowercase())
            })
            .filter_map(|m| m["id"].as_str())
            .collect();
        if hits.is_empty() {
            return Err(format!("no memory folder {p}; see: memories"));
        }
        folders.extend(hits.iter().map(|id| {
            Path::new(&base)
                .join(id)
                .join("memory")
                .to_string_lossy()
                .into_owned()
        }));
    }
    let env = owner_env()?;
    let mut lines = Vec::new();
    let res = cortex_index::memory::cmd_import_memory_with_env(
        v,
        &cortex_index::memory::ImportArgs {
            folders,
            label: None,
            by: Some(env_or("CORTEX_OWNER", "owner")),
            commit: true,
        },
        &settings::env_refs(&env),
        &mut lines,
    );
    print(&lines);
    res.map_err(|e| e.msg)
}

fn new(args: &[String]) -> R {
    // --memory takes every word after it
    let cut = args
        .iter()
        .position(|a| a == "--memory")
        .unwrap_or(args.len());
    let memory = args.get(cut + 1..).unwrap_or_default().to_vec();
    let w = Words::parse(&args[..cut], &["--agent", "--from", "--name"], &[])?;
    let folder = w.at(0, "the folder")?;
    let dest = root().join(folder);
    if dest.exists() {
        return Err(format!("{} already exists", dest.display()));
    }
    let engine = engine()?;
    let from = match w.get("--from") {
        None => None,
        Some(x) => {
            let src = engine.join("examples").join(x);
            if !src.is_dir() {
                return Err(format!(
                    "no example {x} in {}",
                    engine.join("examples").display()
                ));
            }
            Some(src)
        }
    };
    let set = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let log = cortex_index::new_vault::create_vault(
        &engine,
        &cortex_index::new_vault::NewVaultArgs {
            dest: dest.clone(),
            name: w.get("--name").map(String::from),
            agent: w.get("--agent").unwrap_or("the agent").into(),
            owner: env_or("CORTEX_OWNER", "the owner"),
            from,
            git_name: set("CORTEX_GIT_NAME"),
            git_email: set("CORTEX_GIT_EMAIL"),
            ..Default::default()
        },
    )
    .map_err(|e| e.msg)?;
    println!("{log}");
    token::ensure_token(&dest);
    println!("MCP token in {folder}/{}", token::TOKEN_IGNORE);
    if memory.is_empty() {
        Ok(0)
    } else {
        import_into(&dest, &memory)
    }
}

fn pack(args: &[String]) -> R {
    use cortex_index::packs;
    let w = Words::parse(args, &[], &["--dry-run"])?;
    let action = w.at(0, "the pack action")?;
    let engine = engine()?;
    if action == "list" {
        for (name, _) in packs::load_packs(&engine) {
            println!("{name}");
        }
        return Ok(0);
    }
    let v = vault(w.at(1, "the vault")?)?;
    let rest = w.pos[2..].to_vec();
    let lines = match action {
        "status" => packs::status(&engine, &v),
        "install" => packs::install(&engine, &v, &rest),
        "update" => packs::update(&engine, &v, &rest, w.has("--dry-run")),
        "seal" => packs::seal(&v, w.at(2, "the artifact's path")?),
        x => return Err(format!("unknown pack action {x}\n{USAGE}")),
    }
    .map_err(|e| e.msg)?;
    print(&lines);
    Ok(0)
}

fn skill(args: &[String]) -> R {
    use cortex_index::skills;
    let w = Words::parse(args, &["--target", "--out"], &["--split", "--dry-run"])?;
    let action = w.at(0, "the skill action")?;
    let target = || {
        w.get("--target")
            .ok_or_else(|| format!("skill {action} needs --target"))
    };
    let out = |t: &str| {
        w.get("--out")
            .map_or_else(|| root().join(".cortex-skills").join(t), PathBuf::from)
    };
    let lines = match action {
        "list" => skills::listing(&vault(w.at(1, "the vault")?)?),
        "check" => {
            let (ok, lines) = skills::check(
                &vault(w.at(1, "the vault")?)?,
                w.pos.get(2).map(String::as_str),
            )
            .map_err(|e| e.msg)?;
            print(&lines);
            return Ok(u8::from(!ok));
        }
        "build" => {
            let t = target()?;
            skills::build(
                &vault(w.at(1, "the vault")?)?,
                w.at(2, "the skill")?,
                t,
                &out(t),
                w.has("--split"),
                w.has("--dry-run"),
            )
        }
        "export" => {
            let t = target()?;
            skills::export(
                &engine()?,
                w.at(1, "the pack")?,
                t,
                &out(t),
                w.has("--split"),
                w.has("--dry-run"),
            )
        }
        x => return Err(format!("unknown skill action {x}\n{USAGE}")),
    }
    .map_err(|e| e.msg)?;
    print(&lines);
    Ok(0)
}

fn users() -> cortex_hub::users::Store {
    let data = std::env::var("CORTEX_HUB_DATA")
        .ok()
        .filter(|v| !v.is_empty())
        .map_or_else(|| root().join(".cortex-hub"), PathBuf::from);
    cortex_hub::users::Store::open(data.join("users.json"))
}

fn people() -> R {
    let store = users();
    for u in store.list_users() {
        let roles = if u["admin"] == Value::Bool(true) {
            "hub admin".to_string()
        } else {
            let r: Vec<String> = u["roles"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(v, r)| format!("{v}: {}", r.as_str().unwrap_or_default()))
                .collect();
            if r.is_empty() {
                "no cortex".into()
            } else {
                r.join(", ")
            }
        };
        println!(
            "{} · {roles} · {} sessions",
            u["name"].as_str().unwrap_or_default(),
            u["sessions"]
        );
    }
    for i in store.list_invites() {
        let name = i["name"].as_str().filter(|n| !n.is_empty());
        let reset =
            i["reset"].as_str().is_some_and(|r| !r.is_empty()) || i["reset"] == Value::Bool(true);
        println!(
            "invitation {} for {}{}",
            i["id"].as_str().unwrap_or_default(),
            name.unwrap_or("(a name they pick)"),
            if reset { " (new password)" } else { "" }
        );
    }
    Ok(0)
}

fn invite(args: &[String]) -> R {
    use cortex_hub::users;
    let w = Words::parse(
        args,
        &["--name", "--role", "--reset", "--base"],
        &["--admin"],
    )?;
    let store = users();
    let by = env_or("CORTEX_OWNER", "the owner");
    let token = if let Some(name) = w.get("--reset") {
        let uid = store
            .list_users()
            .iter()
            .find(|u| {
                u["name"]
                    .as_str()
                    .is_some_and(|n| n.to_lowercase() == name.to_lowercase())
            })
            .and_then(|u| u["id"].as_str().map(String::from))
            .ok_or_else(|| format!("no account named {name}"))?;
        store.invite("", false, Map::new(), &by, Some(&uid))
    } else {
        let mut roles = Map::new();
        for (_, item) in w.opts.iter().filter(|(n, _)| n == "--role") {
            let (v, r) = item
                .rsplit_once('=')
                .ok_or_else(|| format!("--role {item}: VAULT=ROLE"))?;
            roles.insert(name_of(&vault(v)?), Value::from(r));
        }
        let roles = users::clean_roles(&Value::Object(roles), None).map_err(|e| e.0)?;
        store.invite(
            w.get("--name").unwrap_or(""),
            w.has("--admin"),
            roles,
            &by,
            None,
        )
    }
    .map_err(|e| e.0)?;
    let path = format!("/invite?t={token}");
    match w.get("--base").filter(|b| !b.is_empty()) {
        Some(b) => println!("{}{path}", b.trim_end_matches('/')),
        None => println!("open on the hub's LAN address: https://<hub>{path}"),
    }
    println!("it works once, within {} hours", users::INVITE_HOURS);
    Ok(0)
}

/// `cortex hub …`; `engine_cli` runs one engine command of this same program (for `brain`).
pub fn run(args: &[String], engine_cli: fn(&[String]) -> u8) -> R {
    let Some(cmd) = args.first().map(String::as_str) else {
        println!("{USAGE}");
        return Ok(2);
    };
    let rest = &args[1..];
    match cmd {
        "list" => {
            for (name, v) in vaults() {
                let have = update::file_version(&v.join("_brain/scripts/brain_core.py"));
                let tok = if token::token_path(&v).is_file() {
                    "token"
                } else {
                    "no token yet"
                };
                let have = if have.is_empty() { "?".into() } else { have };
                println!("{name:28} engine v{have:8} {tok}");
            }
            Ok(0)
        }
        "new" => new(rest),
        "brain" => {
            let v = vault(rest.first().ok_or(USAGE)?)?;
            let mut call = rest[1..].to_vec();
            if call.is_empty() {
                return Err(USAGE.into());
            }
            call.insert(1, v.to_string_lossy().into_owned());
            Ok(engine_cli(&call))
        }
        "doctor" => {
            let targets = match rest.first() {
                Some(n) => vec![vault(n)?],
                None => vaults().into_values().collect(),
            };
            let mut worst = 0;
            for v in targets {
                let mut out = Vec::new();
                let code = maint::doctor::cmd_doctor(&v, &mut out).map_err(|e| e.msg)?;
                println!("== {}", name_of(&v));
                print(&out);
                worst = worst.max(code);
            }
            Ok(worst)
        }
        "upgrade" => {
            let engine = engine()?;
            let all: Vec<PathBuf> = vaults().into_values().collect();
            let lines = update::upgrade_all(&engine, &all);
            if lines.is_empty() {
                println!(
                    "every vault already runs engine v{}, its data on the current schema",
                    update::hub_version(&engine)
                );
            }
            print(&lines);
            Ok(0)
        }
        "token" => {
            let w = Words::parse(rest, &[], &["--rotate"])?;
            let v = vault(w.at(0, "the vault")?)?;
            let t = if w.has("--rotate") {
                token::rotate_token(&v)
            } else {
                token::ensure_token(&v)
            };
            println!("{t}");
            Ok(0)
        }
        "commit" => {
            let w = Words::parse(rest, &["-m", "--message"], &[])?;
            let v = vault(w.at(0, "the vault")?)?;
            let message = w
                .get("-m")
                .or_else(|| w.get("--message"))
                .ok_or("commit needs -m MESSAGE")?;
            let env = owner_env()?;
            if gitcommit::git(&v, &["rev-parse", "--git-dir"], &[]).is_none_or(|r| !r.0) {
                return Err(format!(
                    "{} is not a git repository: create vaults with `new`, which makes one",
                    name_of(&v)
                ));
            }
            gitcommit::fix_filemode(&v);
            let add = gitcommit::git(&v, &["add", "-A"], &[]);
            if add.as_ref().is_none_or(|r| !r.0) {
                return Err(add.map_or_else(|| "git did not run".into(), |r| r.2));
            }
            let status = Command::new("git")
                .arg("-C")
                .arg(&v)
                .args(["commit", "-m", message])
                .envs(env)
                .status()
                .map_err(|e| e.to_string())?;
            Ok(status
                .code()
                .and_then(|c| u8::try_from(c).ok())
                .unwrap_or(1))
        }
        "precommit" => {
            let v = vault(rest.first().ok_or(USAGE)?)?;
            Ok(engine_cli(&[
                "precommit".into(),
                v.to_string_lossy().into_owned(),
            ]))
        }
        "pack" => pack(rest),
        "skill" => skill(rest),
        "ideas" => {
            let w = Words::parse(rest, &["--min-count"], &[])?;
            let v = vault(w.at(0, "the vault")?)?;
            if let Some(n) = w.get("--min-count") {
                let n: i64 = n.parse().map_err(|_| "--min-count: a number".to_string())?;
                let mut m = Map::new();
                m.insert("ideas_min_count".into(), Value::from(n));
                println!("{}", settings::save(&v, &m)?);
            }
            println!("{}", settings::find_ideas(&v)?);
            Ok(0)
        }
        "rem" => {
            let w = Words::parse(rest, &["--minutes"], &[])?;
            let v = vault(w.at(0, "the vault")?)?;
            let minutes = match w.get("--minutes") {
                Some(m) => m.parse().map_err(|_| "--minutes: a number".to_string())?,
                None => rem::settings(&v).budget,
            };
            let res = rem::dream(
                &v,
                minutes,
                None,
                None,
                &chrono::Local::now()
                    .format("%Y-%m-%dT%H:%M:%S%:z")
                    .to_string(),
            );
            let result = res.get("result").and_then(Value::as_str).unwrap_or("");
            println!("rem {}: {result}", name_of(&v));
            let done = res.get("done").and_then(Value::as_i64).unwrap_or(0) > 0;
            Ok(u8::from(!(done || result.starts_with("dreamed"))))
        }
        "memories" => {
            let base = env_or("CORTEX_MEMORY_ROOT", "/claude-projects");
            let found = cortex_index::memory::memory_folders(Path::new(&base));
            for m in &found {
                println!(
                    "{:3} notes  {:30}  {}",
                    m["notes"].as_u64().unwrap_or(0),
                    m["label"].as_str().unwrap_or_default(),
                    m["id"].as_str().unwrap_or_default()
                );
            }
            if found.is_empty() {
                println!("no Claude Code memory under {base} (CORTEX_CLAUDE_PROJECTS in .env)");
            }
            Ok(0)
        }
        "import" => {
            let v = vault(rest.first().ok_or(USAGE)?)?;
            if rest.len() < 2 {
                return Err("import <vault> <project>...".into());
            }
            import_into(&v, &rest[1..])
        }
        "people" => people(),
        "invite" => invite(rest),
        x => Err(format!("unknown command {x}\n{USAGE}")),
    }
}
