//! Camino de escritura de la bóveda que usa `learn` (puerto de brain_core.py: `save_node`, validaciones,
//! `add_to_section`, `sensitive`, `cmd_learn`, `capture_learning` y `confirm_provisional`). Rust y Python escriben
//! las mismas notas byte a byte; el reloj se puede inyectar con `CORTEX_FAKE_NOW` (solo pruebas, con la característica `test-clock`).
use crate::state::{self, Lock};
use crate::usage::{parse_events, Event};
use chrono::Datelike;
use cortex_core::es::looks_spanish;
use cortex_core::note::{serialize_fm, Fm, FmMap};
use cortex_core::vault::{self, Vault, VaultNote};
use cortex_core::{norm, term_list};
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::sync::OnceLock;

/// Error de validación (`BrainError`): mensaje y código de salida (1, o 2 si se agotó un límite).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrainError {
    pub msg: String,
    pub code: u8,
}

impl BrainError {
    pub fn new(msg: impl Into<String>) -> BrainError {
        BrainError {
            msg: msg.into(),
            code: 1,
        }
    }
}

type R<T> = Result<T, BrainError>;

const MAX_TITLE: usize = 80;
const MAX_SUMMARY: usize = 140;
const MAX_LEAF_WORDS: usize = 300;
pub(crate) const CONFIRM_SESSIONS: i64 = 3;
const CONFIRM_MIN_DAYS: i64 = 2;
const MAX_PROVISIONAL: i64 = 50;
const LEAF_TYPES: [&str; 5] = ["decision", "error", "example", "fact", "procedure"];
/// Intenciones del contrato de verificación (`VERIFY_INTENTS`).
pub const VERIFY_INTENTS: [&str; 9] = [
    "config", "file", "service", "endpoint", "version", "code", "rule", "behavior", "history",
];
const MAX_CHECKS: usize = 5;
const VERIFY_FORMS: [&str; 6] = [
    r"(key|nokey)\s+\S+\s+in\s+\S.*?(\s+=\s*.+)?",
    r"(path|nopath)\s+\S.*",
    r"grep\s+.+?\s+in\s+\S.*",
    r"url\s+http://(localhost|127\.0\.0\.1)\S*\s+\S+\s*=\s*.+",
    r"version\s+\S+\s+contains\s+.+",
    r"service\s+\S+\s+active",
];

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid regex"))
}

// --------------------------------------------------------------------------- reloj

/// `today()`: fecha local `AAAA-MM-DD`.
pub fn today() -> String {
    let d = state::now_naive().date();
    format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
}

/// `new_id()`: `YYYYMMDD-HHMMSS-<8 hex>`.
pub fn new_id() -> String {
    format!(
        "{}-{}",
        state::now_naive().format("%Y%m%d-%H%M%S"),
        state::random_hex(4)
    )
}

/// `parse_date`: los 10 primeros caracteres como `AAAA-MM-DD` (o `AAAAMMDD`).
fn parse_date(value: &str) -> Option<chrono::NaiveDate> {
    let head: String = value.chars().take(10).collect();
    chrono::NaiveDate::parse_from_str(&head, "%Y-%m-%d")
        .ok()
        .or_else(|| chrono::NaiveDate::parse_from_str(&head, "%Y%m%d").ok())
}

/// `age_days`: días desde `created` (o desde la fecha de modificación del archivo si no se entiende).
pub fn age_days(root: &Path, rel: &str, fm: &FmMap) -> i64 {
    let created = match fm.get("created") {
        Some(Fm::Str(s)) => parse_date(s),
        Some(Fm::Int(i)) => parse_date(&i.to_string()),
        _ => None,
    };
    let from = created.or_else(|| {
        std::fs::metadata(root.join(rel))
            .and_then(|m| m.modified())
            .ok()
            .map(|t| chrono::DateTime::<chrono::Local>::from(t).date_naive())
    });
    match from {
        Some(d) => (state::now_naive().date() - d).num_days(),
        None => 0,
    }
}

// --------------------------------------------------------------------------- guardado

/// `save_node`: con `touch` pone `updated` a hoy; escribe `front matter + cuerpo` de forma atómica.
pub fn save_node(
    root: &Path,
    rel: &str,
    fm: &mut FmMap,
    body: &str,
    touch: bool,
) -> Result<(), String> {
    if touch {
        fm.insert("updated".to_string(), Fm::Str(today()));
    }
    let text = format!("{}{}", serialize_fm(fm), body);
    state::write_durable(&root.join(rel), &text).map_err(|e| e.to_string())
}

// --------------------------------------------------------------------------- bóveda para escribir

/// La bóveda cargada más lo que las validaciones piden: títulos de todos los `.md` y la configuración.
pub struct Ctx {
    pub root: std::path::PathBuf,
    pub v: Vault,
    /// Claves (títulos normalizados) de todos los `.md` salvo `_brain/` y `_templates/` (`Vault.titles`).
    pub titles: HashSet<String>,
    pub cfg: Value,
    /// Claves de `v.notes` en el orden de `Vault.net` de Python (por ruta).
    pub order: Vec<String>,
}

