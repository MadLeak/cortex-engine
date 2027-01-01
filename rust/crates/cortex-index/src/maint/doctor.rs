//! `doctor`: comprueba el entorno, Git, los ganchos y el motor (puerto de `cmd_doctor` de brain_core.py).
//!
//! Diferencias con Python, por no tener Rust ni intérprete ni red en este camino: la primera línea no dice la
//! versión de Python; la visibilidad de un remoto en una forja pública no se consulta (queda `unknown` y no se
//! comprueba); "este motor" son los archivos de `_brain/scripts/` de la propia bóveda.
use super::{rx, MVault, R, VERSION};
use regex::Regex;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// Esquema de datos que conoce este motor: el mayor `ID` de `migrations/` (`engine_schema`).
pub const ENGINE_SCHEMA: i64 = 3;
const PUBLIC_FORGES: [&str; 4] = ["github.com", "gitlab.com", "codeberg.org", "bitbucket.org"];

/// `parse_remote`: `(host, dueño/nombre)` de una URL de remoto Git, o `None` para una ruta local.
pub fn parse_remote(url: &str) -> Option<(String, String)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    static DRIVE: OnceLock<Regex> = OnceLock::new();
    let url = url.trim();
    let re = rx(
        &RE,
        r"(?i)^(?:[a-z+]+://)?(?:[^@/]+@)?([^/:]+)(?::\d+)?[:/](.+?)(?:\.git)?/?$",
    );
    let m = re.captures(url)?;
    if url.starts_with(['/', '.'])
        || url.starts_with("file:")
        || rx(&DRIVE, r"^[A-Za-z]:[\\/]").is_match(url)
    {
        return None;
    }
    Some((m[1].to_lowercase(), m[2].trim_matches('/').to_string()))
}

/// `remote_visibility` sin red: `self-hosted` si no es una forja pública, `unknown` si habría que preguntarle.
pub fn remote_visibility(url: &str) -> &'static str {
    match parse_remote(url) {
        Some((host, _)) if PUBLIC_FORGES.contains(&host.as_str()) => "unknown",
        _ => "self-hosted",
    }
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let r = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    r.status
        .success()
        .then(|| String::from_utf8_lossy(&r.stdout).trim().to_string())
}

/// `Path.resolve()` sin exigir que exista: absoluta, sin `.` ni `..`.
fn resolve(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    let s = out.to_string_lossy().into_owned();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
}

/// `hot_stats`: `(desde, lecturas, lecturas de un nodo caliente, créditos de un nodo caliente sin leerlo)`.
fn hot_stats(v: &MVault) -> Option<(String, usize, usize, usize)> {
    use crate::usage::{parse_events, parse_instant};
    use std::collections::HashSet;
    let text = crate::state::read_state_text(&v.state_dir().join("hot.jsonl"));
    let mut sets: Vec<(f64, HashSet<String>)> = Vec::new();
    for line in text.lines() {
        let Some(j) = super::pyjson::parse(line) else {
            continue;
        };
        let t = j
            .get("t")
            .and_then(super::pyjson::J::as_str)
            .and_then(parse_instant);
        let keys: HashSet<String> = match j.get("keys") {
            Some(super::pyjson::J::Arr(a)) => a
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
            _ => continue,
        };
        if let Some(t) = t {
            sets.push((t, keys));
        }
    }
    let first = sets.first()?.0;
    let hot_at = |t: f64| -> HashSet<String> {
        let mut cur: Option<&HashSet<String>> = None;
        for (ts, ks) in &sets {
            if *ts >= t {
                break;
            }
            cur = Some(ks);
        }
        cur.cloned().unwrap_or_default()
    };
    let events = parse_events(&crate::state::read_state_text(
        &v.state_dir().join("usage.jsonl"),
    ));
    let read_in: HashSet<(Option<String>, String)> = events
        .iter()
        .filter(|e| e.e == "read")
        .map(|e| (e.s.clone(), e.k.clone()))
        .collect();
    let (mut reads, mut hot_reads, mut zero) = (0, 0, 0);
    for e in &events {
        if e.t < first {
            continue;
        }
        if e.e == "read" {
            reads += 1;
            hot_reads += usize::from(hot_at(e.t).contains(&e.k));
        } else if e.e == "used"
            && hot_at(e.t).contains(&e.k)
            && !read_in.contains(&(e.s.clone(), e.k.clone()))
        {
            zero += 1;
        }
    }
    let since = chrono::DateTime::from_timestamp(first as i64, 0)?
        .date_naive()
        .format("%Y-%m-%d")
        .to_string();
    Some((since, reads, hot_reads, zero))
}

struct Report<'a> {
    out: &'a mut Vec<String>,
    failures: usize,
}

impl Report<'_> {
    fn check(&mut self, ok: bool, text: impl AsRef<str>) {
        self.out
            .push(format!("{}{}", if ok { "✔ " } else { "✖ " }, text.as_ref()));
        self.failures += usize::from(!ok);
    }
}

