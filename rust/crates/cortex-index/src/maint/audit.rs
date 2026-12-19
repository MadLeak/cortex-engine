//! `audit` y `lint`: las reglas de validación de la bóveda (puerto de `audit` y `cmd_lint` de brain_core.py).
use super::{be, pystr, read_text, role_of, rx, truthy, MNote, MVault, R};
use crate::write::{self, splitlines};
use cortex_core::es::looks_spanish;
use cortex_core::norm;
use cortex_core::note::{Fm, FmMap};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

const FORBIDDEN: &str = ":?/\\#^[]|*\"<>";
const MAX_TITLE: usize = 80;
const MAX_SUMMARY: usize = 140;
const MAX_L1_CHILDREN: usize = 12;
const SYNAPSES: [&str; 6] = [
    "depends_on",
    "contradicts",
    "supersedes",
    "causes",
    "example_of",
    "related",
];
const STATUSES: [&str; 4] = ["provisional", "seed", "consolidated", "obsolete"];
const VERIFY_INTENTS: [&str; 9] = [
    "config", "file", "service", "endpoint", "version", "code", "rule", "behavior", "history",
];
const MAX_CHECKS: usize = 5;
/// Días tras los que el lint avisa de una nota aún provisional (config: `provisional_stale_days`).
const PROVISIONAL_STALE_DAYS: f64 = 30.0;
const SKILL_FILES: &str = "_attachments/skills";
const SKILL_INVOCATION: [&str; 3] = ["auto", "hidden", "user"];
const SKILL_LOAD: [&str; 2] = ["core", "on-demand"];
const VERIFY_FORMS: [&str; 6] = [
    r"(key|nokey)\s+\S+\s+in\s+\S.*?(\s+=\s*.+)?",
    r"(path|nopath)\s+\S.*",
    r"grep\s+.+?\s+in\s+\S.*",
    r"url\s+http://(localhost|127\.0\.0\.1)\S*\s+\S+\s*=\s*.+",
    r"version\s+\S+\s+contains\s+.+",
    r"service\s+\S+\s+active",
];

