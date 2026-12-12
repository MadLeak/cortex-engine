//! Parser de notas: front matter y cuerpo (puerto de `split_fm`, `parse_fm` y `parse_body` de brain_core.py).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

/// Valor del front matter (subconjunto de YAML que usa Cortex).
#[derive(Debug, Clone, PartialEq)]
pub enum Fm {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    List(Vec<Fm>),
}

/// Claves del front matter.
pub type FmMap = BTreeMap<String, Fm>;

/// Sinapsis tipada de la sección Connections (`- tipo:: [[Destino]] — razón`).
#[derive(Debug, Clone, PartialEq)]
pub struct Synapse {
    pub kind: String,
    pub target: String,
    pub reason: String,
    /// Línea del cuerpo, desde 1.
    pub line: usize,
}

/// Resultado de leer el cuerpo de una nota.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Body {
    pub synapses: Vec<Synapse>,
    /// Líneas (desde 1) de viñetas de Connections con `[[` que no son sinapsis válidas.
    pub malformed: Vec<usize>,
    /// Destinos de todos los enlaces `[[...]]` (sin alias, sección ni `.md`), sin repetir.
    pub links: BTreeSet<String>,
    /// Palabras (`\w+`) del texto propio de la nota.
    pub words: usize,
}

/// Separa el front matter del cuerpo: `(Some(raw), cuerpo)` o `(None, texto)` si no hay.
pub fn split_fm(text: &str) -> (Option<String>, String) {
    static FM_RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = FM_RE.get_or_init(|| {
        regex::Regex::new(r"(?s)\A---\r?\n(.*?)\r?\n---[ \t]*(?:\r?\n|\z)")
            .expect("valid front matter regex")
    });
    match re.captures(text) {
        Some(caps) => (
            Some(caps[1].to_owned()),
            text[caps.get(0).expect("full match").end()..].to_owned(),
        ),
        None => (None, text.to_owned()),
    }
}

/// Lee el front matter crudo: devuelve las claves y los mensajes de error por línea inválida.
pub fn parse_fm(raw: &str) -> (FmMap, Vec<String>) {
    static ITEM_RE: OnceLock<regex::Regex> = OnceLock::new();
    static KEY_RE: OnceLock<regex::Regex> = OnceLock::new();
    let item_re =
        ITEM_RE.get_or_init(|| regex::Regex::new(r"^\s*-(?:\s+(.*))?$").expect("valid item regex"));
    let key_re = KEY_RE.get_or_init(|| {
        regex::Regex::new(r"^([A-Za-z_][\w-]*)\s*:(.*)$").expect("valid key regex")
    });
    let mut data: FmMap = FmMap::new();
    let mut errors: Vec<String> = Vec::new();
    let mut key: Option<String> = None;
    for (n, line) in fm_lines(raw).into_iter().enumerate() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if let Some(caps) = item_re.captures(line) {
            if let Some(k) = key.as_deref() {
                let value = caps.get(1).and_then(|m| scalar(m.as_str()));
                if !matches!(data.get(k), Some(Fm::List(_))) {
                    data.insert(k.to_owned(), Fm::List(Vec::new()));
                }
                if let (Some(Fm::List(items)), Some(val)) = (data.get_mut(k), value) {
                    items.push(val);
                }
                continue;
            }
        }
        match key_re.captures(line) {
            Some(caps) => {
                let name = caps[1].to_owned();
                let value = caps[2].trim();
                let parsed = if value.starts_with('[') && value.ends_with(']') {
                    Fm::List(inline_list(value))
                } else {
                    scalar(value).unwrap_or(Fm::Null)
                };
                data.insert(name.clone(), parsed);
                key = Some(name);
            }
            None => errors.push(format!("frontmatter line {} is invalid", n + 1)),
        }
    }
    (data, errors)
}

/// Divide el crudo en líneas como `str.splitlines()` de Python.
fn fm_lines(raw: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (idx, ch) in raw.char_indices() {
        let brk = matches!(
            ch,
            '\n' | '\r'
                | '\u{0B}'
                | '\u{0C}'
                | '\u{1C}'
                | '\u{1D}'
                | '\u{1E}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if !brk {
            continue;
        }
        let mut end = idx + ch.len_utf8();
        if ch == '\r' && raw[end..].starts_with('\n') {
            end += 1;
        }
        lines.push(&raw[start..idx]);
        start = end;
    }
    if start < raw.len() {
        lines.push(&raw[start..]);
    }
    lines
}

