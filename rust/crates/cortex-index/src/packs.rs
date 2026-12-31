//! Skill packs: a skill shipped with the engine as notes and files, installed into a vault's Skills region.
//! Pure-Rust port of `scripts/packs.py` (`list`, `install`, `status`, `update`, `seal`).
use crate::maint::{be, pyjson, MVault, R};
use crate::state;
use crate::write::{self, save_node, today, Ctx};
use cortex_core::norm;
use cortex_core::note::{self, Fm, FmMap};

pub const FORBIDDEN: &str = ":?/\\#^[]|*\"<>";

pub fn fm_str<'a>(fm: &'a FmMap, k: &str) -> Option<&'a str> {
    match fm.get(k) {
        Some(Fm::Str(s)) => Some(s.as_str()),
        _ => None,
    }
}

pub fn fm_int(fm: &FmMap, k: &str) -> Option<i64> {
    match fm.get(k) {
        Some(Fm::Int(i)) => Some(*i),
        _ => None,
    }
}

pub fn fm_list(fm: &FmMap, k: &str) -> Vec<String> {
    match fm.get(k) {
        Some(Fm::List(items)) => items
            .iter()
            .filter_map(|x| match x {
                Fm::Str(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

pub fn fm_str_list(items: Vec<String>) -> Fm {
    Fm::List(items.into_iter().map(Fm::Str).collect())
}
use regex::Regex;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub const LOCK_FILE: &str = "_brain/packs.json";
pub const SKILL_FILES: &str = "_attachments/skills";
pub const OWN_KEYS: [&str; 7] = [
    "type",
    "summary",
    "skill",
    "skill_version",
    "skill_invocation",
    "skill_description",
    "skill_load",
];
pub const ARTIFACT_KEYS: [&str; 2] = ["artifacts", "artifact_tests"];

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("valid regex"))
}

pub fn vkey(v: &str) -> Vec<u64> {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"\d+")
        .find_iter(v)
        .filter_map(|m| m.as_str().parse::<u64>().ok())
        .collect()
}

pub fn sha256_lf(data: &[u8]) -> String {
    let mut norm_bytes = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'\r' && i + 1 < data.len() && data[i + 1] == b'\n' {
            norm_bytes.push(b'\n');
            i += 2;
        } else {
            norm_bytes.push(data[i]);
            i += 1;
        }
    }
    let digest = Sha256::digest(&norm_bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn artifact_digest(path: &Path) -> Result<String, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(sha256_lf(&data))
}

#[derive(Debug, Clone)]
pub struct PackNote {
    pub title: String,
    pub rel: String,
    pub layer: i64,
    pub up: String,
    pub fm: FmMap,
    pub body: String,
}

impl PackNote {
    pub fn summary(&self) -> String {
        fm_str(&self.fm, "summary").unwrap_or("").to_string()
    }
    pub fn typ(&self) -> String {
        fm_str(&self.fm, "type").unwrap_or("fact").to_string()
    }
    pub fn aliases(&self) -> Vec<String> {
        fm_list(&self.fm, "aliases")
    }
}

#[derive(Debug, Clone)]
pub struct Pack {
    pub folder: PathBuf,
    pub name: String,
    pub version: String,
    pub engine: String,
    pub summary: String,
    pub requires: Vec<String>,
    pub starter: bool,
    /// Parents first, preserving `order` from `pack.json`.
    pub nodes: Vec<PackNote>,
    /// Map of vault-relative destination path (`_attachments/skills/<pack>/...`) -> source file path.
    pub files: BTreeMap<String, PathBuf>,
}

impl Pack {
    pub fn tag(&self) -> String {
        format!("{}@{}", self.name, self.version)
    }

    pub fn load(folder: &Path) -> Result<Pack, String> {
        let meta_text = std::fs::read_to_string(folder.join("pack.json"))
            .map_err(|e| format!("cannot read {}/pack.json: {e}", folder.display()))?;
        let meta: Value = serde_json::from_str(&meta_text)
            .map_err(|e| format!("invalid pack.json in {}: {e}", folder.display()))?;
        let name = meta["name"].as_str().unwrap_or_default().to_string();
        let version = meta["version"].as_str().unwrap_or_default().to_string();
        let engine = meta["engine"].as_str().unwrap_or("0.0.0").to_string();
        let summary = meta["summary"].as_str().unwrap_or_default().to_string();
        let requires: Vec<String> = meta["requires"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let starter = meta["starter"].as_bool().unwrap_or(false);
        let order: HashMap<String, usize> = meta["order"]
            .as_array()
            .map(|a| {
                a.iter()
                    .enumerate()
                    .filter_map(|(i, v)| v.as_str().map(|s| (s.to_string(), i)))
                    .collect()
            })
            .unwrap_or_default();

        let base = folder.join("nodes");
        let mut nodes = Vec::new();
        if base.is_dir() {
            let mut md_files = Vec::new();
            collect_files(&base, &mut md_files);
            md_files.retain(|p| p.extension().and_then(|e| e.to_str()) == Some("md"));
            md_files.sort();
            for p in md_files {
                let rel = p
                    .strip_prefix(&base)
                    .map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                let text = std::fs::read_to_string(&p)
                    .map_err(|e| e.to_string())?
                    .replace("\r\n", "\n");
                let (fm_text, body) = note::split_fm(&text);
                let fm = note::parse_fm(fm_text.as_deref().unwrap_or("")).0;
                let title = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let layer = fm_int(&fm, "layer").unwrap_or(1);
                let up = fm_str(&fm, "up")
                    .map(|s| {
                        let s = s.trim();
                        s.strip_prefix("[[")
                            .and_then(|x| x.strip_suffix("]]"))
                            .unwrap_or(s)
                            .to_string()
                    })
                    .unwrap_or_else(|| "MAP".to_string());
                nodes.push(PackNote {
                    title,
                    rel,
                    layer,
                    up,
                    fm,
                    body,
                });
            }
        }
        let ord_len = order.len();
        nodes.sort_by(|a, b| {
            let depth_a = a.rel.split('/').count();
            let depth_b = b.rel.split('/').count();
            let oa = order.get(&a.title).copied().unwrap_or(ord_len);
            let ob = order.get(&b.title).copied().unwrap_or(ord_len);
            a.layer
                .cmp(&b.layer)
                .then_with(|| depth_a.cmp(&depth_b))
                .then_with(|| oa.cmp(&ob))
                .then_with(|| a.title.cmp(&b.title))
        });

        let src = folder.join("attachments");
        let mut files = BTreeMap::new();
        if src.is_dir() {
            let mut all = Vec::new();
            collect_files(&src, &mut all);
            all.sort();
            for p in all {
                if p.components().any(|c| c.as_os_str() == "__pycache__") {
                    continue;
                }
                if let Ok(rel) = p.strip_prefix(&src) {
                    let key = format!(
                        "{SKILL_FILES}/{name}/{}",
                        rel.to_string_lossy().replace('\\', "/")
                    );
                    files.insert(key, p);
                }
            }
        }

        Ok(Pack {
            folder: folder.to_path_buf(),
            name,
            version,
            engine,
            summary,
            requires,
            starter,
            nodes,
            files,
        })
    }
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_files(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

pub fn load_packs(engine: &Path) -> BTreeMap<String, Pack> {
    let dir = engine.join("packs");
    let mut out = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return out;
    };
    let mut entries: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("pack.json").is_file())
        .collect();
    entries.sort();
    for p in entries {
        if let Ok(pack) = Pack::load(&p) {
            out.insert(pack.name.clone(), pack);
        }
    }
    out
}

pub fn with_required(names: &[String], packs: &BTreeMap<String, Pack>) -> R<Vec<Pack>> {
    let mut out: Vec<Pack> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    fn add(
        name: &str,
        packs: &BTreeMap<String, Pack>,
        out: &mut Vec<Pack>,
        seen: &mut BTreeSet<String>,
    ) -> R<()> {
        let Some(p) = packs.get(name) else {
            let known: Vec<&str> = packs.keys().map(String::as_str).collect();
            return Err(be(format!(
                "no pack {name}; there are: {}",
                if known.is_empty() {
                    "none".into()
                } else {
                    known.join(", ")
                }
            )));
        };
        if !seen.contains(name) {
            seen.insert(name.to_string());
            for r in &p.requires {
                add(r, packs, out, seen)?;
            }
            out.push(p.clone());
        }
        Ok(())
    }
    for n in names {
        add(n, packs, &mut out, &mut seen)?;
    }
    Ok(out)
}

pub fn starters(engine: &Path) -> Vec<String> {
    load_packs(engine)
        .values()
        .filter(|p| p.starter)
        .map(|p| p.name.clone())
        .collect()
}

pub fn child_section_names() -> BTreeSet<String> {
    ["Sub-domains", "Concepts", "Notes", "Details"]
        .iter()
        .map(|s| norm(s))
        .collect()
}

pub fn child_section_for(layer: i64) -> Option<&'static str> {
    match layer {
        1 => Some("Concepts"),
        2 => Some("Notes"),
        _ => None,
    }
}

/// Splits a note body into `(own_text, child_lines, connection_lines)`.
pub fn split_sections(body: &str) -> (String, Vec<String>, Vec<String>) {
    static HDR: OnceLock<Regex> = OnceLock::new();
    let header_re = re(&HDR, r"^##\s+(.+?)\s*$");
    let child_secs = child_section_names();
    let (mut own, mut kids, mut conns) = (Vec::new(), Vec::new(), Vec::new());
    let mut where_sec = 0u8; // 0 = own, 1 = kids, 2 = conns
    for line in body.replace("\r\n", "\n").split('\n') {
        if let Some(c) = header_re.captures(line) {
            let t = norm(&c[1]);
            if child_secs.contains(&t) {
                where_sec = 1;
                continue;
            } else if t == "connections" {
                where_sec = 2;
                continue;
            } else {
                where_sec = 0;
            }
        }
        match where_sec {
            1 => kids.push(line.to_string()),
            2 => conns.push(line.to_string()),
            _ => own.push(line.to_string()),
        }
    }
    let keep = |lines: Vec<String>| -> Vec<String> {
        lines
            .into_iter()
            .filter(|x| !x.trim().is_empty() && !x.trim_start().starts_with("%%"))
            .collect()
    };
    static BLANK: OnceLock<Regex> = OnceLock::new();
    let own_joined = own.join("\n");
    let own_clean = re(&BLANK, r"\n{3,}")
        .replace_all(&own_joined, "\n\n")
        .trim()
        .to_string();
    (own_clean, keep(kids), keep(conns))
}

fn fm_val_to_json(v: &Fm) -> Value {
    match v {
        Fm::Null => Value::Null,
        Fm::Bool(b) => json!(b),
        Fm::Int(i) => json!(i),
        Fm::Str(s) => json!(s),
        Fm::List(l) => Value::Array(l.iter().map(fm_val_to_json).collect()),
    }
}

pub fn own_hash(fm: &FmMap, body: &str) -> String {
    let mut map: BTreeMap<&str, Value> = BTreeMap::new();
    for k in OWN_KEYS {
        if let Some(v) = fm.get(k) {
            if !matches!(v, Fm::Null) {
                map.insert(k, fm_val_to_json(v));
            }
        }
    }
    let own_json = serde_json::to_string(&map).unwrap_or_else(|_| "{}".into());
    let text = format!("{own_json}\n{}", split_sections(body).0);
    sha256_lf(text.as_bytes())
}

fn join_body(layer: i64, own: &str, kids: &[String], conns: &[String]) -> String {
    let mut out = format!("\n{own}\n");
    if let Some(sec) = child_section_for(layer) {
        out.push_str(&format!("\n## {sec}\n"));
        for x in kids {
            out.push_str(x);
            out.push('\n');
        }
    }
    out.push_str("\n## Connections\n");
    for x in conns {
        out.push_str(x);
        out.push('\n');
    }
    out
}

fn target_of(line: &str) -> String {
    static LINK: OnceLock<Regex> = OnceLock::new();
    re(&LINK, r"\[\[([^\]|#]+)")
        .captures(line)
        .map_or_else(|| line.to_string(), |c| norm(&c[1]))
}

pub fn read_lock(root: &Path) -> Value {
    let p = root.join(LOCK_FILE);
    std::fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

fn write_lock(root: &Path, lock: &Value) -> R<()> {
    let text = serde_json::to_string_pretty(lock).map_err(|e| be(e.to_string()))?;
    state::write_atomic(&root.join(LOCK_FILE), &format!("{text}\n")).map_err(|e| be(e.to_string()))
}

pub fn vault_engine(root: &Path) -> R<String> {
    static VER: OnceLock<Regex> = OnceLock::new();
    let p = root.join("_brain/scripts/brain_core.py");
    if let Ok(text) = std::fs::read_to_string(&p) {
        if let Some(c) = re(&VER, r#"(?m)^VERSION = "([^"]+)""#).captures(&text) {
            return Ok(c[1].to_string());
        }
    }
    if root.join("_brain/config.json").is_file() {
        return Ok("2.40.1".to_string());
    }
    Err(be(format!(
        "{} is not a vault (no _brain/scripts/brain_core.py or _brain/config.json)",
        root.display()
    )))
}

fn check_engine(root: &Path, packs: &[Pack]) -> R<()> {
    let have = vault_engine(root)?;
    for p in packs {
        if vkey(&have) < vkey(&p.engine) {
            return Err(be(format!(
                "{} needs engine {}; this vault runs {have}: upgrade the engine first",
                p.tag(),
                p.engine
            )));
        }
    }
    Ok(())
}

fn sealed_entries(entries: &[String], digests: &BTreeMap<String, String>) -> Vec<String> {
    entries
        .iter()
        .filter_map(|e| {
            let p = e.split_whitespace().next()?;
            let d = digests.get(p)?;
            Some(format!("{p} {d}"))
        })
        .collect()
}

fn expected_path(layer: i64, title: &str, parent_rel: Option<&str>) -> String {
    match layer {
        1 => format!("{title}/{title}.md"),
        2 => {
            let dir = parent_rel
                .and_then(|r| Path::new(r).parent())
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            if dir.is_empty() {
                format!("{title}.md")
            } else {
                format!("{dir}/{title}.md")
            }
        }
        _ => {
            let dir = parent_rel
                .and_then(|r| Path::new(r).parent())
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let stem = parent_rel
                .and_then(|r| Path::new(r).file_stem())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if dir.is_empty() {
                format!("{stem}/{title}.md")
            } else {
                format!("{dir}/{stem}/{title}.md")
            }
        }
    }
}

fn copy_file_lf(root: &Path, src: &Path, rel: &str) -> R<String> {
    let dest = root.join(rel);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| be(e.to_string()))?;
    }
    let data = std::fs::read(src).map_err(|e| be(e.to_string()))?;
    let mut clean = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'\r' && i + 1 < data.len() && data[i + 1] == b'\n' {
            clean.push(b'\n');
            i += 2;
        } else {
            clean.push(data[i]);
            i += 1;
        }
    }
    let digest = sha256_lf(&clean);
    std::fs::write(&dest, &clean).map_err(|e| be(e.to_string()))?;
    Ok(digest)
}

