//! Passkeys (WebAuthn Level 3) for the hub: verification, never signing. Ported from scripts/hub_webauthn.py;
//! rust/crates/cortex-hub/tests/webauthn.rs replays what Python answered (rust/tools/gen_golden_webauthn.py), openssl
//! signatures included.
//!
//! The browser's authenticator signs; the hub checks. ES256 (ECDSA on P-256 with SHA-256, COSE -7: phones, password
//! managers, security keys) and RS256 (RSASSA-PKCS1-v1_5 with SHA-256, COSE -257: Windows Hello). Verification uses only
//! public values. Registration asks for no attestation ("none"): the maker of the authenticator is not checked, only
//! that the person proved presence and verification (the UP and UV flags) on this site (RP ID hash and origin).
//!
//! The curve arithmetic is the `p256` crate's (pure Rust, RustCrypto); the RSA public-key operation is `num-bigint`'s
//! `modpow`. Python did both by hand. Everything around them (CBOR, COSE, DER, the ceremonies and their messages) is
//! a port, byte for byte.
use num_bigint::BigUint;
use p256::ecdsa::signature::hazmat::PrehashVerifier;
use p256::ecdsa::{Signature, VerifyingKey};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub const ES256: i64 = -7;
pub const RS256: i64 = -257;
pub const ALGS: [i64; 2] = [ES256, RS256];
pub const UP: u8 = 0x01;
pub const UV: u8 = 0x04;
pub const AT: u8 = 0x40;

/// DER prefix of a SHA-256 DigestInfo (RFC 8017, 9.2 note 1).
const SHA256_INFO: [u8; 19] = [
    0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05,
    0x00, 0x04, 0x20,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAuthnError(pub String);

impl std::fmt::Display for WebAuthnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for WebAuthnError {}

type Res<T> = Result<T, WebAuthnError>;

fn err<T>(msg: impl Into<String>) -> Res<T> {
    Err(WebAuthnError(msg.into()))
}

// -- base64url
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn b64u(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for chunk in b.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |a, (i, &x)| a | (x as u32) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// Python's `base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))`, quirks and all: characters outside the alphabet
/// are skipped, '+' and '/' are taken for '-' and '_', and a pad that completes a quad ends the input.
pub fn unb64u_str(s: &str) -> Res<Vec<u8>> {
    if !s.is_ascii() {
        return err("bad base64url");
    }
    let mut data = s.as_bytes().to_vec();
    let fill = (4 - data.len() % 4) % 4;
    data.extend(std::iter::repeat_n(b'=', fill));
    let (mut out, mut left, mut quad, mut pads) = (Vec::new(), 0u8, 0u8, 0u8);
    for &c in &data {
        if c == b'=' {
            if quad >= 2 {
                pads += 1;
                if quad + pads >= 4 {
                    return Ok(out);
                }
            }
            continue;
        }
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => continue,
        };
        pads = 0;
        match quad {
            0 => {
                quad = 1;
                left = v;
            }
            1 => {
                quad = 2;
                out.push(left << 2 | v >> 4);
                left = v & 0xf;
            }
            2 => {
                quad = 3;
                out.push(left << 4 | v >> 2);
                left = v & 3;
            }
            _ => {
                quad = 0;
                out.push(left << 6 | v);
                left = 0;
            }
        }
    }
    if quad != 0 {
        return err("bad base64url");
    }
    Ok(out)
}

/// `unb64u` of a JSON value: it must be a string.
pub fn unb64u(v: Option<&Value>) -> Res<Vec<u8>> {
    match v {
        Some(Value::String(s)) => unb64u_str(s),
        _ => err("a base64url string"),
    }
}

// -- CBOR (RFC 8949): the subset authenticators send
#[derive(Debug, Clone, PartialEq)]
pub enum Cbor {
    Int(i128),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<Cbor>),
    Map(Vec<(Cbor, Cbor)>),
    Bool(bool),
    Null,
}

impl Cbor {
    /// Python compares True with 1 and False with 0, so a map keeps one entry for both.
    fn num(&self) -> Option<i128> {
        match self {
            Cbor::Int(i) => Some(*i),
            Cbor::Bool(b) => Some(*b as i128),
            _ => None,
        }
    }

    fn same_key(&self, other: &Cbor) -> bool {
        match (self.num(), other.num()) {
            (Some(a), Some(b)) => a == b,
            _ => self == other,
        }
    }