pub fn cmd_doctor(root: &Path, out: &mut Vec<String>) -> R<u8> {
    let v = MVault::load(root)?;
    let mut r = Report { out, failures: 0 };
    r.check(true, "Python (not needed: this is the Rust engine)");
    let g = |args: &[&str]| git(&v.root, args);
    r.check(
        g(&["rev-parse", "--is-inside-work-tree"]).as_deref() == Some("true"),
        "Git repository",
    );
    let email = g(&["config", "user.email"]);
    let shown = |x: &Option<String>| x.clone().unwrap_or_else(|| "None".into());
    r.check(
        email.as_deref().is_some_and(|e| !e.is_empty()),
        format!(
            "Git identity: {} <{}>",
            shown(&g(&["config", "user.name"])),
            shown(&email)
        ),
    );
    r.check(
        // (the hub's image points git at its own copy of the same hooks: CORTEX_HOOKS)
        g(&["config", "core.hooksPath"]).is_some_and(|p| {
            p == ".githooks" || std::env::var("CORTEX_HOOKS").is_ok_and(|h| h == p)
        }),
        "core.hooksPath = .githooks",
    );
    r.check(
        v.root.join(".githooks").join("pre-commit").exists(),
        "pre-commit hook present",
    );
    r.check(
        v.root.join(".githooks").join("pre-push").exists(),
        "pre-push hook present (a cortex is never pushed to a public repository)",
    );
    for line in g(&["remote", "-v"]).unwrap_or_default().lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 3 && parts[2] == "(push)" {
            let seen = remote_visibility(parts[1]);
            if seen != "unknown" {
                r.check(
                    seen != "public",
                    format!("remote {} is {seen} (a cortex is never public)", parts[0]),
                );
            }
        }
    }
    r.check(
        v.root.join("_brain").join("config.json").exists(),
        "_brain/config.json",
    );
    let count = super::layer_count(&v.cfg);
    if !(super::MIN_LAYERS..=super::MAX_LAYERS).contains(&count) {
        r.check(
            false,
            format!(
                "this vault has {count} layers; this engine builds {} to {}",
                super::MIN_LAYERS,
                super::MAX_LAYERS
            ),
        );
    }
    let have = match v.cfg.get("schema") {
        Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(serde_json::Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    };
    let want = ENGINE_SCHEMA;
    r.check(
        have == want,
        format!(
            "vault schema {have} (this engine's: {want}){}",
            if have == want {
                ""
            } else if have < want {
                ": run `brain.py migrate`"
            } else {
                ": the engine is older than the vault"
            }
        ),
    );
    r.check(v.root.join("CLAUDE.md").exists(), "CLAUDE.md (L0)");
    r.check(v.root.join(".obsidian").is_dir(), "Obsidian configuration");
    let here = v.root.join("_brain").join("scripts");
    r.check(
        here.join("panel.html").exists(),
        "panel template _brain/scripts/panel.html",
    );
    if let Some(serde_json::Value::Object(sibs)) = v.cfg.get("siblings") {
        for (name, rel) in sibs {
            let rel = rel.as_str().unwrap_or("");
            let other = resolve(&v.root.join(rel).join("_brain").join("scripts"));
            if other.join("brain.py").exists() {
                let src = if other.join("brain_core.py").exists() {
                    other.join("brain_core.py")
                } else {
                    other.join("brain.py")
                };
                static VER: OnceLock<Regex> = OnceLock::new();
                let text = super::read_text(&src);
                let theirs = rx(&VER, r#"(?m)^VERSION = "([^"]+)""#)
                    .captures(&text)
                    .map_or("?".to_string(), |m| m[1].to_string());
                r.check(
                    theirs == VERSION,
                    format!("same engine version in \"{name}\" (v{theirs})"),
                );
                let same = ["brain.py", "brain_core.py", "panel.html"].iter().all(|f| {
                    matches!(
                        (std::fs::read(other.join(f)), std::fs::read(here.join(f))),
                        (Ok(a), Ok(b)) if a == b
                    )
                });
                if theirs == VERSION && !same {
                    r.out.push(format!(
                        "! \"{name}\" runs v{VERSION} with different files: reinstall the engine there"
                    ));
                }
            } else {
                r.check(
                    false,
                    format!(
                        "sibling vault \"{name}\" not found at {}",
                        other
                            .parent()
                            .and_then(Path::parent)
                            .unwrap_or(&other)
                            .display()
                    ),
                );
            }
        }
    }
    if let Some((since, reads, hot_reads, zero)) = hot_stats(&v) {
        r.out.push(format!(
            "· hot memory since {since}: {zero} answers from the Hot list with no read · {hot_reads} of {reads} reads were of a node the Hot list already held"
        ));
    }
    let failures = r.failures;
    r.out.push(format!(
        "— engine v{VERSION} · {} nodes · {failures} failures",
        v.net.len()
    ));
    Ok(u8::from(failures > 0))
}
