//! Creates a fresh Cortex vault from `template-vault/`: scaffold, engine, config, hooks, starter packs, git.
//! Pure-Rust port of `scripts/new_vault.py`.
use crate::build::{cmd_build, BuildArgs};
use crate::maint::{be, doctor::cmd_doctor, R};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

const SKIP_DIRS: [&str; 4] = ["state", "generated", "__pycache__", ".git"];
const SKIP_FILES: [&str; 3] = ["Panel.html", "Panel.md", "proposals.md"];

#[derive(Debug, Clone)]
pub struct NewVaultArgs {
    pub dest: std::path::PathBuf,
    pub name: Option<String>,
    pub agent: String,
    pub owner: String,
    pub curator: String,
    pub learner: Option<String>,
    pub siblings: Vec<(String, String)>,
    pub from: Option<std::path::PathBuf>,
    pub git_name: Option<String>,
    pub git_email: Option<String>,
    pub no_git: bool,
    pub no_packs: bool,
}

impl Default for NewVaultArgs {
    fn default() -> Self {
        Self {
            dest: std::path::PathBuf::new(),
            name: None,
            agent: "the agent".into(),
            owner: "the owner".into(),
            curator: "the curator agent".into(),
            learner: None,
            siblings: Vec::new(),
            from: None,
            git_name: None,
            git_email: None,
            no_git: false,
            no_packs: false,
        }
    }
}