/// `artifact_digest`: sha256 de un archivo sobre bytes LF, para que un checkout con CRLF coincida con su sello.
fn artifact_digest(bytes: &[u8]) -> String {
    let mut lf = Vec::with_capacity(bytes.len());
    for (i, b) in bytes.iter().enumerate() {
        if *b != b'\r' || bytes.get(i + 1) != Some(&b'\n') {
            lf.push(*b);
        }
    }
    Sha256::digest(&lf)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `skill_errors`: las claves de skill de una nota y los archivos que especifica; vacío si no tiene ninguna.
fn skill_errors(v: &MVault, m: &MNote) -> Vec<String> {
    static NAME: OnceLock<Regex> = OnceLock::new();
    static ITEM: OnceLock<Regex> = OnceLock::new();
    let fm = &m.n.fm;
    let one_of =
        |x: Option<&Fm>, of: &[&str]| matches!(x, Some(Fm::Str(s)) if of.contains(&s.as_str()));
    let mut errs = Vec::new();
    if let Some(skill) = fm.get("skill") {
        let under_l1 = m.up().is_some_and(|u| !u.is_empty() && norm(&u) != "map");
        if m.role() != Some("domain") || !under_l1 {
            errs.push("`skill` belongs on a subdomain (an L1 under another L1)".into());
        }
        if !rx(&NAME, r"\A[a-z0-9][a-z0-9-]*\z").is_match(&pystr(skill)) {
            errs.push("`skill` is a lowercase name, such as raphael".into());
        }
        if !one_of(fm.get("skill_invocation"), &SKILL_INVOCATION) {
            errs.push(format!(
                "skill_invocation must be {}",
                SKILL_INVOCATION.join(", ")
            ));
        }
        for key in ["skill_version", "skill_description"] {
            if !truthy(fm.get(key)) {
                errs.push(format!("a skill needs {key}"));
            }
        }
    }
    if let Some(load) = fm.get("skill_load") {
        if m.role() != Some("concept") {
            errs.push("`skill_load` belongs on an L2, a part of a skill".into());
        }
        if !one_of(Some(load), &SKILL_LOAD) {
            errs.push(format!("skill_load must be {}", SKILL_LOAD.join(" or ")));
        }
    }
    for key in ["artifacts", "artifact_tests"] {
        let Some(value) = fm.get(key) else { continue };
        if m.role() != Some("leaf") {
            errs.push(format!(
                "`{key}` belongs on an L3, the note that specifies the file"
            ));
        }
        let items: Vec<String> = match value {
            Fm::List(l) => l.iter().map(pystr).collect(),
            one => vec![pystr(one)],
        };
        for item in items {
            let re = rx(
                &ITEM,
                r"\A_attachments/skills/([\w.-]+(?:/[\w.-]+)+) ([0-9a-f]{64})\z",
            );
            let parts = re
                .captures(&item)
                .map(|c| (c[1].to_string(), c[2].to_string()))
                .filter(|(rel, _)| !rel.split('/').any(|s| s == ".."));
            let Some((rel, sealed)) = parts else {
                let head: String = item.chars().take(80).collect();
                errs.push(format!(
                    "{key}: write `{SKILL_FILES}/<skill>/<file> <sha256>`, not {head}"
                ));
                continue;
            };
            // pathlib drops the "." segments, so they are dropped here too
            let path = rel
                .split('/')
                .filter(|s| *s != ".")
                .fold(v.root.join(SKILL_FILES), |p, s| p.join(s));
            let bytes = match std::fs::read(&path) {
                Ok(b) => b,
                Err(_) if !path.is_file() => {
                    errs.push(format!(
                        "{key}: {rel} is missing (write it again from this note, then seal it)"
                    ));
                    continue;
                }
                Err(e) => {
                    errs.push(format!("{key}: {rel} cannot be read ({e})"));
                    continue;
                }
            };
            if artifact_digest(&bytes) != sealed {
                errs.push(format!(
                    "{key}: {rel} is not the file this note sealed (run its tests, then seal it)"
                ));
            } else if let Some(found) = write::sensitive(
                &String::from_utf8_lossy(&bytes),
                &super::allowed_addresses(v),
            ) {
                errs.push(format!(
                    "{key}: possible {found} in {rel}; never store credentials or personal data"
                ));
            }
        }
    }
    errs
}

pub type Finding = (String, String, String);

fn types_of(layer: i64) -> &'static [&'static str] {
    match layer {
        1 => &["domain", "tools"],
        2 => &["concept", "tool"],
        _ => &["decision", "error", "example", "fact", "procedure"],
    }
}

fn max_words(layer: i64) -> usize {
    match layer {
        1 => 250,
        _ => 300,
    }
}

fn child_section(layer: Option<i64>) -> &'static str {
    match layer {
        Some(1) => "Branches",
        Some(2) => "Details",
        _ => "Refinements",
    }
}

/// `node_systems`: los sistemas en los que vale una nota (vacío = todos).
fn node_systems(m: &MNote) -> Vec<String> {
    let one = |v: &Fm| -> Option<String> {
        match v {
            Fm::Null => None,
            Fm::Str(s) if s.is_empty() => None,
            other => Some(pystr(other).trim().to_lowercase()),
        }
    };
    match m.n.fm.get("system") {
        Some(Fm::List(l)) => l.iter().filter_map(one).collect(),
        Some(v) => one(v).into_iter().collect(),
        None => Vec::new(),
    }
}

