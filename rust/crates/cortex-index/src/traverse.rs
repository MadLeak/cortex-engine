//! Contexto de `recall`: firmas de las respuestas, su cadena de padres y sus vecinos bajo un presupuesto de
//! líneas y caracteres (puerto de `signature`, `Output` y `traverse` de brain_core.py).
use crate::score::weight_key;
use cortex_core::norm;
use cortex_core::vault::{Vault, VaultNote};
use std::collections::{BTreeMap, BTreeSet};

/// Respuestas que siempre se muestran antes de gastar presupuesto en su contexto.
pub const SURE_PRIMARIES: usize = 5;

/// Modo de recall (`MODES` de Python).
#[derive(Debug, Clone, Copy)]
pub struct Mode {
    pub top: usize,
    pub expand: usize,
    pub neighbors: usize,
    pub hops: usize,
    pub lines: usize,
    pub chars: usize,
}

pub const QUICK: Mode = Mode {
    top: 5,
    expand: 0,
    neighbors: 0,
    hops: 0,
    lines: 8,
    chars: 900,
};
pub const NORMAL: Mode = Mode {
    top: 8,
    expand: 3,
    neighbors: 3,
    hops: 1,
    lines: 20,
    chars: 900,
};
pub const DEEP: Mode = Mode {
    top: 15,
    expand: 6,
    neighbors: 4,
    hops: 2,
    lines: 45,
    chars: 4000,
};

/// Modo por nombre: `quick`, `normal` o `deep`.
pub fn mode(name: &str) -> Option<Mode> {
    match name {
        "quick" => Some(QUICK),
        "normal" => Some(NORMAL),
        "deep" => Some(DEEP),
        _ => None,
    }
}

fn synapse_rank(kind: &str) -> u8 {
    match kind {
        "depends_on" | "contradicts" | "supersedes" => 1,
        "causes" => 2,
        "example_of" => 3,
        "related" => 4,
        _ => 9,
    }
}

/// Pareja ordenada de claves de peso (`pair` de Python).
pub fn pair(a: &str, b: &str) -> (String, String) {
    if a < b {
        (a.to_string(), b.to_string())
    } else {
        (b.to_string(), a.to_string())
    }
}

fn systems(n: &VaultNote) -> Vec<String> {
    crate::score::node_systems(n)
}

fn foreign(n: &VaultNote, host: &str) -> bool {
    crate::score::foreign(n, host)
}

fn system_mark(n: &VaultNote, host: &str) -> String {
    if foreign(n, host) {
        format!(" ({} ONLY)", systems(n).join("/").to_uppercase())
    } else {
        String::new()
    }
}

/// Estado mostrado en la firma: `PROVISIONAL, unconfirmed` para una nota provisional.
fn signature(n: &VaultNote, weights: &BTreeMap<String, f64>, host: &str) -> String {
    let w = weights.get(&weight_key(n)).copied().unwrap_or(0.0);
    let mut status = if n.status() == "provisional" {
        "PROVISIONAL, unconfirmed".to_string()
    } else {
        n.status()
    };
    if !host.is_empty() && foreign(n, host) {
        status += &format!(
            " · {} ONLY, not this {host}",
            systems(n).join("/").to_uppercase()
        );
    }
    format!(
        "[L{}] {} — {} (weight {w:.2} · {} tok · {status})",
        n.layer().unwrap_or(0),
        n.title,
        n.summary(),
        n.tokens
    )
}

struct Output {
    max_lines: usize,
    max_chars: usize,
    buf: Vec<String>,
    trimmed: usize,
}

impl Output {
    /// `keep` = (líneas, caracteres) que se reservan para las que aún deben caber.
    fn add(&mut self, line: &str, keep: (usize, usize)) -> bool {
        let used: usize = self.buf.iter().map(|x| x.chars().count() + 1).sum();
        if self.buf.len() + keep.0 >= self.max_lines
            || used + line.chars().count() + keep.1 > self.max_chars
        {
            self.trimmed += 1;
            return false;
        }
        self.buf.push(line.to_string());
        true
    }
}