fn find_note_rel(root: &Path, title: &str) -> Option<(String, i64)> {
    let v = MVault::load(root).ok()?;
    let k = norm(title);
    v.net
        .iter()
        .find(|m| norm(&m.n.title) == k)
        .map(|m| (m.n.rel.clone(), m.layer().unwrap_or(1)))
}

fn add_to_section(body: &str, section: &str, line: &str) -> String {
    let header = format!("## {section}");
    if body.contains(&header) {
        let mut out = String::new();
        let mut inserted = false;
        for l in body.split('\n') {
            out.push_str(l);
            out.push('\n');
            if !inserted && l.trim() == header {
                out.push_str(line);
                out.push('\n');
                inserted = true;
            }
        }
        out.trim_end_matches('\n').to_string() + "\n"
    } else {
        format!("{}\n\n{header}\n{line}\n", body.trim_end())
    }
}

fn add_note_from_pack(
    root: &Path,
    pack: &Pack,
    src: &PackNote,
    digests: &BTreeMap<String, String>,
) -> R<(String, String)> {
    let (own, _, conns) = split_sections(&src.body);
    let (parent_title, parent_rel, parent_layer) = if norm(&src.up) == "map" {
        ("MAP".to_string(), None, 0)
    } else {
        let (rel, layer) = find_note_rel(root, &src.up).ok_or_else(|| {
            be(format!(
                "parent \"{}\" not found for \"{}\"",
                src.up, src.title
            ))
        })?;
        (src.up.clone(), Some(rel), layer)
    };
    let id = write::new_id();
    let d = today();
    let mut fm = FmMap::new();
    fm.insert("id".into(), Fm::Str(id.clone()));
    fm.insert("layer".into(), Fm::Int(src.layer));
    fm.insert("type".into(), Fm::Str(src.typ()));
    fm.insert("summary".into(), Fm::Str(src.summary()));
    fm.insert("up".into(), Fm::Str(format!("[[{parent_title}]]")));
    fm.insert("aliases".into(), fm_str_list(src.aliases()));
    fm.insert("status".into(), Fm::Str("seed".into()));
    fm.insert("source".into(), Fm::Str(format!("pack {}", pack.tag())));
    fm.insert("external".into(), Fm::List(vec![]));
    fm.insert("created".into(), Fm::Str(d.clone()));
    fm.insert("updated".into(), Fm::Str(d));
    fm.insert("reviewed".into(), Fm::Null);
    for k in OWN_KEYS {
        if let Some(v) = src.fm.get(k) {
            if !fm.contains_key(k) {
                fm.insert(k.into(), v.clone());
            }
        }
    }
    for k in ARTIFACT_KEYS {
        let entries = fm_list(&src.fm, k);
        if !entries.is_empty() {
            fm.insert(k.into(), fm_str_list(sealed_entries(&entries, digests)));
        }
    }
    fm.insert("pack".into(), Fm::Str(pack.tag()));

    let body = join_body(src.layer, &own, &[], &conns);
    let rel = expected_path(src.layer, &src.title, parent_rel.as_deref());
    let sha = own_hash(&fm, &body);
    save_node(root, &rel, &mut fm, &body, false).map_err(be)?;

    if let Some(p_rel) = parent_rel {
        if let Some(sec) = child_section_for(parent_layer) {
            let p_path = root.join(&p_rel);
            if let Ok(text) = std::fs::read_to_string(&p_path) {
                let (p_fm_t, p_body) = note::split_fm(&text.replace("\r\n", "\n"));
                let mut p_fm = note::parse_fm(p_fm_t.as_deref().unwrap_or("")).0;
                let new_body = add_to_section(
                    &p_body,
                    sec,
                    &format!("- [[{}]] — {}", src.title, src.summary()),
                );
                let _ = save_node(root, &p_rel, &mut p_fm, &new_body, false);
            }
        }
    }
    Ok((id, sha))
}

