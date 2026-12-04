"""Cortex combinations: the store, the siblings it syncs, the MCP isolation and the hub's admin-only API.
Run: python3 -m unittest scripts/test_hub_bridges.py

The engine is the stub of test_cortex_mcp (it echoes its argv); RECALL below answers a recall the way
`recall --all` does, with a sibling's lines as `{Vault} [L2] Title — summary`.
"""
import json
import shutil
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer
from pathlib import Path

import test_cortex_mcp as t   # the stub engine and the fake vault (sets CORTEX_UPDATE_CHECK=0)
import cortex_mcp
import cortex_hub
import hub_bridges

NL = chr(10)
RECALL = t.STUB.replace('print("argv " + " ".join(a))', NL.join([
    'if a and a[0] == "recall":',
    '    print("[L2] Own Title — own summary")',
    '    if "--all" in a:',
    '        print("# sibling vault Sib Cortex (read it with its own brain.py):")',
    '        print("{Sib Cortex} [L2] Their Title — their summary")',
    '        print("{Other Cortex} [L2] Secret Title — not combined")',
    'else:',
    '    print("argv " + " ".join(a))']))


def vault(root: Path, name: str, engine: str = t.STUB, **cfg) -> Path:
    v = root / name
    (v / "_brain" / "scripts").mkdir(parents=True)
    (v / "_brain" / "config.json").write_text(json.dumps(dict({"vault": name, "siblings": {}}, **cfg)), encoding="utf-8")
    (v / "_brain" / "scripts" / "brain.py").write_text(engine, encoding="utf-8")
    return v


class StoreTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-bridges-"))

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_a_group_takes_two_or_more_different_cortexes_and_starts_off(self):
        s = hub_bridges.Store(None)
        for bad in ([], ["A"], ["A", "A"], "A", ["A", 3]):
            with self.assertRaises(ValueError):
                s.create(bad)
        with self.assertRaises(ValueError):
            s.create(["A", "B"], "write")
        g = s.create(["A", "B", "C"], "maintain")
        self.assertEqual((g["vaults"], g["mode"], g["enabled"]), (["A", "B", "C"], "maintain", False))
        self.assertEqual(s.peers("A"), {}, "a group is off until the owner switches it on")
        with self.assertRaises(ValueError):
            s.create(["C", "B", "A"])   # the same set twice

    def test_a_cortex_may_sit_in_several_groups_and_maintain_wins(self):
        s = hub_bridges.Store(None)
        g1, g2 = s.create(["A", "B"], "read"), s.create(["A", "C"], "read")
        s.set_enabled(g1["id"], True)
        s.set_enabled(g2["id"], True)
        self.assertEqual(s.peers("A"), {"B": "read", "C": "read"})
        self.assertEqual(s.peers("B"), {"A": "read"})
        self.assertFalse(s.combined("B", "C"), "B and C share no group")
        g3 = s.create(["A", "B", "D"], "maintain")
        s.set_enabled(g3["id"], True)
        self.assertEqual(s.peers("A")["B"], "maintain")
        s.set_enabled(g1["id"], False)
        s.delete(g2["id"])
        self.assertEqual(s.peers("A"), {"B": "maintain", "D": "maintain"})
        with self.assertRaises(KeyError):
            s.set_mode("br-none", "read")

    def test_it_survives_a_restart_and_a_broken_file(self):
        p = self.tmp / "bridges.json"
        s = hub_bridges.Store(p)
        g = s.create(["A", "B"])
        s.set_enabled(g["id"], True)
        s.set_mode(g["id"], "maintain")
        raw = p.read_bytes()
        self.assertNotIn(b"\r", raw)
        self.assertFalse(p.with_name("bridges.json.tmp").exists())
        again = hub_bridges.Store(p)
        self.assertEqual(again.peers("A"), {"B": "maintain"})
        p.write_text("{not json", encoding="utf-8")
        self.assertEqual(hub_bridges.Store(p).list(), [])

    def test_sync_adds_the_peers_to_the_config_and_removes_only_its_own(self):
        a = vault(self.tmp, "A Cortex", siblings={"Mine": "../Mine"})
        b = vault(self.tmp, "B Cortex")
        s = hub_bridges.Store(self.tmp / "bridges.json")
        g = s.create(["A Cortex", "B Cortex"])
        s.set_enabled(g["id"], True)
        self.assertEqual(s.sync(self.tmp), ["A Cortex", "B Cortex"])
        cfg = lambda v: json.loads((v / "_brain" / "config.json").read_text(encoding="utf-8"))   # noqa: E731
        self.assertEqual(cfg(a)["siblings"], {"Mine": "../Mine", "B Cortex": "../B Cortex"})
        self.assertEqual(cfg(b)["siblings"], {"A Cortex": "../A Cortex"})
        self.assertEqual(s.sync(self.tmp), [], "nothing changes the second time")
        s.set_enabled(g["id"], False)
        s.sync(self.tmp)
        self.assertEqual(cfg(a)["siblings"], {"Mine": "../Mine"})
        self.assertEqual(cfg(b)["siblings"], {})
        self.assertNotIn(b"\r", (a / "_brain" / "config.json").read_bytes())


