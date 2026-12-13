//! Índice BM25 por campos (puerto de `bm25_index` de brain_core.py, sin cachés ni preguntas generadas).
use cortex_core::note::{own_text, Fm};
use cortex_core::term_list;
use cortex_core::vault::{Vault, VaultNote};
use std::collections::BTreeMap;

/// Peso de cada campo: título 6, alias 4, resumen 3, tags 0.5, cuerpo 0.25, keywords 0.25
/// (`questions` y `questions_es` llegan cuando se porte `questions.jsonl`).
pub const FIELD_BOOSTS: [(&str, f64); 8] = [
    ("title", 6.0),
    ("aliases", 4.0),
    ("summary", 3.0),
    ("tags", 0.5),
    ("body", 0.25),
    ("questions", 0.5),
    ("questions_es", 1.0),
    ("keywords", 0.25),
];

/// Preguntas generadas por nota (`_brain/questions.jsonl`): clave de peso → (inglés, español).
pub type Questions = BTreeMap<String, (Vec<String>, Vec<String>)>;

/// Lee `_brain/questions.jsonl` de la bóveda; líneas rotas o sin `key` se saltan, como en Python.
pub fn load_questions(root: &std::path::Path) -> Questions {
    let mut out = Questions::new();
    let Ok(text) = std::fs::read_to_string(root.join("_brain").join("questions.jsonl")) else {
        return out;
    };
    for line in text.lines() {
        let Ok(serde_json::Value::Object(d)) = serde_json::from_str::<serde_json::Value>(line)
        else {
            continue;
        };
        let Some(key) = d
            .get("key")
            .and_then(|k| k.as_str())
            .filter(|k| !k.is_empty())
        else {
            continue;
        };
        let list = |f: &str| -> Vec<String> {
            d.get(f)
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        out.insert(key.to_string(), (list("en"), list("es")));
    }
    out
}

/// Frecuencias ponderadas por término y longitud ponderada de cada documento.
#[derive(Debug, Clone, PartialEq)]
pub struct DocStats {
    pub tf: BTreeMap<String, f64>,
    pub len: f64,
}

/// Índice de una bóveda: documentos por clave, frecuencia documental, longitud media.
#[derive(Debug, Clone, Default)]
pub struct Bm25Index {
    pub docs: BTreeMap<String, DocStats>,
    pub df: BTreeMap<String, usize>,
    pub avg: f64,
    pub n: usize,
}

fn join_list(v: Option<&Fm>) -> String {
    match v {
        Some(Fm::List(l)) => l.iter().map(fm_to_string).collect::<Vec<_>>().join(" "),
        Some(other) => fm_to_string(other),
        None => String::new(),
    }
}

fn fm_to_string(v: &Fm) -> String {
    match v {
        Fm::Str(s) => s.clone(),
        Fm::Int(i) => i.to_string(),
        Fm::Bool(b) => if *b { "True" } else { "False" }.to_string(),
        Fm::Null | Fm::List(_) => String::new(),
    }
}

fn field_text(n: &VaultNote, field: &str, body_own: &str) -> String {
    match field {
        "title" => n.title.clone(),
        "aliases" => n.aliases().join(" "),
        "summary" => format!(
            "{} {}",
            n.summary(),
            n.fm.get("summary_long")
                .map(fm_to_string)
                .unwrap_or_default()
        ),
        "tags" => join_list(n.fm.get("tags")),
        "keywords" => join_list(n.fm.get("verify_keywords")),
        _ => body_own.to_string(),
    }
}

/// Construye el índice de una bóveda ya cargada.
pub fn build(vault: &Vault, bodies: &BTreeMap<String, String>, qs: &Questions) -> Bm25Index {
    let mut docs = BTreeMap::new();
    for (k, n) in &vault.notes {
        let body = bodies.get(k).map(String::as_str).unwrap_or("");
        let mut tf: BTreeMap<String, f64> = BTreeMap::new();
        let mut len = 0.0;
        let gen = qs.get(&crate::score::weight_key(n));
        for (field, boost) in FIELD_BOOSTS {
            let terms = match field {
                "questions" => term_list(&gen.map(|g| g.0.join(" ")).unwrap_or_default()),
                "questions_es" => {
                    cortex_core::es::es_terms(&gen.map(|g| g.1.join(" ")).unwrap_or_default())
                }
                _ => term_list(&field_text(n, field, body)),
            };
            len += boost * terms.len() as f64;
            for t in terms {
                *tf.entry(t).or_insert(0.0) += boost;
            }
        }
        docs.insert(k.clone(), DocStats { tf, len });
    }
    let mut df: BTreeMap<String, usize> = BTreeMap::new();
    for d in docs.values() {
        for t in d.tf.keys() {
            *df.entry(t.clone()).or_insert(0) += 1;
        }
    }
    let n = docs.len();
    let avg = docs.values().map(|d| d.len).sum::<f64>() / n.max(1) as f64;
    Bm25Index {
        docs,
        df,
        avg: if avg == 0.0 { 1.0 } else { avg },
        n,
    }
}

/// Texto propio de cada nota (cuerpo sin secciones de enlaces), listo para `build`.
pub fn own_bodies(vault: &Vault) -> BTreeMap<String, String> {
    vault
        .notes
        .iter()
        .map(|(k, n)| (k.clone(), own_text(&n.text)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::path::Path;

    #[test]
    fn index_matches_python() {
        let g: Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/golden/bm25_index.json"
            ))
            .unwrap(),
        )
        .unwrap();
        for (name, want) in g.as_object().unwrap() {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../examples")
                .join(name);
            let v = cortex_core::vault::load(&root).unwrap();
            let bodies = own_bodies(&v);
            for (k, t) in want["own_text"].as_object().unwrap() {
                assert_eq!(bodies[k], t.as_str().unwrap(), "{name} own_text {k}");
            }
            let ix = build(&v, &bodies, &Questions::new());
            assert_eq!(ix.n as u64, want["n"].as_u64().unwrap(), "{name}");
            assert!(
                (ix.avg - want["avg"].as_f64().unwrap()).abs() < 1e-9,
                "{name} avg"
            );
            for (t, df) in want["df"].as_object().unwrap() {
                assert_eq!(
                    ix.df.get(t).copied().unwrap_or(0) as u64,
                    df.as_u64().unwrap(),
                    "{name} df {t}"
                );
            }
            assert_eq!(
                ix.df.len(),
                want["df"].as_object().unwrap().len(),
                "{name} df size"
            );
            for (k, d) in want["docs"].as_object().unwrap() {
                let got = &ix.docs[k];
                assert!(
                    (got.len - d["len"].as_f64().unwrap()).abs() < 1e-9,
                    "{name} len {k}"
                );
                let tf = d["tf"].as_object().unwrap();
                assert_eq!(got.tf.len(), tf.len(), "{name} tf size {k}");
                for (t, w) in tf {
                    assert!(
                        (got.tf[t] - w.as_f64().unwrap()).abs() < 1e-9,
                        "{name} tf {k} {t}"
                    );
                }
            }
        }
    }
}
