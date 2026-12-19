//! Trigramas y corrección de erratas por similitud de Jaccard (puerto de `trigrams` y `correct_typos`).
use std::collections::{BTreeMap, BTreeSet};

/// Umbral de Jaccard mínimo para aceptar una corrección (`TYPO_MIN` de Python).
pub const TYPO_MIN: f64 = 0.5;

/// Vista del índice que necesita la corrección de erratas.
#[derive(Debug, Default, Clone)]
pub struct TermIndex {
    /// Documentos que contienen cada término (frecuencia documental).
    pub df: BTreeMap<String, usize>,
    /// Trigrama → términos del índice que lo contienen (solo términos de 4 o más caracteres).
    pub tri: BTreeMap<String, Vec<String>>,
}

/// Trigramas de `^término$`: ventanas de 3 caracteres (no bytes). Una palabra corta da pocos o ninguno.
pub fn trigrams(term: &str) -> BTreeSet<String> {
    let t: Vec<char> = format!("^{term}$").chars().collect();
    (0..t.len().saturating_sub(2))
        .map(|i| t[i..i + 3].iter().collect::<String>())
        .collect()
}

/// Cada término que el índice no conoce (y mide 4 o más caracteres) se sustituye por el término del índice
/// con mayor Jaccard de trigramas, si llega a `TYPO_MIN`; los demás se devuelven tal cual.
/// Empate de Jaccard: gana mayor `df`; si sigue el empate, el menor alfabéticamente.
pub fn correct_typos(ix: &TermIndex, terms: &BTreeSet<String>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for t in terms {
        if ix.df.contains_key(t) || t.chars().count() < 4 {
            out.insert(t.clone());
            continue;
        }
        let mine = trigrams(t);
        let mut votes: BTreeMap<String, usize> = BTreeMap::new();
        for g in &mine {
            if let Some(cands) = ix.tri.get(g) {
                for cand in cands {
                    *votes.entry(cand.clone()).or_insert(0) += 1;
                }
            }
        }
        let df_of = |term: &str| ix.df.get(term).copied().unwrap_or(0);
        let mut best: Option<&str> = None;
        let mut best_j = 0.0f64;
        // El BTreeMap recorre en orden alfabético: si `j` y `df` empatan, se conserva el menor.
        for (cand, shared) in &votes {
            let shared = *shared as f64;
            // `len(cand)` de Python es la longitud en caracteres del candidato, no sus trigramas.
            let j = shared / (mine.len() as f64 + cand.chars().count() as f64 - shared);
            if j > best_j || (j == best_j && best.is_some_and(|b| df_of(cand) > df_of(b))) {
                best = Some(cand.as_str());
                best_j = j;
            }
        }
        match best {
            Some(b) if best_j >= TYPO_MIN => {
                out.insert(b.to_string());
            }
            _ => {
                out.insert(t.clone());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn golden() -> Value {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/typo.json"
        );
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    fn strings(v: &Value) -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn trigrams_match_python() {
        for c in golden()["trigrams"].as_array().unwrap() {
            let got: Vec<String> = trigrams(c["input"].as_str().unwrap()).into_iter().collect();
            assert_eq!(got, strings(&c["trigrams"]), "{}", c["input"]);
        }
    }

    #[test]
    fn correct_typos_match_python() {
        let g = golden();
        let ix = TermIndex {
            df: g["df"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.as_u64().unwrap() as usize))
                .collect(),
            tri: g["tri"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), strings(v)))
                .collect(),
        };
        for c in g["correct_typos"].as_array().unwrap() {
            let terms: BTreeSet<String> = strings(&c["terms"]).into_iter().collect();
            let got: Vec<String> = correct_typos(&ix, &terms).into_iter().collect();
            assert_eq!(got, strings(&c["out"]), "{}", c["terms"]);
        }
    }
}