impl Ctx {
    pub fn load(root: &Path) -> R<Ctx> {
        let v = vault::load(root).map_err(|e| BrainError::new(e.to_string()))?;
        let mut titles = HashSet::new();
        for rel in vault::scan(root).map_err(|e| BrainError::new(e.to_string()))? {
            let top = rel.split_once('/').map_or("", |(t, _)| t);
            if top == "_templates" || top == "_brain" {
                continue;
            }
            let name = rel.rsplit('/').next().unwrap_or(&rel);
            titles.insert(norm(&name[..name.len() - 3]));
        }
        let cfg = std::fs::read_to_string(root.join("_brain").join("config.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .unwrap_or(Value::Null);
        let mut order: Vec<&VaultNote> = v.notes.values().collect();
        order.sort_by(|a, b| a.rel.cmp(&b.rel));
        let order = order.into_iter().map(VaultNote::key).collect();
        Ok(Ctx {
            root: root.to_path_buf(),
            v,
            titles,
            cfg,
            order,
        })
    }

    pub fn notes(&self) -> impl Iterator<Item = &VaultNote> {
        self.order.iter().map(|k| &self.v.notes[k])
    }

    fn cfg_int(&self, key: &str, default: i64) -> i64 {
        match self.cfg.get(key) {
            Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
            Some(Value::String(s)) => s.trim().parse().ok(),
            Some(Value::Bool(b)) => Some(i64::from(*b)),
            _ => None,
        }
        .unwrap_or(default)
    }

    /// `Vault.node`: por título, por alias o error con sugerencias (`difflib.get_close_matches`).
    pub fn node(&self, title: &str) -> R<&VaultNote> {
        let k = norm(title);
        if let Some(n) = self.v.notes.get(&k) {
            return Ok(n);
        }
        if let Some(n) = self
            .notes()
            .find(|m| m.aliases().iter().any(|a| norm(a) == k))
        {
            return Ok(n);
        }
        let names = &self.order;
        let close = close_matches(&k, names, 3, 0.6);
        let hint = if close.is_empty() {
            String::new()
        } else {
            let titles: Vec<&str> = close
                .iter()
                .map(|c| self.v.notes[c].title.as_str())
                .collect();
            format!("; did you mean: {}?", titles.join(", "))
        };
        Err(BrainError::new(format!("no node named \"{title}\"{hint}")))
    }
}

// --------------------------------------------------------------------------- difflib

/// `difflib.SequenceMatcher(None, a, b).ratio()` (con `autojunk` como Python).
fn ratio(a: &[char], b: &[char]) -> f64 {
    let (la, lb) = (a.len(), b.len());
    if la + lb == 0 {
        return 1.0;
    }
    let mut b2j: BTreeMap<char, Vec<usize>> = BTreeMap::new();
    for (j, c) in b.iter().enumerate() {
        b2j.entry(*c).or_default().push(j);
    }
    if lb >= 200 {
        let ntest = lb / 100 + 1;
        b2j.retain(|_, v| v.len() <= ntest);
    }
    let longest = |alo: usize, ahi: usize, blo: usize, bhi: usize| -> (usize, usize, usize) {
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0usize);
        let mut j2len: BTreeMap<usize, usize> = BTreeMap::new();
        for (i, ch) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut newj2len = BTreeMap::new();
            if let Some(js) = b2j.get(ch) {
                for &j in js {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let k = if j > 0 {
                        j2len.get(&(j - 1)).copied().unwrap_or(0)
                    } else {
                        0
                    } + 1;
                    newj2len.insert(j, k);
                    if k > bestsize {
                        besti = i + 1 - k;
                        bestj = j + 1 - k;
                        bestsize = k;
                    }
                }
            }
            j2len = newj2len;
        }
        while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] {
            besti -= 1;
            bestj -= 1;
            bestsize += 1;
        }
        while besti + bestsize < ahi
            && bestj + bestsize < bhi
            && a[besti + bestsize] == b[bestj + bestsize]
        {
            bestsize += 1;
        }
        (besti, bestj, bestsize)
    };
    let mut queue = vec![(0, la, 0, lb)];
    let mut matches = 0usize;
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = longest(alo, ahi, blo, bhi);
        if k > 0 {
            matches += k;
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    2.0 * matches as f64 / (la + lb) as f64
}

/// `difflib.get_close_matches(word, possibilities, n, cutoff)`.
pub fn close_matches(word: &str, possibilities: &[String], n: usize, cutoff: f64) -> Vec<String> {
    let w: Vec<char> = word.chars().collect();
    let mut hits: Vec<(f64, &String)> = possibilities
        .iter()
        .filter_map(|x| {
            let xs: Vec<char> = x.chars().collect();
            let r = ratio(&xs, &w);
            (r >= cutoff).then_some((r, x))
        })
        .collect();
    hits.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| b.1.cmp(a.1)));
    hits.into_iter().take(n).map(|(_, x)| x.clone()).collect()
}