    /// The value under an integer key of a map.
    pub fn get(&self, key: i128) -> Option<&Cbor> {
        match self {
            Cbor::Map(m) => m.iter().find(|(k, _)| k.num() == Some(key)).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The value under a text key of a map.
    pub fn get_text(&self, key: &str) -> Option<&Cbor> {
        match self {
            Cbor::Map(m) => m
                .iter()
                .find(|(k, _)| matches!(k, Cbor::Text(t) if t == key))
                .map(|(_, v)| v),
            _ => None,
        }
    }
}

/// (value, next offset). Maps, arrays, integers, byte and text strings, tags (skipped), true, false, null.
pub fn cbor_decode(data: &[u8], i: usize, depth: usize) -> Res<(Cbor, usize)> {
    if depth > 16 {
        return err("CBOR nested too deep");
    }
    if i >= data.len() {
        return err("CBOR cut short");
    }
    let first = data[i];
    let (major, info) = (first >> 5, first & 0x1f);
    let mut i = i + 1;
    let arg: u64 = if info < 24 {
        info as u64
    } else if (24..=27).contains(&info) {
        let size = 1usize << (info - 24);
        if i + size > data.len() {
            return err("CBOR cut short");
        }
        let a = data[i..i + size]
            .iter()
            .fold(0u64, |a, &b| a << 8 | b as u64);
        i += size;
        a
    } else {
        return err("CBOR indefinite lengths are not used here");
    };
    match major {
        0 => Ok((Cbor::Int(arg as i128), i)),
        1 => Ok((Cbor::Int(-1 - arg as i128), i)),
        2 | 3 => {
            let end = i as u128 + arg as u128;
            if end > data.len() as u128 {
                return err("CBOR cut short");
            }
            let raw = &data[i..end as usize];
            if major == 2 {
                Ok((Cbor::Bytes(raw.to_vec()), end as usize))
            } else {
                match std::str::from_utf8(raw) {
                    Ok(t) => Ok((Cbor::Text(t.to_string()), end as usize)),
                    Err(_) => err("CBOR text is not UTF-8"),
                }
            }
        }
        4 => {
            let mut out = Vec::new();
            for _ in 0..arg {
                let (v, n) = cbor_decode(data, i, depth + 1)?;
                out.push(v);
                i = n;
            }
            Ok((Cbor::Array(out), i))
        }
        5 => {
            let mut out: Vec<(Cbor, Cbor)> = Vec::new();
            for _ in 0..arg {
                let (k, n) = cbor_decode(data, i, depth + 1)?;
                let (v, n) = cbor_decode(data, n, depth + 1)?;
                i = n;
                if matches!(k, Cbor::Array(_) | Cbor::Map(_)) {
                    return err("CBOR map key is not hashable");
                }
                match out.iter_mut().find(|(ek, _)| ek.same_key(&k)) {
                    Some(slot) => slot.1 = v,
                    None => out.push((k, v)),
                }
            }
            Ok((Cbor::Map(out), i))
        }
        6 => cbor_decode(data, i, depth + 1),
        7 if (20..=22).contains(&info) => Ok((
            match info {
                20 => Cbor::Bool(false),
                21 => Cbor::Bool(true),
                _ => Cbor::Null,
            },
            i,
        )),
        _ => err("CBOR value not used here"),
    }
}

// -- keys
fn bytes_of(v: Option<&Cbor>) -> Option<&[u8]> {
    match v {
        Some(Cbor::Bytes(b)) => Some(b),
        _ => None,
    }
}

fn bit_length(b: &[u8]) -> usize {
    match b.iter().position(|&x| x != 0) {
        None => 0,
        Some(p) => (b.len() - p) * 8 - b[p].leading_zeros() as usize,
    }
}

/// The point (x, y) of two big-endian numbers of any length, when it is on P-256.
fn point(x: &[u8], y: &[u8]) -> Option<VerifyingKey> {
    let pad = |v: &[u8]| -> Option<[u8; 32]> {
        let v = &v[v.iter().position(|&b| b != 0).unwrap_or(v.len())..];
        if v.len() > 32 {
            return None;
        }
        let mut out = [0u8; 32];
        out[32 - v.len()..].copy_from_slice(v);
        Some(out)
    };
    let (x, y) = (pad(x)?, pad(y)?);
    let mut sec1 = vec![4u8];
    sec1.extend_from_slice(&x);
    sec1.extend_from_slice(&y);
    VerifyingKey::from_sec1_bytes(&sec1).ok()
}

/// A COSE public key as kept in users.json: `{"alg", "x", "y"}` for ES256 or `{"alg", "n", "e"}` for RS256.
pub fn cose_key(m: &Cbor) -> Res<Value> {
    if !matches!(m, Cbor::Map(_)) {
        return err("a COSE key map");
    }
    let num = |k: i128| m.get(k).and_then(Cbor::num);
    let (kty, alg) = (num(1), num(3));
    if kty == Some(2) && alg == Some(ES256 as i128) && num(-1) == Some(1) {
        let (x, y) = (bytes_of(m.get(-2)), bytes_of(m.get(-3)));
        let (Some(x), Some(y)) = (x, y) else {
            return err("a P-256 key of two 32-byte coordinates");
        };
        if x.len() != 32 || y.len() != 32 {
            return err("a P-256 key of two 32-byte coordinates");
        }
        if point(x, y).is_none() {
            return err("the key is not on P-256");
        }
        return Ok(json!({"alg": ES256, "x": b64u(x), "y": b64u(y)}));
    }
    if kty == Some(3) && alg == Some(RS256 as i128) {
        if let (Some(n), Some(e)) = (bytes_of(m.get(-1)), bytes_of(m.get(-2))) {
            if (2048..=4096).contains(&bit_length(n)) {
                return Ok(json!({"alg": RS256, "n": b64u(n), "e": b64u(e)}));
            }
        }
        return err("an RSA key of 2048 to 4096 bits");
    }
    err("only ES256 (P-256) and RS256 keys are accepted")
}

/// (r, s) from an ASN.1 DER ECDSA-Sig-Value, strictly, as big-endian bytes without leading zeros.
pub fn der_signature(sig: &[u8]) -> Res<(Vec<u8>, Vec<u8>)> {
    fn bad<T>() -> Res<T> {
        err("bad ECDSA signature")
    }
    fn read_int(b: &[u8], i: usize) -> Res<(Vec<u8>, usize)> {
        if i + 2 > b.len() || b[i] != 0x02 {
            return bad();
        }
        let ln = b[i + 1] as usize;
        if ln == 0 || ln > 33 || i + 2 + ln > b.len() {
            return bad();
        }
        let v = &b[i + 2..i + 2 + ln];
        if v[0] & 0x80 != 0 || (ln > 1 && v[0] == 0 && v[1] & 0x80 == 0) {
            return bad();
        }
        let start = v.iter().position(|&x| x != 0).unwrap_or(v.len());
        Ok((v[start..].to_vec(), i + 2 + ln))
    }
    if sig.len() < 8 || sig[0] != 0x30 || sig[1] as usize != sig.len() - 2 {
        return bad();
    }
    let (r, i) = read_int(sig, 2)?;
    let (s, i) = read_int(sig, i)?;
    if i != sig.len() {
        return bad();
    }
    Ok((r, s))
}

fn field<'a>(key: &'a Value, name: &str) -> Res<&'a Value> {
    match key.get(name) {
        Some(v) => Ok(v),
        None => err(format!("the key lacks {name}")),
    }
}