class McpBase(unittest.TestCase):
    engine = t.STUB

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-bridges-"))
        self.own = vault(self.tmp, "My Cortex", self.engine)
        self.sib = vault(self.tmp, "Sib Cortex", self.engine)
        vault(self.tmp, "Other Cortex", self.engine)
        self.store = hub_bridges.Store(None)
        self.st = cortex_mcp.Server(self.own, "claude", 10.0, bridges=self.store)

    def tearDown(self):
        cortex_mcp._CTX.allows = None
        shutil.rmtree(self.tmp, ignore_errors=True)

    def say(self, args):
        msg = {"method": "tools/call", "id": 1, "params": {"name": "cortex", "arguments": args}}
        return cortex_mcp.answer(msg, self.st)["result"]["content"][0]["text"]

    def group(self, mode="read", enabled=True, vaults=("My Cortex", "Sib Cortex")):
        g = self.store.create(list(vaults), mode)
        self.store.set_enabled(g["id"], enabled)
        return g


class IsolationTests(McpBase):
    def test_without_a_group_a_sibling_is_refused_and_no_name_leaks(self):
        out = self.say({"action": "stats", "vault": "Sib Cortex"})
        self.assertIn("no vault named Sib Cortex is combined", out)
        self.assertNotIn("argv", out)
        out = self.say({"action": "stats", "vault": "Nope"})
        self.assertNotIn("Other Cortex", out)
        self.assertNotIn("Sib Cortex", out)

    def test_an_enabled_group_allows_the_read_and_a_disabled_one_does_not(self):
        g = self.group(enabled=False)
        self.assertIn("is combined", self.say({"action": "stats", "vault": "Sib Cortex"}))
        self.store.set_enabled(g["id"], True)
        self.assertIn("argv stats", self.say({"action": "stats", "vault": "Sib Cortex"}))
        self.assertIn("is combined", self.say({"action": "stats", "vault": "Other Cortex"}), "not in the group")
        self.store.set_enabled(g["id"], False)
        self.assertIn("is combined", self.say({"action": "stats", "vault": "Sib Cortex"}))

    def test_the_lan_scope_still_applies(self):
        self.group()
        cortex_mcp._CTX.allows = lambda n: n != "Sib Cortex"   # a local-only cortex seen from the LAN listener
        self.assertIn("is combined", self.say({"action": "stats", "vault": "Sib Cortex"}))
        cortex_mcp._CTX.allows = lambda n: True
        self.assertIn("argv stats", self.say({"action": "stats", "vault": "Sib Cortex"}))

    def test_a_write_to_a_peer_is_refused_in_read_mode_and_goes_through_in_maintain_mode(self):
        g = self.group("read")
        learn = {"action": "learn", "vault": "Sib Cortex", "up": "a", "title": "b", "summary": "c", "content": "d",
                 "evidence": "e"}
        out = self.say(learn)
        self.assertIn("read mode", out)
        self.assertNotIn("argv learn", out)
        self.store.set_mode(g["id"], "maintain")
        self.assertIn("argv learn --up a --title b", self.say(learn))
        self.assertIn("by claude", self.say(learn), "under the calling agent's name")

    def test_a_server_with_no_store_keeps_to_the_siblings_its_config_declares(self):
        st = cortex_mcp.Server(self.own, "claude", 10.0)
        self.assertEqual(cortex_mcp.combined(st), {})
        (self.own / "_brain" / "config.json").write_text(json.dumps({"siblings": {"Sib Cortex": "../Sib Cortex"}}),
                                                         encoding="utf-8")
        self.assertEqual(cortex_mcp.combined(st), {"Sib Cortex": "read"})


