"""Passkeys on the hub. Run: python3 -m unittest scripts/test_hub_webauthn.py

The authenticator's side (keys and signatures) is made by openssl, never by the code under test."""
import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlencode

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cortex_hub  # noqa: E402
import hub_users  # noqa: E402
import hub_webauthn as w  # noqa: E402

HAVE_OPENSSL = shutil.which("openssl") is not None
PW = "correct horse battery"
HOST = "athena.cortex.home"
ORIGIN = f"http://{HOST}"   # the test hub speaks plain HTTP


def cbor(v) -> bytes:
    """A minimal CBOR encoder for building what an authenticator would send."""
    def head(major, n):
        if n < 24:
            return bytes([major << 5 | n])
        for info, size in ((24, 1), (25, 2), (26, 4), (27, 8)):
            if n < 1 << (8 * size):
                return bytes([major << 5 | info]) + n.to_bytes(size, "big")
    if v is None:
        return b"\xf6"
    if isinstance(v, bool):
        return b"\xf5" if v else b"\xf4"
    if isinstance(v, int):
        return head(0, v) if v >= 0 else head(1, -1 - v)
    if isinstance(v, bytes):
        return head(2, len(v)) + v
    if isinstance(v, str):
        return head(3, len(v.encode())) + v.encode()
    if isinstance(v, list):
        return head(4, len(v)) + b"".join(cbor(x) for x in v)
    if isinstance(v, dict):
        return head(5, len(v)) + b"".join(cbor(k) + cbor(x) for k, x in v.items())
    raise TypeError(v)


class Authenticator:
    """A software authenticator: an openssl key, its COSE form, and signatures over whatever it is given."""

    def __init__(self, kind="ec"):
        self.dir = tempfile.TemporaryDirectory()
        d = Path(self.dir.name)
        self.pem = d / "key.pem"
        if kind == "ec":
            subprocess.run(["openssl", "ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", str(self.pem)],
                           check=True, capture_output=True)
            der = subprocess.run(["openssl", "ec", "-in", str(self.pem), "-pubout", "-outform", "DER"],
                                 check=True, capture_output=True).stdout
            x, y = der[-64:-32], der[-32:]
            self.cose = {1: 2, 3: -7, -1: 1, -2: x, -3: y}
        else:
            subprocess.run(["openssl", "genrsa", "-out", str(self.pem), "2048"], check=True, capture_output=True)
            mod = subprocess.run(["openssl", "rsa", "-in", str(self.pem), "-noout", "-modulus"],
                                 check=True, capture_output=True, text=True).stdout.strip().split("=")[1]
            self.cose = {1: 3, 3: -257, -1: bytes.fromhex(mod), -2: (65537).to_bytes(3, "big")}
        self.cred_id = hashlib.sha256(self.pem.read_bytes()).digest()[:16]
        self.count = 0

    def close(self):
        self.dir.cleanup()

    def sign(self, msg: bytes) -> bytes:
        d = Path(self.dir.name)
        (d / "msg").write_bytes(msg)
        return subprocess.run(["openssl", "dgst", "-sha256", "-sign", str(self.pem), str(d / "msg")],
                              check=True, capture_output=True).stdout

    def auth_data(self, rp_id=HOST, flags=w.UP | w.UV, attested=False) -> bytes:
        ad = hashlib.sha256(rp_id.encode()).digest() + bytes([flags | (w.AT if attested else 0)]) + self.count.to_bytes(4, "big")
        if attested:
            ad += bytes(16) + len(self.cred_id).to_bytes(2, "big") + self.cred_id + cbor(self.cose)
        return ad

    def create(self, challenge, origin=ORIGIN, rp_id=HOST, flags=w.UP | w.UV) -> dict:
        cdj = json.dumps({"type": "webauthn.create", "challenge": challenge, "origin": origin}).encode()
        att = cbor({"fmt": "none", "attStmt": {}, "authData": self.auth_data(rp_id, flags, attested=True)})
        return {"id": w.b64u(self.cred_id), "type": "public-key",
                "response": {"clientDataJSON": w.b64u(cdj), "attestationObject": w.b64u(att), "transports": ["internal"]}}

    def get(self, challenge, origin=ORIGIN, rp_id=HOST, flags=w.UP | w.UV, handle=None) -> dict:
        self.count += 1
        cdj = json.dumps({"type": "webauthn.get", "challenge": challenge, "origin": origin}).encode()
        ad = self.auth_data(rp_id, flags)
        sig = self.sign(ad + hashlib.sha256(cdj).digest())
        return {"id": w.b64u(self.cred_id), "type": "public-key",
                "response": {"clientDataJSON": w.b64u(cdj), "authenticatorData": w.b64u(ad), "signature": w.b64u(sig),
                             "userHandle": handle}}


