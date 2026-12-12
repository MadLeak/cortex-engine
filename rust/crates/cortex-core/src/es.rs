//! Español: raíz Snowball, detección de texto español y términos `es:` (puerto de `es_stem`, `looks_spanish`
//! y `es_terms` de brain_core.py).
use crate::es_data::{SPANISH_STOP, SPANISH_WORDS};
use crate::{norm, STOPWORDS};

/// Raíz Snowball española (Python `snowball.stem_es`).
pub fn es_stem(word: &str) -> String {
    use rust_stemmers::{Algorithm, Stemmer};
    // El `snowball.py` de Python trata `acion`/`ucion` (texto ya sin acentos) como `ación`/`ución`.
    let word = match word {
        w if w.ends_with("acion") => format!("{}ación", &w[..w.len() - 5]),
        w if w.ends_with("ucion") => format!("{}ución", &w[..w.len() - 5]),
        w => w.to_string(),
    };
    Stemmer::create(Algorithm::Spanish).stem(&word).into_owned()
}

/// Por qué un texto parece español (`contains ñ`, `Spanish words: a, b`), o `None`.
/// Python `looks_spanish(text, ignore)`: el texto de `ignore` (los alias de la nota) se salta; las palabras con
/// mayúscula cuentan como nombres propios.
pub fn looks_spanish(text: &str, ignore: &[String]) -> Option<String> {
    let _ = (text, ignore, SPANISH_WORDS, norm);
    todo!("ticket Hermes H10: looks_spanish, fixtures/golden/es.json clave looks_spanish")
}

/// Texto español como raíces con prefijo `es:` (el campo `questions_es`).
pub fn es_terms(text: &str) -> Vec<String> {
    norm(text)
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|w| {
            w.len() > 1
                && SPANISH_STOP.binary_search(w).is_err()
                && STOPWORDS.binary_search(w).is_err()
        })
        .map(|w| format!("es:{}", es_stem(w)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn golden() -> Value {
        let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/golden/es.json");
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    #[test]
    fn es_stem_matches_python() {
        let g = golden();
        let bad: Vec<String> = g["es_stem"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(w, s)| es_stem(w) != s.as_str().unwrap())
            .map(|(w, s)| format!("{w}: {} vs {}", es_stem(w), s))
            .collect();
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn looks_spanish_matches_python() {
        for c in golden()["looks_spanish"].as_array().unwrap() {
            let ignore: Vec<String> = c["ignore"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap().to_string())
                .collect();
            let want = c["why"].as_str().map(String::from);
            assert_eq!(
                looks_spanish(c["text"].as_str().unwrap(), &ignore),
                want,
                "{c}"
            );
        }
    }

    #[test]
    fn es_terms_match_python() {
        for c in golden()["es_terms"].as_array().unwrap() {
            let want: Vec<String> = c["terms"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap().to_string())
                .collect();
            assert_eq!(es_terms(c["text"].as_str().unwrap()), want, "{c}");
        }
    }
}