// --------------------------------------------------------------------------- validación

const FORBIDDEN: &str = ":?/\\#^[]|*\"<>";

/// `validate_title`: `except` es la clave de la nota que se renombra (puede repetir su propio título).
pub fn validate_title(
    titles: &HashSet<String>,
    title: &str,
    except: Option<&str>,
) -> Result<(), String> {
    if title.is_empty() || title != title.trim() {
        return Err("empty title or title with leading/trailing spaces".into());
    }
    let bad: BTreeSet<char> = title.chars().filter(|c| FORBIDDEN.contains(*c)).collect();
    if !bad.is_empty() {
        let list: Vec<String> = bad.iter().map(char::to_string).collect();
        return Err(format!(
            "the title contains forbidden characters: {}",
            list.join(" ")
        ));
    }
    let len = title.chars().count();
    if len > MAX_TITLE {
        return Err(format!("title of {len} characters (max {MAX_TITLE})"));
    }
    let k = norm(title);
    if ["map", "claude", "panel", "proposals"].contains(&k.as_str()) {
        return Err("title reserved by the system".into());
    }
    if titles.contains(&k) && except != Some(k.as_str()) {
        return Err(format!(
            "a note named \"{title}\" already exists (titles are unique ignoring accents and case)"
        ));
    }
    Ok(())
}

/// `validate_summary`.
pub fn validate_summary(summary: &str) -> Result<(), String> {
    if summary.trim().is_empty() {
        return Err("summary is required".into());
    }
    let len = summary.chars().count();
    if len > MAX_SUMMARY {
        return Err(format!("summary of {len} characters (max {MAX_SUMMARY})"));
    }
    if summary.contains("[[") {
        return Err("the summary must not contain links".into());
    }
    Ok(())
}

/// Rol de una capa: `domain`, `concept` o `leaf` (`LAYER_ROLE`).
fn role_of(layer: i64) -> Option<&'static str> {
    match layer {
        1 => Some("domain"),
        2 => Some("concept"),
        3..=5 => Some("leaf"),
        _ => None,
    }
}

/// `section_of`: encabezado bajo el que un nodo de este rol lista a sus hijos (`None` para `leaf`).
pub fn section_of(role: &str) -> Option<&'static str> {
    match role {
        "domain" => Some("Branches"),
        "concept" => Some("Details"),
        _ => None,
    }
}

/// `expected_path`: ruta relativa (con `/`) de una nota nueva de `layer` y `title` bajo `parent`.
pub fn expected_path(
    layer: i64,
    title: &str,
    parent: Option<&VaultNote>,
) -> Result<String, String> {
    let role = role_of(layer).ok_or_else(|| format!("{layer}"))?;
    let dir_of = |p: &VaultNote| -> Vec<String> {
        let mut parts: Vec<String> = p.rel.split('/').map(str::to_string).collect();
        parts.pop();
        parts
    };
    let mut dir: Vec<String>;
    match (role, parent) {
        ("domain", p) => {
            dir = p.map(dir_of).unwrap_or_default();
            dir.truncate(1);
            dir.push(title.to_string());
        }
        ("concept", Some(p)) => dir = dir_of(p),
        (_, Some(p)) => {
            dir = dir_of(p);
            dir.push(p.title.clone());
        }
        (_, None) => return Err("only L1 nodes hang from MAP".into()),
    }
    let limit = layer.max(3) as usize;
    let path = format!("{}/{title}.md", dir.join("/"));
    if dir.len() > limit {
        return Err(format!(
            "would exceed the maximum depth of {limit} folders: {path}"
        ));
    }
    Ok(path)
}

/// `validate_parent`.
pub fn validate_parent(layer: i64, parent: Option<&VaultNote>) -> Result<(), String> {
    let role = role_of(layer).ok_or_else(|| format!("{layer}"))?;
    let Some(p) = parent else {
        return if role == "domain" {
            Ok(())
        } else {
            Err("only L1 nodes hang from MAP".into())
        };
    };
    let prole = p.layer().and_then(role_of);
    if role == "domain" && prole != Some("domain") {
        return Err("an L1 can only hang from MAP or from another L1 (subdomain)".into());
    }
    if role == "concept" && prole != Some("domain") {
        return Err("an L2 must hang from an L1".into());
    }
    if role == "leaf" && layer == 3 && prole != Some("concept") {
        return Err("an L3 must hang from an L2".into());
    }
    if role == "leaf" && layer > 3 && p.layer() != Some(layer - 1) {
        return Err(format!("an L{layer} must hang from an L{}", layer - 1));
    }
    Ok(())
}

