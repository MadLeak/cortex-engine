//! `score` de brain_core.py: BM25 por campos con sinónimos, erratas, frase en el título, familia, uso, estado,
//! verdad y sistema. El español (traducción de la consulta, glosario, preguntas generadas) aún no está portado.
use crate::bm25::{build, load_questions, own_bodies, Bm25Index};
use crate::glossary::Glossary;
use crate::typo::{correct_typos, TermIndex};
use crate::{B, K1};
use cortex_core::es::{es_terms, looks_spanish};
use cortex_core::note::Fm;
use cortex_core::vault::{Vault, VaultNote};
use cortex_core::{norm, term_list};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;

pub const SYN_WEIGHT: f64 = 1.0;
pub const FAMILY_LIFT: f64 = 0.25;
pub const USAGE_WEIGHT: f64 = 0.25;
pub const OTHER_SYSTEM: f64 = 0.5;

/// Parámetros ajustados de la puerta de respuesta (`GATE` de Python).
pub const GATE_BIAS: f64 = 0.9537;
pub const GATE_W: [f64; 5] = [-0.2875, 0.8957, -0.0917, 0.0454, 0.1065];
pub const GATE_MU: [f64; 5] = [0.7825, 0.3733, 0.2288, 1.8907, 0.5];
pub const GATE_SD: [f64; 5] = [0.1797, 0.2641, 0.2178, 0.2798, 0.5];
/// Probabilidad mínima para entregar el cuerpo de la primera respuesta sin que el agente lo pida.
pub const GATE_THRESHOLD: f64 = 0.8678;

const SYNONYMS_TSV: &str =
    include_str!("../../../../template-vault/_brain/scripts/synonyms_en.tsv");

/// Grupos de sinónimos: el tallo de cada palabra apunta a los tallos del resto de su grupo.
pub fn synonyms() -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for line in SYNONYMS_TSV.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let group: BTreeSet<String> = term_list(line).into_iter().collect();
        for t in &group {
            let e = out.entry(t.clone()).or_default();
            e.extend(group.iter().filter(|x| *x != t).cloned());
        }
    }
    out
}

fn status_factor(status: &str) -> f64 {
    match status {
        "provisional" => 0.6,
        "seed" => 0.8,
        "consolidated" => 1.0,
        "obsolete" => 0.0,
        _ => 0.8,
    }
}

/// Clave con la que `weights` guarda el peso de uso de una nota: su `id`, o `t:` + título normalizado.
pub fn weight_key(n: &VaultNote) -> String {
    match n.fm.get("id") {
        Some(Fm::Str(s)) if !s.is_empty() => s.clone(),
        Some(Fm::Int(i)) => i.to_string(),
        _ => format!("t:{}", n.key()),
    }
}

pub fn node_systems(n: &VaultNote) -> Vec<String> {
    let one = |v: &Fm| match v {
        Fm::Str(s) if !s.trim().is_empty() => Some(s.trim().to_lowercase()),
        Fm::Int(i) => Some(i.to_string()),
        _ => None,
    };
    match n.fm.get("system") {
        Some(Fm::List(l)) => l.iter().filter_map(one).collect(),
        Some(v) => one(v).into_iter().collect(),
        None => Vec::new(),
    }
}

pub fn foreign(n: &VaultNote, host: &str) -> bool {
    let s = node_systems(n);
    !s.is_empty() && !s.iter().any(|x| x == host)
}

/// Trigramas de los términos del índice (corrección de erratas).
fn term_index(df: &BTreeMap<String, usize>) -> TermIndex {
    let mut terms = TermIndex {
        df: df.clone(),
        tri: BTreeMap::new(),
    };
    for t in df.keys() {
        if t.chars().count() >= 4 && !t.starts_with("es:") {
            for g in crate::typo::trigrams(t) {
                terms.tri.entry(g).or_default().push(t.clone());
            }
        }
    }
    terms
}

/// Lo que `Scorer` deriva solo del contenido de la bóveda (no del host): lo que guarda la instantánea.
/// Las posiciones de `postings` y `norm_len` son las de `vault.notes` en orden de clave.
#[derive(Debug, Clone, Default)]
pub struct Prebuilt {
    pub df: BTreeMap<String, usize>,
    pub avg: f64,
    pub n: usize,
    pub norm_len: Vec<f64>,
    pub postings: HashMap<String, Vec<(u32, f64)>>,
}

