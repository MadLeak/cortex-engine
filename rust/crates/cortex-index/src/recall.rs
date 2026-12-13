//! Cuerpo que `recall` y `read` entregan al agente (puerto de `body_lines` y `parse_uri` de brain_core.py).
use crate::score::Scorer;
use crate::traverse;
use cortex_core::note::Fm;
use cortex_core::vault::VaultNote;
use regex::Regex;
use std::sync::OnceLock;

/// Tamaño mínimo de cuerpo (caracteres) a partir del cual se intenta un extracto.
pub const EXCERPT_MIN: usize = 600;
/// Tamaño máximo del cuerpo entregado (caracteres).
pub const MAX_BODY: usize = 2000;

/// Decodifica `%XX` como `urllib.parse.unquote` (UTF-8, los inválidos se dejan tal cual).
fn unquote(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `(bóveda, archivo)` de un enlace `obsidian://open?vault=…&file=…`.
pub fn parse_uri(uri: &str) -> Option<(String, String)> {
    static URI_RE: OnceLock<Regex> = OnceLock::new();
    let re = URI_RE.get_or_init(|| {
        Regex::new(r#"obsidian://open\?vault=([^&\s"']+)&file=([^\s"'&\]]+)"#)
            .expect("valid uri regex")
    });
    let m = re.captures(uri)?;
    Some((unquote(&m[1]), unquote(&m[2])))
}

/// Cuerpo a entregar: sin comentarios, con extracto si la consulta lo permite y truncado al tamaño atómico.
/// Devuelve las líneas y si se entregó un extracto (la nota queda "excerpted" en la sesión).
pub fn body_lines(sc: &Scorer, n: &VaultNote, query: &str) -> (Vec<String>, bool) {
    static COMMENT_RE: OnceLock<Regex> = OnceLock::new();
    static BLANKS_RE: OnceLock<Regex> = OnceLock::new();
    let comment =
        COMMENT_RE.get_or_init(|| Regex::new(r"(?s)%%.*?%%").expect("valid comment regex"));
    let blanks = BLANKS_RE.get_or_init(|| Regex::new(r"\n{3,}").expect("valid blank regex"));
    let body = comment.replace_all(&n.text, "");
    let mut body = blanks.replace_all(body.trim(), "\n\n").into_owned();
    let mut note = None;
    let mut excerpted = false;
    if !query.is_empty() && body.chars().count() > EXCERPT_MIN {
        let (text, kept, total) = sc.excerpt(query, &body);
        if kept < total {
            body = text;
            note = Some(format!(
                "# excerpt: {kept} of {total} lines · read --full for the rest"
            ));
            excerpted = true;
        }
    }
    if body.chars().count() > MAX_BODY {
        let cut: String = body.chars().take(MAX_BODY).collect();
        body = format!(
            "{}\n[truncated: the node exceeds the atomic size — propose atomizing it]",
            cut.trim_end()
        );
    }
    let mut out = Vec::new();
    if n.status() == "provisional" {
        let by = match n.fm.get("learned_by") {
            Some(Fm::Str(s)) if !s.is_empty() => s.clone(),
            _ => "an agent".to_string(),
        };
        let created = match n.fm.get("created") {
            Some(Fm::Str(s)) => s.clone(),
            Some(Fm::Int(i)) => i.to_string(),
            _ => "None".to_string(),
        };
        out.push(format!(
            "# provisional: learned by {by} on {created}, not yet confirmed by use; verify before relying on it"
        ));
    }
    if let Some(Fm::List(ext)) = n.fm.get("external") {
        let refs: Vec<String> = ext
            .iter()
            .filter_map(|x| match x {
                Fm::Str(s) => parse_uri(s),
                _ => None,
            })
            .map(|(a, b)| format!("{a}::{b}"))
            .collect();
        if !refs.is_empty() {
            out.push(format!("external: {}", refs.join("; ")));
        }
    }
    out.push(body);
    if let Some(n) = note {
        out.push(n);
    }
    (out, excerpted)
}

/// Opciones de `recall`.
#[derive(Debug, Clone, Default)]
pub struct RecallOpts {
    pub mode: Option<String>,
    pub session: Option<String>,
    pub by: Option<String>,
    pub no_body: bool,
    /// `--all`: también las bóvedas hermanas de `config.json` (`siblings`), cada una con su propia sección.
    pub all: bool,
    /// No leer ni escribir la instantánea (`--no-snapshot`): carga e indexa desde los Markdown.
    pub no_snapshot: bool,
    pub host: Option<String>,
}

/// Sistema en que corre el agente: `CORTEX_SYSTEM`, el `system` de config.json o el detectado.
pub fn host_system(root: &std::path::Path) -> String {
    if let Ok(s) = std::env::var("CORTEX_SYSTEM") {
        if !s.trim().is_empty() {
            return s.trim().to_lowercase();
        }
    }
    let cfg = std::fs::read_to_string(root.join("_brain").join("config.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if let Some(s) = cfg
        .as_ref()
        .and_then(|c| c.get("system"))
        .and_then(|s| s.as_str())
    {
        if !s.is_empty() {
            return s.trim().to_lowercase();
        }
    }
    if cfg!(windows) {
        return "windows".into();
    }
    if cfg!(target_os = "macos") {
        return "macos".into();
    }
    // brain_core.host_system: the ID= line of /etc/os-release (debian, ubuntu, alpine...), else "linux"
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                l.strip_prefix("ID=")
                    .map(|v| v.trim().trim_matches('"').to_lowercase())
            })
        })
        .unwrap_or_else(|| "linux".into())
}

