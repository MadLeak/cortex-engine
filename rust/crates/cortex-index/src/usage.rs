//! Registro de uso (`state/usage.jsonl`): pesos con decaimiento, co-activación hebbiana y activación ACT-R
//! (puerto de `Telemetry.weights_from_log`, `coactivation_from_log` y `activation` de brain_core.py).
use crate::score::weight_key;
use cortex_core::norm;
use cortex_core::vault::Vault;
use std::collections::BTreeMap;

/// Peso de cada tipo de evento (`EVENT_WEIGHT`); los demás eventos no cuentan.
pub fn event_weight(e: &str) -> Option<f64> {
    match e {
        "activated" => Some(0.2),
        "read" => Some(1.0),
        "used" => Some(3.0),
        "validated" => Some(5.0),
        _ => None,
    }
}

/// Un acierto de lectura de la pareja en una sesión suma esto a su sinapsis.
pub const CO_READ: f64 = 0.25;
/// Cuerpos de una sesión que aún se emparejan.
pub const CO_READ_SESSION_MAX: usize = 30;
/// Exponente del decaimiento ACT-R.
pub const HOT_DECAY: f64 = 0.5;

/// Evento del registro con la hora como segundos desde 1970 (hora local ingenua, como `fromisoformat`).
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub t: f64,
    pub e: String,
    pub k: String,
    pub s: Option<String>,
    pub g: Option<String>,
    /// `false` en un crédito que no cuenta para confirmar una nota provisional.
    pub ok: bool,
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `datetime.fromisoformat` para `AAAA-MM-DD[THH:MM[:SS[.ffffff]]]`; `None` si no se entiende.
pub fn parse_instant(s: &str) -> Option<f64> {
    let (date, time) = match s.split_once(['T', ' ']) {
        Some((d, t)) => (d, Some(t)),
        None => (s, None),
    };
    let mut dp = date.split('-');
    let (y, m, d) = (
        dp.next()?.parse::<i64>().ok()?,
        dp.next()?.parse::<i64>().ok()?,
        dp.next()?.parse::<i64>().ok()?,
    );
    if dp.next().is_some() || date.len() != 10 || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let mut secs = days_from_civil(y, m, d) as f64 * 86400.0;
    if let Some(t) = time {
        let mut tp = t.split(':');
        let h = tp.next()?.parse::<f64>().ok()?;
        let mi = tp.next().map_or(Some(0.0), |x| x.parse::<f64>().ok())?;
        let se = tp.next().map_or(Some(0.0), |x| x.parse::<f64>().ok())?;
        if tp.next().is_some() {
            return None;
        }
        secs += h * 3600.0 + mi * 60.0 + se;
    }
    Some(secs)
}

/// Lee el texto de `usage.jsonl`: líneas rotas, sin hora válida o sin `k` se saltan.
pub fn parse_events(text: &str) -> Vec<Event> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Ok(serde_json::Value::Object(d)) = serde_json::from_str::<serde_json::Value>(line)
        else {
            continue;
        };
        let text_of = |f: &str| d.get(f).and_then(|v| v.as_str()).map(String::from);
        let Some(t) = text_of("t").and_then(|t| parse_instant(&t)) else {
            continue;
        };
        let Some(k) = text_of("k").filter(|k| !k.is_empty()) else {
            continue;
        };
        out.push(Event {
            t,
            e: text_of("e").unwrap_or_default(),
            k,
            s: text_of("s").filter(|s| !s.is_empty()),
            g: text_of("g").filter(|g| !g.is_empty()),
            ok: d.get("ok") != Some(&serde_json::Value::Bool(false)),
        });
    }
    out
}