@unittest.skipUnless(HAVE_OPENSSL, "openssl makes the test keys")
class VerifyTest(unittest.TestCase):
    def test_es256_and_rs256_check_openssl_signatures(self):
        for kind in ("ec", "rsa"):
            a = Authenticator(kind)
            try:
                key = w.cose_key(a.cose)
                sig = a.sign(b"hello passkey")
                self.assertTrue(w.verify(key, b"hello passkey", sig), kind)
                self.assertFalse(w.verify(key, b"hello passkey!", sig), kind)
                bad = bytearray(sig)
                bad[-1] ^= 1
                self.assertFalse(w.verify(key, b"hello passkey", bytes(bad)), kind)
            finally:
                a.close()

    def test_malformed_ecdsa_signatures_are_refused(self):
        a = Authenticator("ec")
        try:
            key = w.cose_key(a.cose)
            for sig in (b"", b"\x30\x00", b"\x30\x06\x02\x01\x00\x02\x01\x01", b"\x30\x06\x02\x01\x01\x02\x01\x00",
                        a.sign(b"m") + b"\x00"):
                self.assertFalse(w.verify(key, b"m", sig), sig)
        finally:
            a.close()

    def test_keys_off_the_curve_or_too_small_are_refused(self):
        with self.assertRaises(w.WebAuthnError):
            w.cose_key({1: 2, 3: -7, -1: 1, -2: b"\x01" * 32, -3: b"\x02" * 32})
        with self.assertRaises(w.WebAuthnError):
            w.cose_key({1: 3, 3: -257, -1: b"\xff" * 128, -2: b"\x01\x00\x01"})
        with self.assertRaises(w.WebAuthnError):
            w.cose_key({1: 1, 3: -8, -1: 6, -2: b"\x00" * 32})   # Ed25519: not accepted

    def test_cbor_reads_what_authenticators_send(self):
        v = {"fmt": "none", 1: -7, "l": [1, b"\x00\x01", True, None]}
        self.assertEqual(w.cbor_decode(cbor(v)), (v, len(cbor(v))))
        with self.assertRaises(w.WebAuthnError):
            w.cbor_decode(b"\x5a\xff\xff\xff\xff")   # a byte string longer than the data

    def test_a_ceremony_checks_origin_site_presence_and_verification(self):
        a = Authenticator("ec")
        try:
            new = w.verify_registration(a.create("c1"), "c1", ORIGIN, HOST)
            self.assertEqual(new["id"], w.b64u(a.cred_id))
            for cred, why in ((a.create("c1"), "challenge"), (a.create("c2", origin="https://evil.example"), "origin"),
                              (a.create("c2", rp_id="evil.example"), "site"), (a.create("c2", flags=w.UP), "verify")):
                with self.assertRaises(w.WebAuthnError, msg=why):
                    w.verify_registration(cred, "c2", ORIGIN, HOST)
            stored = {"key": new["key"], "count": 0}
            self.assertEqual(w.verify_assertion(a.get("g1"), stored, "g1", ORIGIN, HOST), 1)
            stored["count"] = 5
            with self.assertRaises(w.WebAuthnError):   # a counter that goes back: a cloned key
                w.verify_assertion(a.get("g2"), stored, "g2", ORIGIN, HOST)
            stored["count"] = 0
            with self.assertRaises(w.WebAuthnError):
                w.verify_assertion(a.get("g3", flags=w.UP), stored, "g3", ORIGIN, HOST)
        finally:
            a.close()


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