/// `contract_errors`: lo que está mal en un contrato de verificación (vacío si está bien o no existe).
pub fn contract_errors(
    intent: Option<&str>,
    keywords: &[String],
    checks: &[String],
) -> Vec<String> {
    let intent = intent.filter(|i| !i.is_empty());
    if intent.is_none() && keywords.is_empty() && checks.is_empty() {
        return Vec::new();
    }
    let mut errs = Vec::new();
    if !intent.is_some_and(|i| VERIFY_INTENTS.contains(&i)) {
        errs.push(format!(
            "verify_intent \"{}\" is not one of {}",
            intent.unwrap_or("-"),
            VERIFY_INTENTS.join(", ")
        ));
    }
    if checks.len() > MAX_CHECKS {
        errs.push(format!("{} verify checks (max {MAX_CHECKS})", checks.len()));
    }
    static FORMS: OnceLock<Vec<Regex>> = OnceLock::new();
    let forms = FORMS.get_or_init(|| {
        VERIFY_FORMS
            .iter()
            .map(|f| Regex::new(&format!(r"\A(?:{f})\z")).expect("valid verify form"))
            .collect()
    });
    for c in checks {
        let c = c.trim();
        if !forms.iter().any(|f| f.is_match(c)) {
            let head: String = c.chars().take(60).collect();
            errs.push(format!("verify check in no known form: {head}"));
        }
    }
    errs
}

// --------------------------------------------------------------------------- texto

/// `tokens`: conjunto de términos con stem (palabras sin las vacías).
pub fn tokens(s: &str) -> BTreeSet<String> {
    term_list(s).into_iter().collect()
}

/// `str.splitlines` de Python.
pub(crate) fn splitlines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut chars) = (0usize, text.char_indices().peekable());
    while let Some((i, c)) = chars.next() {
        let brk = matches!(
            c,
            '\n' | '\r'
                | '\x0b'
                | '\x0c'
                | '\x1c'
                | '\x1d'
                | '\x1e'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if brk {
            out.push(&text[start..i]);
            let mut next = i + c.len_utf8();
            if c == '\r' && matches!(chars.peek(), Some((_, '\n'))) {
                chars.next();
                next += 1;
            }
            start = next;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// `sensitive`: qué parece una credencial o la dirección de una persona, o `None`. Los patrones con
/// `lookahead` de Python se escriben a mano: la contraseña (negativo y positivo) y el correo (`(?!local\b)`
/// se expresa como una alternativa de TLD que excluye exactamente `local`).
pub fn sensitive(text: &str, allowed: &BTreeSet<String>) -> Option<&'static str> {
    static PRE: OnceLock<Regex> = OnceLock::new();
    static SECRETS: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    static PASS: OnceLock<Regex> = OnceLock::new();
    static RUN: OnceLock<Regex> = OnceLock::new();
    static SPECIAL: OnceLock<Regex> = OnceLock::new();
    static GENERIC: OnceLock<Regex> = OnceLock::new();
    static DIGIT: OnceLock<Regex> = OnceLock::new();
    static LETTER: OnceLock<Regex> = OnceLock::new();
    static EMAIL: OnceLock<Regex> = OnceLock::new();
    let pre = re(
        &PRE,
        r"(?i)begin|akia|sk-|gh[po]_|github_pat|xox|server|data source|pass|pwd|contrase|token|secret|key|@",
    );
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
    let pass = re(
        &PASS,
        r"(?i)\b(?:password|passwd|pwd|contraseña|contrasena)\s*[:=]\s*",
    );
    let run = re(&RUN, r"\A[^\s,;]+");
    let special = re(&SPECIAL, r"[\d@$!%?&#]");
    let generic = re(
        &GENERIC,
        r#"(?i)\b(?:api[_-]?key|apikey|secret|client[_-]?secret|access[_-]?token|auth[_-]?token|token)\s*[:=]\s*['"]?([A-Za-z0-9_\-\.\/+=]{16,})"#,
    );
    let email = re(
        &EMAIL,
        r"\b[\w.+-]+@(?:[\w-]+\.)+(?:[A-Za-z]{2,4}|[A-Za-z]{6,}|[A-Za-km-z][A-Za-z]{4}|l[A-Za-np-z][A-Za-z]{3}|lo[A-Zabd-z][A-Za-z]{2}|loc[A-Zb-z][A-Za-z]|loca[A-Za-km-z])\b",
    );
    for line in splitlines(text) {
        if !pre.is_match(line) {
            continue;
        }
        for (name, pattern) in secrets {
            if pattern.is_match(line) {
                return Some(name);
            }
        }
        // password: `(?![<*{\[])(?=[^\s,;]*[\d@$!%?&#])[^\s,;]{4,}` tras el separador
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
                    return Some("password");
                }
            }
        }
        if let Some(c) = generic.captures(line) {
            let g = &c[1];
            if re(&DIGIT, r"\d").is_match(g) && re(&LETTER, r"[A-Za-z]").is_match(g) {
                return Some("token or key");
            }
        }
        if email
            .find_iter(line)
            .any(|m| !allowed.contains(&m.as_str().to_lowercase()))
        {
            return Some("email address");
        }
    }
    None
}

/// `json.dumps(str)` de Python (`ensure_ascii=True`).
fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            c => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
        }
    }
    out.push('"');
    out
}

// --------------------------------------------------------------------------- cuerpo