/// Pesos de uso de la bóveda en `root`: lee `_brain/state/usage.jsonl` y `half_life_days` de `_brain/config.json`
/// (30 por omisión). Sin registro, solo cuentan las sinapsis entrantes.
pub fn load_weights(vault: &Vault, root: &std::path::Path, now: f64) -> BTreeMap<String, f64> {
    let text =
        crate::state::read_state_text(&root.join("_brain").join("state").join("usage.jsonl"));
    let half_life = std::fs::read_to_string(root.join("_brain").join("config.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|c| c.get("half_life_days").and_then(|h| h.as_f64()))
        .unwrap_or(30.0);
    weights_from_log(vault, &parse_events(&text), half_life, now)
}

/// Co-activación de la bóveda en `root`, con la misma vida media que `load_weights`.
pub fn load_coactivation(root: &std::path::Path, now: f64) -> BTreeMap<(String, String), f64> {
    let text =
        crate::state::read_state_text(&root.join("_brain").join("state").join("usage.jsonl"));
    let half_life = std::fs::read_to_string(root.join("_brain").join("config.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|c| c.get("half_life_days").and_then(|h| h.as_f64()))
        .unwrap_or(30.0);
    coactivation_from_log(&parse_events(&text), half_life, now)
}

/// Hora local ingenua actual, en segundos (la misma escala que `Event.t`).
pub fn now_local() -> f64 {
    // por el reloj inyectable, para que el decaimiento y las fechas de los eventos usen el mismo
    crate::state::now_naive().and_utc().timestamp() as f64
}

/// `decay` de Python: `0.5 ** (días / vida media)`.
pub fn decay(t: f64, half_life_days: f64, now: f64) -> f64 {
    let days = ((now - t) / 86400.0).max(0.0);
    0.5f64.powf(days / half_life_days)
}

/// Pesos de uso por nota (clave `weight_key`), normalizados a 1: eventos con decaimiento más medio punto
/// por cada sinapsis entrante.
pub fn weights_from_log(
    vault: &Vault,
    events: &[Event],
    half_life_days: f64,
    now: f64,
) -> BTreeMap<String, f64> {
    let mut raw: BTreeMap<&str, f64> = BTreeMap::new();
    for e in events {
        if let Some(w) = event_weight(&e.e) {
            *raw.entry(e.k.as_str()).or_insert(0.0) += w * decay(e.t, half_life_days, now);
        }
    }
    let mut incoming: BTreeMap<String, usize> = BTreeMap::new();
    for n in vault.notes.values() {
        for s in &n.body.synapses {
            *incoming.entry(norm(&s.target)).or_insert(0) += 1;
        }
    }
    let res: Vec<(String, f64)> = vault
        .notes
        .iter()
        .map(|(k, n)| {
            let key = weight_key(n);
            let v = raw.get(key.as_str()).copied().unwrap_or(0.0)
                + 0.5 * incoming.get(k).copied().unwrap_or(0) as f64;
            (key, v)
        })
        .collect();
    let mx = res.iter().map(|(_, v)| *v).fold(0.0, f64::max);
    res.into_iter()
        .map(|(k, v)| (k, if mx > 0.0 { v / mx } else { 0.0 }))
        .collect()
}

/// Co-activación por pareja ordenada: lecturas de una sesión (`CO_READ`) y usos que comparten grupo (1).
pub fn coactivation_from_log(
    events: &[Event],
    half_life_days: f64,
    now: f64,
) -> BTreeMap<(String, String), f64> {
    let pair = |a: &str, b: &str| {
        if a < b {
            (a.to_string(), b.to_string())
        } else {
            (b.to_string(), a.to_string())
        }
    };
    let mut groups: Vec<(String, f64, Vec<String>)> = Vec::new();
    let mut co: BTreeMap<(String, String), f64> = BTreeMap::new();
    let mut read: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in events {
        if e.e == "used" {
            if let Some(g) = &e.g {
                match groups.iter_mut().find(|x| &x.0 == g) {
                    Some(x) => {
                        if !x.2.contains(&e.k) {
                            x.2.push(e.k.clone());
                        }
                    }
                    None => groups.push((g.clone(), e.t, vec![e.k.clone()])),
                }
                continue;
            }
        }
        if e.e == "read" {
            if let Some(s) = &e.s {
                let seen = read.entry(s.as_str()).or_default();
                if !seen.contains(&e.k.as_str()) && seen.len() < CO_READ_SESSION_MAX {
                    for o in seen.iter() {
                        *co.entry(pair(o, &e.k)).or_insert(0.0) +=
                            CO_READ * decay(e.t, half_life_days, now);
                    }
                    seen.push(e.k.as_str());
                }
            }
        }
    }
    for (_, t, mut keys) in groups {
        let f = decay(t, half_life_days, now);
        keys.sort();
        for i in 0..keys.len() {
            for j in i + 1..keys.len() {
                *co.entry((keys[i].clone(), keys[j].clone())).or_insert(0.0) += f;
            }
        }
    }
    co
}

/// Activación base ACT-R de cada nota usada al menos una vez: `ln Σ w · max(horas, 1)^-HOT_DECAY` sobre
/// lecturas, usos y validaciones (los `activated` no cuentan; eventos futuros tampoco).
pub fn activation(events: &[Event], at: f64) -> BTreeMap<String, f64> {
    let mut acc: BTreeMap<&str, f64> = BTreeMap::new();
    for e in events {
        let w = if e.e == "activated" {
            None
        } else {
            event_weight(&e.e)
        };
        if let Some(w) = w {
            let age = (at - e.t) / 3600.0;
            if age >= 0.0 {
                *acc.entry(e.k.as_str()).or_insert(0.0) += w * age.max(1.0).powf(-HOT_DECAY);
            }
        }
    }
    acc.into_iter()
        .map(|(k, x)| (k.to_string(), x.ln()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::path::Path;

    fn golden() -> Value {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/usage.json"
        );
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    fn setup(name: &str, g: &Value) -> (Vault, Vec<Event>, f64, f64) {
        let base = if name.starts_with("synth") {
            "../../fixtures/vaults"
        } else {
            "../../../examples"
        };
        let v =
            cortex_core::vault::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(base).join(name))
                .unwrap();
        let want = &g["vaults"][name];
        let now = parse_instant(g["ref"].as_str().unwrap()).unwrap();
        (
            v,
            parse_events(want["events"].as_str().unwrap()),
            want["half_life"].as_f64().unwrap(),
            now,
        )
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-9 * b.abs().max(1.0)
    }

    #[test]
    fn weights_match_python() {
        let g = golden();
        for name in g["vaults"].as_object().unwrap().keys() {
            let (v, ev, hl, now) = setup(name, &g);
            let got = weights_from_log(&v, &ev, hl, now);
            let want = g["vaults"][name]["weights"].as_object().unwrap();
            assert_eq!(got.len(), want.len(), "{name}");
            for (k, w) in want {
                assert!(
                    close(got[k], w.as_f64().unwrap()),
                    "{name} {k}: {} vs {w}",
                    got[k]
                );
            }
        }
    }

    #[test]
    fn coactivation_matches_python() {
        let g = golden();
        for name in g["vaults"].as_object().unwrap().keys() {
            let (_, ev, hl, now) = setup(name, &g);
            let got = coactivation_from_log(&ev, hl, now);
            let want = g["vaults"][name]["co"].as_array().unwrap();
            assert_eq!(got.len(), want.len(), "{name}");
            for c in want {
                let key = (
                    c[0].as_str().unwrap().to_string(),
                    c[1].as_str().unwrap().to_string(),
                );
                assert!(close(got[&key], c[2].as_f64().unwrap()), "{name} {key:?}");
            }
        }
    }

    #[test]
    fn activation_matches_python() {
        let g = golden();
        for name in g["vaults"].as_object().unwrap().keys() {
            let (_, ev, _, now) = setup(name, &g);
            let got = activation(&ev, now);
            let want = g["vaults"][name]["activation"].as_object().unwrap();
            assert_eq!(got.len(), want.len(), "{name}");
            for (k, a) in want {
                assert!(close(got[k], a.as_f64().unwrap()), "{name} {k}");
            }
        }
    }
}
