//! `json.dumps` as Python writes it, for what the hub hashes and stores: `sort_keys`, `ensure_ascii=False`, the default
//! `", "` / `": "` separators (what a fingerprint is made of), and `indent=1` (what the stores' files are).
use serde_json::Value;

thread_local! {
    static ASCII: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn quote(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if !c.is_ascii() && ASCII.with(|a| a.get()) => {
                let mut b = [0u16; 2];
                for u in c.encode_utf16(&mut b) {
                    out.push_str(&format!("\\u{:04x}", u));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A number as Python prints it (`repr` of a float: `1e+16`, `1e-07`).
fn number(n: &serde_json::Number) -> String {
    let s = n.to_string();
    if n.is_f64() {
        if let Some((m, e)) = s.split_once('e') {
            let (sign, digits) = match e.strip_prefix('-') {
                Some(d) => ('-', d),
                None => ('+', e.trim_start_matches('+')),
            };
            return format!("{m}e{sign}{digits:0>2}");
        }
    }
    s
}

fn write(v: &Value, sort: bool, indent: Option<usize>, level: usize, out: &mut String) {
    let (nl, pad_in, pad_out) = match indent {
        Some(n) => (
            "\n".to_string(),
            " ".repeat(n * (level + 1)),
            " ".repeat(n * level),
        ),
        None => (String::new(), String::new(), String::new()),
    };
    let item = if indent.is_some() { "," } else { ", " };
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&number(n)),
        Value::String(s) => quote(s, out),
        Value::Array(a) if a.is_empty() => out.push_str("[]"),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(item);
                }
                out.push_str(&nl);
                out.push_str(&pad_in);
                write(x, sort, indent, level + 1, out);
            }
            out.push_str(&nl);
            out.push_str(&pad_out);
            out.push(']');
        }
        Value::Object(o) if o.is_empty() => out.push_str("{}"),
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            if sort {
                keys.sort_by(|a, b| a.chars().cmp(b.chars()));
            }
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push_str(item);
                }
                out.push_str(&nl);
                out.push_str(&pad_in);
                quote(k, out);
                out.push_str(": ");
                write(&o[k.as_str()], sort, indent, level + 1, out);
            }
            out.push_str(&nl);
            out.push_str(&pad_out);
            out.push('}');
        }
    }
}

/// `json.dumps(v, ensure_ascii=False, sort_keys=sort, indent=indent)`.
pub fn dumps(v: &Value, sort: bool, indent: Option<usize>) -> String {
    let mut out = String::new();
    write(v, sort, indent, 0, &mut out);
    out
}

/// `json.dumps(v, ensure_ascii=True, indent=indent)`: what `json.dump` writes by default (non-ASCII as `\\uXXXX`).
pub fn dumps_ascii(v: &Value, sort: bool, indent: Option<usize>) -> String {
    ASCII.with(|a| a.set(true));
    let out = dumps(v, sort, indent);
    ASCII.with(|a| a.set(false));
    out
}
