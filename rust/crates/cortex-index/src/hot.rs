//! Memoria caliente (ACT-R): los nodos más activos, `_brain/generated/hot.md` y su historial `state/hot.jsonl`
//! (puerto de `hot_nodes`, `record_hot`, `render_hot` y `write_hot` de brain_core.py).
use crate::maint::pyjson::{self, J};
use crate::maint::{be, now_secs, MNote, MVault, R};
use crate::state;
use crate::usage::{self, Event};
use std::path::Path;

pub const HOT_MAX: usize = 8;
pub const HOT_MIN: f64 = -2.6;
pub const HOT_HOW: &str = "When a summary here answers the question, answer from it with no recall, then `brain.py credit --used \"<title>\"`; otherwise recall.";

/// Los eventos del registro de uso (`Telemetry.events`).
pub fn events_of(root: &Path) -> Vec<Event> {
    let text = crate::state::read_state_text(&state::state_dir(root).join("usage.jsonl"));
    usage::parse_events(&text)
}

/// Los `HOT_MAX` conceptos y detalles más activos por encima de `HOT_MIN`, el más caliente primero.
pub fn hot_nodes<'a>(v: &'a MVault, events: &[Event], at: f64) -> Vec<&'a MNote> {
    let act = usage::activation(events, at);
    let by_key = v.by_key();
    let mut hot: Vec<(f64, &MNote)> = act
        .iter()
        .filter(|(_, b)| **b >= HOT_MIN)
        .filter_map(|(k, b)| by_key.get(k).map(|n| (*b, *n)))
        .filter(|(_, n)| matches!(n.role(), Some("concept" | "leaf")))
        .filter(|(_, n)| !matches!(n.status().as_str(), "obsolete" | "provisional"))
        .collect();
    hot.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.k().cmp(&b.1.k())));
    hot.into_iter().take(HOT_MAX).map(|(_, n)| n).collect()
}

/// Añade el conjunto caliente a `state/hot.jsonl` si cambió.
pub fn record_hot(v: &MVault, hot: &[&MNote]) -> R<()> {
    let path = v.state_dir().join("hot.jsonl");
    let keys: Vec<String> = hot.iter().map(|n| n.key()).collect();
    // la última línea que se entiende: una marca de conflicto se salta
    let last: Option<Vec<String>> = state::read_state_text(&path)
        .lines()
        .rev()
        .find_map(|line| match pyjson::parse(line)?.get("keys")? {
            J::Arr(a) => Some(
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect(),
            ),
            _ => None,
        });
    if Some(&keys) != last.as_ref() {
        let entry = J::Obj(vec![
            ("t".into(), J::Str(state::now_iso())),
            (
                "keys".into(),
                J::Arr(keys.iter().map(|k| J::Str(k.clone())).collect()),
            ),
        ]);
        let _ = std::fs::create_dir_all(v.state_dir());
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&path)
            .map_err(|e| be(e.to_string()))?;
        std::io::Write::write_all(
            &mut f,
            format!("{}\n", pyjson::dumps(&entry, false, None, false)).as_bytes(),
        )
        .map_err(|e| be(e.to_string()))?;
    }
    Ok(())
}

/// `_brain/generated/hot.md`: solo la lista caliente, para el agente que la carga al empezar una conversación.
pub fn render_hot(v: &MVault, hot: &[&MNote]) -> String {
    let mut out = vec![
        format!("# Hot memory: {}", v.name),
        String::new(),
        format!("The nodes of your cortex needed most lately. {HOT_HOW}"),
        String::new(),
    ];
    if hot.is_empty() {
        out.push("- (none yet: recall when your cortex may know)".into());
    } else {
        out.extend(
            hot.iter()
                .map(|n| format!("- [[{}]] — {}", n.n.title, n.summary())),
        );
    }
    out.join("\n") + "\n"
}

/// Recalcula el conjunto caliente, escribe `hot.md` si cambió y lo registra. `build` y `credit` lo llaman.
pub fn write_hot_in<'a>(v: &'a MVault, events: &[Event], at: f64) -> R<Vec<&'a MNote>> {
    let hot = hot_nodes(v, events, at);
    let text = render_hot(v, &hot);
    let path = v.root.join("_brain").join("generated").join("hot.md");
    let same = std::fs::read_to_string(&path)
        .map(|t| t.replace("\r\n", "\n") == text)
        .unwrap_or(false);
    if !same {
        state::write_atomic(&path, &text).map_err(|e| be(e.to_string()))?;
    }
    record_hot(v, &hot)?;
    Ok(hot)
}

/// `write_hot` de `credit`: carga la bóveda y escribe bajo el cerrojo.
pub fn write_hot(root: &Path) -> R<Vec<String>> {
    let v = MVault::load(root)?;
    let events = events_of(root);
    let _lock = v.lock()?;
    let hot = write_hot_in(&v, &events, now_secs())?;
    Ok(hot.iter().map(|n| n.n.title.clone()).collect())
}