class SigTests(unittest.TestCase):
    def test_sig_parses_a_sibling_line_of_recall_all_and_the_older_forms(self):
        m = cortex_mcp.SIG.match("{Claude Cortex} [L2] Hub TLS \u2014 how the hub speaks HTTPS")
        self.assertEqual((m.group("vault"), m.group("title")), ("Claude Cortex", "Hub TLS"))
        m = cortex_mcp.SIG.match("[L2] Claude Cortex::Hub TLS \u2014 summary")
        self.assertEqual((m.group("vault"), m.group("title")), ("Claude Cortex", "Hub TLS"))
        m = cortex_mcp.SIG.match("[L3] Plain \u2014 summary")
        self.assertEqual((m.group("vault"), m.group("title")), (None, "Plain"))
        self.assertIsNone(cortex_mcp.SIG.match("# sibling vault X (read it with its own brain.py):"))


class FederatedTests(McpBase):
    engine = RECALL

    def test_ask_reads_the_combined_cortex_by_default_and_never_one_that_is_not(self):
        self.group()
        (self.own / "MAP.md").write_text("# MAP\n\n## Hot\n- [[Mine]] \u2014 own\n", encoding="utf-8")
        (self.sib / "MAP.md").write_text("# MAP\n\n## Hot\n- [[Theirs]] \u2014 sib\n", encoding="utf-8")
        out = self.say({"action": "ask", "query": "x", "reads": 2})
        self.assertIn("{Sib Cortex} [L2] Their Title", out)
        self.assertNotIn("Secret Title", out, "a cortex outside the group is dropped from the ranking")
        self.assertIn("## read Their Title", out)
        self.assertIn("argv read Their Title", out)
        out = self.say({"action": "brief", "query": "x", "reads": 2})
        self.assertIn("## combined", out)
        self.assertIn("### Sib Cortex (read)", out)
        self.assertIn("[[Theirs]]", out)
        self.assertIn("{Sib Cortex} [L2] Their Title", out)
        self.assertNotIn("{Sib Cortex}", self.say({"action": "ask", "query": "x", "all": False}))

    def test_without_a_group_nothing_of_another_cortex_shows(self):
        out = self.say({"action": "ask", "query": "x", "reads": 2, "all": True})
        self.assertNotIn("Their Title", out)
        self.assertNotIn("Secret Title", out)
        self.assertNotIn("## combined", self.say({"action": "brief"}))

    def test_the_instructions_name_the_combined_cortexes_their_mode_and_the_citation(self):
        self.assertNotIn("combined with", cortex_mcp.server_instructions(self.st))
        self.group("maintain")
        self.group("read", vaults=("My Cortex", "Other Cortex"))
        text = cortex_mcp.server_instructions(self.st)
        self.assertIn("combined with Other Cortex (read), Sib Cortex (maintain)", text)
        self.assertIn("[[Vault::Title]]", text)
        self.assertIn("writes there are refused", text)