pub fn install(engine: &Path, root: &Path, names: &[String]) -> R<Vec<String>> {
    let packs_map = load_packs(engine);
    let wanted = with_required(names, &packs_map)?;
    check_engine(root, &wanted)?;
    let _ctx = Ctx::load(root)?;
    let mut lock = read_lock(root);
    let lock_obj = lock
        .as_object_mut()
        .ok_or_else(|| be("corrupt packs.json"))?;
    let mut out = Vec::new();
    let mut todo = Vec::new();
    for p in &wanted {
        if let Some(existing) = lock_obj.get(&p.name) {
            let ver = existing["version"].as_str().unwrap_or("?");
            out.push(format!(
                "{} {ver} is already installed (update brings it forward)",
                p.name
            ));
        } else {
            todo.push(p);
        }
    }
    if todo.is_empty() {
        return Ok(out);
    }

    let v = MVault::load(root)?;
    let existing_titles: BTreeSet<String> = v.net.iter().map(|m| norm(&m.n.title)).collect();
    let mut clashes = Vec::new();
    for p in &todo {
        for n in &p.nodes {
            if existing_titles.contains(&norm(&n.title)) {
                clashes.push(format!("a note named \"{}\"", n.title));
            }
        }
        for f in p.files.keys() {
            if root.join(f).exists() {
                clashes.push(format!("the file {f}"));
            }
        }
    }
    if !clashes.is_empty() {
        clashes.truncate(8);
        return Err(be(format!(
            "nothing installed, the vault already has {}",
            clashes.join(", ")
        )));
    }

    for p in todo {
        let mut digests = BTreeMap::new();
        for (rel, src) in &p.files {
            digests.insert(rel.clone(), copy_file_lf(root, src, rel)?);
        }
        let mut notes_rec = Map::new();
        for n in &p.nodes {
            let (id, sha) = add_note_from_pack(root, p, n, &digests)?;
            notes_rec.insert(n.title.clone(), json!({"id": id, "sha": sha}));
        }
        let files_rec: Map<String, Value> =
            digests.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
        lock_obj.insert(
            p.name.clone(),
            json!({
                "version": p.version,
                "files": files_rec,
                "notes": notes_rec,
            }),
        );
        out.push(format!(
            "installed {}: {} notes, {} files",
            p.tag(),
            p.nodes.len(),
            p.files.len()
        ));
    }
    write_lock(root, &lock)?;
    Ok(out)
}