impl Prebuilt {
    /// Indexa la bóveda (BM25 por campos, postings y longitudes normalizadas).
    pub fn build(vault: &Vault, root: &std::path::Path) -> Prebuilt {
        let ix = build(vault, &own_bodies(vault), &load_questions(root));
        let mut postings: HashMap<String, Vec<(u32, f64)>> = HashMap::new();
        let mut norm_len = Vec::with_capacity(ix.docs.len());
        for (i, d) in ix.docs.values().enumerate() {
            norm_len.push(K1 * (1.0 - B + B * d.len / ix.avg));
            for (t, tf) in &d.tf {
                postings.entry(t.clone()).or_default().push((i as u32, *tf));
            }
        }
        Prebuilt {
            df: ix.df,
            avg: ix.avg,
            n: ix.n,
            norm_len,
            postings,
        }
    }
}

/// Todo lo que `score` calcula una sola vez por bóveda.
pub struct Scorer<'a> {
    vault: &'a Vault,
    ix: Bm25Index,
    /// Trigramas de los términos del índice: solo se construyen si una consulta trae un término desconocido.
    terms: OnceCell<TermIndex>,
    syn: BTreeMap<String, BTreeSet<String>>,
    superseded: BTreeSet<String>,
    twins: BTreeSet<String>,
    host: String,
    max_layer: i64,
    /// Claves de nota por posición, y para cada término las notas que lo tienen con su frecuencia.
    glossary: Glossary,
    keys: Vec<String>,
    postings: HashMap<String, Vec<(u32, f64)>>,
    norm_len: Vec<f64>,
}

/// Parte del cuerpo que se conserva si puntúa al menos esta fracción de la mejor unidad.
const EXCERPT_KEEP: f64 = 0.35;
/// Secciones de enlaces: `recall` ya lista los nodos enlazados.
const LINK_SECTIONS: [&str; 4] = ["branches", "details", "connections", "more links"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnitKind {
    Head,
    Code,
    Text,
}

/// Parte una línea en frases: corta en cada tramo de blancos que sigue a `.`, `!` o `?` y precede a
/// una mayúscula, dígito, `¿`, `¡`, comilla, paréntesis, acento grave o asterisco (el lookaround de Python).
fn split_sentences(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() && i > 0 && matches!(chars[i - 1], '.' | '!' | '?') {
            let mut j = i;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len()
                && (chars[j].is_ascii_uppercase()
                    || chars[j].is_ascii_digit()
                    || "¿¡\"(`*".contains(chars[j]))
            {
                out.push(chars[start..i].iter().collect::<String>());
                start = j;
            }
            i = j;
        } else {
            i += 1;
        }
    }
    out.push(chars[start..].iter().collect());
    out
}

/// Unidades de un cuerpo para `excerpt`: encabezados, bloques de código, filas de lista o tabla y frases.
fn excerpt_units(body: &str) -> Vec<(UnitKind, String)> {
    static SECTION_RE: OnceLock<regex::Regex> = OnceLock::new();
    static ITEM_RE: OnceLock<regex::Regex> = OnceLock::new();
    let section_re = SECTION_RE
        .get_or_init(|| regex::Regex::new(r"^##\s+(.+?)\s*$").expect("valid section regex"));
    let item_re = ITEM_RE
        .get_or_init(|| regex::Regex::new(r"^\s*([-*+]|\d+\.|\|)").expect("valid item regex"));
    let mut units = Vec::new();
    let mut fence: Option<Vec<&str>> = None;
    let mut section: Option<String> = None;
    for line in body.split('\n') {
        if fence.is_none() {
            if let Some(m) = section_re.captures(line) {
                section = Some(norm(&m[1]));
            }
            let h1 =
                line.starts_with('#') && line[1..].chars().next().is_some_and(char::is_whitespace);
            if section
                .as_deref()
                .is_some_and(|s| LINK_SECTIONS.contains(&s))
                || h1
            {
                continue;
            }
        }
        if let Some(f) = fence.as_mut() {
            f.push(line);
            if line.trim_start().starts_with("```") {
                units.push((UnitKind::Code, f.join("\n")));
                fence = None;
            }
            continue;
        }
        if line.trim_start().starts_with("```") {
            fence = Some(vec![line]);
        } else if line.trim().is_empty() {
            continue;
        } else if line.starts_with('#') {
            units.push((UnitKind::Head, line.to_string()));
        } else if item_re.is_match(line) {
            units.push((UnitKind::Text, line.to_string()));
        } else {
            units.extend(
                split_sentences(line)
                    .into_iter()
                    .filter(|x| !x.trim().is_empty())
                    .map(|x| (UnitKind::Text, x)),
            );
        }
    }
    if let Some(f) = fence {
        units.push((UnitKind::Code, f.join("\n")));
    }
    units
}

