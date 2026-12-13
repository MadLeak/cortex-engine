//! `log_activity` de brain_core.py: el flujo efímero de señales del panel, `_brain/state/activity.js`
//! (un script, no JSON: una página abierta desde disco carga scripts pero no lee archivos).
use crate::maint::pyjson::{self, J};
use crate::state;
use std::collections::HashMap;
use std::path::Path;

pub const ACTIVITY_PREFIX: &str = "window.BRAIN_ACTIVITY = ";
pub const ACTIVITY_MAX: usize = 400;
pub const PHASE_TITLES: usize = 60;
const QUERY_CHARS: usize = 160;

/// Clave de peso -> `(título, capa)` de cada nota (`Vault.by_key`).
pub type Titles = HashMap<String, (String, Option<i64>)>;

/// Los títulos de la bóveda en `root` (vacío si no se puede leer).
pub fn titles_of(root: &Path) -> Titles {
    match crate::snapshot::load_vault(root) {
        Ok(v) => v
            .notes
            .values()
            .map(|n| (crate::score::weight_key(n), (n.title.clone(), n.layer())))
            .collect(),
        Err(_) => Titles::new(),
    }
}

/// Eventos ya escritos en `activity.js` (vacío si falta o está roto).
fn existing(path: &Path) -> Vec<J> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let body = text
        .strip_prefix(ACTIVITY_PREFIX)
        .unwrap_or("")
        .trim_end()
        .trim_end_matches(';');
    match pyjson::parse(body) {
        Some(J::Obj(o)) => match o.into_iter().find(|(k, _)| k == "events") {
            Some((_, J::Arr(list))) => list,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Añade eventos (cada uno recibe su `i` al final) y reescribe el archivo con los últimos `ACTIVITY_MAX`.
/// `make` recibe la hora `t` y devuelve los eventos sin `i`.
pub fn append(
    root: &Path,
    vault_name: &str,
    make: impl FnOnce(&str) -> Vec<Vec<(String, J)>>,
) -> std::io::Result<()> {
    let path = state::state_dir(root).join("activity.js");
    let mut events = existing(&path);
    let mut seq = events
        .last()
        .and_then(|e| match e.get("i") {
            Some(J::Num(n)) => n.parse::<i64>().ok(),
            _ => None,
        })
        .unwrap_or(0);
    let t = state::now_iso();
    for mut e in make(&t) {
        seq += 1;
        e.push(("i".into(), J::Num(seq.to_string())));
        events.push(J::Obj(e));
    }
    let skip = events.len().saturating_sub(ACTIVITY_MAX);
    let data = J::Obj(vec![
        ("vault".into(), J::Str(vault_name.into())),
        ("updated".into(), J::Str(t)),
        ("events".into(), J::Arr(events[skip..].to_vec())),
    ]);
    state::write_atomic(
        &path,
        &format!(
            "{ACTIVITY_PREFIX}{};\n",
            pyjson::dumps(&data, false, None, true)
        ),
    )
}

fn session_json(session: Option<&str>) -> J {
    session.map_or(J::Null, |s| J::Str(s.into()))
}

/// `log_activity` sin fase: una señal `recall` si hay consulta y una señal por nota conocida.
pub fn log_activity(
    root: &Path,
    vault_name: &str,
    event: &str,
    keys: &[String],
    session: Option<&str>,
    query: Option<&str>,
    titles: &Titles,
) -> std::io::Result<()> {
    append(root, vault_name, |t| {
        let mut new = Vec::new();
        if let Some(q) = query {
            new.push(vec![
                ("t".to_string(), J::Str(t.into())),
                ("s".into(), session_json(session)),
                ("e".into(), J::Str("recall".into())),
                ("q".into(), J::Str(q.chars().take(QUERY_CHARS).collect())),
                ("n".into(), J::Num(keys.len().to_string())),
            ]);
        }
        for k in keys {
            if let Some((title, layer)) = titles.get(k) {
                new.push(vec![
                    ("t".to_string(), J::Str(t.into())),
                    ("s".into(), session_json(session)),
                    ("e".into(), J::Str(event.into())),
                    ("title".into(), J::Str(title.clone())),
                    (
                        "layer".into(),
                        layer.map_or(J::Null, |l| J::Num(l.to_string())),
                    ),
                ]);
            }
        }
        new
    })
}

/// `log_activity` de una fase del ciclo de vida (`brain.py activity`): un evento con sus campos y los títulos tocados.
pub fn log_phase(
    root: &Path,
    vault_name: &str,
    event: &str,
    keys: &[String],
    titles: &Titles,
    phase: &[(String, J)],
) -> std::io::Result<()> {
    append(root, vault_name, |t| {
        let names: Vec<&String> = keys
            .iter()
            .filter_map(|k| titles.get(k).map(|x| &x.0))
            .collect();
        let mut e: Vec<(String, J)> = vec![
            ("t".into(), J::Str(t.into())),
            ("s".into(), J::Null),
            ("e".into(), J::Str(event.into())),
        ];
        e.extend(phase.iter().cloned());
        if !names.is_empty() {
            e.push((
                "titles".into(),
                J::Arr(
                    names
                        .iter()
                        .take(PHASE_TITLES)
                        .map(|t| J::Str((*t).clone()))
                        .collect(),
                ),
            ));
            e.push(("n".into(), J::Num(names.len().to_string())));
        }
        vec![e]
    })
}
