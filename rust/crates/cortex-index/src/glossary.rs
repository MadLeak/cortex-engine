//! Glosario español→inglés y traducción de consultas (puerto de `glossary` y `translate_query`).
use cortex_core::es::{es_stem, looks_spanish};
use cortex_core::es_data::SPANISH_STOP;
use cortex_core::norm;
use regex::Regex;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

const LEXICON_ES: &str = include_str!("../../../../template-vault/_brain/scripts/lexicon_es.tsv");
const MONTHS_ES: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];

/// Vocabulario español→inglés: el léxico del motor y, encima, el `_brain/glossary.json` de la bóveda.
#[derive(Debug, Default)]
pub struct Glossary {
    stop: BTreeSet<String>,
    es: HashMap<Vec<String>, String>,
    stems: HashMap<String, String>,
    longest: usize,
}

fn key_of(s: &str) -> Vec<String> {
    norm(s).split_whitespace().map(String::from).collect()
}

impl Glossary {
    /// Carga léxico y glosario de la bóveda en `root` (si no hay glosario, solo el léxico).
    pub fn load(root: &Path) -> Self {
        let mut order: Vec<Vec<String>> = Vec::new();
        let mut es: HashMap<Vec<String>, String> = HashMap::new();
        let mut put = |k: Vec<String>, v: String, order: &mut Vec<Vec<String>>| {
            if es.insert(k.clone(), v).is_none() {
                order.push(k);
            }
        };
        for line in LEXICON_ES.lines() {
            if !line.starts_with('#') {
                if let Some((k, v)) = line.split_once('\t') {
                    put(key_of(k), v.trim().to_string(), &mut order);
                }
            }
        }
        let mut stop: BTreeSet<String> = SPANISH_STOP.iter().map(|s| (*s).to_string()).collect();
        let json = std::fs::read_to_string(root.join("_brain").join("glossary.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        if let Some(g) = json {
            if let Some(s) = g.get("stop").and_then(|s| s.as_str()) {
                stop.extend(norm(s).split_whitespace().map(String::from));
            }
            if let Some(m) = g.get("es").and_then(|m| m.as_object()) {
                for (k, v) in m {
                    if let Some(v) = v.as_str() {
                        put(key_of(k), v.to_string(), &mut order);
                    }
                }
            }
        }
        let mut stems = HashMap::new();
        for k in &order {
            if k.len() == 1 {
                stems.entry(es_stem(&k[0])).or_insert_with(|| es[k].clone());
            }
        }
        let longest = order.iter().map(Vec::len).max().unwrap_or(1);
        Glossary {
            stop,
            es,
            stems,
            longest,
        }
    }

    /// Consulta española en palabras clave inglesas; una consulta que no parece española pasa igual.
    pub fn translate_query(&self, query: &str) -> String {
        if looks_spanish(query, &[]).is_none() {
            return query.to_string();
        }
        let months = Regex::new(&format!(r"\b(\d{{1,2}}) de ({})\b", MONTHS_ES.join("|")))
            .expect("valid month regex");
        let q = months
            .replace_all(&norm(query), |c: &regex::Captures| {
                let m = MONTHS_ES.iter().position(|x| *x == &c[2]).unwrap_or(0) + 1;
                format!("{m:02}-{:02}", c[1].parse::<u32>().unwrap_or(0))
            })
            .into_owned();
        let word_re = Regex::new(r"[a-z0-9][a-z0-9-]*").expect("valid word regex");
        let words: Vec<&str> = word_re.find_iter(&q).map(|m| m.as_str()).collect();
        let mut out: Vec<String> = Vec::new();
        let mut i = 0;
        while i < words.len() {
            let mut hit = false;
            for size in (1..=self.longest.min(words.len() - i)).rev() {
                let key: Vec<String> = words[i..i + size]
                    .iter()
                    .map(|w| (*w).to_string())
                    .collect();
                if let Some(v) = self.es.get(&key) {
                    out.push(v.clone());
                    i += size;
                    hit = true;
                    break;
                }
            }
            if !hit {
                if !self.stop.contains(words[i]) {
                    out.push(
                        self.stems
                            .get(&es_stem(words[i]))
                            .cloned()
                            .unwrap_or_else(|| words[i].to_string()),
                    );
                }
                i += 1;
            }
        }
        if out.is_empty() {
            query.to_string()
        } else {
            out.join(" ")
        }
    }
}