/// Límites `(inicio, fin)` de una sección `## Nombre` (`_section_bounds`).
pub fn section_bounds(lines: &[String], section: &str) -> Option<(usize, usize)> {
    let head = Regex::new(&format!(r"(?i)\A##\s+{}\s*\z", regex::escape(section))).ok()?;
    let start = lines.iter().position(|l| head.is_match(l.trim()))?;
    let end = (start + 1..lines.len())
        .find(|&j| lines[j].starts_with("## "))
        .unwrap_or(lines.len());
    Some((start, end))
}

/// `add_to_section`: añade `line` al final de la sección (la crea antes de Connections, o al final).
pub fn add_to_section(body: &str, section: &str, line: &str) -> String {
    let mut lines: Vec<String> = body
        .trim_end_matches('\n')
        .split('\n')
        .map(str::to_string)
        .collect();
    match section_bounds(&lines, section) {
        None => {
            let conn = section_bounds(&lines, "Connections");
            match conn {
                Some((at, _)) if section != "Connections" => {
                    let block = [format!("## {section}"), line.to_string(), String::new()];
                    lines.splice(at..at, block);
                }
                _ => {
                    lines.extend([String::new(), format!("## {section}"), line.to_string()]);
                }
            }
        }
        Some((start, end)) => {
            let mut pos = end;
            while pos - 1 > start && lines[pos - 1].trim().is_empty() {
                pos -= 1;
            }
            lines.insert(pos, line.to_string());
        }
    }
    format!("{}\n", lines.join("\n"))
}

// --------------------------------------------------------------------------- learn

/// Argumentos de `learn` (los de `brain.py learn`).
#[derive(Debug, Clone, Default)]
pub struct LearnArgs {
    pub title: String,
    pub summary: String,
    pub up: String,
    pub content: String,
    pub evidence: String,
    pub typ: Option<String>,
    pub by: Option<String>,
    /// `current` o `historical`; vacío se trata como `current`.
    pub truth: String,
    pub contradicts: Option<String>,
    pub verify_intent: Option<String>,
    pub verify_keywords: Option<Vec<String>>,
    pub verify: Option<Vec<String>>,
    pub system: Option<Vec<String>>,
}

fn words(text: &str) -> usize {
    static W: OnceLock<Regex> = OnceLock::new();
    re(&W, r"\w+").find_iter(text).count()
}

fn s(v: &str) -> Fm {
    Fm::Str(v.to_string())
}

/// `cmd_learn`: una lección propia del agente, una L3 provisional bajo un concepto; devuelve el mensaje.
pub fn learn(root: &Path, a: &LearnArgs) -> Result<String, String> {
    learn_coded(root, a).map_err(|e| e.msg)
}

