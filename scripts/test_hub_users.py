"""People on the hub: accounts, roles, invitations and sessions. Run: python3 -m unittest scripts/test_hub_users.py"""
import json
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlencode, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cortex_hub  # noqa: E402
import hub_users  # noqa: E402

PW = "correct horse battery"


class Clock:
    def __init__(self):
        self.t = 1_000_000.0

    def __call__(self):
        return self.t


class StoreTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.clock = Clock()
        self.path = Path(self.tmp.name) / "users.json"
        self.store = hub_users.Store(self.path, self.clock)

    def tearDown(self):
        self.tmp.cleanup()

    def test_passwords_are_scrypt_hashes(self):
        h = hub_users.hash_password(PW)
        self.assertTrue(h.startswith("scrypt$"))
        self.assertTrue(hub_users.check_password(PW, h))
        self.assertFalse(hub_users.check_password(PW + "x", h))
        self.assertFalse(hub_users.check_password(PW, "garbage"))

    def test_an_invitation_makes_one_account_once(self):
        token = self.store.invite("Ana", False, {"Kale Cortex": "reviewer"}, "Owner")
        self.assertEqual(self.store.pending(token)["name"], "Ana")
        with self.assertRaises(ValueError):
            self.store.accept(token, "", "short")
        who = self.store.accept(token, "ignored", PW)
        self.assertEqual((who["name"], who["roles"]), ("Ana", {"Kale Cortex": "reviewer"}))
        with self.assertRaises(ValueError):
            self.store.accept(token, "", PW)
        self.assertEqual(self.store.authenticate("ana", PW)["name"], "Ana", "names match without case")
        self.assertIsNone(self.store.authenticate("Ana", "wrong password"))
        self.assertIsNone(self.store.authenticate("Nobody", PW))
        raw = self.path.read_text()
        self.assertNotIn(token, raw)
        self.assertNotIn(PW, raw)

    def test_invitations_expire_and_names_are_unique(self):
        token = self.store.invite("", False, {}, "Owner")
        self.store.accept(token, "Ben", PW)
        with self.assertRaises(ValueError):
            self.store.invite("ben", False, {}, "Owner")
        late = self.store.invite("Cy", False, {}, "Owner")
        self.clock.t += hub_users.INVITE_HOURS * 3600 + 1
        self.assertIsNone(self.store.pending(late))
        with self.assertRaises(ValueError):
            self.store.accept(late, "", PW)

    def test_sessions_persist_expire_and_end(self):
        who = self.store.accept(self.store.invite("Ana", False, {}, "Owner"), "", PW)
        tok = self.store.new_session(who["id"])
        again = hub_users.Store(self.path, self.clock)   # a restart: the session survives
        self.assertEqual(again.session(tok)["name"], "Ana")
        self.clock.t += hub_users.SESSION_IDLE + 1
        self.assertIsNone(again.session(tok), "an idle session ends")
        tok = again.new_session(who["id"])
        again.end_sessions_of(who["id"])
        self.assertIsNone(again.session(tok))

    def test_a_reset_link_sets_a_new_password_and_ends_sessions(self):
        who = self.store.accept(self.store.invite("Ana", False, {"Kale Cortex": "editor"}, "Owner"), "", PW)
        tok = self.store.new_session(who["id"])
        reset = self.store.invite("", True, {}, "Owner", reset=who["id"])
        again = self.store.accept(reset, "", "another long password")
        self.assertEqual((again["id"], again["admin"], again["roles"]), (who["id"], False, {"Kale Cortex": "editor"}),
                         "a reset keeps the account and its access")
        self.assertIsNone(self.store.session(tok))
        self.assertIsNone(self.store.authenticate("Ana", PW))

    def test_a_new_access_key_ends_the_old_keys_sessions(self):
        admin = {"id": hub_users.KEY_ID, "name": "Owner", "admin": True, "roles": {}}
        tok = self.store.new_session(hub_users.KEY_ID, key="old key")
        self.assertEqual(self.store.session(tok, admin, "old key")["name"], "Owner")
        self.assertIsNone(self.store.session(tok, admin, "new key"))
        self.assertIsNone(self.store.session(tok, admin, None))

    def test_the_cli_sees_the_hubs_changes_and_the_hub_the_clis(self):
        other = hub_users.Store(self.path, self.clock)
        token = other.invite("Dee", True, {}, "Owner")
        self.assertIsNotNone(self.store.pending(token), "the file is re-read when another process changed it")

    def test_rights_follow_the_role(self):
        who = {"admin": False, "roles": {"Kale Cortex": "reviewer"}}
        self.assertTrue(hub_users.allows(who, "view", "Kale Cortex"))
        self.assertTrue(hub_users.allows(who, "review", "Kale Cortex"))
        self.assertFalse(hub_users.allows(who, "settings", "Kale Cortex"))
        self.assertFalse(hub_users.allows(who, "view", "Fern Cortex"))
        self.assertFalse(hub_users.allows(who, "view"), "hub-wide rights are a hub admin's")
        self.assertTrue(hub_users.allows({"admin": True}, "manage", "Fern Cortex"))
        self.assertFalse(hub_users.allows(None, "view", "Kale Cortex"))
        with self.assertRaises(ValueError):
            hub_users.clean_roles({"Kale Cortex": "boss"})


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


