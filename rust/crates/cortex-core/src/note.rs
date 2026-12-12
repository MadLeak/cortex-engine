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
    let _ = raw;
    todo!("ticket Hermes H6: parse_fm, fixtures/golden/notes.json clave parse_fm")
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
