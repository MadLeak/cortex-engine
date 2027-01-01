//! `import-memory` de brain.py: las carpetas de memoria de Claude Code al grafo, por reglas y sin modelo
//! (puerto de `cmd_import_memory` y sus ayudas).
use crate::curate::{self, NewArgs};
use crate::maint::{be, MVault, R};
use crate::write::{save_node, sensitive, today, Ctx};
use cortex_core::norm;
use cortex_core::note::Fm;
use regex::Regex;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

const MAX_TITLE: usize = 80;
const MAX_SUMMARY: usize = 140;
const MAX_WORDS_LEAF: usize = 300;
const FORBIDDEN: &str = ":?/\\#^[]|*\"<>";

type Domain = (&'static str, &'static str);
const OTHER_DOMAIN: Domain = (
    "Imported notes",
    "Notes imported from another memory that fit no other domain.",
);

fn memory_domain(kind: &str) -> Domain {
    match kind {
        "user" => (
            "Owner profile",
            "Who the owner is: role, expertise and preferences.",
        ),
        "feedback" => (
            "Working agreements",
            "How the owner wants the work done: rules, corrections and confirmed approaches.",
        ),
        "project" => (
            "Projects",
            "Ongoing work, goals and constraints that the code alone does not show.",
        ),
        "reference" => (
            "References",
            "Where things live outside the vault: links, dashboards and tickets.",
        ),
        _ => OTHER_DOMAIN,
    }
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid regex"))
}

fn index_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(
        &R,
        r"^\s*-\s*\[([^\]]+)\]\(([^)]+\.md)\)\s*(?:[—–-]\s*(.*))?$",
    )
}

fn words(text: &str) -> usize {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"\w+").find_iter(text).count()
}

fn read_text(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap_or_default();
    String::from_utf8_lossy(&bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

/// El front matter plano de una nota de memoria (`name`, `description`, `type`, donde esté `type`) y su cuerpo.
pub fn read_memory(path: &Path) -> (HashMap<String, String>, String) {
    let text = read_text(path);
    let mut meta: HashMap<String, String> = HashMap::new();
    let mut body = text.clone();
    if let Some(after) = text.strip_prefix("---\n") {
        if let Some(end) = after.find("\n---").map(|i| i + 4) {
            for line in crate::write::splitlines(&text[4..end]) {
                let line = line.trim();
                if let Some((k, val)) = line.split_once(':') {
                    if !val.trim().is_empty() && matches!(k, "name" | "description" | "type") {
                        meta.entry(k.to_string()).or_insert_with(|| {
                            val.trim()
                                .trim_matches('"')
                                .trim_matches('\'')
                                .replace("\\\"", "\"")
                        });
                    }
                }
            }
            let rest = &text[end + 4..];
            body = match rest.split_once('\n') {
                Some((_, after)) => after.to_string(),
                None => String::new(),
            };
        }
    }
    (meta, body.trim().to_string())
}

/// El nombre corto de un proyecto a partir de la carpeta de Claude Code (su ruta con guiones).
pub fn memory_label(folder: &str) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    let parts: Vec<&str> = re(&R, r"[-_]+")
        .split(folder)
        .filter(|x| !x.is_empty())
        .collect();
    let mut cut = 0;
    for (i, x) in parts.iter().enumerate() {
        let low = x.to_lowercase();
        if low == "users" {
            cut = i + 2;
        } else if [
            "dev",
            "documents",
            "officialrepos",
            "repos",
            "projects",
            "src",
        ]
        .contains(&low.as_str())
        {
            cut = i + 1;
        }
    }
    let name = parts.get(cut..).unwrap_or(&[]).join(" ");
    if name.is_empty() {
        folder.to_string()
    } else {
        name
    }
}

fn take_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// El título de una memoria como título de nodo válido y único.
pub fn memory_title(raw: &str, taken: &HashSet<String>, label: &str) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    let mapped: String = raw
        .chars()
        .map(|ch| {
            if ch == ':' {
                " -".to_string()
            } else if FORBIDDEN.contains(ch) {
                "-".to_string()
            } else {
                ch.to_string()
            }
        })
        .collect();
    let squeezed = re(&R, r"\s+").replace_all(&mapped, " ").into_owned();
    let mut t = squeezed.trim_matches(|c| c == ' ' || c == '-').to_string();
    if t.is_empty() {
        t = "Memory".into();
    }
    t = take_chars(&t, MAX_TITLE).trim().to_string();
    if ["map", "claude", "panel", "proposals"].contains(&norm(&t).as_str()) {
        t.push_str(" (memory)");
    }
    let base = t.clone();
    let mut i = 1;
    while taken.contains(&norm(&t)) {
        i += 1;
        t = if i == 2 {
            format!("{} ({label})", take_chars(&base, MAX_TITLE - 20))
        } else {
            format!("{} ({label} {i})", take_chars(&base, MAX_TITLE - 20))
        };
    }
    t
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
        None => String::new(),
    }
}

