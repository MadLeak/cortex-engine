//! The hub's commit of a finished task: `git_dirty`, `fix_filemode` and `agent_commit` of scripts/cortex_mcp.py. A server
//! that commits (the Cortex hub; `St::commit`) commits what a task's `finish` learned, and only that, as the owner when
//! the hub knows who that is and else as the agent.
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

/// The engine's own bookkeeping is never the owner's edit: it goes with the task that read.
pub const ENGINE_STATE: &str = "_brain/state/";

/// What `git -C vault args` printed: (success, stdout, stderr), None when git did not run.
pub fn git(vault: &Path, args: &[&str], env: &[(&str, &str)]) -> Option<(bool, String, String)> {
    let mut c = Command::new("git");
    c.arg("-C").arg(vault).args(args);
    for (k, v) in env {
        c.env(k, v);
    }
    let out = c.output().ok()?;
    Some((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

/// The paths git sees as changed or new in the vault (None when it is not a git repository).
pub fn git_dirty(vault: &Path) -> Option<BTreeSet<String>> {
    let (ok, out, _) = git(
        vault,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        &[],
    )?;
    if !ok {
        return None;
    }
    let items: Vec<&str> = out.split('\0').collect();
    let (mut set, mut i) = (BTreeSet::new(), 0);
    while i < items.len() {
        let e = items[i];
        if e.chars().count() > 3 {
            let path: String = e.chars().skip(3).collect();
            set.insert(path);
            if e.starts_with(['R', 'C']) {
                i += 1; // a rename or copy: its source path follows
            }
        }
        i += 1;
    }
    Some(set)
}

/// Whether the vault lives on a folder shared from Windows into a Linux container (Docker Desktop mounts it as 9p with
/// aname=drvfs): files made on the Windows side show up as mode 0777, so their executable bit means nothing.
fn windows_share(path: &Path) -> bool {
    let Ok(target) = path.canonicalize() else {
        return false;
    };
    let target = target.to_string_lossy().into_owned();
    let Ok(mounts) = std::fs::read_to_string("/proc/self/mounts") else {
        return false;
    };
    let (mut best, mut share) = (String::new(), false);
    for line in mounts.lines() {
        let p: Vec<&str> = line.split_whitespace().collect();
        if p.len() >= 4
            && (target == p[1] || target.starts_with(&format!("{}/", p[1].trim_end_matches('/'))))
            && p[1].len() > best.len()
        {
            best = p[1].to_string();
            share = p[2] == "9p" && p[3].contains("drvfs");
        }
    }
    share
}

/// On a Windows share git must not record the executable bit (core.fileMode false).
fn fix_filemode(vault: &Path) {
    if windows_share(vault)
        && git(vault, &["config", "core.fileMode"], &[]).is_none_or(|(_, o, _)| o.trim() != "false")
    {
        git(vault, &["config", "core.fileMode", "false"], &[]);
    }
}

fn tail(s: &str, n: usize) -> String {
    let t = s.trim();
    let c: Vec<char> = t.chars().collect();
    c[c.len().saturating_sub(n)..].iter().collect()
}

/// Commits what this task changed, and only that: paths that were already changed before it (the owner's own edits, say)
/// are left alone, and nothing is committed while something else is staged. The author and committer are the owner when
/// the hub knows who that is (CORTEX_GIT_NAME / CORTEX_GIT_EMAIL), else the agent, by name.
pub fn agent_commit(
    vault: &Path,
    by: Option<&str>,
    titles: &[String],
    before: &BTreeSet<String>,
) -> String {
    let Some(after) = git_dirty(vault) else {
        return "not a git repository: nothing committed".into();
    };
    let mine: Vec<String> = after
        .iter()
        .filter(|p| !before.contains(*p) || (before.contains(*p) && p.starts_with(ENGINE_STATE)))
        .cloned()
        .collect();
    if mine.is_empty() {
        return "nothing changed on disk: nothing committed".into();
    }
    let staged =
        git(vault, &["diff", "--cached", "--name-only"], &[]).map_or(String::new(), |g| g.1);
    if !staged.trim().is_empty() {
        return "something else is already staged in this vault: left uncommitted for its owner"
            .into();
    }
    fix_filemode(vault);
    let name = by.filter(|b| !b.is_empty()).unwrap_or("cortex-agent");
    let env_of = |k: &str| std::env::var(k).unwrap_or_default().trim().to_string();
    let (mut sign, mut email) = (env_of("CORTEX_GIT_NAME"), env_of("CORTEX_GIT_EMAIL"));
    if sign.is_empty() || email.is_empty() {
        sign = name.to_string();
        let mut slug = String::new();
        let mut dash = false;
        for c in name.to_lowercase().chars() {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                if dash && !slug.is_empty() {
                    slug.push('-');
                }
                dash = false;
                slug.push(c);
            } else {
                dash = true;
            }
        }
        email = format!(
            "{}@cortex.local",
            if slug.is_empty() { "agent" } else { &slug }
        );
    }
    let env = [
        ("GIT_AUTHOR_NAME", sign.as_str()),
        ("GIT_COMMITTER_NAME", sign.as_str()),
        ("GIT_AUTHOR_EMAIL", email.as_str()),
        ("GIT_COMMITTER_EMAIL", email.as_str()),
    ];
    let left: Vec<&String> = before
        .iter()
        .filter(|p| after.contains(*p) && !p.starts_with(ENGINE_STATE))
        .collect();
    let mut add = vec!["add", "--"];
    add.extend(mine.iter().map(String::as_str));
    if !git(vault, &add, &[]).is_some_and(|g| g.0) {
        return "git add failed: nothing committed".into();
    }
    let subject = format!("learning: {}", titles.join("; "));
    let subject = if subject.chars().count() <= 72 {
        subject
    } else {
        format!("{}...", subject.chars().take(69).collect::<String>())
    };
    let body = format!("by {name} through the Cortex MCP");
    match git(vault, &["commit", "-q", "-m", &subject, "-m", &body], &env) {
        Some((true, _, _)) => {}
        other => {
            let mut reset = vec!["reset", "-q", "--"];
            reset.extend(mine.iter().map(String::as_str));
            git(vault, &reset, &[]);
            let why = other.map_or(String::new(), |(_, o, e)| {
                tail(if e.trim().is_empty() { &o } else { &e }, 600)
            });
            return format!("the commit was refused, the changes stay on disk: {why}");
        }
    }
    let head = git(vault, &["log", "-1", "--format=%h"], &[])
        .map_or(String::new(), |g| g.1.trim().to_string());
    let mut out = format!(
        "committed {head} as {sign} <{email}> (learned by {name}): {} files",
        mine.len()
    );
    if !left.is_empty() {
        let shown: Vec<&str> = left.iter().take(5).map(|s| s.as_str()).collect();
        out.push_str(&format!(
            " · left alone, already changed before this task: {}",
            shown.join(", ")
        ));
    }
    out
}

/// Commits these paths as the owner, and only as the owner (CORTEX_GIT_NAME / CORTEX_GIT_EMAIL), and only when nothing
/// else is staged: what the hub writes on its own initiative never carries another name.
pub fn commit_paths(vault: &Path, paths: &[&str], message: &str) -> String {
    let env_of = |k: &str| std::env::var(k).unwrap_or_default();
    let (name, email) = (env_of("CORTEX_GIT_NAME"), env_of("CORTEX_GIT_EMAIL"));
    if name.is_empty() || email.is_empty() {
        return "not committed: set CORTEX_GIT_NAME and CORTEX_GIT_EMAIL".into();
    }
    let inside = git(vault, &["rev-parse", "--is-inside-work-tree"], &[])
        .is_some_and(|g| g.1.trim() == "true");
    if !inside {
        return "not committed: not a git repository".into();
    }
    if git(vault, &["diff", "--cached", "--name-only"], &[]).is_some_and(|g| !g.1.trim().is_empty())
    {
        return "not committed: something else is staged".into();
    }
    let here: Vec<&str> = paths
        .iter()
        .copied()
        .filter(|p| vault.join(p).exists())
        .collect();
    if here.is_empty() {
        return "nothing to commit".into();
    }
    let mut add = vec!["add", "--"];
    add.extend(&here);
    git(vault, &add, &[]);
    let env = [
        ("GIT_AUTHOR_NAME", name.as_str()),
        ("GIT_AUTHOR_EMAIL", email.as_str()),
        ("GIT_COMMITTER_NAME", name.as_str()),
        ("GIT_COMMITTER_EMAIL", email.as_str()),
    ];
    match git(vault, &["commit", "-q", "-m", message], &env) {
        Some((true, _, _)) => "committed as the owner".into(),
        Some((false, o, e)) => format!(
            "not committed: {}",
            tail(if e.trim().is_empty() { &o } else { &e }, 200)
        ),
        None => "not committed: git did not run".into(),
    }
}
