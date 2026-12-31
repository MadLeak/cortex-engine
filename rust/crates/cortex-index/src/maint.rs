//! Comandos de lectura y mantenimiento de `brain.py` (puerto de brain_core.py): `session`, `stats`, `lint`,
//! `doctor`, `activity`, `questions`, `ideas`, `affinity`, `layers` y `externals`. Cada comando escribe sus líneas
//! en un `Vec<String>` (lo que Python imprime) y devuelve el código de salida o un `BrainError`.
use crate::state::{self, Lock};
use crate::write::BrainError;
use cortex_core::note::{parse_body, parse_fm, split_fm, Fm, FmMap};
use cortex_core::vault::{read_note_text, scan, VaultNote};
use cortex_core::{count_tokens, norm};
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub mod audit;
pub mod doctor;
pub mod ideas;
pub mod layers;
pub mod pyjson;

pub type R<T> = Result<T, BrainError>;

pub fn be(msg: impl Into<String>) -> BrainError {
    BrainError {
        msg: msg.into(),
        code: 1,
    }
}

pub const VERSION: &str = "2.40.1";
pub const COLD_FOLDERS: [&str; 4] = ["_inbox", "_sources", "_log", "_archive"];
const SYSTEM_FOLDERS: [&str; 7] = [
    "_brain",
    "_inbox",
    "_sources",
    "_log",
    "_archive",
    "_templates",
    "_attachments",
];
const ROOT_FILES: [&str; 3] = ["CLAUDE.md", "AGENTS.md", "MAP.md"];
pub const MIN_LAYERS: i64 = 3;
pub const MAX_LAYERS: i64 = 5;

pub(crate) fn rx(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid regex"))
}

/// `Node.role` de una capa: `domain`, `concept` o `leaf`.
pub fn role_of(layer: Option<i64>) -> Option<&'static str> {
    match layer? {
        1 => Some("domain"),
        2 => Some("concept"),
        3..=5 => Some("leaf"),
        _ => None,
    }
}

// --------------------------------------------------------------------------- valores del front matter

/// Verdad de Python para un valor del front matter ausente o presente.
pub fn truthy(v: Option<&Fm>) -> bool {
    match v {
        None | Some(Fm::Null) => false,
        Some(Fm::Bool(b)) => *b,
        Some(Fm::Int(i)) => *i != 0,
        Some(Fm::Str(s)) => !s.is_empty(),
        Some(Fm::List(l)) => !l.is_empty(),
    }
}

