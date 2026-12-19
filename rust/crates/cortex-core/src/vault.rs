//! Carga de una bóveda Markdown: recorre carpetas, lee cada nota y la indexa por título normalizado
//! (puerto de `Vault._scan` y `Vault._load` de brain_core.py, solo lectura y sin cachés).
use crate::norm;
use crate::note::{link_target, parse_body, parse_fm, split_fm, Body, Fm, FmMap};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

const IGNORED: [&str; 6] = [
    ".git",
    ".obsidian",
    ".trash",
    ".claude",
    ".githooks",
    "node_modules",
];
const SYSTEM_FOLDERS: [&str; 7] = [
    "_brain",
    "_inbox",
    "_sources",
    "_log",
    "_archive",
    "_templates",
    "_attachments",
];

/// Nota ya leída de la bóveda.
#[derive(Debug, Clone)]
pub struct VaultNote {
    /// Ruta relativa con `/`, por ejemplo `Pests/Slugs.md`.
    pub rel: String,
    pub title: String,
    pub fm: FmMap,
    /// Cuerpo tal cual, sin el front matter.
    pub text: String,
    pub body: Body,
    /// Estimación de tokens del archivo entero (`count_tokens` del texto con front matter).
    pub tokens: usize,
}

impl VaultNote {
    /// Clave de la nota: título normalizado.
    pub fn key(&self) -> String {
        norm(&self.title)
    }

    pub fn layer(&self) -> Option<i64> {
        match self.fm.get("layer") {
            Some(Fm::Int(i)) => Some(*i),
            _ => None,
        }
    }

    pub fn kind(&self) -> Option<String> {
        self.fm_text("type")
    }

    pub fn summary(&self) -> String {
        self.fm_text("summary").unwrap_or_default()
    }

    /// Estado, `seed` por omisión.
    pub fn status(&self) -> String {
        self.fm_text("status").unwrap_or_else(|| "seed".to_string())
    }

    /// Título del padre (`up`), sacado de un enlace `[[...]]` o del texto tal cual.
    pub fn up(&self) -> Option<String> {
        let raw = self.fm_text("up")?;
        let raw = raw.trim();
        if let (Some(start), Some(end)) = (raw.find("[["), raw.find("]]")) {
            if end > start {
                let inner = raw[start + 2..end]
                    .split(['|', '#', '^'])
                    .next()
                    .unwrap_or("");
                return link_target(inner);
            }
        }
        (!raw.is_empty()).then(|| raw.to_string())
    }

    pub fn aliases(&self) -> Vec<String> {
        match self.fm.get("aliases") {
            Some(Fm::List(l)) => l.iter().filter_map(fm_string).collect(),
            Some(other) => fm_string(other).into_iter().collect(),
            None => Vec::new(),
        }
    }

    fn fm_text(&self, key: &str) -> Option<String> {
        self.fm.get(key).and_then(fm_string)
    }
}

fn fm_string(v: &Fm) -> Option<String> {
    match v {
        Fm::Str(s) if !s.is_empty() => Some(s.clone()),
        Fm::Int(i) => Some(i.to_string()),
        Fm::Bool(b) => Some(if *b { "True" } else { "False" }.to_string()),
        _ => None,
    }
}

/// Bóveda cargada: notas por clave (título normalizado); ante títulos repetidos gana la primera por ruta.
#[derive(Debug, Default)]
pub struct Vault {
    pub notes: BTreeMap<String, VaultNote>,
}

/// Recorre la bóveda y devuelve `(ruta, tamaño, mtime en ns)` de cada `.md`, ordenado por ruta.
fn walk(root: &Path, with_meta: bool) -> Vec<(String, u64, i64)> {
    let mut found = Vec::new();
    let mut stack = vec![String::new()];
    while let Some(folder) = stack.pop() {
        let dir = if folder.is_empty() {
            root.to_path_buf()
        } else {
            root.join(&folder)
        };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if folder.is_empty() {
                name.clone()
            } else {
                format!("{folder}/{name}")
            };
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                if !name.starts_with('.') && !IGNORED.contains(&name.as_str()) {
                    stack.push(rel);
                }
            } else if name.ends_with(".md") {
                let (size, mtime) = if with_meta {
                    e.metadata().map_or((0, 0), |m| {
                        let ns = m
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map_or(0, |d| d.as_nanos() as i64);
                        (m.len(), ns)
                    })
                } else {
                    (0, 0)
                };
                found.push((rel, size, mtime));
            }
        }
    }
    found.sort();
    found
}

