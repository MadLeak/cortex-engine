#!/usr/bin/env python3
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
"""Passkeys (WebAuthn Level 3) for the hub, in the standard library only: verification, never signing.

The browser's authenticator signs; the hub checks. Two algorithms cover the passkeys people have: ES256 (ECDSA on P-256
with SHA-256, COSE -7: phones, password managers, security keys) and RS256 (RSASSA-PKCS1-v1_5 with SHA-256, COSE -257:
Windows Hello). Verification uses only public values (the stored public key, the signature, the signed bytes), so the
arithmetic here holds no secret and has nothing to leak through its timing.

Registration asks for no attestation ("none"): which maker built the authenticator is not checked, only that the person
signed in proved presence and verification (the UP and UV flags) on this site (the RP ID hash and the origin).
"""
from __future__ import annotations

import base64
import hashlib
import hmac
import json

ES256, RS256 = -7, -257
ALGS = (ES256, RS256)
UP, UV, AT = 0x01, 0x04, 0x40

# P-256 (secp256r1, FIPS 186-4 D.1.2.3)
P = 0xFFFFFFFF00000001000000000000000000000000FFFFFFFFFFFFFFFFFFFFFFFF
A = P - 3
B = 0x5AC635D8AA3A93E7B3EBBD55769886BC651D06B0CC53B0F63BCE3C3E27D2604B
N = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551
G = (0x6B17D1F2E12C4247F8BCE6E563A440F277037D812DEB33A0F4A13945D898C296,
     0x4FE342E2FE1A7F9B8EE7EB4A7C0F9E162BCE33576B315ECECBB6406837BF51F5)
# DER prefix of a SHA-256 DigestInfo (RFC 8017, 9.2 note 1)
SHA256_INFO = bytes.fromhex("3031300d060960864801650304020105000420")


class WebAuthnError(ValueError):
    pass


def b64u(b: bytes) -> str:
    return base64.urlsafe_b64encode(b).decode().rstrip("=")


def unb64u(s: str) -> bytes:
    if not isinstance(s, str):
        raise WebAuthnError("a base64url string")
    try:
        return base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))
    except (ValueError, TypeError):
        raise WebAuthnError("bad base64url") from None


# -- CBOR (RFC 8949): the subset authenticators send
def cbor_decode(data: bytes, i: int = 0, depth: int = 0):
    """(value, next offset). Maps, arrays, integers, byte and text strings, tags (skipped), true, false, null."""
    if depth > 16:
        raise WebAuthnError("CBOR nested too deep")
    if i >= len(data):
        raise WebAuthnError("CBOR cut short")
    first = data[i]
    major, info = first >> 5, first & 0x1F
    i += 1
    if info < 24:
        arg = info
    elif info in (24, 25, 26, 27):
        size = 1 << (info - 24)
        if i + size > len(data):
            raise WebAuthnError("CBOR cut short")
        arg = int.from_bytes(data[i:i + size], "big")
        i += size
    else:
        raise WebAuthnError("CBOR indefinite lengths are not used here")
    if major == 0:
        return arg, i
    if major == 1:
        return -1 - arg, i
    if major in (2, 3):
        if i + arg > len(data):
            raise WebAuthnError("CBOR cut short")
        raw = data[i:i + arg]
        return (raw if major == 2 else raw.decode("utf-8")), i + arg
    if major == 4:
        out = []
        for _ in range(arg):
            v, i = cbor_decode(data, i, depth + 1)
            out.append(v)
        return out, i
    if major == 5:
        out = {}
        for _ in range(arg):
            k, i = cbor_decode(data, i, depth + 1)
            v, i = cbor_decode(data, i, depth + 1)
            out[k] = v
        return out, i
    if major == 6:
        return cbor_decode(data, i, depth + 1)
    if major == 7 and info in (20, 21, 22):
        return {20: False, 21: True, 22: None}[info], i
    raise WebAuthnError("CBOR value not used here")


