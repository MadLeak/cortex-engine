//! Índice BM25 por campos y contrato de recall.
use cortex_core::NodeId;

/// Resultado de una búsqueda.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub node: NodeId,
    pub score: f64,
}

/// Contrato de búsqueda léxica.
pub trait Index {
    fn search(&self, query: &str, limit: usize) -> Vec<Hit>;
}

/// Pesos de campo del Python actual: título 6, alias 4, resumen 3, cuerpo 0.25.
pub const FIELD_WEIGHTS: [f64; 4] = [6.0, 4.0, 3.0, 0.25];
pub const K1: f64 = 2.0;
pub const B: f64 = 1.0;

/// Contrato de recall completo (BM25 × peso de uso, ACT-R, Hebb).
pub trait Recall {
    fn recall(&self, query: &str, limit: usize) -> Vec<Hit>;
}

/// Puntuación BM25 de un término (Python: idf * tf*(K1+1)/(tf+norm_len), con
/// idf = ln(1 + (n - df + 0.5)/(df + 0.5)) y norm_len = K1*(1 - B + B*len/avg)).
pub fn bm25_term(tf: f64, df: f64, n_docs: f64, len: f64, avg_len: f64) -> f64 {
    let idf = (1.0 + (n_docs - df + 0.5) / (df + 0.5)).ln();
    let norm_len = K1 * (1.0 - B + B * len / avg_len);
    idf * (tf * (K1 + 1.0)) / (tf + norm_len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn bm25_matches_python() {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/text.json"
        );
        let g: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        for c in g["bm25_term"].as_array().unwrap() {
            let f = |k: &str| c[k].as_f64().unwrap();
            let got = bm25_term(f("tf"), f("df"), f("n"), f("len"), f("avg"));
            assert!((got - f("score")).abs() < 1e-9, "{c}");
        }
    }
}
pub mod activity;
pub mod bm25;
pub mod build;
pub mod consolidate;
pub mod curate;
pub mod glossary;
pub mod hot;
pub mod maint;
pub mod memory;
pub mod migrate;
pub mod new_vault;
pub mod packs;
pub mod read;
pub mod recall;
pub mod score;
pub mod skills;
pub mod snapshot;
pub mod state;
pub mod traverse;
pub mod typo;
pub mod usage;
pub mod write;