class LanPeopleTest(unittest.TestCase):
    """The LAN listener with people: each sees and changes only the cortexes their roles give them."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        for name in ("Fern Cortex", "Kale Cortex", "Mint Cortex"):
            v = root / name / "_brain"
            (v / "scripts").mkdir(parents=True)
            (v / "scripts" / "brain.py").write_text("")
            (v / "Panel.html").write_text(f"<html>{name}</html>")
            (v / "config.json").write_text("{}")
        data = root / ".cortex-hub"
        data.mkdir()
        for name in ("Fern Cortex", "Kale Cortex"):
            cortex_hub.save_scope(data, name, "lan")
        self.store = hub_users.Store(data / "users.json")
        self.lan = type("LanHub", (cortex_hub.Hub,), {
            "root": root, "data": data, "scope": "lan", "domain": "athena.cortex.home", "key": "the-access-key",
            "allowed": {"athena.cortex.home", "127.0.0.1"}, "lan_domain": "athena.cortex.home", "lan_names": [],
            "users": self.store, "login_limiter": cortex_hub.hub_oauth.Limiter()})
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), self.lan)
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}"
        self.origin = "https://athena.cortex.home"

    def tearDown(self):
        self.httpd.shutdown()
        self.httpd.server_close()
        self.tmp.cleanup()

    def call(self, path, data=None, headers=None, json_body=None):
        h = {"Host": "athena.cortex.home", "Origin": self.origin, **(headers or {})}
        if json_body is not None:
            data = json.dumps(json_body).encode()
            h.update({"Content-Type": "application/json", "X-Cortex-Csrf": self.lan.csrf})
        req = urllib.request.Request(self.base + path, data=data, headers=h)
        try:
            with urllib.request.build_opener(NoRedirect).open(req) as r:
                return r.status, r.read().decode(), dict(r.headers)
        except urllib.error.HTTPError as e:
            with e:
                return e.code, e.read().decode(), dict(e.headers)

    def sign_in(self, **form) -> dict:
        status, body, headers = self.call("/login", urlencode(form).encode())
        self.assertEqual(status, 302, body)
        return {"Cookie": headers["Set-Cookie"].split(";")[0]}

    def test_a_reviewer_sees_and_reviews_only_their_cortex(self):
        admin = self.sign_in(key="the-access-key")
        status, out, _ = self.call("/api/users/invite", headers=admin,
                                   json_body={"name": "Ana", "roles": {"Kale Cortex": "reviewer"}})
        self.assertEqual(status, 200, out)
        link = json.loads(out)["link"]
        self.assertEqual((urlsplit(link).hostname, urlsplit(link).path), ("athena.cortex.home", "/invite"),
                         "the link points at the LAN listener")
        path = urlsplit(link).path + "?" + urlsplit(link).query
        self.assertEqual(self.call(path)[0], 200, "an invitation opens without signing in")
        token = urlsplit(link).query[2:]
        status, _, headers = self.call("/invite", urlencode({"t": token, "password": PW, "password2": PW}).encode())
        self.assertEqual(status, 302)
        ana = {"Cookie": headers["Set-Cookie"].split(";")[0]}
        self.assertEqual(self.call(path)[0], 404, "used once")

        names = [v["name"] for v in json.loads(self.call("/api/vaults", headers=ana)[1])["vaults"]]
        self.assertEqual(names, ["Kale Cortex"])
        hub = json.loads(self.call("/api/vaults", headers=ana)[1])["hub"]
        self.assertEqual((hub["owner"], hub["review"], hub["user"]["name"]), (False, True, "Ana"))
        self.assertEqual(self.call("/v/kale/Panel.html", headers=ana)[0], 200)
        self.assertEqual(self.call("/v/fern/Panel.html", headers=ana)[0], 404)
        self.assertEqual(self.call("/api/cortex/Kale%20Cortex/settings", headers=ana)[0], 403, "a reviewer is no editor")
        self.assertEqual(self.call("/api/users", headers=ana)[0], 403)
        self.assertEqual(self.call("/api/users/invite", headers=ana, json_body={"name": "Eve", "admin": True})[0], 403)
        self.assertEqual(self.call("/api/connect", headers=ana, json_body={})[0], 403)

        # an editor role: settings, but not the token, the scope or deleting
        uid = json.loads(self.call("/api/users", headers=admin)[1])["users"][0]["id"]
        self.assertEqual(self.call(f"/api/users/{uid}/access", headers=admin,
                                   json_body={"roles": {"Kale Cortex": "editor"}})[0], 200)
        self.assertEqual(self.call("/api/cortex/Kale%20Cortex/settings", headers=ana)[0], 200)
        self.assertEqual(self.call("/api/cortex/Kale%20Cortex/rotate-token", headers=ana, json_body={})[0], 403)
        self.assertEqual(self.call("/api/cortex/Kale%20Cortex/delete", headers=ana, json_body={})[0], 403)
        status, out, _ = self.call("/api/cortex/Kale%20Cortex/settings", headers=ana, json_body={"scope": "local"})
        self.assertEqual(status, 400, out)

        # deleting the account ends its sessions
        self.assertEqual(self.call(f"/api/users/{uid}/delete", headers=admin, json_body={})[0], 200)
        self.assertEqual(self.call("/api/vaults", headers=ana)[0], 401)

    def test_names_and_passwords_sign_in_and_sign_out(self):
        self.store.accept(self.store.invite("Ben", True, {}, "Owner"), "", PW)
        self.assertEqual(self.call("/login", urlencode({"user": "Ben", "password": "nope nope nope"}).encode())[0], 401)
        ben = self.sign_in(user="Ben", password=PW)
        hub = json.loads(self.call("/api/vaults", headers=ben)[1])["hub"]
        self.assertTrue(hub["owner"], "a person made hub admin")
        self.assertEqual(hub["user"], {"name": "Ben", "admin": True, "account": True})
        self.assertEqual(self.call("/logout", b"", headers=ben)[0], 302)
        self.assertEqual(self.call("/api/vaults", headers=ben)[0], 401)

    def test_the_page_signs_out_with_a_fetch_not_a_form(self):
        """The hub sends Referrer-Policy: no-referrer, so a browser's form POST carries Origin: null and would be refused
        as cross-site (it was, on 2026-11-29): signing out is a same-origin fetch."""
        page = cortex_hub.PAGE
        self.assertNotIn('action="/logout"', page)
        self.assertIn("fetch('/logout'", page)
        admin = self.sign_in(key="the-access-key")
        self.assertEqual(self.call("/logout", b"", headers={**admin, "Origin": "null"})[0], 403, "an Origin of null is refused")
        self.assertEqual(self.call("/logout", b"", headers=admin)[0], 302, "the page's own origin signs out")
        self.assertEqual(self.call("/api/vaults", headers=admin)[0], 401)

    def test_changing_ones_password(self):
        self.store.accept(self.store.invite("Cy", False, {"Kale Cortex": "viewer"}, "Owner"), "", PW)
        cy = self.sign_in(user="Cy", password=PW)
        other = self.sign_in(user="Cy", password=PW)
        self.assertEqual(self.call("/api/me/password", headers=cy, json_body={"current": "wrong", "new": "x" * 12})[0], 400)
        self.assertEqual(self.call("/api/me/password", headers=cy, json_body={"current": PW, "new": "a new long password"})[0], 200)
        self.assertEqual(self.call("/api/vaults", headers=cy)[0], 200, "this session stays")
        self.assertEqual(self.call("/api/vaults", headers=other)[0], 401, "the others end")
        self.sign_in(user="Cy", password="a new long password")

    def test_repeated_failures_block_the_address(self):
        for _ in range(5):
            self.call("/login", urlencode({"user": "x", "password": "y"}).encode())
        self.assertEqual(self.call("/login", urlencode({"key": "the-access-key"}).encode())[0], 429)


if __name__ == "__main__":
    unittest.main()