@unittest.skipUnless(HAVE_OPENSSL, "openssl makes the test keys")
class HubPasskeyTest(unittest.TestCase):
    """A person adds a passkey, signs in with it, sees their devices and removes it."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        v = root / "Kale Cortex" / "_brain"
        (v / "scripts").mkdir(parents=True)
        (v / "scripts" / "brain.py").write_text("")
        (v / "config.json").write_text("{}")
        data = root / ".cortex-hub"
        data.mkdir()
        cortex_hub.save_scope(data, "Kale Cortex", "lan")
        self.store = hub_users.Store(data / "users.json")
        self.ana = self.store.accept(self.store.invite("Ana", False, {"Kale Cortex": "viewer"}, "Owner"), "", PW)
        self.lan = type("LanHub", (cortex_hub.Hub,), {
            "root": root, "data": data, "scope": "lan", "domain": HOST, "key": "the-access-key",
            "allowed": {HOST}, "lan_domain": HOST, "lan_names": [], "users": self.store,
            "login_limiter": cortex_hub.hub_oauth.Limiter(), "challenges": {}})
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), self.lan)
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}"
        self.auth = Authenticator("ec")

    def tearDown(self):
        self.auth.close()
        self.httpd.shutdown()
        self.httpd.server_close()
        self.tmp.cleanup()

    def call(self, path, data=None, headers=None, body=None):
        h = {"Host": HOST, "Origin": ORIGIN, **(headers or {})}
        if body is not None:
            data = json.dumps(body).encode()
            h.update({"Content-Type": "application/json", "X-Cortex-Csrf": self.lan.csrf})
        req = urllib.request.Request(self.base + path, data=data, headers=h)
        try:
            with urllib.request.build_opener(NoRedirect).open(req) as r:
                return r.status, r.read().decode(), dict(r.headers)
        except urllib.error.HTTPError as e:
            with e:
                return e.code, e.read().decode(), dict(e.headers)

    def password_session(self) -> dict:
        status, _, headers = self.call("/login", urlencode({"user": "Ana", "password": PW}).encode())
        self.assertEqual(status, 302)
        return {"Cookie": headers["Set-Cookie"].split(";")[0]}

    def add_passkey(self, cookie) -> None:
        status, out, _ = self.call("/api/me/passkeys/options", headers=cookie, body={})
        self.assertEqual(status, 200, out)
        o = json.loads(out)
        self.assertEqual((o["rp"]["id"], o["authenticatorSelection"]["userVerification"]), (HOST, "required"))
        self.assertEqual(w.unb64u(o["user"]["id"]), self.ana["id"].encode())
        status, out, _ = self.call("/api/me/passkeys", headers=cookie,
                                   body={"name": "Test key", "credential": self.auth.create(o["challenge"])})
        self.assertEqual(status, 200, out)

    def passkey_sign_in(self, **kw):
        o = json.loads(self.call("/login/passkey/options", b"")[1])
        cred = self.auth.get(o["challenge"], handle=w.b64u(self.ana["id"].encode()), **kw)
        return self.call("/login/passkey", headers={"Content-Type": "application/json"},
                         data=json.dumps({"credential": cred}).encode()), cred

    def test_add_a_passkey_then_sign_in_with_it(self):
        cookie = self.password_session()
        self.add_passkey(cookie)
        me = json.loads(self.call("/api/me", headers=cookie)[1])
        self.assertEqual([k["name"] for k in me["passkeys"]], ["Test key"])
        self.assertNotIn("key", me["passkeys"][0], "the public key stays on the hub")

        (status, out, headers), cred = self.passkey_sign_in()
        self.assertEqual(status, 200, out)
        self.assertEqual(json.loads(out)["go"], "/")
        pk = {"Cookie": headers["Set-Cookie"].split(";")[0]}
        hub = json.loads(self.call("/api/vaults", headers=pk)[1])["hub"]
        self.assertEqual(hub["user"]["name"], "Ana")

        replay = self.call("/login/passkey", headers={"Content-Type": "application/json"},
                           data=json.dumps({"credential": cred}).encode())
        self.assertEqual(replay[0], 401, "a challenge answers once")
        self.assertEqual(self.passkey_sign_in(origin="https://evil.example")[0][0], 401)

        # the devices: two sessions, the other one signed out from this one
        sessions = json.loads(self.call("/api/me", headers=pk)[1])["sessions"]
        self.assertEqual(len(sessions), 2)
        other = next(x for x in sessions if not x["current"])
        self.assertEqual(self.call(f"/api/me/sessions/{other['id']}/end", headers=pk, body={})[0], 200)
        self.assertEqual(self.call("/api/vaults", headers=cookie)[0], 401)

        # removed, it no longer signs in
        kid = json.loads(self.call("/api/me", headers=pk)[1])["passkeys"][0]["id"]
        self.assertEqual(self.call(f"/api/me/passkeys/{kid}/delete", headers=pk, body={})[0], 200)
        self.assertEqual(self.passkey_sign_in()[0][0], 401)

    def test_a_passkey_cannot_be_added_without_an_account_or_twice(self):
        status, _, headers = self.call("/login", urlencode({"key": "the-access-key"}).encode())
        key_admin = {"Cookie": headers["Set-Cookie"].split(";")[0]}
        self.assertEqual(self.call("/api/me/passkeys/options", headers=key_admin, body={})[0], 403)
        self.assertEqual(self.call("/api/me/passkeys/options", body={})[0], 401)
        cookie = self.password_session()
        self.add_passkey(cookie)
        o = json.loads(self.call("/api/me/passkeys/options", headers=cookie, body={})[1])
        self.assertEqual([c["id"] for c in o["excludeCredentials"]], [w.b64u(self.auth.cred_id)])
        status, out, _ = self.call("/api/me/passkeys", headers=cookie, body={"credential": self.auth.create(o["challenge"])})
        self.assertEqual(status, 400, out)

    def test_the_sign_in_page_offers_a_passkey(self):
        page = self.call("/login")[1]
        self.assertIn("Sign in with a passkey", page)
        self.assertIn("webauthn", page)


if __name__ == "__main__":
    unittest.main()