/// Vecinos de una nota: sinapsis salientes que existen y entrantes, sin repetir ni incluir la propia.
fn neighbors<'a>(
    vault: &'a Vault,
    order: &[&'a str],
    n: &'a VaultNote,
) -> Vec<(&'a str, &'a VaultNote, &'static str)> {
    let mut res: Vec<(&str, &VaultNote, &'static str)> = Vec::new();
    for s in &n.body.synapses {
        if let Some(m) = vault.notes.get(&norm(&s.target)) {
            res.push((s.kind.as_str(), m, "→"));
        }
    }
    let me = n.key();
    for k in order {
        let m = &vault.notes[*k];
        for s in &m.body.synapses {
            if norm(&s.target) == me {
                res.push((s.kind.as_str(), m, "←"));
            }
        }
    }
    let mut seen = BTreeSet::new();
    res.into_iter()
        .filter(|(_, m, _)| m.key() != me && seen.insert(m.key()))
        .collect()
}

/// Claves de nota en el orden de carga de Python (ruta relativa).
pub fn load_order(vault: &Vault) -> Vec<&str> {
    let mut v: Vec<&str> = vault.notes.keys().map(String::as_str).collect();
    v.sort_by(|a, b| vault.notes[*a].rel.cmp(&vault.notes[*b].rel));
    v
}

/// Padres de una nota hacia la raíz.
fn chain<'a>(vault: &'a Vault, n: &'a VaultNote) -> Vec<&'a VaultNote> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::from([n.key()]);
    let mut p = n.up().and_then(|u| vault.notes.get(&norm(&u)));
    while let Some(x) = p {
        if !seen.insert(x.key()) {
            break;
        }
        out.push(x);
        p = x.up().and_then(|u| vault.notes.get(&norm(&u)));
    }
    out
}