pub fn copy_tree(src: &Path, dst: &Path) -> R<()> {
    if !src.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(dst).map_err(|e| be(e.to_string()))?;
    for entry in std::fs::read_dir(src).map_err(|e| be(e.to_string()))? {
        let entry = entry.map_err(|e| be(e.to_string()))?;
        let fname = entry.file_name();
        let name = fname.to_string_lossy();
        let from = entry.path();
        if from.is_dir() {
            if SKIP_DIRS.contains(&name.as_ref()) {
                continue;
            }
            copy_tree(&from, &dst.join(&fname))?;
        } else if from.is_file() {
            if name.ends_with(".pyc")
                || name.ends_with(".tmp")
                || SKIP_FILES.contains(&name.as_ref())
            {
                continue;
            }
            std::fs::copy(&from, dst.join(&fname)).map_err(|e| be(e.to_string()))?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn mark_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(perms.mode() | 0o111);
        let _ = std::fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
fn mark_executable(_path: &Path) {}

fn git(dest: &Path, args: &[&str]) -> (bool, String, String) {
    match Command::new("git").arg("-C").arg(dest).args(args).output() {
        Ok(o) => (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        ),
        Err(e) => (false, String::new(), e.to_string()),
    }
}

fn empty_dir(dest: &Path) {
    if let Ok(rd) = std::fs::read_dir(dest) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                let _ = std::fs::remove_dir_all(p);
            } else {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

pub fn create_vault(engine: &Path, a: &NewVaultArgs) -> R<String> {
    let dest = &a.dest;
    if dest.exists()
        && std::fs::read_dir(dest)
            .ok()
            .is_some_and(|mut r| r.next().is_some())
    {
        return Err(be(format!("{} exists and is not empty", dest.display())));
    }
    match create_inner(engine, a) {
        Ok(log) => Ok(log),
        Err(e) => {
            empty_dir(dest);
            Err(be(format!(
                "{}\nthe vault was not created: {} was emptied, so the same command can be run again",
                e.msg,
                dest.display()
            )))
        }
    }
}

fn create_inner(engine: &Path, a: &NewVaultArgs) -> R<String> {
    let dest = &a.dest;
    let mut lines = Vec::new();
    copy_tree(&engine.join("template-vault"), dest)?;
    if let Some(ref overlay) = a.from {
        if !overlay.is_dir() {
            return Err(be(format!("--from {}: not a folder", overlay.display())));
        }
        copy_tree(overlay, dest)?;
    }
    let skills_src = engine.join("skills");
    if skills_src.is_dir() {
        copy_tree(&skills_src, &dest.join(".claude/skills"))?;
    }

    let cfg_path = dest.join("_brain/config.json");
    let cfg_text = std::fs::read_to_string(&cfg_path).map_err(|e| be(e.to_string()))?;
    let mut cfg: Value = serde_json::from_str(&cfg_text).map_err(|e| be(e.to_string()))?;
    let folder_name = dest
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "cortex".into());
    let cur_vault = cfg["vault"].as_str().unwrap_or("");
    if a.name.is_some() || cur_vault.contains("{{") {
        cfg["vault"] = Value::String(a.name.clone().unwrap_or(folder_name));
    }
    if !a.siblings.is_empty() {
        let sibs = cfg
            .as_object_mut()
            .ok_or_else(|| be("config.json is not an object"))?
            .entry("siblings")
            .or_insert_with(|| serde_json::json!({}));
        if let Some(m) = sibs.as_object_mut() {
            for (k, v) in &a.siblings {
                m.insert(k.clone(), Value::String(v.clone()));
            }
        }
    }
    if let Some(ref learner) = a.learner {
        cfg["learner"] = Value::String(learner.clone());
    }
    let cfg_out = serde_json::to_string_pretty(&cfg).map_err(|e| be(e.to_string()))?;
    std::fs::write(&cfg_path, format!("{cfg_out}\n")).map_err(|e| be(e.to_string()))?;

    let vault_name = cfg["vault"].as_str().unwrap_or("cortex").to_string();
    let agents_path = dest.join("AGENTS.md");
    if agents_path.is_file() {
        let mut text = std::fs::read_to_string(&agents_path).map_err(|e| be(e.to_string()))?;
        for (key, val) in [
            ("VAULT", vault_name.as_str()),
            ("AGENT", a.agent.as_str()),
            ("OWNER", a.owner.as_str()),
            ("CURATOR", a.curator.as_str()),
        ] {
            text = text.replace(&format!("{{{{{key}}}}}"), val);
        }
        std::fs::write(&agents_path, text).map_err(|e| be(e.to_string()))?;
    }

    let hooks = dest.join(".githooks");
    if hooks.is_dir() {
        if let Ok(rd) = std::fs::read_dir(&hooks) {
            for e in rd.flatten() {
                if e.path().is_file() {
                    mark_executable(&e.path());
                }
            }
        }
    }

    lines.push(format!("vault {vault_name} at {}", dest.display()));

    let skip_packs = a.no_packs
        || a.from.is_some()
        || std::env::var("CORTEX_STARTER_PACKS").ok().as_deref() == Some("0");
    if !skip_packs {
        let starter_list = crate::packs::starters(engine);
        if !starter_list.is_empty() {
            let installed = crate::packs::install(engine, dest, &starter_list)?;
            lines.extend(installed);
        }
    }

    if a.no_git {
        let mut build_out = Vec::new();
        cmd_build(dest, &BuildArgs { quiet: false }, &mut build_out)?;
        lines.extend(build_out);
        lines.push(
            "no git: run `git init -b main && git config core.hooksPath .githooks` before the first commit"
                .into(),
        );
        return Ok(lines.join("\n"));
    }

    let _ = git(dest, &["init", "-q", "-b", "main"]);
    let _ = git(dest, &["config", "core.hooksPath", ".githooks"]);
    let _ = git(dest, &["config", "core.fileMode", "false"]);
    if let Some(ref gn) = a.git_name {
        let _ = git(dest, &["config", "user.name", gn]);
    }
    if let Some(ref ge) = a.git_email {
        let _ = git(dest, &["config", "user.email", ge]);
    }
    let mut build_out = Vec::new();
    cmd_build(dest, &BuildArgs { quiet: false }, &mut build_out)?;
    lines.extend(build_out);

    let (_, email, _) = git(dest, &["config", "user.email"]);
    if email.trim().is_empty() {
        lines.push(
            "no git identity: set one (git config user.name/user.email) and commit with `git add -A && git commit -m \"config: new vault\"`"
                .into(),
        );
        return Ok(lines.join("\n"));
    }
    let _ = git(dest, &["add", "-A"]);
    let (ok, out, err) = git(
        dest,
        &[
            "commit",
            "-q",
            "-m",
            "config: new vault from the Cortex template",
        ],
    );
    if ok {
        lines.push("first commit done (the pre-commit hook validated and built the vault)".into());
    } else {
        lines.push(format!("{out}{err}").trim().to_string());
    }
    let mut doc_out = Vec::new();
    let _ = cmd_doctor(dest, &mut doc_out);
    lines.extend(doc_out);
    Ok(lines.join("\n"))
}