/// `str(valor)` de Python.
pub fn pystr(v: &Fm) -> String {
    match v {
        Fm::Null => "None".into(),
        Fm::Bool(b) => if *b { "True" } else { "False" }.into(),
        Fm::Int(i) => i.to_string(),
        Fm::Str(s) => s.clone(),
        Fm::List(l) => format!(
            "[{}]",
            l.iter()
                .map(|x| match x {
                    Fm::Str(s) => format!("'{s}'"),
                    other => pystr(other),
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Un valor como lista de textos (`aliases`, `external`): lista tal cual, escalar verdadero como uno solo.
fn text_list(v: Option<&Fm>) -> Vec<String> {
    match v {
        Some(Fm::List(l)) => l.iter().map(pystr).collect(),
        Some(x) if truthy(Some(x)) => vec![pystr(x)],
        _ => Vec::new(),
    }
}

/// `title_from_link`.
pub fn title_from_link(v: Option<&Fm>) -> Option<String> {
    static LINK: OnceLock<Regex> = OnceLock::new();
    if !truthy(v) {
        return None;
    }
    let s = pystr(v?);
    let link = rx(
        &LINK,
        r"!?\[\[([^\[\]|#^]+)(?:[#^][^\[\]|]*)?(?:\|[^\[\]]*)?\]\]",
    );
    match link.captures(&s) {
        Some(m) => cortex_core::note::link_target(&m[1]),
        None => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        }
    }
}

// --------------------------------------------------------------------------- bóveda

/// Nota leída: la de `cortex-core` más lo que `lint` necesita (errores de front matter y si lo tiene).
#[derive(Debug, Clone)]
pub struct MNote {
    pub n: VaultNote,
    pub fm_errors: Vec<String>,
    pub has_fm: bool,
    /// Lleva marcas de un conflicto de git sin resolver.
    pub conflict: bool,
}

impl MNote {
    pub fn k(&self) -> String {
        norm(&self.n.title)
    }

    pub fn layer(&self) -> Option<i64> {
        self.n.layer()
    }

    pub fn role(&self) -> Option<&'static str> {
        role_of(self.layer())
    }

    pub fn typ(&self) -> Option<&Fm> {
        self.n.fm.get("type")
    }

    pub fn summary(&self) -> String {
        match self.n.fm.get("summary") {
            Some(v) if truthy(Some(v)) => pystr(v),
            _ => String::new(),
        }
    }

    pub fn status(&self) -> String {
        match self.n.fm.get("status") {
            Some(v) if truthy(Some(v)) => pystr(v),
            _ => "seed".into(),
        }
    }

    pub fn up(&self) -> Option<String> {
        title_from_link(self.n.fm.get("up"))
    }

    pub fn aliases(&self) -> Vec<String> {
        text_list(self.n.fm.get("aliases"))
    }

    pub fn external(&self) -> Vec<String> {
        text_list(self.n.fm.get("external"))
    }

    /// `Node.key`: el `id` o `t:` + título normalizado.
    pub fn key(&self) -> String {
        match self.n.fm.get("id") {
            Some(v) if truthy(Some(v)) => pystr(v),
            _ => format!("t:{}", self.k()),
        }
    }
}

/// La bóveda como la ve `Vault` de Python: `net` en orden de ruta, `titles` de todo `.md` salvo `_brain` y
/// `_templates`, archivo, notas sueltas y los índices de hijos, entrantes y menciones.
pub struct MVault {
    pub root: PathBuf,
    pub name: String,
    pub cfg: Value,
    pub layer_set: Vec<i64>,
    pub net: Vec<MNote>,
    pub idx: HashMap<String, usize>,
    pub archive: HashSet<String>,
    pub titles: Vec<(String, Vec<String>)>,
    pub title_ix: HashMap<String, usize>,
    pub loose: Vec<String>,
    /// Notas cuyo archivo no es UTF-8 válido (se leen con caracteres de reemplazo).
    pub bad_utf8: Vec<String>,
    pub children: HashMap<String, Vec<usize>>,
    pub incoming: HashMap<String, Vec<(String, usize)>>,
    pub mentions: HashMap<String, HashSet<String>>,
}

/// Configuración por omisión mezclada con `_brain/config.json` (`Vault.cfg`), en el orden de Python.
pub fn load_cfg(root: &Path, name: &str) -> pyjson::J {
    use pyjson::J;
    let mut cfg = J::Obj(vec![
        ("vault".into(), J::Str(name.into())),
        ("siblings".into(), J::Obj(vec![])),
        ("warn_dependency_on".into(), J::Arr(vec![])),
        ("half_life_days".into(), J::Num("30".into())),
    ]);
    if let Ok(t) = std::fs::read_to_string(root.join("_brain").join("config.json")) {
        if let Some(J::Obj(o)) = pyjson::parse(&t) {
            for (k, v) in o {
                cfg.set(&k, v);
            }
        }
    }
    cfg
}

fn json_to_value(j: &pyjson::J) -> Value {
    serde_json::from_str(&pyjson::dumps(j, false, None, true)).unwrap_or(Value::Null)
}

fn dir_name(root: &Path) -> String {
    let abs = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    abs.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `layer_count`: lo que dice `layers` en la configuración (entero positivo), si no 3.
pub fn layer_count(cfg: &Value) -> i64 {
    match cfg.get("layers") {
        Some(Value::Number(n)) => n.as_i64().filter(|n| *n > 0).unwrap_or(3),
        _ => 3,
    }
}

impl MVault {
    pub fn load(root: &Path) -> R<MVault> {
        if !root.is_dir() {
            let abs = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
            return Err(be(format!("vault does not exist: {}", abs.display())));
        }
        let name0 = dir_name(root);
        let cfgj = load_cfg(root, &name0);
        let cfg = json_to_value(&cfgj);
        let name = match cfg.get("vault") {
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => name0,
        };
        let count = layer_count(&cfg).clamp(MIN_LAYERS, MAX_LAYERS);
        let mut v = MVault {
            root: root.to_path_buf(),
            name,
            cfg,
            layer_set: (1..=count).collect(),
            net: Vec::new(),
            idx: HashMap::new(),
            archive: HashSet::new(),
            titles: Vec::new(),
            title_ix: HashMap::new(),
            loose: Vec::new(),
            bad_utf8: Vec::new(),
            children: HashMap::new(),
            incoming: HashMap::new(),
            mentions: HashMap::new(),
        };
        for rel in scan(root).map_err(|e| be(e.to_string()))? {
            let top = rel.split_once('/').map_or("", |(t, _)| t).to_string();
            if top == "_templates" || top == "_brain" {
                continue;
            }
            let file = rel.rsplit('/').next().unwrap_or(&rel);
            let stem = file[..file.len() - 3].to_string();
            let tk = norm(&stem);
            let slot = match v.title_ix.get(&tk) {
                Some(s) => *s,
                None => {
                    v.titles.push((tk.clone(), Vec::new()));
                    v.title_ix.insert(tk, v.titles.len() - 1);
                    v.titles.len() - 1
                }
            };
            v.titles[slot].1.push(rel.clone());
            if COLD_FOLDERS.contains(&top.as_str()) {
                if top == "_archive" {
                    v.archive.insert(norm(&stem));
                }
                continue;
            }
            if SYSTEM_FOLDERS.contains(&top.as_str()) {
                continue;
            }
            if top.is_empty() {
                if !ROOT_FILES.contains(&rel.as_str()) {
                    v.loose.push(rel);
                }
                continue;
            }
            let (text, valid) =
                read_note_text(&root.join(&rel)).map_err(|e| be(format!("{rel}: {e}")))?;
            if !valid {
                v.bad_utf8.push(rel.clone());
            }
            let conflict = has_conflict_marks(&text);
            let tokens = count_tokens(&text);
            let (raw, body) = split_fm(&text);
            let has_fm = raw.is_some();
            let (fm, fm_errors) = raw.map(|r| parse_fm(&r)).unwrap_or_default();
            let parsed = parse_body(&body);
            let n = VaultNote {
                rel,
                title: stem,
                fm,
                body: parsed,
                text: body,
                tokens,
            };
            let k = norm(&n.title);
            if !v.idx.contains_key(&k) {
                v.idx.insert(k, v.net.len());
                v.net.push(MNote {
                    n,
                    fm_errors,
                    has_fm,
                    conflict,
                });
            }
        }
        for (i, m) in v.net.iter().enumerate() {
            let k = m.k();
            if let Some(up) = m.up() {
                v.children.entry(norm(&up)).or_default().push(i);
            }
            for s in &m.n.body.synapses {
                v.incoming
                    .entry(norm(&s.target))
                    .or_default()
                    .push((s.kind.clone(), i));
            }
            for t in &m.n.body.links {
                if norm(t) != k {
                    v.mentions.entry(norm(t)).or_default().insert(k.clone());
                }
            }
        }
        let keys: Vec<String> = v.net.iter().map(MNote::k).collect();
        for group in v.children.values_mut() {
            group.sort_by(|a, b| keys[*a].cmp(&keys[*b]));
        }
        Ok(v)
    }

    pub fn get(&self, k: &str) -> Option<&MNote> {
        self.idx.get(k).map(|i| &self.net[*i])
    }

    /// `Vault.exists`: hay un `.md` con ese título (en cualquier carpeta) o es `MAP`.
    pub fn exists(&self, title: &str) -> bool {
        let k = norm(title);
        k == "map" || self.title_ix.contains_key(&k)
    }

    pub fn by_key(&self) -> HashMap<String, &MNote> {
        self.net.iter().map(|m| (m.key(), m)).collect()
    }

    pub fn parent(&self, m: &MNote) -> Option<&MNote> {
        self.get(&norm(&m.up()?))
    }

    pub fn chain(&self, m: &MNote) -> Vec<&MNote> {
        let mut out = Vec::new();
        let mut seen: HashSet<String> = HashSet::from([m.k()]);
        let mut p = self.parent(m);
        while let Some(x) = p {
            if seen.contains(&x.k()) {
                break;
            }
            out.push(x);
            seen.insert(x.k());
            p = self.parent(x);
        }
        out
    }

    pub fn cfg_f64(&self, key: &str, default: f64) -> f64 {
        match self.cfg.get(key) {
            Some(Value::Number(n)) => n.as_f64().unwrap_or(default),
            Some(Value::String(s)) => s.trim().parse().unwrap_or(default),
            Some(Value::Bool(b)) => f64::from(u8::from(*b)),
            _ => default,
        }
    }

    pub fn state_dir(&self) -> PathBuf {
        state::state_dir(&self.root)
    }

    pub fn lock(&self) -> R<Lock> {
        Lock::vault(&self.root).map_err(be)
    }

    /// `Vault.sibling`.
    pub fn sibling(&self, name: &str) -> R<MVault> {
        let rel = self
            .cfg
            .get("siblings")
            .and_then(|s| s.get(name))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                be(format!(
                    "\"{name}\" is not in siblings of _brain/config.json"
                ))
            })?;
        let path = self.root.join(rel);
        if !path.is_dir() {
            let abs = std::fs::canonicalize(&path).unwrap_or_else(|_| lexical(&path));
            return Err(be(format!(
                "sibling vault \"{name}\" does not exist at {}",
                abs.display()
            )));
        }
        MVault::load(&path)
    }
}

/// `Vault.name`: `vault` de la configuración o el nombre de la carpeta.
pub fn vault_name(root: &Path) -> String {
    let name0 = dir_name(root);
    match json_to_value(&load_cfg(root, &name0)).get("vault") {
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => name0,
    }
}

/// `Path.resolve()` de una ruta que no existe: quita `.` y resuelve `..` sin tocar el disco.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// `CONFLICT_MARK`: marcas de un conflicto de git sin resolver (`=======` solo es un subrayado de título válido).
fn has_conflict_marks(text: &str) -> bool {
    if !text.contains("<<<<<<<") && !text.contains(">>>>>>>") {
        return false;
    }
    static M: OnceLock<Regex> = OnceLock::new();
    rx(&M, r"(?m)^(<{7}|>{7})(?: |$)").is_match(text)
}

/// `read_text`: UTF-8 con `\r\n` y `\r` convertidos a `\n`.
pub fn read_text(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap_or_default();
    String::from_utf8_lossy(&bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

/// Las notas ordenadas por clave (`sorted(v.net.values(), key=k)`).
pub fn sorted_by_key(v: &MVault) -> Vec<&MNote> {
    let mut all: Vec<&MNote> = v.net.iter().collect();
    all.sort_by_key(|m| m.k());
    all
}

// --------------------------------------------------------------------------- session

fn mode_line(name: &str) -> R<state::Mode> {
    state::mode(name).ok_or_else(|| be(format!("unknown mode {name}")))
}

fn titles_by_key(v: &MVault) -> BTreeMap<String, String> {
    v.net.iter().map(|m| (m.key(), m.n.title.clone())).collect()
}

pub struct SessionArgs {
    pub action: String,
    pub mode: String,
    pub session: Option<String>,
    pub by: Option<String>,
}

/// `cmd_session`: `new`, `close` y `status`.
pub fn cmd_session(root: &Path, a: &SessionArgs, out: &mut Vec<String>) -> R<u8> {
    let v = MVault::load(root)?;
    let s = state::Sessions::new(root).with_titles(titles_by_key(&v));
    let by = a.by.as_deref().filter(|b| !b.is_empty());
    match a.action.as_str() {
        "new" => {
            let (sid, notes) = s.open(&a.mode, by).map_err(be)?;
            let m = mode_line(&a.mode)?;
            out.push(sid);
            out.push(format!(
                "# mode {}: {} bodies per query · {} per session · {} queries{}",
                a.mode,
                m.bodies,
                m.session_bodies,
                m.queries,
                match by {
                    Some(b) => format!(
                        " · the task session of {b} until session close or its next session new"
                    ),
                    None => String::new(),
                }
            ));
            out.extend(notes);
            Ok(0)
        }
        "close" => {
            let sess = a.session.as_deref().filter(|x| !x.is_empty());
            if sess.is_none() && by.is_none() {
                return Err(be("session close needs --session or --by"));
            }
            if sess.is_none() && s.open_task(by).is_none() {
                out.push(format!("no task session open for {}", by.unwrap_or("")));
                return Ok(0);
            }
            let sid = sess
                .map(String::from)
                .or_else(|| s.open_task(by))
                .unwrap_or_default();
            out.extend(s.close(Some(&sid), by).map_err(be)?);
            out.push(format!("session {sid} closed"));
            Ok(0)
        }
        _ => {
            let mut sid = a.session.clone().filter(|x| !x.is_empty());
            if sid.is_none() {
                sid = s.open_task(by);
            }
            if sid.is_none() {
                let name = match by {
                    Some(b) => format!("auto-{}.json", state::agent_slug(Some(b))),
                    None => "auto.json".to_string(),
                };
                let cur = std::fs::read_to_string(s.dir().join(name))
                    .ok()
                    .and_then(|t| serde_json::from_str::<Value>(&t).ok());
                sid = cur.and_then(|c| {
                    let id = c.get("sid")?.as_str()?.to_string();
                    let touched = c.get("touched").and_then(Value::as_f64).unwrap_or(0.0);
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs_f64())
                        .unwrap_or(0.0);
                    (now - touched <= s.idle_seconds() && s.load(&id).is_ok()).then_some(id)
                });
                if sid.is_none() {
                    out.push(
                        "no session open: the next recall or read opens one with the whole budget"
                            .into(),
                    );
                    return Ok(0);
                }
            }
            let sid = sid.unwrap_or_default();
            let d = s.load(&sid).map_err(be)?;
            let mode = d.get("mode").and_then(Value::as_str).unwrap_or("normal");
            let m = mode_line(mode)?;
            let int = |k: &str| d.get(k).and_then(Value::as_i64).unwrap_or(0);
            let visited = d
                .get("visited")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let closed = d.get("closed").is_some_and(|c| match c {
                Value::Bool(b) => *b,
                Value::Null => false,
                Value::Number(n) => n.as_f64() != Some(0.0),
                Value::String(s) => !s.is_empty(),
                _ => true,
            });
            out.push(format!(
                "session {sid} · mode {mode} · queries {}/{} · bodies {}/{} · read: {visited}{}",
                int("queries"),
                m.queries,
                int("total_bodies"),
                m.session_bodies,
                if closed { " · closed" } else { "" }
            ));
            Ok(0)
        }
    }
}

// --------------------------------------------------------------------------- stats

pub fn cmd_stats(root: &Path, out: &mut Vec<String>) -> R<u8> {
    let v = MVault::load(root)?;
    let mut counts: Vec<usize> = v.net.iter().map(|m| m.n.tokens).collect();
    counts.sort_unstable();
    let total: usize = counts.iter().sum();
    let mean = if counts.is_empty() {
        0.0
    } else {
        total as f64 / counts.len() as f64
    };
    out.push(format!(
        "tokens: {total} vault · {mean:.1} mean · {} max · {} nodes",
        counts.last().copied().unwrap_or(0),
        v.net.len()
    ));
    let mut by_status: BTreeMap<String, usize> = BTreeMap::new();
    let mut agents: BTreeMap<String, [usize; 3]> = BTreeMap::new();
    for m in &v.net {
        let status = m.status();
        let provisional = status == "provisional";
        *by_status.entry(status).or_default() += 1;
        if let Some(who) = m.n.fm.get("learned_by").filter(|w| truthy(Some(w))) {
            let c = agents.entry(pystr(who)).or_default();
            c[0] += 1;
            c[1] += usize::from(provisional);
            c[2] += usize::from(truthy(m.n.fm.get("confirmed")) && !truthy(m.n.fm.get("reviewed")));
        }
    }
    let shown: Vec<String> = by_status.iter().map(|(k, c)| format!("{k} {c}")).collect();
    out.push(format!("status: {}", shown.join(" · ")));
    for (who, [all, provisional, unreviewed]) in &agents {
        out.push(format!(
            "learned by {who}: {all} · provisional {provisional} · confirmed, not reviewed {unreviewed}"
        ));
    }
    out.push("heaviest nodes:".into());
    let mut nodes: Vec<&MNote> = v.net.iter().collect();
    nodes.sort_by(|a, b| b.n.tokens.cmp(&a.n.tokens).then_with(|| a.k().cmp(&b.k())));
    for m in nodes.iter().take(10) {
        out.push(format!("  {:>5} tok · {}", m.n.tokens, m.n.title));
    }
    let reads = pyjson::parse(&state::read_state_text(
        &v.state_dir().join("tokens_read.json"),
    ));
    out.push("most tokens read:".into());
    let by_key = v.by_key();
    let mut ranked: Vec<(i64, String)> = Vec::new();
    if let Some(pyjson::J::Obj(o)) = reads {
        for (key, amount) in o {
            let n = match &amount {
                pyjson::J::Num(t) => t
                    .parse::<i64>()
                    .unwrap_or_else(|_| t.parse::<f64>().unwrap_or(0.0) as i64),
                _ => 0,
            };
            let title = by_key.get(&key).map_or(key.clone(), |m| m.n.title.clone());
            ranked.push((n, title));
        }
    }
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    ranked.truncate(10);
    for (amount, title) in &ranked {
        out.push(format!("  {amount:>5} tok · {title}"));
    }
    if ranked.is_empty() {
        out.push("  (none yet)".into());
    }
    Ok(0)
}

// --------------------------------------------------------------------------- telemetría acumulada

/// Sumas de `Telemetry._accumulated` reconstruidas del registro, con t0 = ahora (así el factor global vale 1).
pub struct Acc {
    pub w: HashMap<String, f64>,
    pub co: indexmap::IndexMap<(String, String), f64>,
}

pub fn pair(a: &str, b: &str) -> (String, String) {
    if a < b {
        (a.to_string(), b.to_string())
    } else {
        (b.to_string(), a.to_string())
    }
}

/// Segundos del reloj (inyectable) en la misma escala que `usage::parse_instant`.
pub fn now_secs() -> f64 {
    state::now_naive().and_utc().timestamp() as f64
}

impl Acc {
    pub fn build(v: &MVault) -> Acc {
        let hl = v.cfg_f64("half_life_days", 30.0) * 86400.0;
        let t0 = now_secs();
        let text = crate::state::read_state_text(&v.state_dir().join("usage.jsonl"));
        let mut w: HashMap<String, f64> = HashMap::new();
        let mut co: indexmap::IndexMap<(String, String), f64> = indexmap::IndexMap::new();
        let mut rs: indexmap::IndexMap<String, Vec<String>> = indexmap::IndexMap::new();
        let mut groups: indexmap::IndexMap<String, (f64, Vec<String>)> = indexmap::IndexMap::new();
        for e in crate::usage::parse_events(&text) {
            let f2 = 2f64.powf((e.t - t0) / hl);
            if let Some(wt) = crate::usage::event_weight(&e.e) {
                *w.entry(e.k.clone()).or_insert(0.0) += wt * f2;
            }
            if e.e == "used" && e.g.is_some() {
                let g = groups
                    .entry(e.g.clone().unwrap_or_default())
                    .or_insert((f2, Vec::new()));
                if !g.1.contains(&e.k) {
                    g.1.push(e.k.clone());
                }
            } else if e.e == "read" && e.s.is_some() {
                let seen = rs.entry(e.s.clone().unwrap_or_default()).or_default();
                if !seen.contains(&e.k) && seen.len() < crate::usage::CO_READ_SESSION_MAX {
                    for o in seen.iter() {
                        *co.entry(pair(o, &e.k)).or_insert(0.0) += crate::usage::CO_READ * f2;
                    }
                    seen.push(e.k.clone());
                }
                while rs.len() > 200 {
                    rs.shift_remove_index(0);
                }
            }
        }
        for (f2, keys) in groups.values() {
            let mut ks = keys.clone();
            ks.sort();
            for i in 0..ks.len() {
                for j in i + 1..ks.len() {
                    *co.entry((ks[i].clone(), ks[j].clone())).or_insert(0.0) += f2;
                }
            }
        }
        Acc { w, co }
    }
}

/// `round(x, n)` de Python (correcto sobre el valor binario exacto).
pub fn pyround(x: f64, n: usize) -> f64 {
    format!("{x:.n$}").parse().unwrap_or(x)
}

/// `repr(float)` de Python para los valores que salen de `pyround`.
pub fn pyfloat(x: f64) -> String {
    format!("{x:?}")
}

// --------------------------------------------------------------------------- affinity

pub fn cmd_affinity(root: &Path, out: &mut Vec<String>) -> R<u8> {
    let v = MVault::load(root)?;
    let acc = Acc::build(&v);
    let mut syn: HashMap<String, f64> = HashMap::new();
    for ((x, y), w) in &acc.co {
        *syn.entry(x.clone()).or_insert(0.0) += w;
        *syn.entry(y.clone()).or_insert(0.0) += w;
    }
    let mut nodes: BTreeMap<String, String> = BTreeMap::new();
    for m in sorted_by_key(&v) {
        let incoming = v.incoming.get(&m.k()).map_or(0, Vec::len);
        let w = acc.w.get(&m.key()).copied().unwrap_or(0.0) + 0.5 * incoming as f64;
        let leaf = v.children.get(&m.k()).is_none_or(Vec::is_empty);
        let up = match m.up() {
            Some(u) => pyjson::quote(&u, false),
            None => "null".into(),
        };
        let layer = match m.layer() {
            Some(l) => l.to_string(),
            None => "null".into(),
        };
        nodes.insert(
            m.n.title.clone(),
            format!(
                "{{\"layer\": {layer}, \"leaf\": {leaf}, \"path\": {}, \"syn\": {}, \"up\": {up}, \"w\": {}}}",
                pyjson::quote(&m.n.rel, false),
                pyfloat(pyround(syn.get(&m.key()).copied().unwrap_or(0.0), 4)),
                pyfloat(pyround(w, 4)),
            ),
        );
    }
    let body: Vec<String> = nodes
        .iter()
        .map(|(t, j)| format!("{}: {j}", pyjson::quote(t, false)))
        .collect();
    out.push(format!(
        "{{\"nodes\": {{{}}}, \"vault\": {}}}",
        body.join(", "),
        pyjson::quote(&v.name, false)
    ));
    Ok(0)
}

// --------------------------------------------------------------------------- activity

/// `log_activity` de una fase del ciclo de vida: añade el evento a `state/activity.js`.
pub fn log_phase(v: &MVault, event: &str, keys: &[String], phase: &[(String, pyjson::J)]) -> R<()> {
    let titles: crate::activity::Titles = v
        .by_key()
        .into_iter()
        .map(|(k, m)| (k, (m.n.title.clone(), m.layer())))
        .collect();
    crate::activity::log_phase(&v.root, &v.name, event, keys, &titles, phase)
        .map_err(|e| be(e.to_string()))
}

pub struct ActivityArgs {
    pub event: String,
    pub nodes: Option<String>,
    pub note: Option<String>,
    pub alarm: bool,
}

pub fn cmd_activity(root: &Path, a: &ActivityArgs, out: &mut Vec<String>) -> R<u8> {
    let v = MVault::load(root)?;
    let mut keys: Vec<String> = Vec::new();
    if let Some(src) = a.nodes.as_deref().filter(|s| !s.is_empty()) {
        let text = if src == "-" {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut s)
                .map_err(|e| be(e.to_string()))?;
            s
        } else {
            std::fs::read_to_string(src).map_err(|e| be(e.to_string()))?
        };
        let by_key = v.by_key();
        for line in crate::write::splitlines(&text.replace("\r\n", "\n")) {
            if line.trim().is_empty() {
                continue;
            }
            if let Some(m) = by_key
                .get(line.trim())
                .copied()
                .or_else(|| v.get(&norm(line)))
            {
                keys.push(m.key());
            }
        }
    }
    let mut phase: Vec<(String, pyjson::J)> = Vec::new();
    let note: String = a
        .note
        .clone()
        .unwrap_or_default()
        .chars()
        .take(160)
        .collect();
    if !note.is_empty() {
        phase.push(("note".into(), pyjson::J::Str(note)));
    }
    if a.alarm {
        phase.push(("alarm".into(), pyjson::J::Bool(true)));
    }
    {
        let _lock = v.lock()?;
        log_phase(&v, &a.event, &keys, &phase)?;
    }
    out.push(format!(
        "activity {}{}",
        a.event,
        if keys.is_empty() {
            String::new()
        } else {
            format!(" · {} nodes", keys.len())
        }
    ));
    Ok(0)
}

// --------------------------------------------------------------------------- questions

const QUESTIONS_MAX: usize = 10;
const QUESTIONS_FILE: &str = "questions.jsonl";
const QUESTIONS_PROMPT: &str = "# For each note below, write 5 English and 5 Spanish questions that a person or an agent would type to\n# find it and that it specifically answers. Vary the wording (synonyms, everyday words; at most one question reuses\n# the title), include one 3-5 word keyword query, one question about a concrete fact (name, number, command, date)\n# and one how/why question. Spanish ones are natural Latin American Spanish written on their own, not translations;\n# names, commands and identifiers stay as they are. Output JSON Lines, one per note:\n# {\"id\": \"<ID as given>\", \"en\": [5 questions], \"es\": [5 questions]}\n# then: brain.py questions import <file.jsonl>";

/// SHA-1 en hexadecimal (para `content_hash`).
fn sha1_hex(data: &[u8]) -> String {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for (i, b) in chunk.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

/// `content_hash`: de qué se escribieron las preguntas; si cambia, quedan viejas.
pub fn content_hash(m: &MNote) -> String {
    let text = format!(
        "{}\n{}\n{}",
        m.n.title,
        m.summary(),
        cortex_core::note::own_text(&m.n.text)
    );
    sha1_hex(text.as_bytes())[..12].to_string()
}

fn load_questions(v: &MVault) -> indexmap::IndexMap<String, pyjson::J> {
    let mut qs = indexmap::IndexMap::new();
    let text =
        std::fs::read_to_string(v.root.join("_brain").join(QUESTIONS_FILE)).unwrap_or_default();
    for line in text.lines() {
        if let Some(d @ pyjson::J::Obj(_)) = pyjson::parse(line) {
            let key = match d.get("key") {
                Some(pyjson::J::Str(s)) if !s.is_empty() => s.clone(),
                Some(pyjson::J::Num(n)) => n.clone(),
                _ => continue,
            };
            qs.insert(key, d);
        }
    }
    qs
}

pub struct QuestionsArgs {
    pub action: String,
    pub file: Option<String>,
    pub limit: i64,
}

fn py_json_str(j: &pyjson::J) -> String {
    match j {
        pyjson::J::Str(s) => s.clone(),
        pyjson::J::Null => "None".into(),
        pyjson::J::Bool(b) => if *b { "True" } else { "False" }.into(),
        pyjson::J::Num(n) => n.clone(),
        other => pyjson::dumps(other, false, None, false),
    }
}

pub fn cmd_questions(root: &Path, a: &QuestionsArgs, out: &mut Vec<String>) -> R<u8> {
    let v = MVault::load(root)?;
    let mut qs = load_questions(&v);
    let ranked: Vec<&MNote> = v
        .net
        .iter()
        .filter(|m| m.layer().is_some_and(|l| v.layer_set.contains(&l)) && m.status() != "obsolete")
        .collect();
    let missing: Vec<&MNote> = ranked
        .iter()
        .copied()
        .filter(|m| !qs.contains_key(&m.key()))
        .collect();
    let stale: Vec<&MNote> = ranked
        .iter()
        .copied()
        .filter(|m| {
            qs.get(&m.key()).is_some_and(|q| {
                q.get("hash").and_then(pyjson::J::as_str) != Some(content_hash(m).as_str())
            })
        })
        .collect();
    if a.action == "status" {
        out.push(format!(
            "questions: {} of {} nodes · {} stale · {} missing",
            ranked.len() - missing.len(),
            ranked.len(),
            stale.len(),
            missing.len()
        ));
        return Ok(0);
    }
    if a.action == "todo" {
        let all: Vec<&MNote> = missing.iter().chain(stale.iter()).copied().collect();
        let batch: Vec<&MNote> = all.iter().copied().take(a.limit.max(1) as usize).collect();
        if batch.is_empty() {
            out.push("# every node has current questions".into());
            return Ok(0);
        }
        out.push(format!("{QUESTIONS_PROMPT}\n"));
        static WS: OnceLock<Regex> = OnceLock::new();
        for m in &batch {
            let own = cortex_core::note::own_text(&m.n.text);
            let flat = rx(&WS, r"\s+").replace_all(&own, " ");
            let body: String = flat.trim().chars().take(1100).collect();
            out.push(format!(
                "### ID: {}\nTITLE: {}\nSUMMARY: {}\nTEXT: {}\n",
                m.key(),
                m.n.title,
                m.summary(),
                body
            ));
        }
        out.push(format!("# {} of {} nodes to do", batch.len(), all.len()));
        return Ok(0);
    }
    let Some(file) = a.file.as_deref().filter(|f| !f.is_empty()) else {
        return Err(be("questions import needs a JSON Lines file"));
    };
    let text = std::fs::read_to_string(file).map_err(|e| be(e.to_string()))?;
    import_questions_lines(&v, &mut qs, &text, out)
}

/// Lists notes missing or with stale questions for REM, with their current usage weights.
pub fn questions_todo_for_rem(root: &Path) -> R<Vec<Value>> {
    let v = MVault::load(root)?;
    let vault = cortex_core::vault::load(root).map_err(|e| be(e.to_string()))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let w = crate::usage::load_weights(&vault, root, now);
    let qs = load_questions(&v);
    static WS: OnceLock<Regex> = OnceLock::new();
    let mut out = Vec::new();
    for m in &v.net {
        if !m.layer().is_some_and(|l| v.layer_set.contains(&l)) || m.status() == "obsolete" {
            continue;
        }
        let key = m.key();
        if qs.get(&key).is_some_and(|q| {
            q.get("hash").and_then(pyjson::J::as_str) == Some(content_hash(m).as_str())
        }) {
            continue;
        }
        let own = cortex_core::note::own_text(&m.n.text);
        let flat = rx(&WS, r"\s+").replace_all(&own, " ");
        let body: String = flat.trim().chars().take(1100).collect();
        let weight = w.get(&key).copied().unwrap_or(0.0);
        out.push(serde_json::json!({
            "id": key,
            "title": m.n.title,
            "summary": m.summary(),
            "text": body,
            "w": weight,
        }));
    }
    Ok(out)
}

/// Imports questions directly from an in-memory JSON Lines string (used by REM in-process).
pub fn cmd_questions_import_text(root: &Path, text: &str, out: &mut Vec<String>) -> R<u8> {
    let v = MVault::load(root)?;
    let mut qs = load_questions(&v);
    import_questions_lines(&v, &mut qs, text, out)
}

fn import_questions_lines(
    v: &MVault,
    qs: &mut indexmap::IndexMap<String, pyjson::J>,
    text: &str,
    out: &mut Vec<String>,
) -> R<u8> {
    let by_key = v.by_key();
    let allowed = allowed_addresses(v);
    let (mut added, mut problems) = (0usize, Vec::<String>::new());
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    for (i, line) in crate::write::splitlines(&text).into_iter().enumerate() {
        let i = i + 1;
        if line.trim().is_empty() {
            continue;
        }
        let Some(d @ pyjson::J::Obj(_)) = pyjson::parse(line) else {
            problems.push(format!("line {i}: not JSON"));
            continue;
        };
        let id = d
            .get("id")
            .map(py_json_str)
            .unwrap_or_else(|| "None".into());
        let Some(m) = by_key.get(&id).copied() else {
            let shown = match d.get("id") {
                Some(pyjson::J::Str(s)) => format!("'{s}'"),
                _ => id.clone(),
            };
            problems.push(format!("line {i}: unknown id {shown}"));
            continue;
        };
        let mut langs: Vec<(String, Vec<String>)> = Vec::new();
        for lang in ["en", "es"] {
            let list: Vec<String> = match d.get(lang) {
                Some(pyjson::J::Arr(items)) => items
                    .iter()
                    .map(|q| py_json_str(q).trim().to_string())
                    .filter(|q| !q.is_empty())
                    .take(QUESTIONS_MAX)
                    .collect(),
                _ => Vec::new(),
            };
            langs.push((lang.to_string(), list));
        }
        if langs.iter().all(|(_, l)| l.is_empty()) {
            problems.push(format!("line {i}: no questions"));
            continue;
        }
        let joined: Vec<&str> = langs
            .iter()
            .flat_map(|(_, l)| l.iter().map(String::as_str))
            .collect();
        if let Some(found) = crate::write::sensitive(&joined.join("\n"), &allowed) {
            problems.push(format!("line {i}: looks like a {found}, skipped"));
            continue;
        }
        let mut obj = vec![
            ("key".to_string(), pyjson::J::Str(m.key())),
            ("hash".to_string(), pyjson::J::Str(content_hash(m))),
        ];
        for (lang, list) in langs {
            obj.push((
                lang,
                pyjson::J::Arr(list.into_iter().map(pyjson::J::Str).collect()),
            ));
        }
        qs.insert(m.key(), pyjson::J::Obj(obj));
        added += 1;
    }
    let keep: HashSet<String> = v.net.iter().map(MNote::key).collect();
    let mut keys: Vec<&String> = qs.keys().collect();
    keys.sort();
    let lines: Vec<String> = keys
        .into_iter()
        .filter(|k| keep.contains(*k))
        .map(|k| pyjson::dumps(&qs[k], false, None, false))
        .collect();
    {
        let _lock = v.lock()?;
        state::write_atomic(
            &v.root.join("_brain").join(QUESTIONS_FILE),
            &format!("{}\n", lines.join("\n")),
        )
        .map_err(|e| be(e.to_string()))?;
    }
    for p in &problems {
        out.push(format!("✖ {p}"));
    }
    out.push(format!(
        "questions: {added} nodes imported · {} stored in _brain/{QUESTIONS_FILE}",
        lines.len()
    ));
    Ok(u8::from(!problems.is_empty() && added == 0))
}

/// `allowed_addresses` de la configuración, en minúsculas.
pub fn allowed_addresses(v: &MVault) -> std::collections::BTreeSet<String> {
    match v.cfg.get("allowed_addresses") {
        Some(Value::Object(o)) => o.keys().map(|k| k.to_lowercase()).collect(),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_str().map(str::to_lowercase))
            .collect(),
        _ => Default::default(),
    }
}

// --------------------------------------------------------------------------- externals

/// `urllib.parse.unquote`.
fn unquote(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (
                (b[i + 1] as char).to_digit(16),
                (b[i + 2] as char).to_digit(16),
            ) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `parse_uri`: `(bóveda, nota)` de un `obsidian://open?vault=..&file=..`.
pub fn parse_uri(uri: &str) -> Option<(String, String)> {
    static URI: OnceLock<Regex> = OnceLock::new();
    let m = rx(
        &URI,
        r#"obsidian://open\?vault=([^&\s"']+)&file=([^\s"'&\]]+)"#,
    )
    .captures(uri)?;
    Some((unquote(&m[1]), unquote(&m[2])))
}

pub struct ExternalsArgs {
    pub clean: bool,
}

pub fn cmd_externals(root: &Path, a: &ExternalsArgs, out: &mut Vec<String>) -> R<u8> {
    let v = MVault::load(root)?;
    let mut cache: HashMap<String, Option<MVault>> = HashMap::new();
    let (mut removed, mut total) = (0usize, 0usize);
    for m in sorted_by_key(&v) {
        let mut keep: Vec<String> = Vec::new();
        let ext = m.external();
        for uri in &ext {
            total += 1;
            let r = parse_uri(uri);
            let ok = match &r {
                Some((vault, note)) => {
                    let h = cache
                        .entry(vault.clone())
                        .or_insert_with(|| v.sibling(vault).ok());
                    h.as_ref().is_some_and(|h| h.get(&norm(note)).is_some())
                }
                None => false,
            };
            if !a.clean {
                let shown = match &r {
                    Some((vv, nn)) => format!("{vv}::{nn}"),
                    None => uri.clone(),
                };
                out.push(format!(
                    "{} {} → {shown}",
                    if ok { "ok    " } else { "BROKEN" },
                    m.n.title
                ));
            }
            if ok || !a.clean {
                keep.push(uri.clone());
            } else {
                removed += 1;
            }
        }
        if a.clean && keep.len() != ext.len() {
            let mut fm: FmMap = m.n.fm.clone();
            fm.insert(
                "external".into(),
                Fm::List(keep.into_iter().map(Fm::Str).collect()),
            );
            crate::write::save_node(root, &m.n.rel, &mut fm, &m.n.text, true).map_err(be)?;
        }
    }
    if a.clean {
        let mut cfgj = load_cfg(root, &v.name);
        let mut missing: Vec<String> = Vec::new();
        if let Some(pyjson::J::Obj(sibs)) = cfgj.get("siblings").cloned() {
            for (k, r) in sibs {
                let rel = r.as_str().unwrap_or("");
                if !root.join(rel).is_dir() {
                    missing.push(k);
                }
            }
        }
        for k in &missing {
            if let Some(pyjson::J::Obj(mut s)) = cfgj.get("siblings").cloned() {
                s.retain(|(n, _)| n != k);
                cfgj.set("siblings", pyjson::J::Obj(s));
            }
            if let Some(pyjson::J::Arr(mut w)) = cfgj.get("warn_dependency_on").cloned() {
                if let Some(p) = w.iter().position(|x| x.as_str() == Some(k)) {
                    w.remove(p);
                }
                cfgj.set("warn_dependency_on", pyjson::J::Arr(w));
            }
        }
        if !missing.is_empty() {
            state::write_atomic(
                &root.join("_brain").join("config.json"),
                &format!("{}\n", pyjson::dumps(&cfgj, false, Some(2), false)),
            )
            .map_err(|e| be(e.to_string()))?;
        }
        out.push(format!(
            "cleanup: {removed} broken references removed · siblings removed: {}",
            if missing.is_empty() {
                "none".to_string()
            } else {
                missing.join(", ")
            }
        ));
    } else {
        out.push(format!("— {total} external references"));
    }
    Ok(0)
}

pub fn today_str() -> String {
    crate::write::today()
}