/// Como `learn`, con el código de salida del error.
pub fn learn_coded(root: &Path, a: &LearnArgs) -> R<String> {
    let ctx = Ctx::load(root)?;
    let typ = a
        .typ
        .clone()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "fact".into());
    if !LEAF_TYPES.contains(&typ.as_str()) {
        return Err(BrainError::new(format!(
            "type \"{typ}\" not valid: {}",
            LEAF_TYPES.join(", ")
        )));
    }
    let by =
        a.by.clone()
            .filter(|b| !b.is_empty())
            .or_else(|| {
                ctx.cfg
                    .get("learner")
                    .and_then(Value::as_str)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "agent".into());
    static BY: OnceLock<Regex> = OnceLock::new();
    if !re(&BY, r"\A[\w-]{1,32}\z").is_match(&by) {
        return Err(BrainError::new("--by is a short agent name"));
    }
    // cada fallo independiente en un solo informe, para que baste una pasada de arreglos
    let mut problems: Vec<String> = [
        validate_title(&ctx.titles, &a.title, None),
        validate_summary(&a.summary),
    ]
    .into_iter()
    .filter_map(Result::err)
    .collect();
    let found = ctx.node(&a.up).and_then(|p| {
        validate_parent(3, Some(p))
            .map(|()| p)
            .map_err(BrainError::new)
    });
    let (parent, missing) = match found {
        Ok(p) => (Some(p), String::new()),
        Err(e) => (None, e.msg),
    };
    let (content, evidence) = (a.content.trim(), a.evidence.trim());
    if content.is_empty() || evidence.is_empty() {
        problems.push(
            "--content and --evidence must not be empty: say what happened and how it is known"
                .into(),
        );
    }
    if format!("{content}{evidence}").contains("[[") {
        problems.push(
            "no links in a learning: the curator links nodes (use --contradicts for a node it corrects)"
                .into(),
        );
    }
    let n_words = words(&format!("{content}\n{evidence}"));
    if n_words > MAX_LEAF_WORDS {
        problems.push(format!(
            "{n_words} words (max {MAX_LEAF_WORDS}): one fact per learning"
        ));
    }
    if let Some(why) = looks_spanish(&format!("{}\n{}", a.title, a.summary), &[]) {
        problems.push(format!(
            "title or summary looks Spanish ({why}): the vault is written in English"
        ));
    }
    let intent = a.verify_intent.as_deref().filter(|i| !i.is_empty());
    let truth = if a.truth.is_empty() {
        "current"
    } else {
        a.truth.as_str()
    };
    let keywords = a.verify_keywords.clone().unwrap_or_default();
    let checks = a.verify.clone().unwrap_or_default();
    if truth == "current" && intent.is_none() {
        problems.push(format!(
            "a current learning needs its verify contract: --verify-intent ({}), --verify-keywords and, when something can be checked, --verify lines such as \"key a.b in <file> = <value>\", \"path <path>\" or \"grep <regex> in <file>\" (use --truth historical for a dated record)",
            VERIFY_INTENTS.join(", ")
        ));
    } else {
        problems.extend(contract_errors(intent, &keywords, &checks));
    }
    if let [one] = problems.as_slice() {
        return Err(BrainError::new(one));
    }
    if !problems.is_empty() {
        return Err(BrainError::new(format!(
            "{} problems, fix them all in one pass: {}",
            problems.len(),
            problems.join(" | ")
        )));
    }
    let mut all = vec![a.title.as_str(), a.summary.as_str(), content, evidence];
    all.extend(checks.iter().map(String::as_str));
    let allowed: BTreeSet<String> = ctx
        .cfg
        .get("allowed_addresses")
        .and_then(Value::as_object)
        .map(|m| m.keys().map(|k| k.to_lowercase()).collect())
        .unwrap_or_default();
    if let Some(found) = sensitive(&all.join("\n"), &allowed) {
        return Err(BrainError::new(format!(
            "possible {found}: never store credentials or personal data"
        )));
    }
    let Some(parent) = parent else {
        return capture_learning(&ctx, a, &by, content, evidence, &missing, None);
    };
    let target = match a.contradicts.as_deref().filter(|t| !t.is_empty()) {
        Some(t) => Some(ctx.node(t)?),
        None => None,
    };
    let cap = ctx.cfg_int("max_provisional", MAX_PROVISIONAL);
    let provisional = ctx.notes().filter(|n| n.status() == "provisional").count() as i64;
    if target.is_none() && provisional >= cap {
        // una corrección nunca se rechaza
        return capture_learning(
            &ctx,
            a,
            &by,
            content,
            evidence,
            &format!("{cap} provisional nodes already await confirmation (credit or settle some to free room)"),
            Some("it waits there for the curator, so the learning is not lost"),
        );
    }
    let sig: BTreeSet<String> = tokens(&a.title)
        .union(&tokens(&a.summary))
        .cloned()
        .collect();
    for m in ctx.notes() {
        let other: BTreeSet<String> = tokens(&m.title)
            .union(&tokens(&m.summary()))
            .cloned()
            .collect();
        let is_target = target.is_some_and(|t| t.key() == m.key());
        if !is_target && !sig.is_empty() && !other.is_empty() {
            let inter = sig.intersection(&other).count();
            let union = sig.union(&other).count();
            if inter as f64 / union as f64 >= 0.6 {
                return Err(BrainError::new(format!(
                    "\"{0}\" already says something close: credit it if it holds, or learn with --contradicts \"{0}\" if it is wrong",
                    m.title
                )));
            }
        }
    }
    let rel = expected_path(3, &a.title, Some(parent)).map_err(BrainError::new)?;
    if root.join(&rel).exists() {
        return Err(BrainError::new(format!("{rel} already exists")));
    }
    let today = today();
    let id = new_id();
    let mut fm = FmMap::new();
    fm.insert("id".into(), s(&id));
    fm.insert("layer".into(), Fm::Int(3));
    fm.insert("type".into(), s(&typ));
    fm.insert("summary".into(), s(a.summary.trim()));
    fm.insert("up".into(), s(&format!("[[{}]]", parent.title)));
    fm.insert("aliases".into(), Fm::List(vec![]));
    fm.insert("status".into(), s("provisional"));
    fm.insert("source".into(), s(&format!("learned by {by} {today}")));
    fm.insert("external".into(), Fm::List(vec![]));
    fm.insert("created".into(), s(&today));
    fm.insert("updated".into(), s(&today));
    fm.insert("reviewed".into(), Fm::Null);
    fm.insert("truth".into(), s(truth));
    fm.insert("learned_by".into(), s(&by));
    if let Some(i) = intent {
        let list = |v: &[String]| Fm::List(v.iter().map(|x| s(x)).collect());
        fm.insert("verify_intent".into(), s(i));
        fm.insert("verify_keywords".into(), list(&keywords));
        fm.insert("verify".into(), list(&checks));
    }
    if let Some(sys) = a.system.as_ref().filter(|x| !x.is_empty()) {
        fm.insert(
            "system".into(),
            Fm::List(sys.iter().map(|x| s(&x.trim().to_lowercase())).collect()),
        );
    }
    let mut body = format!(
        "\n## Content\n{content}\n\n## Evidence\n{evidence}\n\n## Connections\n%% Format: - type:: link to target — reason. Types: depends_on, contradicts, causes, example_of, related. %%\n"
    );
    if let Some(t) = target {
        body.push_str(&format!(
            "- contradicts:: [[{}]] — learned by {by}: see Evidence\n",
            t.title
        ));
    }
    {
        let _lock = Lock::vault(root).map_err(BrainError::new)?;
        let mut parent = refresh(root, parent)?;
        save_node(root, &rel, &mut fm, &body, false).map_err(BrainError::new)?;
        let parent_body = add_to_section(
            &parent.text,
            section_of("concept").unwrap_or("Details"),
            &format!("- [[{}]] — {}", a.title, a.summary.trim()),
        );
        save_node(root, &parent.rel, &mut parent.fm, &parent_body, false)
            .map_err(BrainError::new)?;
    }
    let mut extra = Map::new();
    extra.insert("st".into(), Value::String("provisional".into()));
    state::record(root, "planted", &[id], None, None, &extra).map_err(BrainError::new)?;
    let need = ctx.cfg_int("confirm_sessions", CONFIRM_SESSIONS);
    let mut msg = format!(
        "learned {rel} (L3 {typ}, provisional): it becomes a seed once it helps in {need} sessions"
    );
    if let Some(t) = target {
        msg.push_str(&format!(
            "; it contradicts \"{}\", so the curator decides",
            t.title
        ));
    }
    Ok(msg)
}