pub fn status(engine: &Path, root: &Path) -> R<Vec<String>> {
    let v = MVault::load(root)?;
    let by_key = v.by_key();
    let packs_map = load_packs(engine);
    let lock = read_lock(root);
    let mut out = Vec::new();
    let Some(obj) = lock.as_object() else {
        return Ok(vec!["no packs installed".into()]);
    };
    for (name, rec) in obj {
        let ver = rec["version"].as_str().unwrap_or("?");
        let mut line = format!("{name} {ver}");
        match packs_map.get(name) {
            None => line.push_str(" · this engine no longer ships it"),
            Some(p) if vkey(&p.version) > vkey(ver) => {
                line.push_str(&format!(" · {} available", p.version))
            }
            _ => {}
        }
        out.push(line);
        if let Some(notes) = rec["notes"].as_object() {
            for (t, r) in notes {
                let id = r["id"].as_str().unwrap_or("");
                let sha = r["sha"].as_str().unwrap_or("");
                match by_key.get(id) {
                    None => out.push(format!("  note removed here: {t}")),
                    Some(m) => {
                        let raw = std::fs::read_to_string(root.join(&m.n.rel)).unwrap_or_default();
                        let (ft, body) = note::split_fm(&raw.replace("\r\n", "\n"));
                        let fm = note::parse_fm(ft.as_deref().unwrap_or("")).0;
                        if own_hash(&fm, &body) != sha {
                            out.push(format!("  note edited here: {}", m.n.title));
                        }
                    }
                }
            }
        }
        if let Some(files) = rec["files"].as_object() {
            for (f, sha_v) in files {
                let sha = sha_v.as_str().unwrap_or("");
                let p = root.join(f);
                if !p.is_file() {
                    out.push(format!("  file missing: {f}"));
                } else if artifact_digest(&p).ok().as_deref() != Some(sha) {
                    out.push(format!("  file changed here: {f}"));
                }
            }
        }
    }
    if out.is_empty() {
        out.push("no packs installed".into());
    }
    Ok(out)
}