/// `contract_errors` sobre los valores del front matter.
fn contract_errors(fm: &FmMap) -> Vec<String> {
    static FORMS: OnceLock<Vec<Regex>> = OnceLock::new();
    let intent = fm.get("verify_intent");
    let kws = fm.get("verify_keywords");
    let checks_v = fm.get("verify");
    let checks: Vec<String> = match checks_v {
        Some(Fm::List(l)) => l.iter().map(pystr).collect(),
        Some(v) if truthy(Some(v)) => vec![pystr(v)],
        _ => Vec::new(),
    };
    let intent_empty = !truthy(intent);
    let kws_truthy = truthy(kws);
    if intent_empty && !kws_truthy && checks.is_empty() {
        return Vec::new();
    }
    let mut errs = Vec::new();
    let intent_s = match intent {
        Some(Fm::Str(s)) => Some(s.as_str()),
        _ => None,
    };
    if !intent_s.is_some_and(|i| VERIFY_INTENTS.contains(&i)) {
        let shown = if intent_empty {
            "-".to_string()
        } else {
            pystr(intent.unwrap_or(&Fm::Null))
        };
        errs.push(format!(
            "verify_intent \"{shown}\" is not one of {}",
            VERIFY_INTENTS.join(", ")
        ));
    }
    if let Some(k) = kws {
        if !matches!(k, Fm::List(_) | Fm::Null) {
            errs.push("verify_keywords must be a list".into());
        }
    }
    if checks.len() > MAX_CHECKS {
        errs.push(format!("{} verify checks (max {MAX_CHECKS})", checks.len()));
    }
    let forms = FORMS.get_or_init(|| {
        VERIFY_FORMS
            .iter()
            .map(|f| Regex::new(&format!(r"\A(?:{f})\z")).expect("valid verify form"))
            .collect()
    });
    for c in &checks {
        if !forms.iter().any(|f| f.is_match(c.trim())) {
            let head: String = c.chars().take(60).collect();
            errs.push(format!("verify check in no known form: {head}"));
        }
    }
    errs
}

/// Qué patrones de credencial salta una línea (`SECRETS`, uno por patrón que encaja).
fn secret_names(line: &str) -> Vec<&'static str> {
    static SECRETS: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    static PASS: OnceLock<Regex> = OnceLock::new();
    static RUN: OnceLock<Regex> = OnceLock::new();
    static SPECIAL: OnceLock<Regex> = OnceLock::new();
    let secrets = SECRETS.get_or_init(|| {
        [
            ("private key", r"-----BEGIN [A-Z ]*PRIVATE KEY-----"),
            ("AWS", r"\bAKIA[0-9A-Z]{16}\b"),
            ("API token", r"\b(?:sk-ant-|sk-)[A-Za-z0-9_\-]{20,}"),
            (
                "GitHub token",
                r"\b(?:ghp_|gho_|github_pat_)[A-Za-z0-9_]{20,}",
            ),
            ("Slack token", r"\bxox[baprs]-[A-Za-z0-9-]{10,}"),
            (
                "connection string",
                r"(?i)(?:server|data source)\s*=[^;\n]+;[^\n]*(?:password|pwd)\s*=\s*[^;\s]+",
            ),
        ]
        .into_iter()
        .map(|(n, p)| (n, Regex::new(p).expect("valid secret regex")))
        .collect()
    });
    let mut out: Vec<&'static str> = secrets
        .iter()
        .filter(|(_, p)| p.is_match(line))
        .map(|(n, _)| *n)
        .collect();
    let pass = rx(
        &PASS,
        r"(?i)\b(?:password|passwd|pwd|contraseña|contrasena)\s*[:=]\s*",
    );
    let run = rx(&RUN, r"\A[^\s,;]+");
    let special = rx(&SPECIAL, r"[\d@$!%?&#]");
    for m in pass.find_iter(line) {
        let rest = &line[m.end()..];
        let Some(first) = rest.chars().next() else {
            continue;
        };
        if "<*{[".contains(first) {
            continue;
        }
        if let Some(r) = run.find(rest) {
            if r.as_str().chars().count() >= 4 && special.is_match(r.as_str()) {
                out.push("password");
                break;
            }
        }
    }
    out
}