class HubApiTests(unittest.TestCase):
    """Admins only: the localhost listener is the owner's, a LAN listener with no sign-in is nobody's."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-bridges-"))
        for n in ("A Cortex", "B Cortex", "C Cortex"):
            vault(self.tmp, n)
        self.store = hub_bridges.Store(None)
        self.saved = (cortex_hub.Hub.root, cortex_hub.Hub.mcp_hub)
        cortex_hub.Hub.root = self.tmp
        cortex_hub.Hub.mcp_hub = cortex_mcp.Hub(self.tmp, 10.0, bridges=self.store)
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), cortex_hub.Hub)
        lan = type("LanHub", (cortex_hub.Hub,), {"scope": "lan", "key": "the-key", "allowed": {"127.0.0.1"}})
        self.lan = ThreadingHTTPServer(("127.0.0.1", 0), lan)
        for h in (self.httpd, self.lan):
            threading.Thread(target=h.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}"
        self.lan_base = f"http://127.0.0.1:{self.lan.server_address[1]}"

    def tearDown(self):
        for h in (self.httpd, self.lan):
            h.shutdown()
            h.server_close()
        cortex_hub.Hub.root, cortex_hub.Hub.mcp_hub = self.saved
        shutil.rmtree(self.tmp, ignore_errors=True)

    def call(self, path, body=None, csrf=True, base=None):
        base = base or self.base
        h = {"Origin": base, "Content-Type": "application/json"}
        if csrf:
            h["X-Cortex-Csrf"] = cortex_hub.Hub.csrf
        req = urllib.request.Request(base + path, data=None if body is None else json.dumps(body).encode(), headers=h)
        try:
            with urllib.request.urlopen(req) as r:
                return r.status, json.loads(r.read() or b"null")
        except urllib.error.HTTPError as e:
            with e:
                return e.code, e.read().decode()

    def test_an_admin_makes_switches_re_modes_and_deletes_a_group(self):
        code, got = self.call("/api/bridges/create", {"vaults": ["A Cortex", "B Cortex"], "mode": "read"})
        self.assertEqual((code, got["enabled"], got["mode"]), (200, False, "read"))
        gid = got["id"]
        self.assertEqual(self.call("/api/bridges/create", {"vaults": ["A Cortex", "Ghost"]})[0], 400)
        self.assertEqual(self.call("/api/bridges/create", {"vaults": ["A Cortex"]})[0], 400)
        code, got = self.call("/api/bridges/enabled", {"id": gid, "enabled": True})
        self.assertEqual((code, got["enabled"]), (200, True))
        self.assertEqual(self.store.peers("A Cortex"), {"B Cortex": "read"})
        cfg = json.loads((self.tmp / "A Cortex" / "_brain" / "config.json").read_text(encoding="utf-8"))
        self.assertIn("B Cortex", cfg["siblings"], "the engine's recall --all follows the group")
        self.assertEqual(self.call("/api/bridges/mode", {"id": gid, "mode": "maintain"})[1]["mode"], "maintain")
        self.assertEqual(self.call("/api/bridges/mode", {"id": gid, "mode": "root"})[0], 400)
        self.assertEqual(self.call("/api/bridges/enabled", {"id": "nope", "enabled": True})[0], 404)
        code, got = self.call("/api/bridges")
        self.assertEqual((code, [g["id"] for g in got["groups"]], got["vaults"]), (200, [gid], ["A Cortex", "B Cortex", "C Cortex"]))
        self.assertEqual(self.call("/api/bridges/delete", {"id": gid})[0], 200)
        self.assertEqual(self.store.peers("A Cortex"), {})
        cfg = json.loads((self.tmp / "A Cortex" / "_brain" / "config.json").read_text(encoding="utf-8"))
        self.assertEqual(cfg["siblings"], {})

    def test_a_vault_with_git_ends_clean_and_one_without_git_still_syncs(self):
        import os
        import subprocess
        from unittest import mock
        a, b = self.tmp / "A Cortex", self.tmp / "B Cortex"
        git = lambda *x: subprocess.run(["git", "-C", str(a), *x], capture_output=True, text=True)   # noqa: E731
        git("init", "-q")
        git("config", "user.name", "T")
        git("config", "user.email", "t@t")
        git("config", "core.autocrlf", "false")
        git("add", "-A")
        git("commit", "-q", "-m", "start")
        env = {"CORTEX_GIT_NAME": "Owner", "CORTEX_GIT_EMAIL": "owner@example.com"}
        with mock.patch.dict(os.environ, env):
            gid = self.call("/api/bridges/create", {"vaults": ["A Cortex", "B Cortex"]})[1]["id"]
            self.assertEqual(git("status", "--porcelain").stdout, "")
            self.call("/api/bridges/enabled", {"id": gid, "enabled": True})
            self.assertEqual(git("status", "--porcelain").stdout, "")
            self.assertIn("B Cortex", (a / "_brain" / "config.json").read_text(encoding="utf-8"))
            self.assertEqual(git("log", "-1", "--format=%an").stdout.strip(), "Owner")
            self.call("/api/bridges/enabled", {"id": gid, "enabled": False})
            self.assertEqual(git("status", "--porcelain").stdout, "")
            self.assertNotIn("B Cortex", (a / "_brain" / "config.json").read_text(encoding="utf-8"))
            self.call("/api/bridges/enabled", {"id": gid, "enabled": True})
        self.assertIn("A Cortex", (b / "_brain" / "config.json").read_text(encoding="utf-8"), "no git: still synced")

    def test_the_page_csrf_is_required(self):
        self.assertEqual(self.call("/api/bridges/create", {"vaults": ["A Cortex", "B Cortex"]}, csrf=False)[0], 403)
        self.assertEqual(self.store.list(), [])

    def test_only_a_hub_admin_manages_groups(self):
        g = self.store.create(["A Cortex", "B Cortex"])
        for path, body in (("/api/bridges/create", {"vaults": ["A Cortex", "C Cortex"]}),
                           ("/api/bridges/enabled", {"id": g["id"], "enabled": True}),
                           ("/api/bridges/delete", {"id": g["id"]})):
            self.assertIn(self.call(path, body, base=self.lan_base)[0], (401, 403), path)
        self.assertIn(self.call("/api/bridges", base=self.lan_base)[0], (401, 403))
        self.assertEqual([x["id"] for x in self.store.list()], [g["id"]])
        self.assertFalse(self.store.get(g["id"])["enabled"])

    def test_the_menu_entry_is_only_for_an_admin_on_a_hub_with_mcp(self):
        code, got = self.call("/api/vaults")
        self.assertTrue(got["hub"]["combine"])
        cortex_hub.Hub.mcp_hub = None
        code, got = self.call("/api/vaults")
        self.assertFalse(got["hub"]["combine"])
        self.assertEqual(self.call("/api/bridges/create", {"vaults": ["A Cortex", "B Cortex"]})[0], 404)


class LanAdminTests(unittest.TestCase):
    """On the LAN listener a signed-in person who is no hub admin cannot combine cortexes; the access key can."""

    PW = "correct horse battery"

    def setUp(self):
        import hub_users
        from urllib.parse import urlencode
        self.urlencode = urlencode
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-bridges-"))
        for n in ("A Cortex", "B Cortex"):
            vault(self.tmp, n)
        data = self.tmp / ".cortex-hub"
        data.mkdir()
        for n in ("A Cortex", "B Cortex"):
            cortex_hub.save_scope(data, n, "lan")
        self.store = hub_bridges.Store(None)
        self.users = hub_users.Store(data / "users.json")
        self.users.accept(self.users.invite("Ana", False, {"A Cortex": "admin", "B Cortex": "admin"}, "Owner"), "", self.PW)
        self.saved = cortex_hub.Hub.mcp_hub
        cortex_hub.Hub.mcp_hub = cortex_mcp.Hub(self.tmp, 10.0, bridges=self.store)
        self.lan = type("LanHub", (cortex_hub.Hub,), {
            "root": self.tmp, "data": data, "scope": "lan", "domain": "athena.cortex.home", "key": "the-access-key",
            "allowed": {"athena.cortex.home", "127.0.0.1"}, "lan_domain": "athena.cortex.home", "lan_names": [],
            "users": self.users, "login_limiter": cortex_hub.hub_oauth.Limiter()})
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), self.lan)
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}"

    def tearDown(self):
        self.httpd.shutdown()
        self.httpd.server_close()
        cortex_hub.Hub.mcp_hub = self.saved
        shutil.rmtree(self.tmp, ignore_errors=True)

    def call(self, path, data=None, headers=None, body=None):
        h = {"Host": "athena.cortex.home", "Origin": "https://athena.cortex.home", **(headers or {})}
        if body is not None:
            data = json.dumps(body).encode()
            h.update({"Content-Type": "application/json", "X-Cortex-Csrf": self.lan.csrf})

        class No(urllib.request.HTTPRedirectHandler):
            def redirect_request(self, *a, **k):
                return None
        try:
            with urllib.request.build_opener(No).open(urllib.request.Request(self.base + path, data=data, headers=h)) as r:
                return r.status, r.read().decode(), dict(r.headers)
        except urllib.error.HTTPError as e:
            with e:
                return e.code, e.read().decode(), dict(e.headers)

    def sign_in(self, **form):
        status, body, headers = self.call("/login", self.urlencode(form).encode())
        self.assertEqual(status, 302, body)
        return {"Cookie": headers["Set-Cookie"].split(";")[0]}

    def test_a_cortex_admin_who_is_no_hub_admin_is_refused(self):
        ana = self.sign_in(user="Ana", password=self.PW)
        pair = {"vaults": ["A Cortex", "B Cortex"]}
        self.assertEqual(self.call("/api/bridges", headers=ana)[0], 403)
        self.assertEqual(self.call("/api/bridges/create", headers=ana, body=pair)[0], 403)
        self.assertEqual(self.store.list(), [])
        self.assertFalse(json.loads(self.call("/api/vaults", headers=ana)[1])["hub"]["combine"])
        admin = self.sign_in(key="the-access-key")
        self.assertEqual(self.call("/api/bridges/create", headers=admin, body=pair)[0], 200)
        self.assertEqual(self.call("/api/bridges", headers=admin)[0], 200)
        self.assertTrue(json.loads(self.call("/api/vaults", headers=admin)[1])["hub"]["combine"])


if __name__ == "__main__":
    unittest.main()