impl<'a> Scorer<'a> {
    /// `host`: sistema de este agente; `max_layer`: capas de la bóveda (3 a 5).
    pub fn new(vault: &'a Vault, root: &std::path::Path, host: &str, max_layer: i64) -> Self {
        Self::with_prebuilt(vault, root, host, max_layer, Prebuilt::build(vault, root))
    }

    /// Como `new`, con el índice ya construido (de `Prebuilt::build` o de una instantánea).
    pub fn with_prebuilt(
        vault: &'a Vault,
        root: &std::path::Path,
        host: &str,
        max_layer: i64,
        pre: Prebuilt,
    ) -> Self {
        let Prebuilt {
            df,
            avg,
            n,
            norm_len,
            postings,
        } = pre;
        let ix = Bm25Index {
            docs: BTreeMap::new(),
            df,
            avg,
            n,
        };
        let keys: Vec<String> = vault.notes.keys().cloned().collect();
        let mut superseded = BTreeSet::new();
        let mut twins = BTreeSet::new();
        let host = host.to_string();
        for n in vault.notes.values() {
            let mine = node_systems(n).contains(&host);
            for s in &n.body.synapses {
                if s.kind == "supersedes" {
                    superseded.insert(norm(&s.target));
                }
                if mine {
                    twins.insert(norm(&s.target));
                }
            }
        }
        Scorer {
            vault,
            ix,
            terms: OnceCell::new(),
            syn: synonyms(),
            superseded,
            twins,
            host,
            max_layer,
            glossary: Glossary::load(root),
            keys,
            postings,
            norm_len,
        }
    }

    fn truth_factor(&self, k: &str, n: &VaultNote) -> f64 {
        let truth = match n.fm.get("truth") {
            Some(Fm::Str(s)) if !s.is_empty() => s.as_str(),
            _ => "current",
        };
        if truth != "historical" && self.superseded.contains(k) {
            return 0.4;
        }
        if truth == "superseded" {
            0.4
        } else {
            1.0
        }
    }

    fn parent(&self, n: &VaultNote) -> Option<(&String, &VaultNote)> {
        let up = n.up()?;
        self.vault.notes.get_key_value(&norm(&up))
    }

    fn in_layers(&self, n: &VaultNote) -> bool {
        n.layer().is_some_and(|l| (1..=self.max_layer).contains(&l))
    }

    /// La consulta tal como se busca: sinónimos y glosario aplicados.
    pub fn translated_query(&self, query: &str) -> String {
        self.glossary.translate_query(query)
    }

    /// Parte del peso idf de la consulta que cae en título, alias y resumen de `n`; 0 con menos de dos palabras.
    pub fn coverage(&self, query: &str, n: &VaultNote) -> f64 {
        let ix = &self.ix;
        let terms: BTreeSet<String> = term_list(&self.glossary.translate_query(query))
            .into_iter()
            .filter(|t| ix.df.contains_key(t))
            .collect();
        if terms.is_empty() {
            return 0.0;
        }
        let n_docs = ix.n as f64;
        let idf = |t: &String| {
            let df = ix.df[t] as f64;
            (1.0 + (n_docs - df + 0.5) / (df + 0.5)).ln()
        };
        let head: BTreeSet<String> = term_list(&format!(
            "{} {} {}",
            n.title,
            n.summary(),
            n.aliases().join(" ")
        ))
        .into_iter()
        .collect();
        let hits: Vec<&String> = terms.iter().filter(|t| head.contains(*t)).collect();
        if hits.len() < 2 {
            return 0.0;
        }
        hits.iter().map(|t| idf(t)).sum::<f64>() / terms.iter().map(idf).sum::<f64>()
    }

