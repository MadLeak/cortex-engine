//! The hub's commit of a finished task against Python: rust/fixtures/golden/gitcommit.json, recorded by
//! rust/tools/gen_golden_gitcommit.py from scripts/cortex_mcp.py's `agent_commit` on real temporary repositories. The same
//! repositories are built here and the answer, the commit's author, committer, subject, body and files, and what git
//! still sees afterwards are compared.
use cortex_mcp::gitcommit::{agent_commit, git, git_dirty};
use serde_json::Value;
use std::path::Path;

const IDENT: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "Base"),
    ("GIT_AUTHOR_EMAIL", "base@x.test"),
    ("GIT_COMMITTER_NAME", "Base"),
    ("GIT_COMMITTER_EMAIL", "base@x.test"),
];

fn apply(repo: &Path, ops: &Value) {
    for op in ops.as_array().into_iter().flatten() {
        if op == "commit_all" {
            git(repo, &["add", "-A"], &[]).unwrap();
            let r = git(repo, &["commit", "-q", "-m", "baseline"], &IDENT).unwrap();
            assert!(r.0, "{}", r.2);
        } else if op == "detach" {
            assert!(git(repo, &["checkout", "-q", "--detach"], &[]).unwrap().0);
        } else if let Some(w) = op.get("write") {
            let p = repo.join(w[0].as_str().unwrap());
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, w[1].as_str().unwrap()).unwrap();
        } else if let Some(s) = op.get("stage") {
            git(repo, &["add", s.as_str().unwrap()], &[]).unwrap();
        } else if let Some(h) = op.get("hook") {
            let p = repo.join(".git").join("hooks").join("pre-commit");
            std::fs::write(&p, format!("#!/bin/sh\n{}", h.as_str().unwrap())).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    }
}

#[test]
fn a_finished_task_is_committed_as_python_commits_it() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/gitcommit.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let base = std::env::temp_dir().join(format!("gitcommit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let hash = regex::Regex::new(r"committed [0-9a-f]+ as").unwrap();
    let mut bad = Vec::new();
    for (n, step) in g["steps"].as_array().unwrap().iter().enumerate() {
        let (sc, want) = (&step["scenario"], &step["want"]);
        let name = sc["name"].as_str().unwrap();
        let repo = base.join(format!("s{n}"));
        std::fs::create_dir_all(&repo).unwrap();
        let init = sc["git_init"] != Value::Bool(false);
        if init {
            assert!(git(&repo, &["init", "-q"], &[]).unwrap().0);
            git(&repo, &["config", "core.autocrlf", "false"], &[]);
        }
        apply(&repo, &sc["prepare"]);
        apply(&repo, &sc["dirty"]);
        let before = git_dirty(&repo).unwrap_or_default();
        apply(&repo, &sc["task"]);
        let titles: Vec<String> = sc["titles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_str().unwrap().to_string())
            .collect();
        let envs: Vec<(String, String)> = sc["env"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
            .collect();
        std::env::remove_var("CORTEX_GIT_NAME");
        std::env::remove_var("CORTEX_GIT_EMAIL");
        for (k, v) in &envs {
            std::env::set_var(k, v);
        }
        let got = agent_commit(
            &repo,
            sc["by"].as_str(),
            &titles,
            &before,
            sc["kind"].as_str().unwrap_or("learning"),
        );
        for (k, _) in &envs {
            std::env::remove_var(k);
        }
        let got = hash.replace(&got, "committed <H> as").into_owned();
        let mut diffs = Vec::new();
        if got != want["result"].as_str().unwrap() {
            diffs.push(format!("result {got:?} != {}", want["result"]));
        }
        if init {
            let log = git(&repo, &["log", "-1", "--format=%an|%ae|%cn|%ce|%s|%b"], &[])
                .unwrap()
                .1;
            if log.trim() != want["log"].as_str().unwrap() {
                diffs.push(format!("log {:?} != {}", log.trim(), want["log"]));
            }
            let files = git(
                &repo,
                &[
                    "show",
                    "--name-only",
                    "--format=",
                    "HEAD",
                    "-z",
                    "--no-renames",
                ],
                &[],
            )
            .unwrap()
            .1;
            let mut files: Vec<&str> = files.split('\0').filter(|f| !f.is_empty()).collect();
            files.sort_unstable();
            let w: Vec<&str> = want["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f.as_str().unwrap())
                .collect();
            if files != w {
                diffs.push(format!("files {files:?} != {w:?}"));
            }
            let after: Vec<String> = git_dirty(&repo).unwrap_or_default().into_iter().collect();
            let w: Vec<String> = want["after"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f.as_str().unwrap().to_string())
                .collect();
            if after != w {
                diffs.push(format!("after {after:?} != {w:?}"));
            }
            let staged = git(&repo, &["diff", "--cached", "--name-only"], &[])
                .unwrap()
                .1;
            if staged.trim() != want["staged"].as_str().unwrap() {
                diffs.push(format!("staged {:?}", staged.trim()));
            }
        }
        if !diffs.is_empty() {
            bad.push(format!("{name}: {}", diffs.join("; ")));
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