/// Lista las rutas `.md` de la bóveda (relativas, con `/`), ordenadas como Python.
pub fn scan(root: &Path) -> io::Result<Vec<String>> {
    Ok(walk(root, false).into_iter().map(|f| f.0).collect())
}

/// Si la ruta relativa `rel` es una nota que `load` lee (ni en carpeta de sistema ni en la raíz).
pub fn is_note_path(rel: &str) -> bool {
    let top = rel.split_once('/').map_or("", |(t, _)| t);
    !top.is_empty() && !SYSTEM_FOLDERS.contains(&top)
}

/// `(ruta, tamaño, mtime en ns)` de cada nota que `load` lee, ordenado por ruta (huella para cachés).
pub fn scan_stat(root: &Path) -> Vec<(String, u64, i64)> {
    let mut v = walk(root, true);
    v.retain(|f| is_note_path(&f.0));
    v
}

/// `read_note_text`: el texto de una nota (saltos en LF) y si sus bytes eran UTF-8 válido. Quita el BOM (el Bloc de
/// notas y PowerShell lo escriben) y reemplaza los bytes que no son UTF-8: una nota mal guardada sale como error de
/// lint en vez de parar la bóveda.
pub fn read_note_text(path: &Path) -> io::Result<(String, bool)> {
    let bytes = std::fs::read(path)?;
    let body = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let text = String::from_utf8_lossy(body);
    let valid = matches!(text, std::borrow::Cow::Borrowed(_));
    Ok((text.replace("\r\n", "\n").replace('\r', "\n"), valid))
}

/// Lee y parsea una nota por su ruta relativa (lo que `load` hace con cada archivo).
pub fn read_note(root: &Path, rel: &str) -> io::Result<VaultNote> {
    let (text, _) = read_note_text(&root.join(rel))?;
    let tokens = crate::count_tokens(&text);
    let (raw, body) = split_fm(&text);
    let fm = raw.map(|r| parse_fm(&r).0).unwrap_or_default();
    let title = rel
        .rsplit('/')
        .next()
        .unwrap_or(rel)
        .trim_end_matches(".md")
        .to_string();
    Ok(VaultNote {
        rel: rel.to_string(),
        title,
        fm,
        body: parse_body(&body),
        text: body,
        tokens,
    })
}

/// Carga la bóveda de `root`; no escribe nada en disco.
pub fn load(root: &Path) -> io::Result<Vault> {
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("vault does not exist: {}", root.display()),
        ));
    }
    let mut vault = Vault::default();
    for rel in scan(root)? {
        if !is_note_path(&rel) {
            continue; // los archivos de la raíz (MAP.md, AGENTS.md...) nunca son nodos
        }
        let note = read_note(root, &rel)?;
        vault.notes.entry(note.key()).or_insert(note);
    }
    Ok(vault)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn load_matches_python() {
        let g: Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/golden/vault.json"
            ))
            .unwrap(),
        )
        .unwrap();
        for (name, want) in g.as_object().unwrap() {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../examples")
                .join(name);
            let v = load(&root).unwrap();
            assert_eq!(
                v.notes.len() as u64,
                want["count"].as_u64().unwrap(),
                "{name}: count"
            );
            for w in want["notes"].as_array().unwrap() {
                let n = &v.notes[w["k"].as_str().unwrap()];
                assert_eq!(json!(n.rel), w["rel"], "{name}");
                assert_eq!(json!(n.title), w["title"], "{name}");
                assert_eq!(json!(n.layer()), w["layer"], "{name} {}", n.title);
                assert_eq!(json!(n.kind()), w["type"], "{name} {}", n.title);
                assert_eq!(json!(n.summary()), w["summary"], "{name} {}", n.title);
                assert_eq!(json!(n.status()), w["status"], "{name} {}", n.title);
                assert_eq!(json!(n.up()), w["up"], "{name} {}", n.title);
                assert_eq!(json!(n.aliases()), w["aliases"], "{name} {}", n.title);
                assert_eq!(json!(n.body.words), w["words"], "{name} {}", n.title);
                assert_eq!(json!(n.body.links), w["links"], "{name} {}", n.title);
                assert_eq!(
                    json!(n.body.malformed),
                    w["malformed"],
                    "{name} {}",
                    n.title
                );
                let syn: Vec<Value> = n
                    .body
                    .synapses
                    .iter()
                    .map(|s| json!([s.kind, s.target, s.reason, s.line]))
                    .collect();
                assert_eq!(json!(syn), w["synapses"], "{name} {}", n.title);
            }
        }
    }
}