    /// Probabilidad de que la primera respuesta sea la correcta y su cobertura. `ranked` no puede estar vacío.
    pub fn gate_probability(&self, query: &str, ranked: &[(f64, String)]) -> (f64, f64) {
        let s1 = ranked[0].0;
        let s2 = ranked.get(1).map_or(0.0, |r| r.0);
        let known = term_list(&self.glossary.translate_query(query))
            .into_iter()
            .filter(|t| self.ix.df.contains_key(t))
            .collect::<BTreeSet<_>>()
            .len();
        let cov = self.coverage(query, &self.vault.notes[&ranked[0].1]);
        let cov2 = ranked
            .get(1)
            .map_or(0.0, |r| self.coverage(query, &self.vault.notes[&r.1]));
        let x = [
            if s1 != 0.0 { s2 / s1 } else { 1.0 },
            cov,
            cov2,
            (known as f64).ln_1p(),
            if looks_spanish(query, &[]).is_some() {
                1.0
            } else {
                0.0
            },
        ];
        let mut z = GATE_BIAS;
        for i in 0..5 {
            z += GATE_W[i] * (x[i] - GATE_MU[i]) / GATE_SD[i];
        }
        (1.0 / (1.0 + (-z.clamp(-50.0, 50.0)).exp()), cov)
    }

    /// Las líneas y frases de `body` que responden a la consulta, en orden, con `…` donde se omitió algo:
    /// `(texto, unidades conservadas, unidades totales)`. Bloques de código y filas de tabla son unidades propias.
    pub fn excerpt(&self, query: &str, body: &str) -> (String, usize, usize) {
        let ix = &self.ix;
        let units = excerpt_units(body);
        let translated = self.glossary.translate_query(query);
        let terms: BTreeSet<String> = term_list(&translated)
            .into_iter()
            .filter(|t| ix.df.contains_key(t))
            .collect();
        let n_docs = ix.n as f64;
        let idf = |t: &String| {
            let df = ix.df[t] as f64;
            (1.0 + (n_docs - df + 0.5) / (df + 0.5)).ln()
        };
        let scores: Vec<f64> = units
            .iter()
            .map(|(kind, u)| {
                if *kind == UnitKind::Head {
                    return 0.0;
                }
                let own: BTreeSet<String> = term_list(u).into_iter().collect();
                own.intersection(&terms).map(idf).sum()
            })
            .collect();
        let whole = (body.to_string(), units.len(), units.len());
        let best = scores.iter().copied().fold(0.0, f64::max);
        if best == 0.0 {
            return whole;
        }
        let mut keep: BTreeSet<usize> = scores
            .iter()
            .enumerate()
            .filter(|(_, sc)| **sc >= EXCERPT_KEEP * best)
            .map(|(i, _)| i)
            .collect();
        if let Some(first) = units.iter().position(|(k, _)| *k != UnitKind::Head) {
            keep.insert(first);
        }
        for i in keep.clone() {
            if let Some(j) = (0..i).rev().find(|j| units[*j].0 == UnitKind::Head) {
                keep.insert(j);
            }
            if units[i].1.trim_start().starts_with('|') {
                let mut j = i;
                while j > 0 && units[j - 1].1.trim_start().starts_with('|') {
                    j -= 1;
                }
                keep.extend(j..(j + 2).min(i));
            }
        }
        let len = |u: &str| u.chars().count();
        let kept_len: usize = keep.iter().map(|i| len(&units[*i].1)).sum();
        let all_len: usize = units.iter().map(|(_, u)| len(u)).sum();
        if kept_len as f64 > 0.7 * all_len as f64 {
            return whole;
        }
        let mut out: Vec<&str> = Vec::new();
        let mut last: isize = -1;
        for &i in &keep {
            if i as isize > last + 1 {
                out.push("…");
            }
            out.push(&units[i].1);
            last = i as isize;
        }
        if last < units.len() as isize - 1 {
            out.push("…");
        }
        (out.join("\n"), keep.len(), units.len())
    }