# -- keys
def cose_key(m) -> dict:
    """A COSE public key as kept in users.json: {"alg", "x", "y"} for ES256 or {"alg", "n", "e"} for RS256."""
    if not isinstance(m, dict):
        raise WebAuthnError("a COSE key map")
    kty, alg = m.get(1), m.get(3)
    if kty == 2 and alg == ES256 and m.get(-1) == 1:
        x, y = m.get(-2), m.get(-3)
        if not (isinstance(x, bytes) and isinstance(y, bytes) and len(x) == len(y) == 32):
            raise WebAuthnError("a P-256 key of two 32-byte coordinates")
        if not on_curve((int.from_bytes(x, "big"), int.from_bytes(y, "big"))):
            raise WebAuthnError("the key is not on P-256")
        return {"alg": ES256, "x": b64u(x), "y": b64u(y)}
    if kty == 3 and alg == RS256:
        n, e = m.get(-1), m.get(-2)
        if not (isinstance(n, bytes) and isinstance(e, bytes)) or not 2048 <= int.from_bytes(n, "big").bit_length() <= 4096:
            raise WebAuthnError("an RSA key of 2048 to 4096 bits")
        return {"alg": RS256, "n": b64u(n), "e": b64u(e)}
    raise WebAuthnError("only ES256 (P-256) and RS256 keys are accepted")


def on_curve(pt) -> bool:
    x, y = pt
    return 0 <= x < P and 0 <= y < P and (y * y - (x * x * x + A * x + B)) % P == 0


def _add(p1, p2):
    if p1 is None:
        return p2
    if p2 is None:
        return p1
    (x1, y1), (x2, y2) = p1, p2
    if x1 == x2:
        if (y1 + y2) % P == 0:
            return None
        lam = (3 * x1 * x1 + A) * pow(2 * y1, -1, P) % P
    else:
        lam = (y2 - y1) * pow(x2 - x1, -1, P) % P
    x3 = (lam * lam - x1 - x2) % P
    return x3, (lam * (x1 - x3) - y1) % P


def _mul2(u1: int, p1, u2: int, p2):
    """u1·p1 + u2·p2 (Shamir's trick); public scalars only."""
    both = _add(p1, p2)
    acc = None
    for bit in range(max(u1.bit_length(), u2.bit_length()) - 1, -1, -1):
        acc = _add(acc, acc)
        b1, b2 = (u1 >> bit) & 1, (u2 >> bit) & 1
        if b1 and b2:
            acc = _add(acc, both)
        elif b1:
            acc = _add(acc, p1)
        elif b2:
            acc = _add(acc, p2)
    return acc


def der_signature(sig: bytes) -> tuple[int, int]:
    """(r, s) from an ASN.1 DER ECDSA-Sig-Value, strictly."""
    def read_int(b: bytes, i: int) -> tuple[int, int]:
        if i + 2 > len(b) or b[i] != 0x02:
            raise WebAuthnError("bad ECDSA signature")
        ln = b[i + 1]
        if ln == 0 or ln > 33 or i + 2 + ln > len(b):
            raise WebAuthnError("bad ECDSA signature")
        v = b[i + 2:i + 2 + ln]
        if v[0] & 0x80 or (ln > 1 and v[0] == 0 and not v[1] & 0x80):
            raise WebAuthnError("bad ECDSA signature")
        return int.from_bytes(v, "big"), i + 2 + ln
    if len(sig) < 8 or sig[0] != 0x30 or sig[1] != len(sig) - 2:
        raise WebAuthnError("bad ECDSA signature")
    r, i = read_int(sig, 2)
    s, i = read_int(sig, i)
    if i != len(sig):
        raise WebAuthnError("bad ECDSA signature")
    return r, s


def verify_es256(key: dict, msg: bytes, sig: bytes) -> bool:
    try:
        r, s = der_signature(sig)
    except WebAuthnError:
        return False
    if not (1 <= r < N and 1 <= s < N):
        return False
    q = (int.from_bytes(unb64u(key["x"]), "big"), int.from_bytes(unb64u(key["y"]), "big"))
    if not on_curve(q):
        return False
    e = int.from_bytes(hashlib.sha256(msg).digest(), "big")
    w = pow(s, -1, N)
    pt = _mul2(e * w % N, G, r * w % N, q)
    return pt is not None and pt[0] % N == r


def verify_rs256(key: dict, msg: bytes, sig: bytes) -> bool:
    n_b = unb64u(key["n"]).lstrip(b"\0")
    n, e = int.from_bytes(n_b, "big"), int.from_bytes(unb64u(key["e"]), "big")
    k = len(n_b)
    if len(sig) != k or e < 3 or e % 2 == 0:
        return False
    s = int.from_bytes(sig, "big")
    if s >= n:
        return False
    em = pow(s, e, n).to_bytes(k, "big")
    t = SHA256_INFO + hashlib.sha256(msg).digest()
    if k < len(t) + 11:
        return False
    want = b"\x00\x01" + b"\xff" * (k - len(t) - 3) + b"\x00" + t
    return hmac.compare_digest(em, want)