pub fn verify_es256(key: &Value, msg: &[u8], sig: &[u8]) -> Res<bool> {
    let Ok((r, s)) = der_signature(sig) else {
        return Ok(false);
    };
    // 1 <= r, s < N: a scalar of 32 bytes that is not zero and below the curve order
    let scalar = |v: &[u8]| -> Option<[u8; 32]> {
        if v.is_empty() || v.len() > 32 {
            return None;
        }
        let mut out = [0u8; 32];
        out[32 - v.len()..].copy_from_slice(v);
        Some(out)
    };
    let (Some(r), Some(s)) = (scalar(&r), scalar(&s)) else {
        return Ok(false);
    };
    let Ok(sig) = Signature::from_scalars(r, s) else {
        return Ok(false);
    };
    let x = unb64u(Some(field(key, "x")?))?;
    let y = unb64u(Some(field(key, "y")?))?;
    let Some(q) = point(&x, &y) else {
        return Ok(false);
    };
    // (r, s) and (r, N - s) are the same signature to ECDSA, and Python accepts both
    let sig = sig.normalize_s();
    Ok(q.verify_prehash(&Sha256::digest(msg), &sig).is_ok())
}

pub fn verify_rs256(key: &Value, msg: &[u8], sig: &[u8]) -> Res<bool> {
    let n_all = unb64u(Some(field(key, "n")?))?;
    let n_b = &n_all[n_all.iter().position(|&b| b != 0).unwrap_or(n_all.len())..];
    let e_b = unb64u(Some(field(key, "e")?))?;
    let (n, e) = (BigUint::from_bytes_be(n_b), BigUint::from_bytes_be(&e_b));
    let k = n_b.len();
    if sig.len() != k || e < BigUint::from(3u8) || !e.bit(0) {
        return Ok(false);
    }
    let s = BigUint::from_bytes_be(sig);
    if s >= n {
        return Ok(false);
    }
    let raw = s.modpow(&e, &n).to_bytes_be();
    let mut em = vec![0u8; k - raw.len().min(k)];
    em.extend_from_slice(&raw);
    let mut t = SHA256_INFO.to_vec();
    t.extend_from_slice(&Sha256::digest(msg));
    if k < t.len() + 11 {
        return Ok(false);
    }
    let mut want = vec![0x00, 0x01];
    want.extend(std::iter::repeat_n(0xff, k - t.len() - 3));
    want.push(0x00);
    want.extend_from_slice(&t);
    Ok(em.ct_eq(&want).into())
}