/// Líneas de contexto de las mejores respuestas y las notas principales mostradas.
pub fn traverse(
    vault: &Vault,
    host: &str,
    results: &[(f64, String)],
    mode: &Mode,
    weights: &BTreeMap<String, f64>,
    co: &BTreeMap<(String, String), f64>,
    label: &str,
) -> (Vec<String>, Vec<String>) {
    let results = &results[..results.len().min(mode.top)];
    let order = load_order(vault);
    let mut out = Output {
        max_lines: mode.lines,
        max_chars: mode.chars,
        buf: Vec::new(),
        trimmed: 0,
    };
    let mut listed: BTreeSet<String> = BTreeSet::new();
    let mut primary = Vec::new();
    let sigs: Vec<String> = results
        .iter()
        .map(|(_, k)| format!("{label}{}", signature(&vault.notes[k], weights, host)))
        .collect();
    for (i, (_, k)) in results.iter().enumerate() {
        let n = &vault.notes[k];
        if listed.contains(k) {
            continue;
        }
        if !out.add(&sigs[i], (0, 0)) {
            break;
        }
        listed.insert(k.clone());
        primary.push(k.clone());
        if i >= mode.expand {
            continue;
        }
        let ahead: Vec<&String> = (i + 1..SURE_PRIMARIES.min(sigs.len()))
            .filter(|j| !listed.contains(&results[*j].1))
            .map(|j| &sigs[j])
            .collect();
        let keep = (
            ahead.len(),
            ahead.iter().map(|s| s.chars().count() + 1).sum(),
        );
        for p in chain(vault, n) {
            if !listed.contains(&p.key())
                && out.add(
                    &format!("   ↑ [L{}] {}", p.layer().unwrap_or(0), p.title),
                    keep,
                )
            {
                listed.insert(p.key());
            }
        }
        let mut nb = neighbors(vault, &order, n);
        let me = weight_key(n);
        nb.sort_by(|a, b| {
            let ka = (
                synapse_rank(a.0),
                -co.get(&pair(&me, &weight_key(a.1))).copied().unwrap_or(0.0),
                -weights.get(&weight_key(a.1)).copied().unwrap_or(0.0),
            );
            let kb = (
                synapse_rank(b.0),
                -co.get(&pair(&me, &weight_key(b.1))).copied().unwrap_or(0.0),
                -weights.get(&weight_key(b.1)).copied().unwrap_or(0.0),
            );
            ka.0.cmp(&kb.0)
                .then(ka.1.partial_cmp(&kb.1).unwrap_or(std::cmp::Ordering::Equal))
                .then(ka.2.partial_cmp(&kb.2).unwrap_or(std::cmp::Ordering::Equal))
        });
        for (typ, m, d) in nb.into_iter().take(mode.neighbors) {
            if listed.contains(&m.key()) {
                continue;
            }
            let obsolete = if m.status() == "obsolete" {
                " (OBSOLETE)"
            } else {
                ""
            };
            let line = format!(
                "   ↳ {typ}{d} [L{}] {}{obsolete}{}",
                m.layer().unwrap_or(0),
                m.title,
                system_mark(m, host)
            );
            if out.add(&line, keep) {
                listed.insert(m.key());
            }
            if mode.hops >= 2 && typ != "related" {
                let second: Vec<_> = neighbors(vault, &order, m)
                    .into_iter()
                    .filter(|x| x.0 != "related")
                    .take(2)
                    .collect();
                for (typ2, m2, d2) in second {
                    let line2 = format!(
                        "      ↳ {typ2}{d2} [L{}] {}{}",
                        m2.layer().unwrap_or(0),
                        m2.title,
                        system_mark(m2, host)
                    );
                    if !listed.contains(&m2.key()) && out.add(&line2, keep) {
                        listed.insert(m2.key());
                    }
                }
            }
        }
    }
    if out.trimmed > 0 {
        out.buf
            .push(format!("# … {} lines trimmed by budget", out.trimmed));
    }
    (out.buf, primary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::path::Path;

    #[test]
    fn traverse_matches_python() {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/traverse.json"
        );
        let g: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        for (name, want) in g.as_object().unwrap() {
            let base = if name.starts_with("synth") {
                "../../fixtures/vaults"
            } else {
                "../../../examples"
            };
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(base).join(name);
            let v = cortex_core::vault::load(&root).unwrap();
            for (k, t) in want["tokens"].as_object().unwrap() {
                assert_eq!(
                    v.notes[k].tokens as u64,
                    t.as_u64().unwrap(),
                    "{name} tokens {k}"
                );
            }
            let weights: BTreeMap<String, f64> = want["weights"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, w)| (k.clone(), w.as_f64().unwrap()))
                .collect();
            let co: BTreeMap<(String, String), f64> = want["co"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| {
                    (
                        (
                            c[0].as_str().unwrap().to_string(),
                            c[1].as_str().unwrap().to_string(),
                        ),
                        c[2].as_f64().unwrap(),
                    )
                })
                .collect();
            let host = want["host"].as_str().unwrap();
            let scorer = crate::score::Scorer::new(&v, &root, host, 3);
            for c in want["cases"].as_array().unwrap() {
                let q = c["q"].as_str().unwrap();
                let m = mode(c["mode"].as_str().unwrap()).unwrap();
                let ranked = scorer.score(q, &weights);
                let (lines, primary) = traverse(&v, host, &ranked, &m, &weights, &co, "");
                let want_lines: Vec<&str> = c["lines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| l.as_str().unwrap())
                    .collect();
                assert_eq!(lines, want_lines, "{name} {q:?} {}", c["mode"]);
                let want_primary: Vec<&str> = c["primary"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| l.as_str().unwrap())
                    .collect();
                assert_eq!(primary, want_primary, "{name} {q:?}");
            }
        }
    }
}