fn to_inbox(root: &Path, pack: &Pack, label: &str, why: &str, text: &str, lang: &str) -> R<String> {
    let safe: String = label
        .chars()
        .map(|c| if FORBIDDEN.contains(c) { '-' } else { c })
        .collect();
    let stamp = chrono::Local::now().format("%Y-%m-%d %H%M");
    let rel = format!(
        "_inbox/{stamp} Pack {} {} - {safe}.md",
        pack.name, pack.version
    );
    static TICK: OnceLock<Regex> = OnceLock::new();
    let max_t = re(&TICK, r"`{3,}")
        .find_iter(text)
        .map(|m| m.as_str().len() + 1)
        .max()
        .unwrap_or(3)
        .max(3);
    let fence = "`".repeat(max_t);
    let body = format!(
        "---\ncaptured: {}\nsource: pack {}\n---\n\n{why}\n\n{fence}{lang}\n{}\n{fence}\n",
        today(),
        pack.tag(),
        text.trim_end()
    );
    let p = root.join(&rel);
    if let Some(par) = p.parent() {
        std::fs::create_dir_all(par).map_err(|e| be(e.to_string()))?;
    }
    state::write_atomic(&p, &body).map_err(|e| be(e.to_string()))?;
    Ok(rel)
}

pub fn update(engine: &Path, root: &Path, names: &[String], dry_run: bool) -> R<Vec<String>> {
    let packs_map = load_packs(engine);
    let mut lock = read_lock(root);
    let lock_obj = lock.as_object().cloned().unwrap_or_default();
    for n in names {
        if !lock_obj.contains_key(n) {
            return Err(be(format!("{n} is not installed here (install it first)")));
        }
    }
    let ask: Vec<String> = if names.is_empty() {
        lock_obj
            .keys()
            .filter(|n| packs_map.contains_key(*n))
            .cloned()
            .collect()
    } else {
        names
            .iter()
            .filter(|n| packs_map.contains_key(*n))
            .cloned()
            .collect()
    };
    let todo: Vec<Pack> = with_required(&ask, &packs_map)?
        .into_iter()
        .filter(|p| {
            lock_obj
                .get(&p.name)
                .is_some_and(|r| vkey(&p.version) > vkey(r["version"].as_str().unwrap_or("0")))
        })
        .collect();
    if todo.is_empty() {
        return Ok(vec!["every installed pack is current".into()]);
    }
    check_engine(root, &todo)?;
    let mut out = Vec::new();
    for p in &todo {
        let old_ver = lock_obj
            .get(&p.name)
            .and_then(|r| r["version"].as_str())
            .unwrap_or("?");
        out.push(format!("{} {old_ver} -> {}", p.name, p.version));
        if dry_run {
            continue;
        }
        let rec = lock
            .as_object_mut()
            .ok_or_else(|| be("corrupt packs.json"))?
            .entry(p.name.clone())
            .or_insert_with(|| json!({"version": p.version, "files": {}, "notes": {}}));
        let mut digests = BTreeMap::new();
        for (rel, src) in &p.files {
            let dest = root.join(rel);
            let want = artifact_digest(src).map_err(be)?;
            let old = rec["files"][rel].as_str().map(String::from);
            let have = artifact_digest(&dest).ok();
            digests.insert(rel.clone(), have.clone().unwrap_or_else(|| want.clone()));
            if have.as_deref() == Some(&want) {
                // current
            } else if Some(&want) == old.as_ref() && have.is_some() {
                // changed here, pack unchanged
            } else if have.is_none() || have == old {
                let d = copy_file_lf(root, src, rel)?;
                digests.insert(rel.clone(), d);
                out.push(format!(
                    "  file {}: {rel}",
                    if have.is_none() { "written" } else { "updated" }
                ));
            } else {
                let text = std::fs::read_to_string(src).unwrap_or_default();
                let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("");
                let name = Path::new(rel)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(rel);
                let where_in = to_inbox(
                    root,
                    p,
                    name,
                    &format!(
                        "`{rel}` was changed in this cortex, so it was kept. This is the version of {}.",
                        p.tag()
                    ),
                    &text,
                    ext,
                )?;
                out.push(format!(
                    "  file kept, changed here: {rel} (the new one: {where_in})"
                ));
            }
            if let Some(fobj) = rec["files"].as_object_mut() {
                fobj.insert(rel.clone(), json!(want));
            }
        }
        let v = MVault::load(root)?;
        let by_key = v.by_key();
        for n in &p.nodes {
            let old_rec = rec["notes"].get(&n.title).cloned();
            let Some(old_r) = old_rec else {
                let (id, sha) = add_note_from_pack(root, p, n, &digests)?;
                if let Some(nobj) = rec["notes"].as_object_mut() {
                    nobj.insert(n.title.clone(), json!({"id": id, "sha": sha}));
                }
                out.push(format!("  note added: {}", n.title));
                continue;
            };
            let id = old_r["id"].as_str().unwrap_or("");
            let r_sha = old_r["sha"].as_str().unwrap_or("");
            let Some(m) = by_key.get(id) else {
                out.push(format!("  note left out, removed here: {}", n.title));
                continue;
            };
            let raw = std::fs::read_to_string(root.join(&m.n.rel)).unwrap_or_default();
            let (ft, body) = note::split_fm(&raw.replace("\r\n", "\n"));
            let mut fm = note::parse_fm(ft.as_deref().unwrap_or("")).0;
            let want = own_hash(&n.fm, &n.body);
            let have = own_hash(&fm, &body);
            if want != r_sha && have != r_sha && have != want {
                let pack_text = std::fs::read_to_string(p.folder.join("nodes").join(&n.rel))
                    .unwrap_or_default();
                let where_in = to_inbox(
                    root,
                    p,
                    &m.n.title,
                    &format!(
                        "The note \"{}\" was edited in this cortex, so it was kept. This is the text of {}.",
                        m.n.title,
                        p.tag()
                    ),
                    &pack_text,
                    "markdown",
                )?;
                out.push(format!(
                    "  note kept, edited here: {} (the new text: {where_in})",
                    m.n.title
                ));
            } else if want != have && have == r_sha {
                let (own, _, conns) = split_sections(&n.body);
                let (_, kids, here) = split_sections(&body);
                let known: BTreeSet<String> = conns.iter().map(|x| target_of(x)).collect();
                let mut merged = conns;
                for x in here {
                    if !known.contains(&target_of(&x)) {
                        merged.push(x);
                    }
                }
                let new_body = join_body(n.layer, &own, &kids, &merged);
                for k in OWN_KEYS {
                    fm.shift_remove(k);
                    if let Some(val) = n.fm.get(k) {
                        fm.insert(k.into(), val.clone());
                    }
                }
                fm.insert("source".into(), Fm::Str(format!("pack {}", p.tag())));
                fm.insert("reviewed".into(), Fm::Null);
                fm.insert("pack".into(), Fm::Str(p.tag()));
                fm.insert("updated".into(), Fm::Str(today()));
                save_node(root, &m.n.rel, &mut fm, &new_body, false).map_err(be)?;
                out.push(format!("  note updated: {}", m.n.title));
            }
            if let Some(nobj) = rec["notes"].as_object_mut() {
                nobj.insert(n.title.clone(), json!({"id": id, "sha": want}));
            }
        }
        rec["version"] = json!(p.version);
    }
    if dry_run {
        out.push("dry run: nothing was changed".into());
    } else {
        write_lock(root, &lock)?;
    }
    Ok(out)
}