/// A signature over `msg` checked against a stored key (`{"alg": ...}`).
pub fn verify(key: &Value, msg: &[u8], sig: &[u8]) -> Res<bool> {
    match key.get("alg").and_then(Value::as_i64) {
        Some(ES256) => verify_es256(key, msg, sig),
        Some(RS256) => verify_rs256(key, msg, sig),
        _ => Ok(false),
    }
}

// -- ceremonies
#[derive(Debug, Clone, PartialEq)]
pub struct AuthData {
    pub rp_hash: [u8; 32],
    pub flags: u8,
    pub count: u32,
    /// The credential id and its key, when the AT flag is set.
    pub credential: Option<(Vec<u8>, Value)>,
}

/// The authenticator data: RP ID hash, flags, counter and, when AT is set, the new credential.
pub fn auth_data(raw: &[u8]) -> Res<AuthData> {
    if raw.len() < 37 {
        return err("authenticator data cut short");
    }
    let mut rp_hash = [0u8; 32];
    rp_hash.copy_from_slice(&raw[..32]);
    let mut out = AuthData {
        rp_hash,
        flags: raw[32],
        count: u32::from_be_bytes([raw[33], raw[34], raw[35], raw[36]]),
        credential: None,
    };
    if out.flags & AT != 0 {
        if raw.len() < 55 {
            return err("authenticator data cut short");
        }
        let ln = u16::from_be_bytes([raw[53], raw[54]]) as usize;
        if ln == 0 || ln > 1023 || raw.len() < 55 + ln {
            return err("bad credential id");
        }
        let (cose, _) = cbor_decode(raw, 55 + ln, 0)?;
        out.credential = Some((raw[55..55 + ln].to_vec(), cose_key(&cose)?));
    }
    Ok(out)
}

/// Python's `repr` of a JSON value, for the message that names an origin.
pub fn py_repr(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => {
            let quote = if s.contains('\'') && !s.contains('"') {
                '"'
            } else {
                '\''
            };
            let mut out = String::from(quote);
            for c in s.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if c == quote => {
                        out.push('\\');
                        out.push(c);
                    }
                    c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                        out.push_str(&format!("\\x{:02x}", c as u32))
                    }
                    c => out.push(c),
                }
            }
            out.push(quote);
            out
        }
        Value::Array(a) => format!("[{}]", a.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{}: {}", py_repr(&Value::String(k.clone())), py_repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

pub fn client_data(
    raw: &[u8],
    kind: &str,
    challenge: &str,
    origin: &str,
) -> Res<Map<String, Value>> {
    let parsed = std::str::from_utf8(raw)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(t).ok());
    let Some(parsed) = parsed else {
        return err("unreadable client data");
    };
    let Value::Object(cd) = parsed else {
        return err(format!("client data of type {kind}"));
    };
    if cd.get("type").and_then(Value::as_str) != Some(kind) {
        return err(format!("client data of type {kind}"));
    }
    match cd.get("challenge").and_then(Value::as_str) {
        Some(c) if bool::from(c.as_bytes().ct_eq(challenge.as_bytes())) => {}
        _ => return err("the challenge does not match"),
    }
    if cd.get("origin").and_then(Value::as_str) != Some(origin) {
        let given = cd.get("origin").cloned().unwrap_or(Value::Null);
        return err(format!(
            "signed for {}, not {}",
            py_repr(&given),
            py_repr(&Value::String(origin.into()))
        ));
    }
    if cd.get("crossOrigin") == Some(&Value::Bool(true)) {
        return err("a cross-origin ceremony");
    }
    Ok(cd)
}

