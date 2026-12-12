//! Cuerpo que `recall` y `read` entregan al agente (puerto de `body_lines` y `parse_uri` de brain_core.py).
use crate::score::Scorer;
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
