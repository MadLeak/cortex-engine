//! JSON building blocks shared by the views.
use serde_json::{json, Map, Value};

/// Rounds to 4 decimals so the bytes do not depend on the last float bits; `-0` becomes `0`.
pub fn num(x: f64) -> Value {
    let x = if x.is_finite() { x } else { 0.0 };
    let r = (x * 1e4).round() / 1e4;
    let r = if r == 0.0 { 0.0 } else { r };
    Value::from(r)
}

pub fn pair(p: [f64; 2]) -> Value {
    json!([num(p[0]), num(p[1])])
}

pub fn obj(fields: Vec<(&str, Value)>) -> Value {
    let mut m = Map::new();
    for (k, v) in fields {
        m.insert(k.to_string(), v);
    }
    Value::Object(m)
}

/// Compact JSON followed by one newline.
pub fn render(v: &Value) -> String {
    let mut s = serde_json::to_string(v).unwrap_or_else(|_| "null".into());
    s.push('\n');
    s
}