fn audit_secrets(v: &MVault, warnings: bool, out: &mut Vec<Finding>) {
    static PRE: OnceLock<Regex> = OnceLock::new();
    static GENERIC: OnceLock<Regex> = OnceLock::new();
    static DIGIT: OnceLock<Regex> = OnceLock::new();
    static LETTER: OnceLock<Regex> = OnceLock::new();
    static EMAIL: OnceLock<Regex> = OnceLock::new();
    let pre = rx(
        &PRE,
        r"(?i)begin|akia|sk-|gh[po]_|github_pat|xox|server|data source|pass|pwd|contrase|token|secret|key|@",
    );
    let generic = rx(
        &GENERIC,
        r#"(?i)\b(?:api[_-]?key|apikey|secret|client[_-]?secret|access[_-]?token|auth[_-]?token|token)\s*[:=]\s*['"]?([A-Za-z0-9_\-\.\/+=]{16,})"#,
    );
    let email = rx(
        &EMAIL,
        r"\b[\w.+-]+@(?:[\w-]+\.)+(?:[A-Za-z]{2,4}|[A-Za-z]{6,}|[A-Za-km-z][A-Za-z]{4}|l[A-Za-np-z][A-Za-z]{3}|lo[A-Zabd-z][A-Za-z]{2}|loc[A-Zb-z][A-Za-z]|loca[A-Za-km-z])\b",
    );
    let allowed: BTreeSet<String> = super::allowed_addresses(v);
    for (_, paths) in &v.titles {
        for rel in paths {
            let text = read_text(&v.root.join(rel));
            for (i, line) in splitlines(&text).into_iter().enumerate() {
                let num = i + 1;
                if !pre.is_match(line) {
                    continue;
                }
                for name in secret_names(line) {
                    out.push((
                        "ERROR".into(),
                        rel.clone(),
                        format!("line {num}: possible secret ({name}); never store credentials"),
                    ));
                }
                if let Some(c) = generic.captures(line) {
                    let g = &c[1];
                    if rx(&DIGIT, r"\d").is_match(g) && rx(&LETTER, r"[A-Za-z]").is_match(g) {
                        out.push((
                            "ERROR".into(),
                            rel.clone(),
                            format!(
                                "line {num}: possible secret (token or key); never store credentials"
                            ),
                        ));
                    }
                }
                if warnings
                    && !line.contains("obsidian://")
                    && email
                        .find_iter(line)
                        .any(|m| !allowed.contains(&m.as_str().to_lowercase()))
                {
                    out.push((
                        "WARN".into(),
                        rel.clone(),
                        format!(
                            "line {num}: possible personal data (email); store roles, not people"
                        ),
                    ));
                }
            }
        }
    }
}

fn has_cycle(v: &MVault, m: &MNote) -> bool {
    let mut seen: HashSet<String> = HashSet::from([m.k()]);
    let mut p = v.parent(m);
    while let Some(x) = p {
        if seen.contains(&x.k()) {
            return x.k() == m.k();
        }
        seen.insert(x.k());
        p = v.parent(x);
    }
    false
}

/// `over_limit`: los episodios son evidencia y no se atomizan.
fn over_limit(m: &MNote, layer: i64) -> bool {
    if role_of(Some(layer)) == Some("leaf")
        && matches!(m.typ(), Some(Fm::Str(t)) if t == "example")
        && matches!(m.n.fm.get("truth"), Some(Fm::Str(t)) if t == "historical")
    {
        return false;
    }
    m.n.body.words > max_words(layer)
}

fn number_list(nums: &[i64]) -> String {
    let s: Vec<String> = nums.iter().map(i64::to_string).collect();
    match s.len() {
        0 => String::new(),
        1 => s[0].clone(),
        n => format!("{} or {}", s[..n - 1].join(", "), s[n - 1]),
    }
}