/// Suma `amount` tokens leídos de la nota `key` en `state/tokens_read.json`.
fn add_tokens_read(root: &std::path::Path, key: &str, amount: usize) -> Result<(), String> {
    use serde_json::{Map, Value};
    let path = crate::state::state_dir(root).join("tokens_read.json");
    let mut totals: Map<String, Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let cur = totals.get(key).and_then(Value::as_i64).unwrap_or(0);
    totals.insert(key.to_string(), Value::from(cur + amount as i64));
    // json.dumps(sort_keys=True)
    let sorted: std::collections::BTreeMap<_, _> = totals.into_iter().collect();
    let text = crate::state::dumps(&Value::Object(sorted.into_iter().collect()));
    crate::state::write_atomic(&path, &text).map_err(|e| e.to_string())
}

/// `siblings` de `config.json` en el orden en que está escrito: `(nombre, ruta relativa)`.
pub fn config_siblings(root: &std::path::Path) -> Vec<(String, String)> {
    use crate::maint::pyjson::{self, J};
    let cfg = std::fs::read_to_string(root.join("_brain").join("config.json"))
        .ok()
        .and_then(|t| pyjson::parse(&t));
    match cfg.as_ref().and_then(|c| c.get("siblings")) {
        Some(J::Obj(o)) => o
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    match v {
                        J::Str(s) => s.clone(),
                        J::Null => "None".into(),
                        J::Bool(b) => if *b { "True" } else { "False" }.into(),
                        J::Num(n) => n.clone(),
                        other => pyjson::dumps(other, false, None, false),
                    },
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `(root / rel).resolve()` sin exigir que exista: `.` y `..` resueltos con las rutas, no con el disco.
pub fn resolve_rel(root: &std::path::Path, rel: &str) -> std::path::PathBuf {
    let joined = root.join(rel);
    if let Ok(p) = joined.canonicalize() {
        let s = p.to_string_lossy().into_owned();
        // Windows: `canonicalize` devuelve la forma `\\?\C:\...`
        return std::path::PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s));
    }
    let mut out = std::path::PathBuf::new();
    for c in joined.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Las secciones de `recall --all`: por cada hermana de `config.json`, sus mejores firmas con medio presupuesto
/// de líneas y caracteres y sin contexto, o la razón por la que no se pudo leer.
fn sibling_sections(
    root: &std::path::Path,
    query: &str,
    mode: &traverse::Mode,
    _host: &str,
) -> Vec<String> {
    let mut out = Vec::new();
    for (name, rel) in config_siblings(root) {
        let path = resolve_rel(root, &rel);
        if !path.is_dir() {
            out.push(format!(
                "# sibling vault \"{name}\" does not exist at {}",
                path.display()
            ));
            continue;
        }
        let Ok((h, pre)) = crate::snapshot::load_or_build(&path) else {
            out.push(format!("# cannot read {}", path.display()));
            continue;
        };
        let host = host_system(&path);
        let now = crate::usage::now_local();
        let weights = crate::usage::load_weights(&h, &path, now);
        let max_layer = h
            .notes
            .values()
            .filter_map(|n| n.layer())
            .max()
            .unwrap_or(3)
            .clamp(3, 5);
        let sc = Scorer::with_prebuilt(&h, &path, &host, max_layer, pre);
        let ranked = sc.score(query, &weights);
        let sub = traverse::Mode {
            top: mode.top,
            expand: 0,
            neighbors: mode.neighbors,
            hops: mode.hops,
            lines: (mode.lines / 2).max(4),
            chars: (mode.chars / 2).max(500),
        };
        let (lines, _) = traverse::traverse(
            &h,
            &host,
            &ranked,
            &sub,
            &weights,
            &Default::default(),
            &format!("{{{name}}} "),
        );
        if !lines.is_empty() {
            out.push(format!(
                "# sibling vault {name} (read it with its own brain.py):"
            ));
            out.extend(lines);
        }
    }
    out
}

/// `cortex recall`: sesión, contexto de las respuestas, cuerpo de la ganadora si la puerta lo permite,
/// presupuesto y registro de lo activado. Devuelve las líneas a imprimir.
pub fn run(root: &std::path::Path, query: &str, opts: &RecallOpts) -> Result<Vec<String>, String> {
    use crate::state::{self, Sessions};
    use serde_json::Value;
    let (v, pre) = if opts.no_snapshot {
        let v = cortex_core::vault::load(root)
            .map_err(|e| format!("no se pudo leer {}: {e}", root.display()))?;
        let pre = crate::score::Prebuilt::build(&v, root);
        (v, pre)
    } else {
        crate::snapshot::load_or_build(root)
            .map_err(|e| format!("no se pudo leer {}: {e}", root.display()))?
    };
    let host = opts.host.clone().unwrap_or_else(|| host_system(root));
    let ses = Sessions::new(root).with_titles(state::titles_by_key(&v));
    let mut out = Vec::new();
    let sid = match &opts.session {
        Some(s) => s.clone(),
        None => {
            let (sid, notes) = ses.auto(opts.mode.as_deref(), true, opts.by.as_deref())?;
            out.extend(notes);
            sid
        }
    };
    let mut data = ses.load(&sid)?;
    let sess_mode = data
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("normal")
        .to_string();
    let mode_name = match &opts.mode {
        Some(m) => m.clone(),
        None => sess_mode.clone(),
    };
    let mode = state::mode(&mode_name).ok_or_else(|| format!("unknown mode \"{mode_name}\""))?;
    let have = state::mode(&sess_mode).unwrap_or(mode);
    if mode.bodies > have.bodies {
        return Err(format!(
            "the session is in {sess_mode} mode; deep mode is used in a deep session (subagent)"
        ));
    }
    let queries = data.get("queries").and_then(Value::as_u64).unwrap_or(0);
    if queries >= u64::from(mode.queries) {
        return Err(format!(
            "limit of {} queries in this session: answer with what you have",
            mode.queries
        ));
    }
    data.insert("queries".into(), (queries + 1).into());
    data.insert("query_bodies".into(), 0.into());
    data.insert("query".into(), query.into());
    ses.save(&sid, &data)?;
    let now = crate::usage::now_local();
    let weights = crate::usage::load_weights(&v, root, now);
    let co = crate::usage::load_coactivation(root, now);
    let max_layer = v
        .notes
        .values()
        .filter_map(|n| n.layer())
        .max()
        .unwrap_or(3)
        .clamp(3, 5);
    let sc = Scorer::with_prebuilt(&v, root, &host, max_layer, pre);
    let ranked = sc.score(query, &weights);
    let tmode = traverse::Mode {
        top: mode.top as usize,
        expand: mode.expand as usize,
        neighbors: mode.neighbors as usize,
        hops: mode.hops as usize,
        lines: mode.lines as usize,
        chars: mode.chars as usize,
    };
    let (lines, primary) = traverse::traverse(&v, &host, &ranked, &tmode, &weights, &co, "");
    let vault_name = std::fs::read_to_string(root.join("_brain").join("config.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|c| c.get("vault").and_then(Value::as_str).map(String::from))
        .unwrap_or_else(|| {
            root.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    out.push(format!(
        "# recall \"{query}\" · vault {vault_name} · system {host} · mode {mode_name} · {} signatures",
        primary.len()
    ));
    let searched = sc.translated_query(query);
    if searched != query {
        out.push(format!("# searched as: {searched}"));
    }
    if lines.is_empty() {
        out.push("# no matches. Orientation (L1):".to_string());
        let mut doms: Vec<&VaultNote> = v
            .notes
            .values()
            .filter(|n| {
                n.layer() == Some(1) && n.up().is_some_and(|u| cortex_core::norm(&u) == "map")
            })
            .collect();
        doms.sort_by(|a, b| {
            let wa = weights
                .get(&crate::score::weight_key(a))
                .copied()
                .unwrap_or(0.0);
            let wb = weights
                .get(&crate::score::weight_key(b))
                .copied()
                .unwrap_or(0.0);
            wb.partial_cmp(&wa).unwrap_or(std::cmp::Ordering::Equal)
        });
        for n in doms.into_iter().take(8) {
            out.push(format!("[L1] {} — {}", n.title, n.summary()));
        }
    } else {
        out.extend(lines);
    }
    if opts.all {
        out.extend(sibling_sections(root, query, &tmode, &host));
    }
    let total_bodies = data
        .get("total_bodies")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if !ranked.is_empty() && !opts.no_body && total_bodies < u64::from(mode.session_bodies) {
        let n = &v.notes[&ranked[0].1];
        let key = crate::score::weight_key(n);
        let (p, cov) = sc.gate_probability(query, &ranked);
        let visited: Vec<String> = data
            .get("visited")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let solid = matches!(n.layer(), Some(2) | Some(3))
            && matches!(n.status().as_str(), "seed" | "consolidated");
        if solid && !visited.contains(&key) && p >= crate::score::GATE_THRESHOLD {
            let other = if crate::score::foreign(n, &host) {
                format!(
                    " · {} ONLY, not this {host}",
                    crate::score::node_systems(n).join("/").to_uppercase()
                )
            } else {
                String::new()
            };
            out.push(format!(
                "# answer: [L{}] {} ({}) · {}{other} · {:.0}% likely the answer; its title and summary cover {:.0}% of the question",
                n.layer().unwrap_or(0),
                n.title,
                n.rel.replace('\\', "/"),
                n.status(),
                p * 100.0,
                cov * 100.0
            ));
            let (given, excerpted) = body_lines(&sc, n, query);
            let amount = cortex_core::count_tokens(&given.join("\n"));
            out.extend(given);
            if excerpted {
                let ex = data
                    .entry("excerpted")
                    .or_insert_with(|| Value::Array(vec![]));
                if let Some(a) = ex.as_array_mut() {
                    a.push(key.clone().into());
                }
                let et = data
                    .entry("excerpt_tokens")
                    .or_insert_with(|| Value::Object(Default::default()));
                if let Some(o) = et.as_object_mut() {
                    o.insert(key.clone(), amount.into());
                }
            }
            let read = data.get("tokens_read").and_then(Value::as_u64).unwrap_or(0) + amount as u64;
            data.insert("tokens_read".into(), read.into());
            add_tokens_read(root, &key, amount)?;
            if let Some(a) = data.get_mut("visited").and_then(Value::as_array_mut) {
                a.push(key.clone().into());
            }
            let qb = data
                .get("query_bodies")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                + 1;
            let tb = total_bodies + 1;
            data.insert("query_bodies".into(), qb.into());
            data.insert("total_bodies".into(), tb.into());
            ses.save(&sid, &data)?;
            state::record(
                root,
                "read",
                std::slice::from_ref(&key),
                Some(&sid),
                None,
                &Default::default(),
            )?;
            out.push(format!(
                "# budget: {qb}/{} query · {tb}/{} session · {read} tok read",
                mode.bodies, mode.session_bodies
            ));
        }
    }
    let total_bodies = data
        .get("total_bodies")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let left = u64::from(mode.session_bodies).saturating_sub(total_bodies);
    out.push(format!(
        "# read: brain.py read \"<Title>\" · max {} bodies in this query · {left} left in the session",
        mode.bodies
    ));
    let keys: Vec<String> = primary
        .iter()
        .map(|k| crate::score::weight_key(&v.notes[k]))
        .collect();
    // la consulta solo va al panel (`log_activity`), no a usage.jsonl
    state::record_q(
        root,
        "activated",
        &keys,
        Some(&sid),
        None,
        &Default::default(),
        Some(query),
    )?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortex_core::note::Fm;
    use serde_json::Value;
    use std::path::Path;

    #[test]
    fn body_matches_python() {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/body.json"
        );
        let g: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        for (name, want) in g.as_object().unwrap() {
            let base = if name.starts_with("synth") {
                "../../fixtures/vaults"
            } else {
                "../../../examples"
            };
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(base).join(name);
            let mut v = cortex_core::vault::load(&root).unwrap();
            for (k, over) in want["notes"].as_object().unwrap() {
                let n = v.notes.get_mut(k).unwrap();
                n.text = over["body"].as_str().unwrap().to_string();
                for (fk, fv) in over["fm"].as_object().unwrap() {
                    let val = match fv {
                        Value::String(s) => Fm::Str(s.clone()),
                        Value::Array(a) => Fm::List(
                            a.iter()
                                .map(|x| Fm::Str(x.as_str().unwrap().to_string()))
                                .collect(),
                        ),
                        _ => continue,
                    };
                    n.fm.insert(fk.clone(), val);
                }
            }
            let sc = Scorer::new(&v, &root, "linux", 3);
            for c in want["cases"].as_array().unwrap() {
                let (k, q) = (c["k"].as_str().unwrap(), c["q"].as_str().unwrap());
                let (lines, excerpted) = body_lines(&sc, &v.notes[k], q);
                let want_lines: Vec<&str> = c["lines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| l.as_str().unwrap())
                    .collect();
                assert_eq!(lines, want_lines, "{name} {k} {q:?}");
                assert_eq!(
                    excerpted,
                    c["excerpted"].as_bool().unwrap(),
                    "{name} {k} {q:?}"
                );
            }
        }
    }
}