    /// Notas ordenadas por puntuación descendente (luego capa y clave), como `score` de Python.
    pub fn score(&self, query: &str, weights: &BTreeMap<String, f64>) -> Vec<(f64, String)> {
        let ix = &self.ix;
        let raw_query = query;
        let query = &self.glossary.translate_query(raw_query);
        let phrase = norm(query);
        let mut qw: BTreeMap<String, f64> = BTreeMap::new();
        let mut unknown = BTreeSet::new();
        if looks_spanish(raw_query, &[]).is_some() {
            for t in es_terms(raw_query) {
                if ix.df.contains_key(&t) {
                    qw.insert(t, 1.0);
                }
            }
        }
        for t in term_list(query).into_iter().collect::<BTreeSet<_>>() {
            if ix.df.contains_key(&t) {
                qw.insert(t, 1.0);
                continue;
            }
            let known: Vec<&String> = self
                .syn
                .get(&t)
                .map(|s| s.iter().filter(|x| ix.df.contains_key(*x)).collect())
                .unwrap_or_default();
            for x in &known {
                qw.entry((*x).clone()).or_insert(SYN_WEIGHT);
            }
            if known.is_empty() {
                unknown.insert(t);
            }
        }
        if !unknown.is_empty() {
            let terms = self.terms.get_or_init(|| term_index(&ix.df));
            for t in correct_typos(terms, &unknown) {
                qw.entry(t).or_insert(1.0);
            }
        }
        let n_docs = ix.n as f64;
        let idf: BTreeMap<&String, f64> = qw
            .iter()
            .map(|(t, w)| {
                let df = ix.df.get(t).copied().unwrap_or(0) as f64;
                (t, w * (1.0 + (n_docs - df + 0.5) / (df + 0.5)).ln())
            })
            .collect();
        // sumas por nota en el orden de los términos de la consulta, como Python
        let mut acc: HashMap<u32, f64> = HashMap::new();
        for (t, i) in &idf {
            if let Some(list) = self.postings.get(*t) {
                for (d, tf) in list {
                    *acc.entry(*d).or_insert(0.0) +=
                        i * tf * (K1 + 1.0) / (tf + self.norm_len[*d as usize]);
                }
            }
        }
        let mut raw: BTreeMap<&str, f64> = BTreeMap::new();
        for (d, mut s) in acc {
            let k = &self.keys[d as usize];
            let n = &self.vault.notes[k];
            if status_factor(&n.status()) == 0.0 || !self.in_layers(n) || s == 0.0 {
                continue;
            }
            if phrase.chars().count() > 3 && k.contains(&phrase) {
                s *= 1.5;
            }
            raw.insert(k, s);
        }
        // un concepto atomizado hereda parte de la coincidencia de su mejor detalle
        let mut lift: BTreeMap<&str, f64> = BTreeMap::new();
        for (k, s) in &raw {
            let n = &self.vault.notes[*k];
            if n.layer().is_some_and(|l| l >= 3) {
                if let Some((pk, p)) = self.parent(n) {
                    if p.layer() == Some(2) && status_factor(&p.status()) != 0.0 {
                        let e = lift.entry(pk.as_str()).or_insert(0.0);
                        *e = e.max(*s);
                    }
                }
            }
        }
        let mut res: BTreeMap<&str, f64> = BTreeMap::new();
        let keys: BTreeSet<&str> = raw.keys().chain(lift.keys()).copied().collect();
        for k in keys {
            let n = &self.vault.notes[k];
            let s = raw.get(k).copied().unwrap_or(0.0)
                + FAMILY_LIFT * lift.get(k).copied().unwrap_or(0.0);
            let w = if n.status() == "provisional" {
                0.0
            } else {
                weights.get(&weight_key(n)).copied().unwrap_or(0.0)
            };
            let other = if self.twins.contains(k) && foreign(n, &self.host) {
                OTHER_SYSTEM
            } else {
                1.0
            };
            res.insert(
                k,
                s * (1.0 + USAGE_WEIGHT * w.sqrt())
                    * status_factor(&n.status())
                    * self.truth_factor(k, n)
                    * other,
            );
        }
        // un detalle que casa por sí solo tan bien como su concepto va delante: el concepto lideraba por prestado
        for (k, s) in &raw {
            let n = &self.vault.notes[*k];
            if n.layer().is_some_and(|l| l >= 3) {
                if let Some((pk, _)) = self.parent(n) {
                    if let Some(&rp) = res.get(pk.as_str()) {
                        if *s >= raw.get(pk.as_str()).copied().unwrap_or(0.0)
                            && res[*k] < rp
                            && self.truth_factor(k, n) >= 1.0
                        {
                            res.insert(k, rp * 1.0001);
                        }
                    }
                }
            }
        }
        let mut out: Vec<(f64, String)> = res.iter().map(|(k, s)| (*s, (*k).to_string())).collect();
        out.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    self.vault.notes[&a.1]
                        .layer()
                        .cmp(&self.vault.notes[&b.1].layer())
                })
                .then_with(|| a.1.cmp(&b.1))
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::path::Path;

    #[test]
    fn score_matches_python() {
        run_golden("cases");
    }

    #[test]
    fn score_spanish_matches_python() {
        run_golden("es_cases");
    }

    #[test]
    fn gate_matches_python() {
        let g: Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/golden/gate.json"
            ))
            .unwrap(),
        )
        .unwrap();
        for (name, want) in g.as_object().unwrap() {
            let base = if name.starts_with("synth") {
                "../../fixtures/vaults"
            } else {
                "../../../examples"
            };
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(base).join(name);
            let v = cortex_core::vault::load(&root).unwrap();
            let weights: BTreeMap<String, f64> = want["weights"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, w)| (k.clone(), w.as_f64().unwrap()))
                .collect();
            let sc = Scorer::new(&v, &root, "linux", 3);
            for c in want["cases"].as_array().unwrap() {
                let q = c["q"].as_str().unwrap();
                let ranked = sc.score(q, &weights);
                let (p, cov) = sc.gate_probability(q, &ranked);
                assert!(
                    (p - c["p"].as_f64().unwrap()).abs() < 1e-9,
                    "{name} {q:?} p {p} vs {}",
                    c["p"]
                );
                assert!(
                    (cov - c["cov"].as_f64().unwrap()).abs() < 1e-9,
                    "{name} {q:?} cov"
                );
            }
        }
    }

    #[test]
    fn excerpt_matches_python() {
        let g: Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/golden/excerpt.json"
            ))
            .unwrap(),
        )
        .unwrap();
        for (name, cases) in g.as_object().unwrap() {
            let base = if name.starts_with("synth") {
                "../../fixtures/vaults"
            } else {
                "../../../examples"
            };
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(base).join(name);
            let v = cortex_core::vault::load(&root).unwrap();
            let sc = Scorer::new(&v, &root, "linux", 3);
            for c in cases.as_array().unwrap() {
                let (q, body) = (c["q"].as_str().unwrap(), c["body"].as_str().unwrap());
                let (text, kept, total) = sc.excerpt(q, body);
                assert_eq!(text, c["text"].as_str().unwrap(), "{name} {q:?} {body:?}");
                assert_eq!(
                    (kept as u64, total as u64),
                    (c["kept"].as_u64().unwrap(), c["total"].as_u64().unwrap()),
                    "{name} {q:?}"
                );
            }
        }
    }

    fn run_golden(key: &str) {
        let g: Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/golden/score.json"
            ))
            .unwrap(),
        )
        .unwrap();
        for (name, want) in g.as_object().unwrap() {
            let base = if want.get("example").is_some() {
                "../../../examples"
            } else {
                "../../fixtures/vaults"
            };
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(base).join(name);
            let v = cortex_core::vault::load(&root).unwrap();
            let weights: BTreeMap<String, f64> = want["weights"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, w)| (k.clone(), w.as_f64().unwrap()))
                .collect();
            let sc = Scorer::new(&v, &root, want["host"].as_str().unwrap(), 3);
            for c in want[key].as_array().into_iter().flatten() {
                let q = c["q"].as_str().unwrap();
                let got = sc.score(q, &weights);
                assert_eq!(got.len() as u64, c["n"].as_u64().unwrap(), "{name} {q:?} n");
                for (i, r) in c["res"].as_array().unwrap().iter().enumerate() {
                    let ws = r[0].as_f64().unwrap();
                    assert!(
                        (got[i].0 - ws).abs() < 1e-9 * ws.max(1.0),
                        "{name} {q:?} #{i} score {} vs {ws}",
                        got[i].0
                    );
                    let wk = r[1].as_str().unwrap();
                    let tie = (i > 0 && (got[i - 1].0 - got[i].0).abs() < 1e-9)
                        || got
                            .get(i + 1)
                            .is_some_and(|x| (x.0 - got[i].0).abs() < 1e-9);
                    assert!(
                        got[i].1 == wk || tie,
                        "{name} {q:?} #{i} {} vs {wk}",
                        got[i].1
                    );
                }
            }
        }
    }
}
