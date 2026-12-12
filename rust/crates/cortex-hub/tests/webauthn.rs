//! Replays rust/fixtures/golden/webauthn.json (recorded from scripts/hub_webauthn.py by rust/tools/gen_golden_webauthn.py,
//! with openssl-made test keys): base64url, CBOR, COSE keys, ES256 and RS256 signatures (good, tampered, high-s,
//! malformed DER), registrations and assertions (origin, RP id, flags, counters, client data, attestation shapes).
//! Every case must be answered as Python answered it; a refusal Python raised as WebAuthnError must carry the same
//! words, one it raised some other way (TypeError, KeyError, UnicodeDecodeError) must be a refusal here too.
use cortex_hub::webauthn::*;
use serde_json::{json, Value};

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

/// Python's value, as the generator's `jv` writes it, back into CBOR.
fn from_jv(v: &Value) -> Cbor {
    match v {
        Value::Null => Cbor::Null,
        Value::Bool(b) => Cbor::Bool(*b),
        Value::Object(o) => {
            if let Some(i) = o.get("i") {
                Cbor::Int(s(i).parse().unwrap())
            } else if let Some(b) = o.get("b") {
                Cbor::Bytes(unhex(s(b)))
            } else if let Some(t) = o.get("s") {
                Cbor::Text(s(t).into())
            } else if let Some(a) = o.get("a") {
                Cbor::Array(a.as_array().unwrap().iter().map(from_jv).collect())
            } else {
                Cbor::Map(
                    o["m"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|kv| (from_jv(&kv[0]), from_jv(&kv[1])))
                        .collect(),
                )
            }
        }
        _ => panic!("not a jv value: {v}"),
    }
}

fn to_jv(v: &Cbor) -> Value {
    match v {
        Cbor::Null => Value::Null,
        Cbor::Bool(b) => json!(b),
        Cbor::Int(i) => json!({"i": i.to_string()}),
        Cbor::Bytes(b) => json!({"b": hex(b)}),
        Cbor::Text(t) => json!({"s": t}),
        Cbor::Array(a) => json!({"a": a.iter().map(to_jv).collect::<Vec<_>>()}),
        Cbor::Map(m) => {
            json!({"m": m.iter().map(|(k, v)| json!([to_jv(k), to_jv(v)])).collect::<Vec<_>>()})
        }
    }
}

/// The answer a case wants, checked against ours: `got` is Ok(value) or Err(message).
fn check(case: &Value, got: Result<Value, String>) -> Option<String> {
    let want = &case["want"];
    let label = format!("{} {} {}", case["fn"], case["tag"], case["args"]);
    match (want.get("ok"), want.get("err"), got) {
        (Some(ok), _, Ok(v)) if *ok == v => None,
        (Some(ok), _, Ok(v)) => Some(format!("{label}: want {ok}, got {v}")),
        (Some(ok), _, Err(e)) => Some(format!("{label}: want {ok}, refused: {e}")),
        (_, Some(e), Ok(v)) => Some(format!("{label}: want refusal {e}, got {v}")),
        (_, Some(e), Err(m)) => (s(&e[0]) == "WebAuthnError" && s(&e[1]) != m)
            .then(|| format!("{label}: want '{}', got '{m}'", s(&e[1]))),
        _ => Some(format!("{label}: malformed case")),
    }
}

fn r<T>(v: Result<T, WebAuthnError>, f: impl FnOnce(T) -> Value) -> Result<Value, String> {
    v.map(f).map_err(|e| e.0)
}

#[test]
fn the_rust_passkeys_answer_what_python_does() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/webauthn.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let mut failures = Vec::new();
    let mut counts = std::collections::BTreeMap::new();
    for c in g["cases"].as_array().unwrap() {
        let f = s(&c["fn"]);
        *counts.entry(f.to_string()).or_insert(0) += 1;
        let got = match f {
            "unb64u" => r(unb64u_str(s(&c["args"][0])), |b| json!(hex(&b))),
            "unb64u_value" => {
                // None, an int, bytes and a list are not strings: each is refused
                let v = json!(5);
                let given = (s(&c["kind"]) != "NoneType").then_some(&v);
                r(unb64u(given), |b| json!(hex(&b)))
            }
            "cbor" | "cbor_at" => {
                let at = c["args"].get(1).map_or(0, |n| n.as_u64().unwrap() as usize);
                r(
                    cbor_decode(&unhex(s(&c["args"][0])), at, 0),
                    |(v, end)| json!({"v": to_jv(&v), "end": end}),
                )
            }
            "cose_key" => r(cose_key(&from_jv(&c["args"][0])), |k| k),
            "verify" => r(
                verify(&c["key"], &unhex(s(&c["msg"])), &unhex(s(&c["sig"]))),
                |b| json!(b),
            ),
            "registration" => r(
                verify_registration(&c["cred"], s(&c["challenge"]), s(&c["origin"]), s(&c["rp"])),
                |reg| reg.to_value(),
            ),
            "assertion" => r(
                verify_assertion(
                    &c["cred"],
                    &c["stored"],
                    s(&c["challenge"]),
                    s(&c["origin"]),
                    s(&c["rp"]),
                ),
                |n| json!(n),
            ),
            other => panic!("unknown case {other}"),
        };
        if let Some(m) = check(c, got) {
            failures.push(m);
        }
    }
    assert!(
        failures.is_empty(),
        "{} of the cases differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
    for f in [
        "unb64u",
        "cbor",
        "cose_key",
        "verify",
        "registration",
        "assertion",
    ] {
        assert!(
            counts.get(f).copied().unwrap_or(0) > 10,
            "{f} cases: {counts:?}"
        );
    }
}

#[test]
fn the_helpers_hold_their_own() {
    assert_eq!(b64u(&[0xfb, 0xff, 0x00]), "-_8A");
    assert_eq!(b64u(b""), "");
    assert_eq!(unb64u_str("-_8A").unwrap(), vec![0xfb, 0xff, 0x00]);
    assert_eq!(py_repr(&json!("it's")), "\"it's\"");
    assert_eq!(py_repr(&json!(null)), "None");
}