pub struct ImportArgs {
    pub folders: Vec<String>,
    pub label: Option<String>,
    pub by: Option<String>,
    pub commit: bool,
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

fn porcelain(root: &Path, env: &[(&str, &str)]) -> BTreeSet<String> {
    git(
        root,
        &["status", "--porcelain=v1", "--untracked-files=all"],
        env,
    )
    .map(|(_, o, _)| {
        o.lines()
            .map(|x| x.chars().skip(3).collect::<String>())
            .collect()
    })
    .unwrap_or_default()
}

fn sort_key(p: &Path) -> String {
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if cfg!(windows) {
        name.to_lowercase()
    } else {
        name
    }
}

struct Plan {
    parent_name: String,
    label: String,
    note: PathBuf,
    idx_title: String,
    hook: String,
}

struct Chosen {
    source: String,
    title: String,
    domain: Domain,
    summary: String,
    body: String,
    label: String,
}

pub fn cmd_import_memory(root: &Path, a: &ImportArgs, out: &mut Vec<String>) -> R<u8> {
    cmd_import_memory_with_env(root, a, &[], out)
}

#[allow(clippy::too_many_lines)]
pub fn cmd_import_memory_with_env(
    root: &Path,
    a: &ImportArgs,
    git_env: &[(&str, &str)],
    out: &mut Vec<String>,
) -> R<u8> {
    let v = MVault::load(root)?;
    let by = a.by.clone().unwrap_or_default();
    let by = if by.trim().is_empty() {
        "owner".to_string()
    } else {
        by.trim().to_string()
    };
    let allowed: BTreeSet<String> = match v.cfg.get("allowed_addresses") {
        Some(serde_json::Value::Object(o)) => o.keys().map(|k| k.to_lowercase()).collect(),
        _ => BTreeSet::new(),
    };
    let mut plans: Vec<Plan> = Vec::new();
    for folder in &a.folders {
        let mut f = PathBuf::from(folder);
        if f.file_name().is_none_or(|n| n != "memory") && f.join("memory").is_dir() {
            f = f.join("memory");
        }
        if !f.is_dir() {
            return Err(be(format!("no memory folder at {folder}")));
        }
        let parent_name = f
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let label = match a.label.as_deref().filter(|l| !l.is_empty()) {
            Some(l) => l.to_string(),
            None => memory_label(&parent_name),
        };
        let mut listed: HashMap<String, (String, String)> = HashMap::new();
        if f.join("MEMORY.md").exists() {
            for line in crate::write::splitlines(&read_text(&f.join("MEMORY.md"))) {
                if let Some(m) = index_re().captures(line) {
                    if f.join(&m[2]).is_file() {
                        listed.insert(
                            m[2].to_string(),
                            (
                                m[1].trim().to_string(),
                                m.get(3).map_or("", |x| x.as_str()).trim().to_string(),
                            ),
                        );
                    }
                }
            }
        }
        let mut notes: Vec<PathBuf> = std::fs::read_dir(&f)
            .map_err(|e| be(e.to_string()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "md"))
            .collect();
        notes.sort_by_key(|p| sort_key(p));
        for note in notes {
            let name = note
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name != "MEMORY.md" {
                let (idx_title, hook) = listed.get(&name).cloned().unwrap_or_default();
                plans.push(Plan {
                    parent_name: parent_name.clone(),
                    label: label.clone(),
                    note,
                    idx_title,
                    hook,
                });
            }
        }
    }
    let in_git = root.join(".git").exists();
    let before_paths = if a.commit && in_git {
        Some(porcelain(root, git_env))
    } else {
        None
    };
    let mut have: HashSet<String> = v
        .net
        .iter()
        .map(|n| match n.n.fm.get("source") {
            Some(x) if crate::maint::truthy(Some(x)) => crate::maint::pystr(x),
            _ => String::new(),
        })
        .collect();
    if root.join("_inbox").is_dir() {
        static R: OnceLock<Regex> = OnceLock::new();
        let src = re(&R, r"(?m)^source: (claude-code memory .+)$");
        if let Ok(rd) = std::fs::read_dir(root.join("_inbox")) {
            for p in rd.flatten().map(|e| e.path()) {
                if p.extension().is_some_and(|x| x == "md") && p.is_file() {
                    if let Some(m) = src.captures(&read_text(&p)) {
                        have.insert(m[1].trim().to_string());
                    }
                }
            }
        }
    }
    let mut taken: HashSet<String> = v.title_ix.keys().cloned().collect();
    for d in ["user", "feedback", "project", "reference", ""] {
        taken.insert(norm(memory_domain(d).0));
    }
    let mut chosen: Vec<Chosen> = Vec::new();
    let (mut imported, mut skipped, mut inbox, mut known) = (0, 0, 0, 0);
    let mut slug_title: HashMap<String, String> = HashMap::new();
    for plan in &plans {
        let note_name = plan
            .note
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let source = format!("claude-code memory {}/{note_name}", plan.parent_name);
        let (meta, body) = read_memory(&plan.note);
        if have.contains(&source) {
            known += 1;
            continue;
        }
        let get = |k: &str| meta.get(k).cloned().unwrap_or_default();
        let joined = format!("{}\n{}\n{}", get("description"), plan.hook, body);
        if let Some(found) = sensitive(&joined, &allowed) {
            out.push(format!(
                "skipped {note_name}: possible {found} (allow an address in config allowed_addresses to import it)"
            ));
            skipped += 1;
            continue;
        }
        let stem = note_name
            .strip_suffix(".md")
            .unwrap_or(&note_name)
            .to_string();
        let raw = if !plan.idx_title.is_empty() {
            plan.idx_title.clone()
        } else {
            let from_name = capitalize(get("name").replace('-', " ").trim());
            if from_name.is_empty() {
                stem.clone()
            } else {
                from_name
            }
        };
        let title = memory_title(&raw, &taken, &plan.label);
        taken.insert(norm(&title));
        static WS: OnceLock<Regex> = OnceLock::new();
        let basis = if !get("description").is_empty() {
            get("description")
        } else if !plan.hook.is_empty() {
            plan.hook.clone()
        } else {
            title.clone()
        };
        let mut summary = re(&WS, r"\s+")
            .replace_all(&basis.replace("[[", "").replace("]]", ""), " ")
            .into_owned();
        if summary.chars().count() > MAX_SUMMARY {
            let cut = take_chars(&summary, MAX_SUMMARY - 1);
            let head = cut.rsplit_once(' ').map_or(cut.as_str(), |(h, _)| h);
            summary = format!("{}…", head.trim_end_matches([' ', ',', ';', ':']));
        }
        if words(&body) <= MAX_WORDS_LEAF {
            slug_title.insert(stem, title.clone());
            if !get("name").is_empty() {
                slug_title.insert(get("name"), title.clone());
            }
        }
        chosen.push(Chosen {
            source,
            title,
            domain: memory_domain(&get("type")),
            summary,
            body,
            label: plan.label.clone(),
        });
    }
    static LINKS: OnceLock<Regex> = OnceLock::new();
    let links = |text: &str| -> String {
        re(&LINKS, r"\[\[([^\]|#]+)(?:[|#][^\]]*)?\]\]")
            .replace_all(text, |m: &regex::Captures| {
                let name = m[1].trim();
                match slug_title.get(name) {
                    Some(t) => format!("[[{t}]]"),
                    None => name.to_string(),
                }
            })
            .into_owned()
    };
    for c in &chosen {
        let body = links(&c.body);
        if words(&body) > MAX_WORDS_LEAF {
            let rel = format!("_inbox/{} import {}.md", today(), c.title);
            let path = root.join(&rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| be(e.to_string()))?;
            }
            std::fs::write(
                &path,
                crate::state::platform_newlines(&format!(
                    "---\ncaptured: {}\nsource: {}\n---\n\n# {}\n\n{body}\n",
                    today(),
                    c.source,
                    c.title
                )),
            )
            .map_err(|e| be(e.to_string()))?;
            out.push(format!(
                "captured {rel}: over {MAX_WORDS_LEAF} words, for the curator to atomize"
            ));
            inbox += 1;
            continue;
        }
        let (domain, dsum) = c.domain;
        let vv = MVault::load(root)?;
        if !vv.exists(domain) {
            let msg = curate::new(
                root,
                &NewArgs {
                    layer: 1,
                    title: domain.to_string(),
                    summary: dsum.to_string(),
                    aliases: Some(Vec::new()),
                    ..NewArgs::default()
                },
            )?;
            out.push(msg);
        } else {
            let ctx = Ctx::load(root)?;
            if ctx.node(domain)?.layer() != Some(1) {
                return Err(be(format!(
                    "\"{domain}\" exists and is not an L1: rename it, then import again"
                )));
            }
        }
        let msg = curate::new(
            root,
            &NewArgs {
                layer: 2,
                title: c.title.clone(),
                summary: c.summary.clone(),
                up: Some(domain.to_string()),
                aliases: Some(Vec::new()),
                source: Some(c.source.clone()),
                ..NewArgs::default()
            },
        )?;
        out.push(msg);
        let ctx = Ctx::load(root)?;
        let mut n = ctx.node(&c.title)?.clone();
        let placeholder = "## Idea\n%% The idea in 2 to 5 sentences. %%";
        let heading = format!("# {}\n", c.title);
        n.text = if n.text.contains(placeholder) {
            n.text.replacen(placeholder, &format!("## Idea\n{body}"), 1)
        } else if n.text.contains(&heading) {
            n.text
                .replacen(&heading, &format!("{heading}\n{body}\n"), 1)
        } else {
            format!("\n{body}\n{}", n.text)
        };
        n.fm.insert("learned_by".to_string(), Fm::Str(by.clone()));
        save_node(root, &n.rel.clone(), &mut n.fm, &n.text.clone(), false).map_err(be)?;
        imported += 1;
    }
    out.push(format!(
        "imported {imported} memories · {known} already here · {inbox} to _inbox · {skipped} skipped"
    ));
    if let Some(before) = before_paths {
        if imported > 0 || inbox > 0 {
            let after = porcelain(root, git_env);
            let mine: Vec<String> = after.difference(&before).cloned().collect();
            let staged = git(root, &["diff", "--cached", "--name-only"], git_env)
                .map(|(_, o, _)| o.trim().to_string())
                .unwrap_or_default();
            if !staged.is_empty() {
                out.push("not committed: something else is staged in this vault".into());
            } else if !mine.is_empty() {
                let mut add: Vec<String> = vec!["add".into(), "--".into()];
                add.extend(mine.iter().map(|p| p.trim_matches('"').to_string()));
                let add_refs: Vec<&str> = add.iter().map(String::as_str).collect();
                let _ = git(root, &add_refs, git_env);
                let labels: BTreeSet<&str> = chosen.iter().map(|c| c.label.as_str()).collect();
                let labels = if labels.is_empty() {
                    "memory".to_string()
                } else {
                    labels.into_iter().collect::<Vec<_>>().join(", ")
                };
                let msg = format!(
                    "import: {} memories from Claude Code ({labels})",
                    imported + inbox
                );
                match git(root, &["commit", "-q", "-m", &msg], git_env) {
                    Some((true, _, _)) => out.push("committed".into()),
                    Some((false, o, e)) => {
                        let text = if e.trim().is_empty() { o } else { e };
                        let t = text.trim();
                        let n = t.chars().count();
                        out.push(format!(
                            "not committed: {}",
                            t.chars().skip(n.saturating_sub(300)).collect::<String>()
                        ));
                    }
                    None => out.push("not committed: ".into()),
                }
            }
        }
    }
    Ok(0)
}

/// Claude Code's memory folders the hub can see (one per project), with how many notes each holds.
pub fn memory_folders(base: &Path) -> Vec<serde_json::Value> {
    let mut found: Vec<(String, String, usize)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(base) {
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for p in dirs {
            let notes = std::fs::read_dir(p.join("memory")).map_or(0, |d| {
                d.flatten()
                    .filter(|f| {
                        let n = f.file_name().to_string_lossy().into_owned();
                        n.ends_with(".md") && n != "MEMORY.md" && f.path().is_file()
                    })
                    .count()
            });
            if notes > 0 {
                let id = p
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                found.push((memory_label(&id), id, notes));
            }
        }
    }
    found.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then(a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    found
        .into_iter()
        .map(|(label, id, notes)| serde_json::json!({"id": id, "label": label, "notes": notes}))
        .collect()
}
