//! `layers`: muestra las capas de la bóveda o añade niveles (de 3 a 5), solo hacia arriba.
use super::pyjson::{self, J};
use super::{be, layer_count, read_text, rx, MVault, MAX_LAYERS, MIN_LAYERS, R};
use crate::state::{self, write_atomic};
use regex::Captures;
use std::path::Path;
use std::sync::OnceLock;

/// (n, rol, plantilla, etiqueta, palabras máximas, color RGB del grafo).
const LAYERS: [(i64, &str, &str, &str, i64, i64); 5] = [
    (1, "domain", "L1 Domain.md", "L1 Domains", 250, 0),
    (2, "concept", "L2 Concept.md", "L2 Concepts", 300, 0),
    (3, "leaf", "L3 Detail.md", "L3 Details", 300, 0),
    (
        4,
        "leaf",
        "L4 Refinement.md",
        "L4 Refinements",
        300,
        13_738_524,
    ),
    (
        5,
        "leaf",
        "L5 Refinement.md",
        "L5 Refinements",
        300,
        14_045_822,
    ),
];

pub struct LayersArgs {
    pub to: Option<i64>,
}

fn layers_for(count: i64) -> &'static [(i64, &'static str, &'static str, &'static str, i64, i64)] {
    &LAYERS[..count.clamp(MIN_LAYERS, MAX_LAYERS) as usize]
}

/// `_agents_layers`: la tabla de capas de AGENTS.md para `count` capas.
fn agents_layers(text: &str, count: i64) -> String {
    static ROW: OnceLock<regex::Regex> = OnceLock::new();
    static L3: OnceLock<regex::Regex> = OnceLock::new();
    static COLD: OnceLock<regex::Regex> = OnceLock::new();
    let lines: Vec<&str> = text.split('\n').collect();
    let row = rx(&ROW, r"^\| L(\d) \|");
    let have: Vec<String> = lines
        .iter()
        .filter_map(|l| row.captures(l).map(|c| c[1].to_string()))
        .collect();
    let mut text = lines
        .iter()
        .filter(|x| !(x.starts_with("This vault has ") && x.contains(" layers")))
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    let rows: String = layers_for(count)
        .iter()
        .filter(|d| d.0 > MIN_LAYERS && !have.contains(&d.0.to_string()))
        .map(|d| {
            format!(
                "| L{} | Refinement of an L{} detail, in a folder named for it | {} |\n",
                d.0,
                d.0 - 1,
                d.4
            )
        })
        .collect();
    if !rows.is_empty() {
        let re = rx(&L3, r"(?m)^(\| L3 \|.*\n)((?:\| L[45] \|.*\n)*)");
        text = re
            .replace(&text, |m: &Captures| format!("{}{}{rows}", &m[1], &m[2]))
            .into_owned();
    }
    if count > MIN_LAYERS {
        let sentence = format!(
            "This vault has {count} layers: L1 to L3 as above, and L4{} refine an L3 detail (the same types and word limit; a note's folder is named for its parent). `learn` writes an L3 under an L2 concept; refinements are placed by the curator.",
            if count == 5 { " and L5" } else { "" }
        );
        let re = rx(&COLD, r"(?m)^(\| Cold \|.*\n)");
        text = re
            .replace(&text, |m: &Captures| format!("{}\n{sentence}\n", &m[1]))
            .into_owned();
    }
    text
}

pub fn cmd_layers(root: &Path, a: &LayersArgs, out: &mut Vec<String>) -> R<u8> {
    let v = MVault::load(root)?;
    let have = layer_count(&v.cfg);
    let Some(to) = a.to else {
        out.push(format!(
            "{have} layers: {}",
            layers_for(have)
                .iter()
                .map(|d| format!("L{} {}", d.0, d.1))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        return Ok(0);
    };
    if to == have {
        return Err(be(format!("the vault already has {have} layers")));
    }
    if to < have {
        return Err(be(format!(
            "the vault has {have} layers and layers are only added, never removed ({to} is fewer); removing a level means deciding where every note goes, which is the curator's task"
        )));
    }
    if to > MAX_LAYERS {
        return Err(be(format!(
            "a vault has {MIN_LAYERS} to {MAX_LAYERS} layers"
        )));
    }
    let _lock = v.lock()?;
    let io = |e: std::io::Error| be(e.to_string());
    let cfg_path = root.join("_brain").join("config.json");
    let mut cfg = match std::fs::read_to_string(&cfg_path) {
        Ok(t) => pyjson::parse(&t).unwrap_or(J::Obj(vec![])),
        Err(_) => J::Obj(vec![]),
    };
    cfg.set("layers", J::Num(to.to_string()));
    state::write_durable(
        &cfg_path,
        &format!("{}\n", pyjson::dumps(&cfg, false, Some(2), false)),
    )
    .map_err(io)?;
    let tpl = root.join("_templates");
    let base = tpl.join(LAYERS[2].2);
    for d in layers_for(to) {
        if d.0 > MIN_LAYERS && tpl.is_dir() && !tpl.join(d.2).exists() {
            let text = if base.exists() {
                read_text(&base)
            } else {
                "---\nlayer: 3\n---\n\n## Content\n".to_string()
            };
            let text = text.replace("layer: 3", &format!("layer: {}", d.0));
            write_atomic(&tpl.join(d.2), &text).map_err(io)?;
        }
    }
    let agents = root.join("AGENTS.md");
    if agents.exists() {
        write_atomic(&agents, &agents_layers(&read_text(&agents), to)).map_err(io)?;
    }
    let graph = root.join(".obsidian").join("graph.json");
    if graph.exists() {
        let mut g = pyjson::parse(&read_text(&graph)).unwrap_or(J::Obj(vec![]));
        let mut groups = match g.get("colorGroups") {
            Some(J::Arr(a)) => a.clone(),
            _ => Vec::new(),
        };
        for l in MIN_LAYERS + 1..=to {
            let q = format!("[layer:{l}]");
            if !groups
                .iter()
                .any(|x| x.get("query").and_then(J::as_str) == Some(q.as_str()))
            {
                groups.push(J::Obj(vec![
                    ("query".into(), J::Str(q)),
                    (
                        "color".into(),
                        J::Obj(vec![
                            ("a".into(), J::Num("1".into())),
                            ("rgb".into(), J::Num(LAYERS[(l - 1) as usize].5.to_string())),
                        ]),
                    ),
                ]));
            }
        }
        g.set("colorGroups", J::Arr(groups));
        write_atomic(
            &graph,
            &format!("{}\n", pyjson::dumps(&g, true, Some(2), false)),
        )
        .map_err(io)?;
    }
    let base_file = root.join("_brain").join("Layers.base");
    if base_file.exists() {
        let mut text = read_text(&base_file);
        for d in layers_for(to) {
            if d.0 > MIN_LAYERS && !text.contains(&format!("note.layer == {}", d.0)) {
                let view = format!(
                    "  - type: table\n    name: {}\n    filters:\n      and:\n        - note.layer == {}\n    order:\n      - file.name\n      - type\n      - up\n      - summary\n      - status\n",
                    d.3, d.0
                );
                let marker = "  - type: table\n    name: Seeds to review";
                text = if text.contains(marker) {
                    text.replacen(marker, &format!("{view}{marker}"), 1)
                } else {
                    format!("{text}{view}")
                };
            }
        }
        write_atomic(&base_file, &text).map_err(io)?;
    }
    out.push(format!(
        "the vault now has {to} layers (was {have}): config, templates, AGENTS.md and the Obsidian files are updated; no note moved. Run `brain.py build` for the panel, then commit."
    ));
    Ok(0)
}