/// Runs a skill's Python test file when a Python interpreter exists on the host.
/// In Python-less runtime containers, returns a clear refusal explaining why.
pub fn run_test(root: &Path, rel: &str) -> Option<String> {
    let py = ["python3", "python"].into_iter().find(|cmd| {
        Command::new(cmd)
            .args(["-c", "import sys"])
            .output()
            .is_ok_and(|o| o.status.success())
    });
    let Some(py) = py else {
        return Some("cannot run artifact tests: no python3 interpreter in this runtime".into());
    };
    let out = Command::new(py)
        .args(["-I", "-B"])
        .arg(root.join(rel))
        .current_dir(root)
        .output();
    match out {
        Err(e) => Some(e.to_string()),
        Ok(o) if o.status.success() => None,
        Ok(o) => {
            let text = if o.stderr.is_empty() {
                String::from_utf8_lossy(&o.stdout)
            } else {
                String::from_utf8_lossy(&o.stderr)
            };
            let t = text.trim();
            let n = t.chars().count();
            Some(t.chars().skip(n.saturating_sub(1500)).collect())
        }
    }
}

pub fn seal(root: &Path, path: &str) -> R<Vec<String>> {
    let rel = path.replace('\\', "/");
    let v = MVault::load(root)?;
    let named: Vec<_> = v
        .net
        .iter()
        .filter(|m| {
            ARTIFACT_KEYS.iter().any(|k| {
                fm_list(&m.n.fm, k)
                    .iter()
                    .any(|e| e.split_whitespace().next() == Some(&rel))
            })
        })
        .collect();
    if named.is_empty() {
        return Err(be(format!("no note names {rel} in its artifacts")));
    }
    if !root.join(&rel).is_file() {
        return Err(be(format!("{rel} does not exist")));
    }
    let mut tests = BTreeSet::new();
    for m in &named {
        for e in fm_list(&m.n.fm, "artifact_tests") {
            if let Some(t) = e.split_whitespace().next() {
                tests.insert(t.to_string());
            }
        }
    }
    if tests.is_empty() {
        return Err(be(format!(
            "the note of {rel} names no tests (artifact_tests): nothing can prove the file"
        )));
    }
    for t in &tests {
        if !t.starts_with(&format!("{SKILL_FILES}/")) || t.split('/').any(|c| c == "..") {
            return Err(be(format!(
                "not sealed, a test lies outside {SKILL_FILES}: {t}"
            )));
        }
        if let Some(err) = run_test(root, t) {
            return Err(be(format!("not sealed, {t} fails:\n{err}")));
        }
    }
    let digest = artifact_digest(&root.join(&rel)).map_err(be)?;
    for m in &named {
        let mut fm = m.n.fm.clone();
        for k in ARTIFACT_KEYS {
            let l = fm_list(&fm, k);
            if !l.is_empty() {
                let updated: Vec<String> = l
                    .iter()
                    .map(|e| {
                        if e.split_whitespace().next() == Some(&rel) {
                            format!("{rel} {digest}")
                        } else {
                            e.to_string()
                        }
                    })
                    .collect();
                fm.insert(k.into(), fm_str_list(updated));
            }
        }
        fm.insert("updated".into(), Fm::Str(today()));
        let (_, body) = note::split_fm(
            &std::fs::read_to_string(root.join(&m.n.rel))
                .unwrap_or_default()
                .replace("\r\n", "\n"),
        );
        save_node(root, &m.n.rel, &mut fm, &body, false).map_err(be)?;
    }
    let plural = if tests.len() > 1 { "s" } else { "" };
    Ok(vec![format!(
        "sealed {rel} ({}) after {} test file{plural}",
        &digest[..12],
        tests.len()
    )])
}

/// Ensures `pyjson` stays linked cleanly for future callers.
#[allow(dead_code)]
fn _unused_pyjson() -> pyjson::J {
    pyjson::J::Null
}