def verify(key: dict, msg: bytes, sig: bytes) -> bool:
    if key.get("alg") == ES256:
        return verify_es256(key, msg, sig)
    if key.get("alg") == RS256:
        return verify_rs256(key, msg, sig)
    return False


# -- ceremonies
def auth_data(raw: bytes) -> dict:
    """The authenticator data: RP ID hash, flags, counter and, when AT is set, the new credential."""
    if len(raw) < 37:
        raise WebAuthnError("authenticator data cut short")
    out = {"rp_hash": raw[:32], "flags": raw[32], "count": int.from_bytes(raw[33:37], "big")}
    if out["flags"] & AT:
        if len(raw) < 55:
            raise WebAuthnError("authenticator data cut short")
        ln = int.from_bytes(raw[53:55], "big")
        if ln == 0 or ln > 1023 or len(raw) < 55 + ln:
            raise WebAuthnError("bad credential id")
        out["cred_id"] = raw[55:55 + ln]
        cose, _ = cbor_decode(raw, 55 + ln)
        out["key"] = cose_key(cose)
    return out


def client_data(raw: bytes, kind: str, challenge: str, origin: str) -> dict:
    try:
        cd = json.loads(raw.decode("utf-8"))
    except (ValueError, UnicodeDecodeError):
        raise WebAuthnError("unreadable client data") from None
    if not isinstance(cd, dict) or cd.get("type") != kind:
        raise WebAuthnError(f"client data of type {kind}")
    if not isinstance(cd.get("challenge"), str) or not hmac.compare_digest(cd["challenge"], challenge):
        raise WebAuthnError("the challenge does not match")
    if cd.get("origin") != origin:
        raise WebAuthnError(f"signed for {cd.get('origin')!r}, not {origin!r}")
    if cd.get("crossOrigin") is True:
        raise WebAuthnError("a cross-origin ceremony")
    return cd


def _flags_ok(ad: dict, rp_id: str) -> None:
    if not hmac.compare_digest(ad["rp_hash"], hashlib.sha256(rp_id.encode()).digest()):
        raise WebAuthnError("made for another site")
    if not ad["flags"] & UP:
        raise WebAuthnError("the person was not present")
    if not ad["flags"] & UV:
        raise WebAuthnError("the authenticator did not verify the person (PIN, fingerprint or face)")


def verify_registration(cred: dict, challenge: str, origin: str, rp_id: str) -> dict:
    """A new passkey from navigator.credentials.create(): {"id", "key", "count", "transports"}."""
    resp = cred.get("response") if isinstance(cred, dict) else None
    if not isinstance(resp, dict):
        raise WebAuthnError("a credential with a response")
    client_data(unb64u(resp.get("clientDataJSON")), "webauthn.create", challenge, origin)
    att, _ = cbor_decode(unb64u(resp.get("attestationObject")))
    if not isinstance(att, dict) or not isinstance(att.get("authData"), bytes):
        raise WebAuthnError("an attestation object with authenticator data")
    ad = auth_data(att["authData"])
    _flags_ok(ad, rp_id)
    if "cred_id" not in ad:
        raise WebAuthnError("no credential in the authenticator data")
    if b64u(ad["cred_id"]) != cred.get("id"):
        raise WebAuthnError("the credential id does not match")
    transports = [t for t in (resp.get("transports") or []) if isinstance(t, str)][:8]
    return {"id": b64u(ad["cred_id"]), "key": ad["key"], "count": ad["count"], "transports": transports}


def verify_assertion(cred: dict, stored: dict, challenge: str, origin: str, rp_id: str) -> int:
    """A sign-in from navigator.credentials.get() checked against the stored passkey; its new counter."""
    resp = cred.get("response") if isinstance(cred, dict) else None
    if not isinstance(resp, dict):
        raise WebAuthnError("a credential with a response")
    cdj = unb64u(resp.get("clientDataJSON"))
    client_data(cdj, "webauthn.get", challenge, origin)
    raw_ad = unb64u(resp.get("authenticatorData"))
    ad = auth_data(raw_ad)
    _flags_ok(ad, rp_id)
    if not verify(stored["key"], raw_ad + hashlib.sha256(cdj).digest(), unb64u(resp.get("signature"))):
        raise WebAuthnError("the signature does not verify")
    old = stored.get("count") or 0
    if (ad["count"] or old) and ad["count"] <= old:
        raise WebAuthnError("the signature counter went back: this passkey may have been cloned")
    return ad["count"]
