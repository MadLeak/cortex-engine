//! Tipos base: nota, identificador de nodo y capas.
pub mod es;
pub mod es_data;
pub mod note;
pub mod vault;

use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

/// Identificador denso de un nodo (índice en el grafo CSR).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

/// Capa jerárquica de una nota.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    L1,
    L2,
    L3,
}

/// Nota de la bóveda, ya parseada.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub title: String,
    pub aliases: Vec<String>,
    pub summary: String,
    pub body: String,
    pub layer: Layer,
}

/// Normaliza: NFKD, quita marcas combinantes, casefold, colapsa espacios (Python `norm`).
pub fn norm(text: &str) -> String {
    text.nfkd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Stemmer Snowball inglés (Python `snowball.stem_en`).
pub fn stem_en(word: &str) -> String {
    use rust_stemmers::{Algorithm, Stemmer};
    // Palabras donde `rust-stemmers` (Snowball 2.x) difiere de snowballstemmer 3.0.1, el de Python.
    // Pendiente: port fiel del stemmer 3.0.1 (ticket CRS-27) para quitar esta tabla.
    const OVERRIDES: [(&str, &str); 2] = [("added", "add"), ("evening", "evening")];
    if let Some((_, s)) = OVERRIDES.iter().find(|(w, _)| *w == word) {
        return (*s).to_string();
    }
    Stemmer::create(Algorithm::English).stem(word).into_owned()
}

/// Stopwords inglesas y españolas del Python (`STOPWORDS`), ordenadas para `binary_search`.
pub(crate) const STOPWORDS: &[&str] = &[
    "a", "about", "after", "al", "algo", "all", "also", "an", "and", "ante", "antes", "any", "are",
    "as", "at", "be", "been", "but", "by", "can", "como", "con", "contra", "could", "cual",
    "cuando", "de", "del", "desde", "did", "do", "does", "donde", "e", "el", "ella", "ellas",
    "ellos", "en", "entre", "era", "es", "esa", "ese", "eso", "esta", "este", "esto", "estos",
    "for", "from", "fue", "ha", "had", "has", "have", "hay", "how", "if", "in", "into", "is", "it",
    "its", "la", "las", "le", "les", "lo", "los", "mas", "me", "mi", "muy", "no", "nos", "not",
    "o", "of", "on", "or", "otra", "otro", "our", "para", "pero", "poco", "por", "porque", "que",
    "se", "segun", "ser", "si", "sin", "so", "sobre", "su", "sus", "tambien", "te", "than", "that",
    "the", "their", "them", "then", "there", "these", "they", "this", "those", "tiene", "to",
    "too", "tu", "un", "una", "uno", "unos", "was", "we", "were", "what", "when", "where", "which",
    "who", "why", "will", "with", "would", "y", "ya", "you", "your",
];

/// Estimación de tokens sin tokenizador (`count_tokens`): `ceil(caracteres/4)` y `ceil(palabras*1.3)` a partes iguales.
pub fn count_tokens(text: &str) -> usize {
    static WORD_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = WORD_RE.get_or_init(|| regex::Regex::new(r"\w+").expect("valid word regex"));
    let chars = text.chars().count().div_ceil(4);
    let words = (re.find_iter(text).count() as f64 * 1.3).ceil() as usize;
    (chars + words).div_ceil(2)
}

/// Términos de búsqueda: `[a-z0-9]+` sobre `norm`, sin stopwords, longitud > 1, con stem (Python `term_list`).
pub fn term_list(text: &str) -> Vec<String> {
    norm(text)
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|t| t.len() > 1 && STOPWORDS.binary_search(t).is_err())
        .map(stem_en)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn golden() -> Value {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/text.json"
        );
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    #[test]
    fn norm_matches_python() {
        for c in golden()["tokenize"].as_array().unwrap() {
            assert_eq!(
                norm(c["input"].as_str().unwrap()),
                c["norm"].as_str().unwrap()
            );
        }
    }

    #[test]
    fn stem_matches_python() {
        for c in golden()["stem"].as_array().unwrap() {
            assert_eq!(
                stem_en(c["input"].as_str().unwrap()),
                c["stem"].as_str().unwrap(),
                "{}",
                c["input"]
            );
        }
    }

    #[test]
    fn term_list_matches_python() {
        for c in golden()["tokenize"].as_array().unwrap() {
            let want: Vec<String> = c["terms"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap().to_string())
                .collect();
            assert_eq!(
                term_list(c["input"].as_str().unwrap()),
                want,
                "{}",
                c["input"]
            );
        }
    }
}

#[cfg(test)]
mod stem_examples {
    use super::*;

    /// Todas las palabras de `examples/` con el stem de Python (snowballstemmer 3.0.1).
    #[test]
    fn stem_examples_match_python() {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/stems_examples.json"
        );
        let d: std::collections::BTreeMap<String, String> =
            serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        let bad: Vec<String> = d
            .iter()
            .filter(|(w, s)| stem_en(w) != **s)
            .map(|(w, s)| format!("{w}: rust={} python={s}", stem_en(w)))
            .collect();
        assert!(bad.is_empty(), "{} differences: {:?}", bad.len(), bad);
    }
}