pub fn audit(v: &MVault, warnings: bool) -> Vec<Finding> {
    static ID: OnceLock<Regex> = OnceLock::new();
    static SYS: OnceLock<Regex> = OnceLock::new();
    let id_re = rx(&ID, r"^\d{8}-\d{6}(?:-[0-9a-f]{2,8})?$");
    let sys_re = rx(&SYS, r"^[a-z][a-z0-9-]*$");
    let mut out: Vec<Finding> = Vec::new();
    macro_rules! e {
        ($r:expr, $($arg:tt)*) => { out.push(("ERROR".into(), $r.to_string(), format!($($arg)*))) };
    }
    macro_rules! w {
        ($r:expr, $($arg:tt)*) => { if warnings { out.push(("WARN".into(), $r.to_string(), format!($($arg)*))) } };
    }
    for rel in &v.loose {
        e!(
            rel,
            "note outside a domain folder (the root only allows CLAUDE.md and MAP.md)"
        );
    }
    for rel in &v.bad_utf8 {
        e!(rel, "the file is not valid UTF-8 (saved in another encoding?): re-save it as UTF-8; its text is read with replacement characters meanwhile");
    }
    for m in v.net.iter().filter(|m| m.has_fm && m.conflict) {
        e!(m.n.rel, "git merge conflict markers (<<<<<<< / >>>>>>>) are left in this note: resolve the conflict before committing");
    }
    for (_, paths) in &v.titles {
        if paths.len() > 1 {
            e!(paths[0], "duplicate title: {}", paths.join(", "));
        }
    }
    if warnings {
        // una nota provisional que nadie resuelve ocupa para siempre un sitio del límite: hay que decirlo
        let stale = v.cfg_f64("provisional_stale_days", PROVISIONAL_STALE_DAYS) as i64;
        let held: Vec<(&MNote, i64)> = v
            .net
            .iter()
            .filter(|m| m.status() == "provisional")
            .map(|m| (m, write::age_days(&v.root, &m.n.rel, &m.n.fm)))
            .filter(|(_, days)| *days > stale)
            .collect();
        if !held.is_empty() {
            let events = crate::hot::events_of(&v.root);
            let need = v.cfg_f64("confirm_sessions", write::CONFIRM_SESSIONS as f64) as i64;
            for (m, days) in held {
                let by = m.n.fm.get("learned_by").filter(|b| truthy(Some(b)));
                w!(
                    m.n.rel,
                    "provisional for {days} days (learned by {}), helped in {}/{need} sessions: credit it if it holds, contradict it if it is wrong, or archive it",
                    by.map_or("unknown".to_string(), pystr),
                    write::confirm_sessions_of(&events, &m.key()).len()
                );
            }
        }
    }
    let warn_dep: Vec<String> = match v.cfg.get("warn_dependency_on") {
        Some(serde_json::Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_str().map(String::from))
            .collect(),
        _ => Vec::new(),
    };
    let mut ids: HashMap<String, String> = HashMap::new();
    for m in &v.net {
        let r = m.n.rel.clone();
        let k = m.k();
        if !m.has_fm {
            e!(r, "no frontmatter");
            continue;
        }
        for er in &m.fm_errors {
            e!(r, "{er}");
        }
        let bad: BTreeSet<char> =
            m.n.title
                .chars()
                .filter(|c| FORBIDDEN.contains(*c))
                .collect();
        if !bad.is_empty() {
            let list: Vec<String> = bad.iter().map(char::to_string).collect();
            e!(r, "title with forbidden characters: {}", list.join(" "));
        }
        let tlen = m.n.title.chars().count();
        if tlen > MAX_TITLE {
            e!(r, "title of {tlen} characters (max {MAX_TITLE})");
        }
        let idv = m.n.fm.get("id");
        if !truthy(idv) {
            w!(r, "no id (run: brain.py lint --fix)");
        } else {
            let i = pystr(idv.unwrap_or(&Fm::Null));
            if !id_re.is_match(&i) {
                e!(r, "invalid id format: {i}");
            } else if let Some(other) = ids.get(&i) {
                e!(r, "duplicate id with {other}");
            } else {
                ids.insert(i, r.clone());
            }
        }
        let Some(layer) = m.layer().filter(|l| v.layer_set.contains(l)) else {
            e!(r, "layer must be {}", number_list(&v.layer_set));
            continue;
        };
        for er in contract_errors(&m.n.fm) {
            e!(r, "{er}");
        }
        for er in skill_errors(v, m) {
            e!(r, "{er}");
        }
        for x in node_systems(m) {
            if !sys_re.is_match(&x) {
                e!(
                    r,
                    "system \"{x}\" must be one lowercase word, such as ubuntu or windows"
                );
            }
        }
        let types = types_of(layer);
        let typ_ok = matches!(m.typ(), Some(Fm::Str(t)) if types.contains(&t.as_str()));
        if !typ_ok {
            let shown = m.typ().map_or("None".to_string(), pystr);
            e!(
                r,
                "type \"{shown}\" not valid for L{layer}: {}",
                types.join(", ")
            );
        }
        let up = m.up();
        if matches!(m.typ(), Some(Fm::Str(t)) if t == "tool") {
            if let Some(p) = up.as_deref().and_then(|u| v.get(&norm(u))) {
                if !matches!(p.typ(), Some(Fm::Str(t)) if t == "tools") {
                    w!(
                        r,
                        "a tool concept belongs under the Tools domain (type: tools)"
                    );
                }
            }
        }
        let status_ok =
            matches!(m.n.fm.get("status"), Some(Fm::Str(s)) if STATUSES.contains(&s.as_str()));
        if !status_ok {
            e!(r, "status must be {}", STATUSES.join(", "));
        }
        let s = m.summary();
        if s.trim().is_empty() {
            e!(r, "missing summary");
        } else if s.chars().count() > MAX_SUMMARY {
            e!(
                r,
                "summary of {} characters (max {MAX_SUMMARY})",
                s.chars().count()
            );
        } else if s.contains("[[") {
            e!(r, "the summary must not contain links");
        }
        if let Some(sp) = looks_spanish(&format!("{}\n{s}", m.n.title), &m.aliases()) {
            w!(r, "not_english: title or summary looks Spanish ({sp}); the vault is written in English (proper nouns can go in aliases)");
        }
        if !truthy(m.n.fm.get("created")) {
            w!(r, "no created date");
        }
        // jerarquía
        match up.as_deref() {
            None => e!(r, "missing up"),
            Some(u) if norm(u) == "map" => {
                if role_of(Some(layer)) != Some("domain") {
                    e!(r, "only L1 nodes hang from MAP");
                } else if m.n.rel != format!("{}/{}.md", m.n.title, m.n.title) {
                    w!(
                        r,
                        "expected location: {}/{}.md (use brain.py move)",
                        m.n.title,
                        m.n.title
                    );
                }
            }
            Some(u) => match v.get(&norm(u)) {
                None => e!(r, "up points to a missing node: {u}"),
                Some(p) => {
                    let checked = write::validate_parent(layer, Some(&p.n))
                        .and_then(|()| write::expected_path(layer, &m.n.title, Some(&p.n)));
                    match checked {
                        Ok(expected) => {
                            if expected != m.n.rel {
                                w!(r, "expected location: {expected} (use brain.py move)");
                            }
                        }
                        Err(msg) => e!(r, "{msg}"),
                    }
                    if !p.n.body.links.iter().any(|t| norm(t) == k) {
                        w!(
                            r,
                            "parent \"{}\" does not link to this node in ## {}",
                            p.n.title,
                            child_section(p.layer())
                        );
                    }
                    if has_cycle(v, m) {
                        e!(r, "cycle in the up chain");
                    }
                }
            },
        }
        // sinapsis
        let mut seen: HashSet<String> = HashSet::new();
        for x in &m.n.body.synapses {
            let tk = norm(&x.target);
            if !SYNAPSES.contains(&x.kind.as_str()) {
                e!(
                    r,
                    "line {}: unknown synapse type \"{}\" ({})",
                    x.line,
                    x.kind,
                    SYNAPSES.join(", ")
                );
            }
            if x.reason.is_empty() {
                e!(
                    r,
                    "line {}: synapse to \"{}\" without a reason",
                    x.line,
                    x.target
                );
            }
            if tk == k {
                e!(r, "line {}: synapse to itself", x.line);
            } else if seen.contains(&tk) {
                e!(r, "line {}: duplicate synapse to \"{}\"", x.line, x.target);
            } else if v.archive.contains(&tk) {
                w!(
                    r,
                    "line {}: synapse to an archived node: {}",
                    x.line,
                    x.target
                );
            } else if !v.exists(&x.target) {
                e!(r, "line {}: broken synapse to \"{}\"", x.line, x.target);
            }
            seen.insert(tk);
        }
        for line in &m.n.body.malformed {
            e!(
                r,
                "line {line} of Connections is malformed: use `- type:: [[Target]] — reason`"
            );
        }
        for t in &m.n.body.links {
            if !v.exists(t) && !seen.contains(&norm(t)) {
                w!(r, "link without target: [[{t}]]");
            }
        }
        if m.n.text.contains("obsidian://") {
            e!(r, "obsidian:// URIs only go in the external property");
        }
        for uri in m.external() {
            match super::parse_uri(&uri) {
                None => e!(
                    r,
                    "invalid external reference (use brain.py external add): {uri}"
                ),
                Some((vault, _)) => {
                    if warn_dep.contains(&vault) {
                        w!(r, "external dependency on \"{vault}\": keep it minimal");
                    }
                }
            }
        }
        if over_limit(m, layer) {
            w!(
                r,
                "{} words (max {}): atomize",
                m.n.body.words,
                max_words(layer)
            );
        }
        let role = role_of(Some(layer));
        if role == Some("domain") {
            let l2 = v.children.get(&k).map_or(0, |c| {
                c.iter()
                    .filter(|i| v.net[**i].role() == Some("concept"))
                    .count()
            });
            if l2 > MAX_L1_CHILDREN {
                w!(
                    r,
                    "{l2} concepts (max {MAX_L1_CHILDREN}): split into subdomains"
                );
            }
        }
        if !v.mentions.contains_key(&k) && role != Some("domain") {
            w!(r, "orphan: no node links to it");
        }
    }
    audit_secrets(v, warnings, &mut out);
    out
}

