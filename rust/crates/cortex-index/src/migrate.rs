//! `migrate` de brain.py: lleva los datos de la bóveda al esquema de este motor, sin modelo. Las tres migraciones
//! que el motor trae (`migrations/m0001..m0003`) están escritas aquí; la opción oculta `--dir` (otra carpeta de
//! migraciones de Python) no existe en Rust.
use crate::maint::audit::audit;
use crate::maint::pyjson::{self, J};
use crate::maint::{be, MVault, R};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

struct Migration {
    id: i64,
    title: &'static str,
}

const MIGRATIONS: [Migration; 3] = [
    Migration {
        id: 1,
        title: "baseline: engine state and the MCP token stay out of git",
    },
    Migration {
        id: 2,
        title: "the push token stays out of git",
    },
    Migration {
        id: 3,
        title: "the vault states its number of layers",
    },
];

const IGNORE: [&str; 9] = [
    "_brain/state/sessions/",
    "_brain/state/usage.jsonl",
    "_brain/state/.lock",
    "_brain/state/cache.json",
    "_brain/state/activity.js",
    "_brain/state/mcp.token",
    "_brain/state/*.pickle",
    "*.tmp",
    "__pycache__/",
];
const PUSH_TOKEN: &str = "_brain/state/remote.token";

fn read_text(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap_or_default();
    String::from_utf8_lossy(&bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

fn gitignore_lines(root: &Path) -> BTreeSet<String> {
    let path = root.join(".gitignore");
    if path.exists() {
        crate::write::splitlines(&read_text(&path))
            .into_iter()
            .map(|l| l.trim().to_string())
            .collect()
    } else {
        BTreeSet::new()
    }
}

fn config(root: &Path) -> Result<J, String> {
    let path = root.join("_brain").join("config.json");
    if !path.exists() {
        return Ok(J::Obj(Vec::new()));
    }
    pyjson::parse(&read_text(&path))
        .ok_or_else(|| "Expecting value: line 1 column 1 (char 0)".to_string())
}

fn plan(m: &Migration, root: &Path) -> Vec<String> {
    match m.id {
        1 => {
            let have = gitignore_lines(root);
            if IGNORE.iter().any(|l| !have.contains(*l)) {
                vec![".gitignore".into()]
            } else {
                vec![]
            }
        }
        2 => {
            if gitignore_lines(root).contains(PUSH_TOKEN) {
                vec![]
            } else {
                vec![".gitignore".into()]
            }
        }
        _ => match config(root) {
            Ok(c) if c.get("layers").is_some() => vec![],
            _ => vec!["_brain/config.json".into()],
        },
    }
}

fn write_text(path: &Path, text: &str) -> Result<(), String> {
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    std::fs::write(path, text).map_err(|e| e.to_string())
}

fn append_ignore(root: &Path, header: &str, lines: &[String]) -> Result<(), String> {
    let path = root.join(".gitignore");
    let mut text = if path.exists() {
        read_text(&path)
    } else {
        String::new()
    };
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !text.is_empty() && header.starts_with('\n') {
        text.push('\n');
    }
    text.push_str(header.trim_start_matches('\n'));
    text.push_str(&lines.join("\n"));
    text.push('\n');
    write_text(&path, &text)
}

fn up(m: &Migration, root: &Path) -> Result<(), String> {
    match m.id {
        1 => {
            let have = gitignore_lines(root);
            let missing: Vec<String> = IGNORE
                .iter()
                .filter(|l| !have.contains(**l))
                .map(|l| (*l).to_string())
                .collect();
            if missing.is_empty() {
                return Ok(());
            }
            append_ignore(
                root,
                "\n# Engine state and the MCP token stay out of git (migration 0001)\n",
                &missing,
            )
        }
        2 => {
            if gitignore_lines(root).contains(PUSH_TOKEN) {
                return Ok(());
            }
            append_ignore(
                root,
                "# The push token stays out of git (migration 0002)\n",
                &[PUSH_TOKEN.to_string()],
            )
        }
        _ => {
            let mut cfg = config(root)?;
            if cfg.get("layers").is_some() {
                return Ok(());
            }
            cfg.set("layers", J::Num("3".into()));
            write_text(
                &root.join("_brain").join("config.json"),
                &(pyjson::dumps(&cfg, false, Some(2), false) + "\n"),
            )
        }
    }
}

fn set_schema(root: &Path, n: i64) -> Result<(), String> {
    let mut cfg = config(root)?;
    cfg.set("schema", J::Num(n.to_string()));
    write_text(
        &root.join("_brain").join("config.json"),
        &(pyjson::dumps(&cfg, false, Some(2), false) + "\n"),
    )
}

fn vault_schema(root: &Path) -> i64 {
    match config(root).ok().and_then(|c| c.get("schema").cloned()) {
        Some(J::Num(n)) => n.parse::<i64>().unwrap_or(0),
        Some(J::Str(s)) => s.trim().parse::<i64>().unwrap_or(0),
        Some(J::Bool(true)) => 1,
        _ => 0,
    }
}

fn git(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Option<(bool, String, String)> {
    let r = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .envs(env.iter().copied())
        .output()
        .ok()?;
    Some((
        r.status.success(),
        String::from_utf8_lossy(&r.stdout).into_owned(),
        String::from_utf8_lossy(&r.stderr).into_owned(),
    ))
}

fn errors_in(root: &Path) -> R<usize> {
    let v = MVault::load(root)?;
    Ok(audit(&v, false).iter().filter(|h| h.0 == "ERROR").count())
}

pub struct MigrateArgs {
    pub dry_run: bool,
    pub commit: bool,
}

fn last_300(t: &str) -> String {
    let t = t.trim();
    let n = t.chars().count();
    t.chars().skip(n.saturating_sub(300)).collect()
}

pub fn cmd_migrate(root: &Path, a: &MigrateArgs, out: &mut Vec<String>) -> R<u8> {
    cmd_migrate_with_env(root, a, &[], out)
}

#[allow(clippy::too_many_lines)]
pub fn cmd_migrate_with_env(
    root: &Path,
    a: &MigrateArgs,
    git_env: &[(&str, &str)],
    out: &mut Vec<String>,
) -> R<u8> {
    let v = MVault::load(root)?;
    let cur = vault_schema(root);
    let top = MIGRATIONS.iter().map(|m| m.id).max().unwrap_or(0);
    if cur > top {
        return Err(be(format!(
            "schema {cur} is newer than this engine knows ({top}): upgrade the engine; nothing changed"
        )));
    }
    let pending: Vec<&Migration> = MIGRATIONS.iter().filter(|m| m.id > cur).collect();
    if pending.is_empty() {
        out.push(format!("schema {cur}: up to date"));
        return Ok(0);
    }
    let in_git = root.join(".git").exists();
    for m in pending {
        let label = format!("{:04} {}", m.id, m.title);
        let mut set: BTreeSet<String> = plan(m, root).into_iter().collect();
        set.insert("_brain/config.json".into());
        let paths: Vec<String> = set.into_iter().collect();
        if a.dry_run {
            out.push(format!("would apply {label}: {}", paths.join(", ")));
            continue;
        }
        if in_git {
            let mut args = vec!["status", "--porcelain=v1", "--"];
            args.extend(paths.iter().map(String::as_str));
            let dirty: Vec<String> = git(root, &args, git_env)
                .map(|(_, o, _)| o)
                .unwrap_or_default()
                .lines()
                .filter(|l| !l.starts_with("??"))
                .map(|l| l.chars().skip(3).collect())
                .collect();
            if !dirty.is_empty() {
                out.push(format!(
                    "✖ {label} waits: uncommitted changes in {}: commit or discard them, then migrate again",
                    dirty.join(", ")
                ));
                return Ok(1);
            }
        }
        let before: Vec<(String, Option<Vec<u8>>)> = paths
            .iter()
            .map(|p| (p.clone(), std::fs::read(root.join(p)).ok()))
            .collect();
        let errors_before = errors_in(root)?;
        let result: Result<(), String> = (|| {
            let _lock = v.lock().map_err(|e| e.msg)?;
            up(m, root)?;
            set_schema(root, m.id)?;
            drop(_lock);
            let errors = errors_in(root).map_err(|e| e.msg)?;
            if errors > errors_before {
                return Err(format!(
                    "lint found {} new errors after it",
                    errors - errors_before
                ));
            }
            Ok(())
        })();
        if let Err(e) = result {
            for (p, data) in before {
                match data {
                    None => {
                        let _ = std::fs::remove_file(root.join(&p));
                    }
                    Some(bytes) => {
                        let _ = std::fs::write(root.join(&p), bytes);
                    }
                }
            }
            out.push(format!("✖ {label} failed and was undone: {e}"));
            return Ok(1);
        }
        out.push(format!("applied {label}"));
        if a.commit && in_git {
            let staged = git(root, &["diff", "--cached", "--name-only"], git_env)
                .map(|(_, o, _)| o)
                .unwrap_or_default();
            if !staged.trim().is_empty() {
                out.push(format!(
                    "  not committed: something else is staged in this vault ({} ...)",
                    staged.split_whitespace().next().unwrap_or("")
                ));
                continue;
            }
            let mut add = vec!["add", "--"];
            add.extend(paths.iter().map(String::as_str));
            let _ = git(root, &add, git_env);
            match git(
                root,
                &["commit", "-q", "-m", &format!("migration: {label}")],
                git_env,
            ) {
                Some((true, _, _)) => out.push("  committed".into()),
                Some((false, o, e)) => out.push(format!(
                    "  not committed: {}",
                    last_300(if e.trim().is_empty() { &o } else { &e })
                )),
                None => out.push("  not committed: git not found".into()),
            }
        }
    }
    if !a.dry_run {
        out.push(format!("schema {}: up to date", vault_schema(root)));
    }
    Ok(0)
}
