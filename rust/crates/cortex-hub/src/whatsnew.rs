//! What's new: one post per release, read from `whats-new/` and opened by the hub as a forum thread. Ported from
//! scripts/hub_whatsnew.py; rust/tests/whatsnew.rs replays what Python answered (rust/tools/gen_golden_whatsnew.py).
//!
//! Each `whats-new/<version>-<slug>.md` has front matter (version, date, kind, title) and four sections. `publish`
//! opens a `whats-new` thread for every post, once per version (the forum remembers the key, so a thread the owner
//! deleted is not opened again). Nothing is written into the vaults.
use crate::forum::Store;
use crate::forum::{ForumError, Opening};
use fancy_regex::Regex;
use serde_json::Value;
use std::path::Path;
use std::sync::OnceLock;

pub const KINDS: [&str; 3] = ["feature", "fix", "change"];
pub const FIELDS: [&str; 4] = ["version", "date", "kind", "title"];
pub const SECTIONS: [&str; 4] = [
    "What changed",
    "What you can do now",
    "Limits and rules",
    "Requires",
];
pub const AUTHOR: &str = "hub";

/// One post, as `load` returns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    pub version: String,
    pub date: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub file: String,
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("a valid pattern"))
}

/// Python's `str.strip()`: Unicode white space plus the four separators \x1c to \x1f.
fn py_strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
}

/// The numbers of a version, to compare as numbers (`2.10.0` after `2.9.0`).
pub fn vkey(v: &str) -> Vec<u128> {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"\d+")
        .find_iter(v)
        .filter_map(|m| m.ok())
        .map(|m| m.as_str().parse::<u128>().unwrap_or(u128::MAX))
        .collect()
}

/// (front matter fields, body). Front matter is `key: value` lines between two `---` lines.
pub fn parse(text: &str) -> (Vec<(String, String)>, String) {
    static R: OnceLock<Regex> = OnceLock::new();
    let text = text.replace("\r\n", "\n");
    let r = re(&R, r"(?s)\A---\n(.*?)\n---\n(.*)\z");
    let Ok(Some(m)) = r.captures(&text) else {
        return (Vec::new(), text);
    };
    let mut meta: Vec<(String, String)> = Vec::new();
    for ln in m[1].split('\n') {
        if let Some((k, v)) = ln.split_once(':') {
            let k = py_strip(k);
            if !k.is_empty() {
                let v = py_strip(v).to_string();
                match meta.iter_mut().find(|(mk, _)| mk == k) {
                    Some(slot) => slot.1 = v,
                    None => meta.push((k.to_string(), v)),
                }
            }
        }
    }
    (meta, py_strip(&m[2]).to_string())
}

