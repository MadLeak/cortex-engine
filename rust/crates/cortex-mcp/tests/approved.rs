//! A write that waits for its owner, from the agent's side, against what scripts/cortex_mcp.py does
//! (rust/fixtures/golden/approved.json, recorded by rust/tools/gen_golden_approved.py): the approval held only while the
//! node is unchanged, given back when the engine refuses, a denial returned again, and the commits.
mod common;
use cortex_hub::approvals::Store;
use cortex_mcp::actions::{curate, run, St};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

fn git(repo: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["-c", "user.name=Base", "-c", "user.email=base@x.test"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_write_waits_for_its_owner_as_in_python() {
    let g: Value =
        serde_json::from_str(include_str!("../../../fixtures/golden/approved.json")).unwrap();
    let rules: Vec<(Regex, String)> = g["normalize"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let to = r[1].as_str().unwrap().to_string();
            (Regex::new(r[0].as_str().unwrap()).unwrap(), to)
        })
        .collect();
    let norm = |t: &str| {
        rules.iter().fold(t.replace("\r\n", "\n"), |t, (re, to)| {
            re.replace_all(&t, regex::NoExpand(to)).into_owned()
        })
    };
    let (vaults, vault) = common::fresh_fern("approved");
    std::fs::write(
        vault.join(".gitignore"),
        "__pycache__/\n_brain/state/\n_brain/scripts/\n",
    )
    .unwrap();
    git(&vault, &["init", "-q"]);
    git(&vault, &["config", "core.autocrlf", "false"]);
    git(&vault, &["add", "-A"]);
    git(&vault, &["commit", "-q", "-m", "baseline"]);
    let store = Arc::new(Store::open(vaults.join("../approvals.json")));
    let mut st = St::new(
        vault.clone(),
        Some("tester".into()),
        false,
        Duration::from_secs(60),
    )
    .with_approvals(store.clone());
    st.commit = true;
    let id = Regex::new(r"[Rr]equest ([0-9a-f]{8})\b").unwrap();
    let mut saved: HashMap<String, String> = HashMap::new();
    let mut bad = Vec::new();
    for s in g["steps"].as_array().unwrap() {
        let name = s["name"].as_str().unwrap();
        if let Some(d) = s.get("decide") {
            let rid = &saved[d[0].as_str().unwrap()];
            store.decide(rid, d[1].as_str().unwrap(), "owner").unwrap();
            continue;
        }
        if let Some(a) = s.get("append") {
            let p = vault.join(a[0].as_str().unwrap());
            let text = std::fs::read_to_string(&p).unwrap() + a[1].as_str().unwrap();
            std::fs::write(p, text).unwrap();
            git(&vault, &["commit", "-q", "-am", "by hand"]);
            continue;
        }
        let head = git(&vault, &["rev-parse", "HEAD"]);
        let mut args = s["args"].clone();
        if let Some(k) = s.get("approval") {
            args["approval"] = json!(saved[k.as_str().unwrap()]);
        }
        let (ok, text) = match s["tool"].as_str().unwrap() {
            "curate" => curate(&st, args.as_object().unwrap()),
            _ => run(&st, &args),
        };
        if let Some(k) = s.get("save") {
            let rid = id.captures(&text).map_or(String::new(), |c| c[1].into());
            saved.insert(k.as_str().unwrap().into(), rid);
        }
        let mut got = json!({"ok": ok, "text": norm(&text)});
        if git(&vault, &["rev-parse", "HEAD"]) != head {
            let shown = git(&vault, &["show", "--name-only", "--format=", "-z", "HEAD"]);
            let mut files: Vec<&str> = shown.split('\0').filter(|f| !f.is_empty()).collect();
            files.sort_unstable();
            got["subject"] = json!(git(&vault, &["log", "-1", "--format=%an|%s"]).trim());
            got["files"] = json!(files);
        }
        if got != s["want"] {
            bad.push(format!("{name}\n  rust   {got}\n  python {}", s["want"]));
        }
    }
    for pair in g["same"].as_array().unwrap() {
        assert_eq!(
            saved[pair[0].as_str().unwrap()],
            saved[pair[1].as_str().unwrap()]
        );
    }
    let requests: Vec<Value> = store
        .listing(&["fern-cortex"])
        .iter()
        .map(|r| {
            let mut m = r.to_value(false);
            m.as_object_mut().unwrap().retain(|k, _| {
                ["verb", "status", "layer", "node", "by", "summary"].contains(&k.as_str())
            });
            m
        })
        .collect();
    if json!(requests) != g["requests"] {
        bad.push(format!(
            "requests\n  rust   {}\n  python {}",
            json!(requests),
            g["requests"]
        ));
    }
    let _ = std::fs::remove_dir_all(vaults.parent().unwrap());
    assert!(
        bad.is_empty(),
        "{} differences:\n{}",
        bad.len(),
        bad.join("\n")
    );
}