fn flags_ok(ad: &AuthData, rp_id: &str) -> Res<()> {
    if !bool::from(ad.rp_hash[..].ct_eq(&Sha256::digest(rp_id.as_bytes())[..])) {
        return err("made for another site");
    }
    if ad.flags & UP == 0 {
        return err("the person was not present");
    }
    if ad.flags & UV == 0 {
        return err("the authenticator did not verify the person (PIN, fingerprint or face)");
    }
    Ok(())
}

/// A new passkey, as `verify_registration` returns it.
#[derive(Debug, Clone, PartialEq)]
pub struct Registration {
    pub id: String,
    pub key: Value,
    pub count: u32,
    pub transports: Vec<String>,
}

impl Registration {
    /// `{"id", "key", "count", "transports"}`, as Python returns it.
    pub fn to_value(&self) -> Value {
        json!({"id": self.id, "key": self.key, "count": self.count, "transports": self.transports})
    }
}

fn response(cred: &Value) -> Res<&Map<String, Value>> {
    match cred.get("response") {
        Some(Value::Object(r)) => Ok(r),
        _ => err("a credential with a response"),
    }
}

/// A new passkey from navigator.credentials.create().
pub fn verify_registration(
    cred: &Value,
    challenge: &str,
    origin: &str,
    rp_id: &str,
) -> Res<Registration> {
    let resp = response(cred)?;
    client_data(
        &unb64u(resp.get("clientDataJSON"))?,
        "webauthn.create",
        challenge,
        origin,
    )?;
    let (att, _) = cbor_decode(&unb64u(resp.get("attestationObject"))?, 0, 0)?;
    let Some(Cbor::Bytes(raw_ad)) = att.get_text("authData") else {
        return err("an attestation object with authenticator data");
    };
    let ad = auth_data(raw_ad)?;
    flags_ok(&ad, rp_id)?;
    let Some((cred_id, key)) = ad.credential else {
        return err("no credential in the authenticator data");
    };
    if cred.get("id") != Some(&Value::String(b64u(&cred_id))) {
        return err("the credential id does not match");
    }
    let transports: Vec<String> = match resp.get("transports") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Vec::new(),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|t| t.as_str().map(String::from))
            .collect(),
        Some(Value::String(s)) => s.chars().map(String::from).collect(),
        Some(Value::Object(o)) => o.keys().cloned().collect(),
        Some(_) => return err("transports is a list"),
    }
    .into_iter()
    .take(8)
    .collect();
    Ok(Registration {
        id: b64u(&cred_id),
        key,
        count: ad.count,
        transports,
    })
}

/// A sign-in from navigator.credentials.get() checked against the stored passkey (`{"key", "count"}`); its new
/// counter.
pub fn verify_assertion(
    cred: &Value,
    stored: &Value,
    challenge: &str,
    origin: &str,
    rp_id: &str,
) -> Res<u32> {
    let resp = response(cred)?;
    let cdj = unb64u(resp.get("clientDataJSON"))?;
    client_data(&cdj, "webauthn.get", challenge, origin)?;
    let raw_ad = unb64u(resp.get("authenticatorData"))?;
    let ad = auth_data(&raw_ad)?;
    flags_ok(&ad, rp_id)?;
    let Some(key) = stored.get("key") else {
        return err("the stored passkey has no key");
    };
    let mut signed = raw_ad.clone();
    signed.extend_from_slice(&Sha256::digest(&cdj));
    if !verify(key, &signed, &unb64u(resp.get("signature"))?)? {
        return err("the signature does not verify");
    }
    let old = stored.get("count").and_then(Value::as_i64).unwrap_or(0) as i128;
    let count = ad.count as i128;
    if (count != 0 || old != 0) && count <= old {
        return err("the signature counter went back: this passkey may have been cloned");
    }
    Ok(ad.count)
}