fn get<'a>(meta: &'a [(String, String)], k: &str) -> &'a str {
    meta.iter()
        .find(|(mk, _)| mk == k)
        .map(|(_, v)| v.as_str())
        .unwrap_or("")
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// What is wrong with one post file (empty when it is fine).
pub fn problems(path: &Path) -> Vec<String> {
    static FILE: OnceLock<Regex> = OnceLock::new();
    static DATE: OnceLock<Regex> = OnceLock::new();
    static HEADS: OnceLock<Regex> = OnceLock::new();
    let name = file_name(path);
    let Some(m) = re(&FILE, r"^(\d+\.\d+\.\d+)-[a-z0-9][a-z0-9-]*\.md$")
        .captures(&name)
        .ok()
        .flatten()
    else {
        return vec![format!("{name}: the name is <version>-<slug>.md")];
    };
    let mut out = Vec::new();
    let text = match std::fs::read(path)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
    {
        Some(t) => t,
        None => return vec![format!("{name}: cannot be read as UTF-8 text")],
    };
    let (meta, body) = parse(&text);
    for k in FIELDS {
        if get(&meta, k).is_empty() {
            out.push(format!("{name}: front matter lacks {k}"));
        }
    }
    let version = get(&meta, "version");
    if !version.is_empty() && version != &m[1] {
        out.push(format!(
            "{name}: front matter version {version} differs from the file name"
        ));
    }
    let kind = get(&meta, "kind");
    if !kind.is_empty() && !KINDS.contains(&kind) {
        out.push(format!("{name}: kind is one of {}", KINDS.join(", ")));
    }
    let date = get(&meta, "date");
    if !date.is_empty()
        && !re(&DATE, r"^\d{4}-\d{2}-\d{2}\z")
            .is_match(date)
            .unwrap_or(false)
    {
        out.push(format!("{name}: date is YYYY-MM-DD"));
    }
    let heads: Vec<String> = re(&HEADS, r"(?m)^## (.+?)\s*$")
        .captures_iter(&body)
        .filter_map(|c| c.ok())
        .map(|c| c[1].to_string())
        .collect();
    for s in SECTIONS {
        if !heads.iter().any(|h| h == s) {
            out.push(format!("{name}: lacks the section '{s}'"));
        } else {
            let pat = format!(r"(?m)^## {}\s*\n+\S", fancy_regex::escape(s));
            let ok = Regex::new(&pat)
                .map(|r| r.is_match(&body).unwrap_or(false))
                .unwrap_or(false);
            if !ok {
                out.push(format!("{name}: the section '{s}' is empty"));
            }
        }
    }
    out
}

/// The posts of the folder, oldest version first; files that do not parse are left out.
pub fn load(folder: &Path) -> Vec<Post> {
    let mut names: Vec<std::path::PathBuf> = std::fs::read_dir(folder)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "md"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let mut posts = Vec::new();
    for f in names {
        if !problems(&f).is_empty() {
            continue;
        }
        let Some(text) = std::fs::read(&f)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
        else {
            continue;
        };
        let (meta, body) = parse(&text);
        posts.push(Post {
            version: get(&meta, "version").to_string(),
            date: get(&meta, "date").to_string(),
            kind: get(&meta, "kind").to_string(),
            title: get(&meta, "title").to_string(),
            body,
            file: file_name(&f),
        });
    }
    posts.sort_by_key(|p| vkey(&p.version));
    posts
}

pub fn thread_title(p: &Post) -> String {
    format!("{} {}: {}", p.version, p.kind, p.title)
}

pub fn thread_text(p: &Post) -> String {
    format!(
        "What's new in Cortex {} ({}, {})\n\n{}",
        p.version, p.kind, p.date, p.body
    )
}

/// Open a whats-new thread for every post the forum has not published; returns the versions opened and what was
/// refused (each refusal as the line the hub prints). Only posts whose version is at most `engine` (compared as
/// numbers) are opened: a post written ahead of its release waits until that version ships. A post the forum refuses
/// (too long, looks like a secret) is skipped.
pub fn publish(store: &Store, folder: &Path, engine: Option<&str>) -> (Vec<String>, Vec<String>) {
    let (mut opened, mut refused) = (Vec::new(), Vec::new());
    let ceiling = engine.map(vkey);
    for p in load(folder) {
        if ceiling.as_ref().is_some_and(|c| vkey(&p.version) > *c) {
            continue;
        }
        let key = format!("whats-new:{}", p.version);
        let how = Opening {
            agent: false,
            viewer: None,
            key: Some(&key),
        };
        match store.create(
            AUTHOR,
            &Value::from("whats-new"),
            &Value::from(thread_title(&p)),
            &Value::from(thread_text(&p)),
            "",
            &how,
        ) {
            Ok(Some(_)) => opened.push(p.version.clone()),
            Ok(None) => {}
            Err(e @ ForumError::Refused(_)) => {
                refused.push(format!("whats-new {}: not opened ({e})", p.version))
            }
            Err(e) => refused.push(format!("whats-new {}: not opened ({e})", p.version)),
        }
    }
    (opened, refused)
}