pub struct LintArgs {
    pub fix: bool,
    pub quiet: bool,
}

fn mtime_date(path: &Path) -> String {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map(|t| {
            chrono::DateTime::<chrono::Local>::from(t)
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_default()
}

pub fn cmd_lint(root: &Path, a: &LintArgs, out: &mut Vec<String>) -> R<u8> {
    let mut v = MVault::load(root)?;
    if a.fix {
        let mut fixed = 0;
        {
            let _lock = v.lock()?;
            for m in &v.net {
                if !m.has_fm {
                    continue;
                }
                let before = m.n.fm.clone();
                let mut fm = before.clone();
                fm.entry("id".to_string()).or_insert(Fm::Null);
                if !truthy(fm.get("id")) {
                    fm.insert("id".into(), Fm::Str(write::new_id()));
                }
                if !truthy(fm.get("created")) {
                    fm.insert("created".into(), Fm::Str(mtime_date(&root.join(&m.n.rel))));
                }
                if !truthy(fm.get("updated")) {
                    let c = fm.get("created").cloned().unwrap_or(Fm::Null);
                    fm.insert("updated".into(), c);
                }
                if !truthy(fm.get("status")) {
                    fm.insert("status".into(), Fm::Str("seed".into()));
                }
                if let Some(l) = m.layer() {
                    if (1..=5).contains(&l) && !truthy(fm.get("type")) {
                        let t = match l {
                            1 => "domain",
                            2 => "concept",
                            _ => "fact",
                        };
                        fm.insert("type".into(), Fm::Str(t.into()));
                    }
                }
                for key in ["aliases", "external"] {
                    if matches!(fm.get(key), None | Some(Fm::Null)) {
                        fm.insert(key.to_string(), Fm::List(Vec::new()));
                    }
                }
                if fm != before {
                    write::save_node(root, &m.n.rel, &mut fm, &m.n.text, false).map_err(be)?;
                    fixed += 1;
                }
            }
        }
        out.push(format!("fixed {fixed} nodes"));
        v = MVault::load(root)?;
    }
    let findings = audit(&v, !a.quiet);
    let errors = findings.iter().filter(|h| h.0 == "ERROR").count();
    for (level, path, msg) in findings.iter().take(200) {
        out.push(format!("{level:<5}  {path}: {msg}"));
    }
    if findings.len() > 200 {
        out.push(format!("… {} more findings", findings.len() - 200));
    }
    out.push(format!(
        "— {errors} errors · {} warnings · {} nodes",
        findings.len() - errors,
        v.net.len()
    ));
    Ok(u8::from(errors > 0))
}