/// `refresh`: relee una nota del disco dentro del cerrojo que está por escribirla, para que lo que otro proceso cambió
/// desde que se cargó no se pierda.
pub(crate) fn refresh(root: &Path, n: &VaultNote) -> R<VaultNote> {
    vault::read_note(root, &n.rel).map_err(|e| BrainError::new(format!("{}: {e}", n.rel)))
}

/// `capture_learning`: una lección sin concepto donde colgar (o sin sitio: `tail` dice por qué espera) va a `_inbox`, ya comprobada, para el curador.
/// Como en Python (`write_text`), el archivo lleva los saltos de la plataforma: CRLF en Windows, LF en el resto.
fn capture_learning(
    ctx: &Ctx,
    a: &LearnArgs,
    by: &str,
    content: &str,
    evidence: &str,
    why: &str,
    tail: Option<&str>,
) -> R<String> {
    let rel = format!(
        "_inbox/{} {}.md",
        state::now_naive().format("%Y-%m-%d %H%M"),
        a.title
    );
    if ctx.root.join(&rel).exists() {
        return Err(BrainError::new(format!("{rel} already exists")));
    }
    let typ = a
        .typ
        .clone()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "fact".into());
    let truth = if a.truth.is_empty() {
        "current"
    } else {
        a.truth.as_str()
    };
    let lines = [
        "---".to_string(),
        format!("captured: {}", today()),
        format!("source: learned by {by}"),
        format!("learned_by: {by}"),
        format!("wanted_up: {}", json_str(&a.up)),
        format!("type: {typ}"),
        format!("truth: {truth}"),
        format!("summary: {}", json_str(a.summary.trim())),
        "---".to_string(),
        String::new(),
        format!("# {}", a.title),
        String::new(),
        "## Content".to_string(),
        content.to_string(),
        String::new(),
        "## Evidence".to_string(),
        evidence.to_string(),
        String::new(),
    ];
    {
        let _lock = Lock::vault(&ctx.root).map_err(BrainError::new)?;
        state::write_atomic(
            &ctx.root.join(&rel),
            &state::platform_newlines(&lines.join("\n")),
        )
        .map_err(|e| BrainError::new(e.to_string()))?;
    }
    let tail = match tail {
        Some(t) => format!(": {t}"),
        None => ", so there is no concept to hang it from yet. The curator places it (atomize); to learn straight into the graph next time, create the L1 domain and the L2 concept first (cortex_curate verb=create, or `new --layer 1/2`)".into(),
    };
    Ok(format!(
        "captured {rel} in _inbox: {}{tail}",
        why.trim_end_matches('.')
    ))
}

// --------------------------------------------------------------------------- confirmación

/// `confirm_sessions_of`: las sesiones distintas cuyo crédito cuenta para confirmar la nota `key`, en orden.
pub fn confirm_sessions_of(events: &[Event], key: &str) -> Vec<String> {
    let found: BTreeSet<&str> = events
        .iter()
        .filter(|e| e.e == "used" && e.k == key && e.ok)
        .filter_map(|e| e.s.as_deref())
        .collect();
    found.into_iter().map(String::from).collect()
}