/// Escalar del front matter (puerto de `_scalar`): `None` representa un valor nulo.
fn scalar(v: &str) -> Option<Fm> {
    static INT_RE: OnceLock<regex::Regex> = OnceLock::new();
    let int_re = INT_RE.get_or_init(|| regex::Regex::new(r"-?\d+").expect("valid integer regex"));
    let v = v.trim();
    if v.is_empty() {
        return None;
    }
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        return Some(Fm::Str(unescape_dq(&v[1..v.len() - 1])));
    }
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        return Some(Fm::Str(v[1..v.len() - 1].replace("''", "'")));
    }
    let v = match v.find(" #") {
        Some(pos) => v[..pos].trim_end(),
        None => v,
    };
    if int_re.is_match(v) {
        // Python da enteros arbitrarios; Fm::Int es i64, lo que desborda queda como texto.
        if let Ok(i) = v.parse::<i64>() {
            return Some(Fm::Int(i));
        }
    }
    match v {
        "true" => Some(Fm::Bool(true)),
        "false" => Some(Fm::Bool(false)),
        "null" | "~" => None,
        _ => Some(Fm::Str(v.to_owned())),
    }
}

/// Desescapa `\"` y `\\` dentro de comillas dobles (el `re.sub` de `_scalar`).
fn unescape_dq(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(n @ ('"' | '\\')) => out.push(n),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Lista en línea `[a, "b, c"]` (puerto de `_inline_list`): respeta comillas y descarta nulos.
fn inline_list(v: &str) -> Vec<Fm> {
    let s = v.trim();
    let inner = s.get(1..s.len().saturating_sub(1)).unwrap_or("");
    let mut items: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for c in inner.chars() {
        match quote {
            Some(q) => {
                current.push(c);
                if c == q {
                    quote = None;
                }
            }
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                current.push(c);
            }
            None if c == ',' => items.push(std::mem::take(&mut current)),
            None => current.push(c),
        }
    }
    if !current.trim().is_empty() {
        items.push(current);
    }
    let mut result = Vec::new();
    for item in &items {
        if let Some(fm) = scalar(item) {
            result.push(fm);
        }
    }
    result
}

/// Lee el cuerpo: sinapsis, enlaces, líneas mal formadas y número de palabras.
pub fn parse_body(body: &str) -> Body {
    let _ = body;
    todo!("ticket Hermes H7: parse_body, fixtures/golden/notes.json clave parse_body")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn golden() -> Value {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/notes.json"
        );
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    fn fm_json(v: &Fm) -> Value {
        match v {
            Fm::Null => Value::Null,
            Fm::Bool(b) => json!(b),
            Fm::Int(i) => json!(i),
            Fm::Str(s) => json!(s),
            Fm::List(l) => Value::Array(l.iter().map(fm_json).collect()),
        }
    }

    #[test]
    fn split_fm_matches_python() {
        for c in golden()["split_fm"].as_array().unwrap() {
            let (raw, body) = split_fm(c["input"].as_str().unwrap());
            assert_eq!(raw.as_deref(), c["raw"].as_str(), "{}", c["input"]);
            assert_eq!(body, c["body"].as_str().unwrap(), "{}", c["input"]);
        }
    }

    #[test]
    fn parse_fm_matches_python() {
        for c in golden()["parse_fm"].as_array().unwrap() {
            let (data, errors) = parse_fm(c["input"].as_str().unwrap());
            let got: serde_json::Map<String, Value> =
                data.iter().map(|(k, v)| (k.clone(), fm_json(v))).collect();
            assert_eq!(Value::Object(got), c["data"], "{}", c["input"]);
            assert_eq!(json!(errors), c["errors"], "{}", c["input"]);
        }
    }

    #[test]
    fn parse_body_matches_python() {
        for c in golden()["parse_body"].as_array().unwrap() {
            let b = parse_body(c["input"].as_str().unwrap());
            let syn: Vec<Value> = b
                .synapses
                .iter()
                .map(|s| json!({"type": s.kind, "target": s.target, "reason": s.reason, "line": s.line}))
                .collect();
            assert_eq!(json!(syn), c["synapses"], "{}", c["input"]);
            assert_eq!(json!(b.malformed), c["malformed"], "{}", c["input"]);
            assert_eq!(json!(b.links), c["links"], "{}", c["input"]);
            assert_eq!(json!(b.words), c["words"], "{}", c["input"]);
        }
    }
}