/// `credit_counts`: separa las claves acreditadas en las que cuentan para confirmar una nota provisional y las que no.
/// El crédito tiene que venir de una sesión que existe y que se abrió después de plantarse la nota: quien aprende algo
/// no lo confirma desde la misma sesión que lo escribió, ni con un id de sesión inventado.
fn credit_counts(root: &Path, keys: &[String], sid: &str) -> (Vec<String>, Vec<String>) {
    let Ok(session) = state::Sessions::new(root).load(sid) else {
        return (Vec::new(), keys.to_vec());
    };
    let opened = session
        .get("created")
        .and_then(Value::as_str)
        .and_then(crate::usage::parse_instant);
    let mut planted: BTreeMap<String, f64> = BTreeMap::new();
    for e in crate::hot::events_of(root) {
        if e.e == "planted" {
            let t = planted.entry(e.k).or_insert(e.t);
            *t = t.max(e.t);
        }
    }
    keys.iter().cloned().partition(|k| {
        planted
            .get(k)
            .is_none_or(|t| opened.is_some_and(|o| o > *t))
    })
}

/// La parte de `cmd_credit` tras elegir notas y sesión: registra el uso (lo que no cuenta para confirmar lleva
/// `ok: false` y solo sirve al orden), rehace la memoria caliente y devuelve las líneas que siguen a `credited N nodes`:
/// lo confirmado y por qué el resto de las provisionales aún no lo está.
pub fn credit(root: &Path, keys: &[String], sid: &str) -> Result<Vec<String>, String> {
    let (counted, ignored) = credit_counts(root, keys, sid);
    let group = state::random_hex(4);
    let mut extra = Map::new();
    state::record(root, "used", &counted, Some(sid), Some(&group), &extra)?;
    extra.insert("ok".into(), Value::Bool(false));
    state::record(root, "used", &ignored, Some(sid), Some(&group), &extra)?;
    crate::hot::write_hot(root).map_err(|e| e.msg)?;
    let (done, waiting) = settle(root, keys, &ignored)?;
    Ok(done
        .into_iter()
        .map(|t| format!("confirmed \"{t}\": provisional → seed"))
        .chain(waiting)
        .collect())
}

/// `confirm_provisional`: una nota provisional pasa a `seed` cuando ayudó en `confirm_sessions` sesiones distintas,
/// tiene `confirm_min_days` días y no está en ninguna contradicción. Devuelve los títulos confirmados.
pub fn confirm_provisional(root: &Path, keys: &[String]) -> Result<Vec<String>, String> {
    settle(root, keys, &[]).map(|r| r.0)
}

/// Los títulos confirmados y, de las notas de `keys` que siguen provisionales, una línea con lo que les falta
/// (`confirm_progress`); `ignored` son las claves cuyo último crédito no contó.
fn settle(
    root: &Path,
    keys: &[String],
    ignored: &[String],
) -> Result<(Vec<String>, Vec<String>), String> {
    let ctx = Ctx::load(root).map_err(|e| e.msg)?;
    let need = ctx.cfg_int("confirm_sessions", CONFIRM_SESSIONS);
    let min_days = ctx.cfg_int("confirm_min_days", CONFIRM_MIN_DAYS);
    let events = parse_events(&crate::state::read_state_text(
        &state::state_dir(root).join("usage.jsonl"),
    ));
    let by_key: BTreeMap<String, &VaultNote> = ctx
        .notes()
        .map(|n| (crate::score::weight_key(n), n))
        .collect();
    let mut incoming_contradicts: HashSet<String> = HashSet::new();
    for n in ctx.notes() {
        for syn in &n.body.synapses {
            if syn.kind == "contradicts" {
                incoming_contradicts.insert(norm(&syn.target));
            }
        }
    }
    let (mut done, mut waiting) = (Vec::new(), Vec::new());
    for k in keys {
        let Some(n) = by_key.get(k) else { continue };
        if n.status() != "provisional" {
            continue;
        }
        let young = age_days(root, &n.rel, &n.fm) < min_days;
        let disputed = n.body.synapses.iter().any(|x| x.kind == "contradicts")
            || incoming_contradicts.contains(&n.key());
        let sessions = confirm_sessions_of(&events, k);
        if young || disputed || (sessions.len() as i64) < need {
            let mut line = format!(
                "\"{}\": helped in {}/{need} sessions",
                n.title,
                sessions.len()
            );
            if ignored.contains(k) {
                line.push_str(" · this credit did not count: it came from a session opened before the note was learned, or an unknown session");
            }
            if young {
                line.push_str(&format!(" · waits until it is {min_days} days old"));
            }
            if disputed {
                line.push_str(" · blocked: it is in a contradiction the curator must settle");
            }
            waiting.push(line);
            continue;
        }
        let mut fm = n.fm.clone();
        fm.insert("status".into(), s("seed"));
        fm.insert("confirmed".into(), s(&today()));
        // lo que la confirmó queda en la nota: state/ es local y se poda
        let kept = match usize::try_from(need) {
            Ok(last) if last > 0 => &sessions[sessions.len().saturating_sub(last)..],
            _ => &sessions[..],
        };
        fm.insert(
            "confirmed_sessions".into(),
            Fm::List(kept.iter().map(|x| s(x)).collect()),
        );
        let _lock = Lock::vault(root)?;
        save_node(root, &n.rel, &mut fm, &n.text, false)?;
        done.push(n.title.clone());
    }
    Ok((done, waiting))
}
