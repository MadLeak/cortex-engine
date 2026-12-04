"""Hub tests. Run: python3 -m unittest scripts/test_cortex_hub.py"""
import json
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cortex_hub  # noqa: E402


class HubTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        v = root / "Fern Cortex" / "_brain"
        (v / "scripts").mkdir(parents=True)
        (v / "scripts" / "brain.py").write_text("")
        (v / "generated").mkdir()
        (v / "state").mkdir()
        (v / "Panel.html").write_text("<html>panel</html>")
        (v / "config.json").write_text("{}")
        (v / "generated" / "graph.json").write_text(json.dumps({"version": "2.11.0", "cold": {"_inbox": 2}, "nodes": [
            {"layer": 1, "status": "consolidated"}, {"layer": 3, "status": "seed"}, {"layer": 3, "status": "provisional"}]}))
        (v / "state" / "activity.js").write_text(cortex_hub.ACTIVITY_PREFIX + json.dumps({"vault": "Fern Cortex", "events": [
            {"t": "2020-01-01T10:00:00", "e": "recall", "q": "when to water", "i": 1},
            {"t": "2020-01-01T10:00:01", "e": "activated", "title": "Beds", "i": 2}]}) + ";\n")
        (root / "notes").mkdir()   # not a vault: no _brain/scripts/brain.py
        cortex_hub.Hub.root = root
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), cortex_hub.Hub)
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}"

    def tearDown(self):
        self.httpd.shutdown()
        self.httpd.server_close()
        self.tmp.cleanup()

    def get(self, path, headers=None):
        try:
            with urllib.request.urlopen(urllib.request.Request(self.base + path, headers=headers or {})) as r:
                return r.status, r.read().decode()
        except urllib.error.HTTPError as e:
            e.close()
            return e.code, ""

    def post(self, path, data: bytes, headers=None):
        h = {"Origin": self.base, "Content-Type": "application/json", "X-Cortex-Csrf": cortex_hub.Hub.csrf, **(headers or {})}
        try:
            with urllib.request.urlopen(urllib.request.Request(self.base + path, data=data, headers=h)) as r:
                return r.status, r.read().decode()
        except urllib.error.HTTPError as e:
            with e:
                return e.code, e.read().decode()

    def test_serves_only_the_panel_files(self):
        self.assertEqual(self.get("/v/Fern%20Cortex/Panel.html"), (200, "<html>panel</html>"))
        self.assertEqual(self.get("/v/Fern%20Cortex/state/activity.js")[0], 200)
        for path in ("/v/Fern%20Cortex/config.json", "/v/Fern%20Cortex/../config.json", "/v/Fern%20Cortex/%2e%2e/config.json",
                     "/v/notes/Panel.html", "/etc/passwd"):
            self.assertEqual(self.get(path)[0], 404, path)

    def test_cards_sum_layers_seeds_and_latest_activity(self):
        status, body = self.get("/api/vaults")
        (v,) = json.loads(body)["vaults"]
        self.assertEqual((status, v["name"], v["version"], v["nodes"], v["inbox"]), (200, "Fern Cortex", "2.11.0", 3, 2))
        self.assertEqual((v["layers"], v["status"]["seed"], v["status"]["provisional"]), ({"1": 1, "2": 0, "3": 2}, 1, 1))
        cfg = Path(self.tmp.name) / "Fern Cortex" / "_brain" / "config.json"
        cfg.write_text(json.dumps({"layers": 4}))
        (v4,) = json.loads(self.get("/api/vaults")[1])["vaults"]
        self.assertEqual(list(v4["layers"]), ["1", "2", "3", "4"], "a card counts the layers its vault has")
        cfg.write_text(json.dumps({"layers": 9}))
        (v9,) = json.loads(self.get("/api/vaults")[1])["vaults"]
        self.assertEqual(list(v9["layers"]), ["1", "2", "3"], "a count nobody builds falls back to three")
        cfg.write_text("{}")
        self.assertEqual([e["e"] for e in v["recent"]], ["recall"], "activated events are left out of the card")
        self.assertFalse(v["live"])
        self.assertIn("Cortex hub", self.get("/")[1])

    def test_other_host_names_are_refused(self):
        self.assertEqual(self.get("/api/vaults", {"Host": "evil.example:80"})[0], 421, "DNS rebinding")
        self.assertEqual(self.get("/api/vaults", {"Host": "localhost:8790"})[0], 200)

    def test_each_agent_answers_at_its_own_host(self):
        cortex_hub.Hub.domain = "cortex.localhost"
        try:
            self.assertEqual(self.get("/", {"Host": "fern.cortex.localhost"}), (200, "<html>panel</html>"))
            self.assertEqual(self.get("/state/activity.js", {"Host": "fern.cortex.localhost"})[0], 200)
            self.assertEqual(self.get("/config.json", {"Host": "fern.cortex.localhost"})[0], 404)
            self.assertEqual(self.get("/", {"Host": "kale.cortex.localhost"})[0], 421, "no such agent")
            (v,) = json.loads(self.get("/api/vaults")[1])["vaults"]
            self.assertEqual(v["url"], "http://fern.cortex.localhost:443/")
        finally:
            cortex_hub.Hub.domain = None
        self.assertEqual(cortex_hub.subdomain("OpenCode Cortex"), "opencode")

    def test_mcp_rides_the_hub_behind_each_vaults_token(self):
        v = cortex_hub.Hub.root / "Fern Cortex"
        token = cortex_hub.cortex_mcp.ensure_token(v)
        ping = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "ping"}).encode()
        bearer = {"Authorization": f"Bearer {token}", "Origin": ""}
        self.assertEqual(self.post("/mcp/fern", ping, bearer)[0], 403, "--mcp off: the page's checks, no MCP")
        cortex_hub.Hub.mcp_hub, cortex_hub.Hub.mcp_require_token = cortex_hub.cortex_mcp.Hub(cortex_hub.Hub.root, 10.0), True
        try:
            status, out = self.post("/mcp/fern", ping, {"Authorization": f"Bearer {token}"})
            self.assertEqual((status, json.loads(out)["result"]), (200, {}))
            self.assertEqual(self.post("/mcp/fern", ping, {"Authorization": "Bearer guess"})[0], 401)
            self.assertEqual(self.post("/mcp/fern", ping, {"Authorization": f"Bearer {token}", "Host": "evil.example"})[0],
                             421, "DNS rebinding")
            self.assertEqual(self.get("/mcp/fern")[0], 405)
            self.assertIn(cortex_hub.cortex_mcp.TOKEN_IGNORE, (v / ".gitignore").read_text(encoding="utf-8"))
        finally:
            cortex_hub.Hub.mcp_hub, cortex_hub.Hub.mcp_require_token = None, False
            cortex_hub.Hub.mcp_tokens = {}

    def test_a_scope_is_saved_even_before_the_data_folder_exists(self):
        data = cortex_hub.Hub.root / ".cortex-hub"
        cortex_hub.save_scope(data, "Fern Cortex", "local")
        self.assertEqual(cortex_hub.load_scopes(data), {"Fern Cortex": "local"})

    def test_with_mcp_connecting_gives_the_clients_config_not_a_python_prompt(self):
        cortex_hub.Hub.mcp_hub = cortex_hub.cortex_mcp.Hub(cortex_hub.Hub.root, 10.0)
        cortex_hub.Hub.domain, cortex_hub.Hub.public_port = "cortex.localhost", 8790
        try:
            status, out = self.post("/api/connect", json.dumps(
                {"agent": "Fern", "kind": "claude-code", "vault": "Fern Cortex", "role": "curator"}).encode(),
                {"Host": "localhost:8790", "Origin": "http://localhost:8790"})
        finally:
            cortex_hub.Hub.mcp_hub, cortex_hub.Hub.domain, cortex_hub.Hub.public_port = None, None, 443
        self.assertEqual(status, 200, out)
        out = json.loads(out)
        token = cortex_hub.cortex_mcp.token_path(cortex_hub.Hub.root / "Fern Cortex").read_text(encoding="utf-8").strip()
        p = out["prompt"]
        self.assertTrue(out["mcp"])
        self.assertIn('claude mcp add --transport http --scope user fern-cortex "http://cortex.localhost:8790/mcp/'
                      'Fern%20Cortex?by=fern" --header "Authorization: Bearer ' + token + '"', p)
        self.assertIn('"httpUrl"', cortex_hub.mcp_setup("Fern", "Fern Cortex", "gemini", "reader", "fern",
                                                        "http://x", "t"))
        self.assertIn("docker exec -i", p)
        self.assertNotIn("brain.py", p)

    def test_one_nav_for_every_destination_and_the_panels_menu_is_an_accessible_button(self):
        status, page = self.get("/agents")
        self.assertEqual(status, 200)
        self.assertIn('<button type="button" class="navlink" id="nav-panels"', page)
        self.assertNotIn('<summary>Panels</summary>', page, "no filled <summary> next to plain links")
        for hook in ('aria-haspopup="true"', 'aria-expanded="false"', 'role="menu"', 'rel="manifest"', 'name="theme-color"',
                     "serviceWorker.register('/sw.js'", "ArrowDown", "Escape", "aria-current"):
            self.assertIn(hook, page)
        self.assertNotIn("Fern Cortex", page, "the list of panels is read from /api/vaults, never written into the page")
        self.assertEqual(self.get("/panel/fern")[0], 200, "a deep link opens the shell on that panel")
        self.assertIn("bar.className = 'hubbar'", (Path(__file__).parents[1] / "template-vault/_brain/scripts/panel.html").read_text(encoding="utf-8"),
                      "a panel opened on its own carries the hub bar; it comes from the template, so a rebuild keeps it")

    def test_the_page_knows_when_the_hub_serves_mcp(self):
        self.assertFalse(json.loads(self.get("/api/vaults")[1])["hub"]["mcp"])
        cortex_hub.Hub.mcp_hub = cortex_hub.cortex_mcp.Hub(cortex_hub.Hub.root, 10.0)
        try:
            self.assertTrue(json.loads(self.get("/api/vaults")[1])["hub"]["mcp"])
        finally:
            cortex_hub.Hub.mcp_hub = None
        page = self.get("/connect")[1]
        for hook in ('id="c-python-row"', 'id="c-sub"', 'id="c-custom"', 'id="c-out-lead"', "function mode()",
                     "function openFromLink()", "get('settings')"):
            self.assertIn(hook, page)

    def test_local_http_links_lan_vaults_over_https(self):
        """--local-http: plain HTTP on this machine, HTTPS on the LAN listener, each with its own port in the links."""
        local = type("LocalHttp", (cortex_hub.Hub,), {"domain": "cortex.localhost", "tls": None, "public_port": 8790,
                                                       "lan_domain": "alastor.cortex.home", "lan_ip": "192.168.1.20",
                                                       "lan_tls": True, "lan_public_port": 443})
        h = local.__new__(local)
        self.assertEqual(h.vault_url("Fern Cortex", "local"), "http://fern.cortex.localhost:8790/")
        self.assertEqual(h.vault_url("Fern Cortex", "lan"), "https://fern.alastor.cortex.home/")
        self.assertEqual(h.url("192.168.1.20", lan=True), "https://192.168.1.20")
        local.lan_public_port = 8443
        self.assertEqual(h.vault_url("Fern Cortex", "lan"), "https://fern.alastor.cortex.home:8443/")

    def test_connect_needs_same_origin_and_the_page_token(self):
        body = json.dumps({"agent": "Fern", "kind": "codex", "vault": "Fern Cortex", "role": "reader"}).encode()
        self.assertEqual(self.post("/api/connect", body, {"Origin": "https://evil.example"})[0], 403)
        self.assertEqual(self.post("/api/connect", body, {"X-Cortex-Csrf": "guess"})[0], 403)
        status, out = self.post("/api/connect", json.dumps({"agent": "../x", "kind": "codex"}).encode())
        self.assertEqual(status, 400, out)

    def test_joining_a_vault_gives_a_prompt_with_the_hosts_paths(self):
        cortex_hub.Hub.host_root = "C:\\Users\\me/Vaults"   # compose writes ${USERPROFILE}/Vaults
        try:
            status, out = self.post("/api/connect", json.dumps(
                {"agent": "Fern", "kind": "hermes", "vault": "Fern Cortex", "role": "reader", "python": "py"}).encode())
        finally:
            cortex_hub.Hub.host_root = None
        self.assertEqual(status, 200, out)
        out = json.loads(out)
        self.assertFalse(out["created"])
        p = out["prompt"]
        self.assertIn('py "C:\\Users\\me\\Vaults\\Fern Cortex\\_brain\\scripts\\brain.py" doctor', p)
        self.assertIn("<!-- cortex:fern-cortex -->", p)
        self.assertIn("===== SKILL B =====", p, "Hermes gets its skill")
        self.assertIn("--by fern", p)
        self.assertIn("first commit", p, "the fake vault has no git repository")

    def test_creating_a_vault_runs_new_vault(self):
        status, out = self.post("/api/connect", json.dumps({"agent": "Kale", "kind": "codex", "role": "curator"}).encode())
        self.assertEqual(status, 200, out)
        out = json.loads(out)
        v = cortex_hub.Hub.root / "Kale Cortex"
        self.assertTrue(out["created"])
        self.assertTrue((v / "_brain/scripts/brain.py").is_file() and (v / "_brain/Panel.html").is_file())
        self.assertIn("~/.codex/AGENTS.md", out["prompt"].replace("\\", "/"))
        self.assertIn("Curate (you are this vault's curator)", out["prompt"])
        self.assertEqual(self.post("/api/connect", json.dumps({"agent": "Kale", "kind": "codex"}).encode())[0], 400,
                         "an existing folder is never overwritten")

    def test_every_view_serves_the_same_shell(self):
        for path in ("/", "/agents", "/wall", "/review", "/connect", "/panel/Fern%20Cortex", "/panel/fern-cortex"):
            with urllib.request.urlopen(self.base + path) as r:
                body = r.read().decode()
                self.assertEqual(r.status, 200, path)
                self.assertTrue(r.headers["Content-Type"].startswith("text/html"), path)
            self.assertIn('id="review"', body, path)
            self.assertIn("data-link", body, path)
            self.assertNotIn("__CSRF__", body)
        self.assertEqual(self.get("/nope")[0], 404)
        self.assertEqual(self.get("/panel")[0], 404)

    def test_review_lists_verdicts_and_applies_only_the_owners_decisions(self):
        status, out = self.post("/api/connect", json.dumps({"agent": "Kale", "kind": "codex", "role": "curator"}).encode())
        self.assertEqual(status, 200, out)
        v = cortex_hub.Hub.root / "Kale Cortex"
        sys.path.insert(0, str(v / "_brain/scripts"))
        import brain_core
        brain = [sys.executable, str(v / "_brain/scripts/brain.py"), "new"]
        subprocess.run(brain + ["--layer", "1", "--title", "Garden", "--summary", "What grows in the beds and when it is watered."], check=True, capture_output=True)
        subprocess.run(brain + ["--layer", "2", "--up", "Garden", "--title", "Kale Waters Weekly",
                                "--summary", "Kale beds get water every Sunday morning, more in a heat wave."], check=True, capture_output=True)
        seed = brain_core.Vault(v).node("Kale Waters Weekly")
        store = cortex_hub.review_dir(cortex_hub.Hub.root, None)
        store.mkdir(parents=True)
        (store / "Kale Cortex.jsonl").write_text(json.dumps({"id": seed.key, "title": seed.title, "action": "consolidate", "hash": "x"}) + "\n")
        self.assertEqual(json.loads(self.get("/api/review")[1])["vaults"][0]["open"], 1)
        self.assertEqual(self.get("/review")[0], 200)
        body = json.dumps({"vault": "Kale Cortex", "decisions": {seed.key: "consolidated"}}).encode()
        self.assertEqual(self.post("/api/review/apply", body, {"X-Cortex-Csrf": "guess"})[0], 403)
        self.assertEqual(self.post("/api/review/apply", json.dumps({"vault": "Kale Cortex", "decisions": {seed.key: "delete"}}).encode())[0], 500)
        status, out = self.post("/api/review/apply", body)
        self.assertEqual(status, 200, out)
        self.assertEqual(json.loads(out)["changed"], 1)
        self.assertEqual(brain_core.Vault(v).by_key()[seed.key].status, "consolidated")
        self.assertEqual(json.loads(self.get("/api/review")[1])["vaults"][0]["open"], 0, "a decided node leaves the queue")


class ScopeTest(unittest.TestCase):
    """A vault marked lan shows on the LAN listener; a local one never leaves this machine."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        for name in ("Fern Cortex", "Kale Cortex"):
            v = root / name / "_brain"
            (v / "scripts").mkdir(parents=True)
            (v / "scripts" / "brain.py").write_text("")
            (v / "Panel.html").write_text(f"<html>{name}</html>")
        data = root / ".cortex-hub"
        data.mkdir()
        cortex_hub.save_scope(data, "Kale Cortex", "lan")
        self.lan = type("LanHub", (cortex_hub.Hub,), {"root": root, "data": data, "scope": "lan", "domain": "cortex.home",
                                                      "allowed": {"cortex.home", "127.0.0.1"}, "lan_domain": "cortex.home"})
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), self.lan)
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}"

    def tearDown(self):
        self.httpd.shutdown()
        self.httpd.server_close()
        self.tmp.cleanup()

    def get(self, path, host):
        try:
            with urllib.request.urlopen(urllib.request.Request(self.base + path, headers={"Host": host})) as r:
                return r.status, r.read().decode()
        except urllib.error.HTTPError as e:
            e.close()
            return e.code, ""

    def test_lan_listener_shows_only_lan_vaults(self):
        self.assertEqual(self.get("/", "kale.cortex.home"), (200, "<html>Kale Cortex</html>"))
        self.assertEqual(self.get("/", "fern.cortex.home")[0], 421, "a local vault has no LAN host")
        (v,) = json.loads(self.get("/api/vaults", "cortex.home")[1])["vaults"]
        self.assertEqual((v["name"], v["scope"]), ("Kale Cortex", "lan"))
        self.assertEqual(self.get("/v/Fern%20Cortex/Panel.html", "cortex.home")[0], 404)
        self.assertEqual(self.get("/v/kale/", "127.0.0.1"), (200, "<html>Kale Cortex</html>"), "by IP, by agent label")
        self.assertEqual(self.get("/v/fern/", "127.0.0.1")[0], 404)

    def test_connect_records_the_scope_and_refuses_lan_without_a_lan_listener(self):
        root, data, lock = self.lan.root, self.lan.data, threading.Lock()
        out = cortex_hub.connect(root, str(root), {"agent": "Fern", "kind": "codex", "vault": "Fern Cortex", "scope": "lan"},
                                 "o", lock, data, lan=True)
        self.assertEqual(out["scope"], "lan")
        self.assertEqual(cortex_hub.load_scopes(data)["Fern Cortex"], "lan")
        with self.assertRaises(ValueError):
            cortex_hub.connect(root, str(root), {"agent": "Fern", "kind": "codex", "vault": "Fern Cortex", "scope": "lan"},
                               "o", lock, data, lan=False)


class LanProxyTest(unittest.TestCase):
    """A hub on a server behind a reverse proxy: the LAN listener answers the proxied name, serves MCP for the cortexes
    marked lan behind each vault's token, and treats whoever signed in with the access key as the owner."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        for name in ("Fern Cortex", "Kale Cortex"):
            v = root / name / "_brain"
            (v / "scripts").mkdir(parents=True)
            (v / "scripts" / "brain.py").write_text("")
            (v / "Panel.html").write_text(f"<html>{name}</html>")
            (v / "config.json").write_text("{}")
        data = root / ".cortex-hub"
        data.mkdir()
        cortex_hub.save_scope(data, "Kale Cortex", "lan")
        self.kale = cortex_hub.cortex_mcp.ensure_token(root / "Kale Cortex")
        self.fern = cortex_hub.cortex_mcp.ensure_token(root / "Fern Cortex")
        self.lan = type("LanHub", (cortex_hub.Hub,), {
            "root": root, "data": data, "scope": "lan", "domain": "athena.cortex.home", "key": "the-access-key",
            "allowed": {"athena.cortex.home", "cortex.example.com"}, "lan_domain": "athena.cortex.home",
            "lan_names": ["cortex.example.com"], "sessions": {},
            "mcp_hub": cortex_hub.cortex_mcp.Hub(root, 10.0), "mcp_require_token": True, "mcp_tokens": {}})
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), self.lan)
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}"

    def tearDown(self):
        self.httpd.shutdown()
        self.httpd.server_close()
        self.tmp.cleanup()

    def call(self, path, data=None, headers=None):
        h = {"Host": "cortex.example.com", **(headers or {})}
        req = urllib.request.Request(self.base + path, data=data, headers=h)
        opener = urllib.request.build_opener(NoRedirect)
        try:
            with opener.open(req) as r:
                return r.status, r.read().decode(), dict(r.headers)
        except urllib.error.HTTPError as e:
            with e:
                return e.code, e.read().decode(), dict(e.headers)

    def sign_in(self) -> dict:
        status, _, headers = self.call("/login", b"key=the-access-key")
        self.assertEqual(status, 302)
        cookie = headers["Set-Cookie"]
        self.assertNotIn("Domain=", cookie, "the proxied name is not under the LAN domain: a host-only cookie")
        return {"Cookie": cookie.split(";")[0]}

    def test_mcp_serves_lan_cortexes_behind_their_tokens_without_signing_in(self):
        ping = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "ping"}).encode()
        ok = self.call("/mcp/Kale%20Cortex", ping, {"Authorization": f"Bearer {self.kale}", "Content-Type": "application/json"})
        self.assertEqual((ok[0], json.loads(ok[1])["result"]), (200, {}))
        self.assertEqual(self.call("/mcp/Kale%20Cortex", ping, {"Authorization": "Bearer guess"})[0], 401)
        self.assertEqual(self.call("/mcp/Fern%20Cortex", ping, {"Authorization": f"Bearer {self.fern}"})[0], 404,
                         "a local cortex is not served on the LAN listener, even with its token")
        self.assertEqual(json.loads(self.call("/mcp/health")[1])["vaults"], ["Kale Cortex"])
        self.assertEqual(self.call("/mcp/Kale%20Cortex", ping, {"Authorization": f"Bearer {self.kale}",
                                                                  "Host": "evil.example"})[0], 421)

    def test_the_page_asks_for_the_key_and_the_signed_in_owner_may_change_a_cortex(self):
        self.assertEqual(self.call("/api/vaults")[0], 401)
        self.assertEqual(self.call("/api/cortex/Kale%20Cortex/settings")[0], 401)
        cookie = self.sign_in()
        hub = json.loads(self.call("/api/vaults", headers=cookie)[1])["hub"]
        self.assertTrue(hub["owner"])
        self.assertEqual(self.call("/api/cortex/Kale%20Cortex/settings", headers=cookie)[0], 200)
        self.assertEqual(self.lan.mcp_base(self.lan.__new__(self.lan)), "https://cortex.example.com",
                         "agents are given the proxied name")

    def test_panels_open_by_path_on_the_proxied_name(self):
        cookie = self.sign_in()
        kale = json.loads(self.call("/api/vaults", headers=cookie)[1])["vaults"][0]
        self.assertEqual((kale["url"], kale["lan_url"]), ("https://cortex.example.com/v/kale/",) * 2,
                         "only the proxied name resolves: no <agent>.<host>.cortex.home link")
        self.assertNotIn("ip_url", kale)
        self.assertEqual(self.call("/v/kale/Panel.html", headers=cookie)[1], "<html>Kale Cortex</html>")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


class TlsTest(unittest.TestCase):
    """A new machine name or address renews the server certificate under the same CA; nothing public can be signed."""

    def test_the_ca_outlives_a_new_address(self):
        import shutil
        import subprocess
        import hub_tls
        if not shutil.which("openssl"):
            self.skipTest("no openssl")
        with tempfile.TemporaryDirectory() as d:
            tls, zones = Path(d), ["cortex.local", "cortex.home", "localhost"]
            hub_tls.ensure(tls, ["cortex.local", "*.cortex.local", "alastor.cortex.home"], ["127.0.0.1", "10.0.0.100"], zones)
            ca = (tls / "ca.crt").read_bytes()
            done = hub_tls.ensure(tls, ["cortex.local", "*.cortex.local", "zeus.cortex.home"], ["127.0.0.1", "192.168.1.9"], zones)[2]
            self.assertEqual((tls / "ca.crt").read_bytes(), ca, "same CA")
            self.assertEqual(len(done), 1, "only the server certificate")
            ok = subprocess.run(["openssl", "verify", "-CAfile", str(tls / "ca.crt"), str(tls / "hub.crt")], capture_output=True)
            self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)
            # a certificate for a public name, signed with the CA's own key, does not verify
            subprocess.run(["openssl", "req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
                            "-keyout", f"{d}/x.key", "-out", f"{d}/x.csr", "-subj", "/CN=bank.example"], check=True, capture_output=True)
            Path(d, "x.ext").write_text("subjectAltName=DNS:bank.example\n")
            subprocess.run(["openssl", "x509", "-req", "-in", f"{d}/x.csr", "-CA", str(tls / "ca.crt"), "-CAkey", str(tls / "ca.key"),
                            "-set_serial", "1", "-days", "1", "-extfile", f"{d}/x.ext", "-out", f"{d}/x.crt"], check=True, capture_output=True)
            bad = subprocess.run(["openssl", "verify", "-CAfile", str(tls / "ca.crt"), f"{d}/x.crt"], capture_output=True, text=True)
            self.assertNotEqual(bad.returncode, 0)
            self.assertIn("permitted subtree violation", bad.stdout + bad.stderr)


class DnsTest(unittest.TestCase):
    def test_answers_its_domain_only(self):
        import hub_dns
        import struct

        def ask(name, qtype):
            q = b"".join(bytes([len(x)]) + x.encode() for x in name.split(".")) + b"\0"
            r = hub_dns.answer(struct.pack("!HHHHHH", 9, 0x0100, 1, 0, 0, 0) + q + struct.pack("!HH", qtype, 1),
                               {"cortex.local": "127.0.0.1", "alastor.cortex.home": "10.0.0.100"})
            return r[3] & 15, struct.unpack("!H", r[6:8])[0], r[-4:]
        self.assertEqual(ask("claude.cortex.local", 1), (0, 1, bytes([127, 0, 0, 1])))
        self.assertEqual(ask("Cortex.Local", 1)[:2], (0, 1))
        self.assertEqual(ask("claude.cortex.local", 28)[:2], (0, 0), "no IPv6 record, but the name exists")
        self.assertEqual(ask("evilcortex.local", 1)[:2], (5, 0), "refused")
        self.assertEqual(ask("example.com", 1)[:2], (5, 0))
        self.assertEqual(ask("claude.alastor.cortex.home", 1), (0, 1, bytes([10, 0, 0, 100])))
        self.assertEqual(ask("claude.other.cortex.home", 1)[:2], (5, 0), "another machine's hub answers for itself")


class LanTest(unittest.TestCase):
    """The LAN scope: everything but the sign-in page needs the access key."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        cortex_hub.Hub.root, cortex_hub.Hub.key = Path(self.tmp.name), "test-key-123"
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), cortex_hub.Hub)
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}"

    def tearDown(self):
        cortex_hub.Hub.key = None
        self.httpd.shutdown()
        self.httpd.server_close()
        self.tmp.cleanup()

    def test_sign_in(self):
        class NoRedirect(urllib.request.HTTPRedirectHandler):
            def redirect_request(self, *a, **k):
                return None
        op = urllib.request.build_opener(NoRedirect)

        def call(path, data=None, cookie=None):
            h = {"Origin": self.base, **({"Cookie": cookie} if cookie else {})}
            try:
                r = op.open(urllib.request.Request(self.base + path, data=data, headers=h))
                return r.status, r.headers
            except urllib.error.HTTPError as e:
                e.close()
                return e.code, e.headers

        self.assertEqual(call("/api/vaults")[0], 401)
        self.assertEqual(call("/")[0], 302)
        self.assertEqual(call("/login")[0], 200)
        self.assertEqual(call("/login", b"key=wrong")[0], 401)
        status, h = call("/login", b"key=test-key-123")
        self.assertEqual(status, 302)
        cookie = h["Set-Cookie"]
        self.assertIn("HttpOnly", cookie)
        self.assertIn("SameSite=Strict", cookie)
        self.assertEqual(call("/api/vaults", cookie=cookie.split(";")[0])[0], 200)

    def test_the_install_files_are_public_and_the_pages_behind_the_login_stay_closed(self):
        class NoRedirect(urllib.request.HTTPRedirectHandler):
            def redirect_request(self, *a, **k):
                return None
        op = urllib.request.build_opener(NoRedirect)

        def get(path):
            try:
                with op.open(self.base + path) as r:
                    return r.status, r.read(), r.headers
            except urllib.error.HTTPError as e:
                e.close()
                return e.code, b"", e.headers
        for path in cortex_hub.PWA_PUBLIC:
            self.assertEqual(get(path)[0], 200, path)
        manifest = json.loads(get("/manifest.webmanifest")[1])
        self.assertEqual((manifest["display"], manifest["start_url"], manifest["scope"]), ("standalone", "/agents", "/"))
        self.assertTrue(get("/icon-192.png")[1].startswith(b"\x89PNG"))
        worker = get("/sw.js")[1].decode()
        self.assertIn("'navigate'", worker, "it touches page navigations only")
        for private in ("caches.open", "cache.put", "cache.add", "/api/", "/v/"):
            self.assertNotIn(private, worker, "it stores and mentions no private route")
        self.assertEqual(get("/agents")[0], 302, "the shell itself still needs the login")
        self.assertEqual(get("/api/vaults")[0], 401)
        self.assertEqual(get("/v/x/Panel.html")[0], 302)
        for private in ("Fern", "Kale", "cortex-csrf"):
            self.assertNotIn(private, get("/manifest.webmanifest")[1].decode() + worker)


if __name__ == "__main__":
    unittest.main()


def fake_memory(folder: Path) -> Path:
    """A Claude Code memory folder as it looks on disk: MEMORY.md and one note per memory."""
    m = folder / "C--Users-me-Dev-OfficialRepos-Demo-App" / "memory"
    m.mkdir(parents=True)
    note = lambda name, typ, desc, body: (m / f"{name}.md").write_text(   # noqa: E731
        f"---\nname: {name}\ndescription: {desc}\nmetadata:\n  type: {typ}\n---\n\n{body}\n", encoding="utf-8")
    note("owner-profile", "user", "Engineer who prefers short answers", "Works on data pipelines.")
    note("plan-first", "feedback", "Plan first, act only on an explicit OK",
         "Propose a plan before editing. **Why:** surprises cost a day. See [[owner-profile]] and [[gone-note]].")
    note("mail-rule", "feedback", "Write to me at me@example.com", "Contact: me@example.com")
    note("long-call", "project", "A long call summary", " ".join(["word"] * 400))
    note("qa-dev", "project", "The SQL server is QA, not PROD", "Downloads are allowed, read-only.")
    (m / "MEMORY.md").write_text(
        "- [Owner profile](owner-profile.md) — who\n- [Plan first](plan-first.md) — rule\n"
        "- [Mail rule](mail-rule.md) — mail\n- [Long call](long-call.md) — call\n"
        "- [SQL Server is QA/DEV](qa-dev.md) — server\n", encoding="utf-8")
    return m


class MemoryTest(unittest.TestCase):
    """The hub lists the owner's Claude Code memory folders and imports the chosen ones into a new cortex."""

    def test_memory_folders_are_listed_and_imported(self):
        import os
        import shutil
        engine = Path(__file__).resolve().parents[1] / "template-vault"
        with tempfile.TemporaryDirectory() as tmp:
            fake_memory(Path(tmp) / "projects")
            (Path(tmp) / "projects" / "empty-project" / "memory").mkdir(parents=True)
            found = cortex_hub.memory_folders(Path(tmp) / "projects")
            self.assertEqual(found, [{"id": "C--Users-me-Dev-OfficialRepos-Demo-App", "label": "Demo App", "notes": 5}])
            v = Path(tmp) / "Demo Cortex"
            shutil.copytree(engine / "_brain", v / "_brain", ignore=shutil.ignore_patterns("__pycache__"))
            shutil.copytree(engine / "_templates", v / "_templates")
            out = cortex_hub.import_memories(v, [found[0]["id"]], "the owner", Path(tmp) / "projects")
            self.assertIn("imported 3 memories", out)
            self.assertTrue((v / "Working agreements" / "Plan first.md").is_file())
            with self.assertRaises(ValueError):
                cortex_hub.import_memories(v, ["../../etc"], "the owner", Path(tmp) / "projects")


class SettingsTest(unittest.TestCase):
    """A cortex's Settings: config committed as the owner, the remote and push token, deleting only with the name."""

    def setUp(self):
        import os
        import shutil
        engine = Path(__file__).resolve().parents[1] / "template-vault"
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.v = self.root / "Demo Cortex"
        shutil.copytree(engine / "_brain", self.v / "_brain", ignore=shutil.ignore_patterns("__pycache__"))
        shutil.copy(engine / ".gitignore", self.v / ".gitignore")
        self.env = {**os.environ, "GIT_AUTHOR_NAME": "Owner", "GIT_AUTHOR_EMAIL": "o@example.com",
                    "GIT_COMMITTER_NAME": "Owner", "GIT_COMMITTER_EMAIL": "o@example.com"}
        self.git("init", "-q", "-b", "main")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "seed")

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, *a):
        return subprocess.run(["git", "-C", str(self.v), *a], capture_output=True, text=True, env=self.env)

    def test_settings_are_validated_written_and_committed_as_the_owner(self):
        from unittest import mock
        with mock.patch.dict("os.environ", {"CORTEX_GIT_NAME": "Owner", "CORTEX_GIT_EMAIL": "o@example.com"}):
            msg = cortex_hub.hub_settings.save(self.v, {"auto_idle_minutes": "45", "learner": "codex"})
        self.assertIn("auto_idle_minutes = 45", msg)
        cfg = json.loads((self.v / "_brain" / "config.json").read_text(encoding="utf-8"))
        self.assertEqual((cfg["auto_idle_minutes"], cfg["learner"]), (45, "codex"))
        self.assertTrue(self.git("log", "-1", "--format=%an|%s").stdout.startswith("Owner|config: "))
        for bad in ({"auto_idle_minutes": 1}, {"learner": "a b"}, {"nope": 1}, {"vault": "../x"}):
            with self.assertRaises(ValueError, msg=str(bad)):
                cortex_hub.hub_settings.save(self.v, bad)
        self.assertEqual(cortex_hub.hub_settings.save(self.v, {"auto_idle_minutes": 45}), "nothing changed")

    def test_remote_and_push_token_stay_local_and_secret(self):
        hs = cortex_hub.hub_settings
        with self.assertRaises(ValueError):
            hs.set_remote(self.v, "https://user:pass@github.com/me/x.git")
        hs.set_remote(self.v, "https://github.com/me/my-cortex.git")
        self.assertEqual(self.git("remote", "get-url", "origin").stdout.strip(), "https://github.com/me/my-cortex.git")
        with self.assertRaises(ValueError):
            hs.push(self.v)                                  # no token yet
        hs.set_push_token(self.v, "ghp_secretsecret")
        got = hs.read(self.v, "local")
        self.assertTrue(got["push_token"])
        self.assertEqual(got["layers"], 3, "the number of layers is shown, not a setting")
        self.assertNotIn("layers", hs.CONFIG)
        with self.assertRaises(ValueError):
            hs.save(self.v, {"layers": 4})
        self.assertNotIn("ghp_secretsecret", json.dumps(got))
        self.assertEqual(self.git("check-ignore", "_brain/state/remote.token").returncode, 0, "never committed")
        hs.set_remote(self.v, "git@github.com:me/my-cortex.git")
        with self.assertRaises(ValueError):
            hs.push(self.v)                                  # the hub pushes over https only
        hs.set_remote(self.v, "")
        self.assertEqual(self.git("remote").stdout.strip(), "")
        hs.set_push_token(self.v, "")
        self.assertFalse(hs.read(self.v, "local")["push_token"])

    def test_delete_needs_the_exact_name(self):
        with self.assertRaises(ValueError):
            cortex_hub.hub_settings.delete(self.v, "demo cortex")
        self.assertTrue(self.v.exists())
        self.assertEqual(cortex_hub.hub_settings.delete(self.v, "Demo Cortex"), "Demo Cortex deleted")
        self.assertFalse(self.v.exists())

    def test_the_routes_need_this_machine_and_the_page_token(self):
        from http.server import ThreadingHTTPServer
        cortex_hub.Hub.root = self.root
        httpd = ThreadingHTTPServer(("127.0.0.1", 0), cortex_hub.Hub)
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{httpd.server_address[1]}"

        def call(path, body=None, headers=None):
            h = {"Origin": base, "Content-Type": "application/json", **(headers or {})}
            req = urllib.request.Request(base + path, data=None if body is None else json.dumps(body).encode(), headers=h)
            try:
                with urllib.request.urlopen(req) as r:
                    return r.status, json.loads(r.read() or b"{}")
            except urllib.error.HTTPError as e:
                with e:
                    return e.code, e.read().decode()
        try:
            status, got = call("/api/cortex/Demo%20Cortex/settings")
            self.assertEqual((status, got["folder"], got["git"]), (200, "Demo Cortex", True))
            self.assertEqual(call("/api/cortex/Demo%20Cortex/delete", {"confirm": "Demo Cortex"})[0], 403, "no page token")
            ok = {"X-Cortex-Csrf": cortex_hub.Hub.csrf}
            self.assertEqual(call("/api/cortex/Demo%20Cortex/delete", {"confirm": "nope"}, ok)[0], 400)
            self.assertEqual(call("/api/cortex/Nope/settings", {}, ok)[0], 404)
            status, got = call("/api/cortex/Demo%20Cortex/delete", {"confirm": "Demo Cortex"}, ok)
            self.assertEqual((status, got["message"]), (200, "Demo Cortex deleted"))
            self.assertFalse(self.v.exists())
        finally:
            httpd.shutdown()
            httpd.server_close()


class IdeasHubTest(unittest.TestCase):
    """Find ideas (Settings, `cortex ideas`): the miner's notes, committed as the owner and only as the owner."""

    def setUp(self):
        import os
        import shutil
        engine = Path(__file__).resolve().parents[1] / "template-vault"
        self.tmp = tempfile.TemporaryDirectory()
        self.v = Path(self.tmp.name) / "Demo Cortex"
        shutil.copytree(engine / "_brain", self.v / "_brain", ignore=shutil.ignore_patterns("__pycache__", "state"))
        shutil.copytree(engine / "_templates", self.v / "_templates")
        shutil.copy(engine / ".gitignore", self.v / ".gitignore")
        (self.v / "_inbox").mkdir(exist_ok=True)
        brain = lambda *a: subprocess.run([sys.executable, str(self.v / "_brain/scripts/brain.py"), "--vault", str(self.v), *a],  # noqa: E731
                                          capture_output=True, text=True, check=True, cwd=str(self.v.parent))
        brain("new", "--layer", "1", "--title", "Farms", "--summary", "Where the flowers grow.")
        for up in ("Roses farm", "Carnation farm"):
            brain("new", "--layer", "2", "--up", "Farms", "--title", up, "--summary", f"{up} and its fields.")
        for i, up in enumerate(("Roses farm", "Carnation farm") * 2):
            brain("new", "--layer", "3", "--up", up, "--type", "fact", "--title", f"Pallet rule {i}",
                  "--summary", f"Pallets are loaded in order {i}.")
        self.env = {**os.environ, "GIT_AUTHOR_NAME": "Setup", "GIT_AUTHOR_EMAIL": "s@example.com",
                    "GIT_COMMITTER_NAME": "Setup", "GIT_COMMITTER_EMAIL": "s@example.com"}
        self.git("init", "-q", "-b", "main")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "seed")

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, *a):
        return subprocess.run(["git", "-C", str(self.v), *a], capture_output=True, text=True, env=self.env)

    def test_the_notes_are_committed_as_the_owner(self):
        from unittest import mock
        hs = cortex_hub.hub_settings
        with mock.patch.dict("os.environ", {"CORTEX_GIT_NAME": "Real Owner", "CORTEX_GIT_EMAIL": "owner@example.com"}):
            self.assertEqual(hs.ideas_waiting(self.v), 0)
            msg = hs.find_ideas(self.v)
            self.assertIn("committed as the owner", msg)
            self.assertGreaterEqual(hs.ideas_waiting(self.v), 1)
            self.assertEqual(hs.read(self.v, "local")["ideas_waiting"], hs.ideas_waiting(self.v))
            self.assertEqual(self.git("log", "-1", "--format=%an|%ae|%cn|%s").stdout.strip(),
                             "Real Owner|owner@example.com|Real Owner|ideas: candidates for the curator")
            self.assertEqual(self.git("status", "--porcelain").stdout.strip(), "")
            for _ in range(3):   # at most 5 links per run: the rest follow, then there is nothing new
                again = hs.find_ideas(self.v)
                if "0 written" in again:
                    break
            self.assertIn("0 written", again)
            commits = self.git("rev-list", "--count", "HEAD").stdout.strip()
            self.assertIn("0 written", hs.find_ideas(self.v))
            self.assertEqual(self.git("rev-list", "--count", "HEAD").stdout.strip(), commits, "nothing new, no commit")

    def test_without_the_owners_identity_nothing_is_written(self):
        from unittest import mock
        with mock.patch.dict("os.environ", {"CORTEX_GIT_NAME": "", "CORTEX_GIT_EMAIL": ""}):
            with self.assertRaises(ValueError):
                cortex_hub.hub_settings.find_ideas(self.v)
        self.assertEqual(len(list((self.v / "_inbox").glob("*.md"))), 0)

    def test_the_threshold_is_a_setting(self):
        from unittest import mock
        hs = cortex_hub.hub_settings
        with mock.patch.dict("os.environ", {"CORTEX_GIT_NAME": "Real Owner", "CORTEX_GIT_EMAIL": "owner@example.com"}):
            hs.save(self.v, {"ideas_min_count": 9})
            self.assertIn("0 concepts", hs.find_ideas(self.v))
            with self.assertRaises(ValueError):
                hs.save(self.v, {"ideas_min_count": 1})


class UpgradeTest(unittest.TestCase):
    """On start the hub puts every older vault on its own engine and commits that as the Cortex hub."""

    def test_an_older_engine_is_upgraded_and_committed_by_the_hub(self):
        import os
        import re
        import shutil
        engine = Path(__file__).resolve().parents[1] / "template-vault"
        with tempfile.TemporaryDirectory() as tmp:
            v = Path(tmp) / "Old Cortex"
            shutil.copytree(engine / "_brain", v / "_brain", ignore=shutil.ignore_patterns("__pycache__"))
            core = v / "_brain" / "scripts" / "brain_core.py"
            want = re.search(r'VERSION = "([^"]+)"', core.read_text(encoding="utf-8")).group(1)
            core.write_text(core.read_text(encoding="utf-8").replace(f'VERSION = "{want}"', 'VERSION = "2.0.0"'),
                            encoding="utf-8")
            env = {**os.environ, "GIT_AUTHOR_NAME": "Owner", "GIT_AUTHOR_EMAIL": "o@example.com",
                   "GIT_COMMITTER_NAME": "Owner", "GIT_COMMITTER_EMAIL": "o@example.com"}
            git = lambda *a: subprocess.run(["git", "-C", str(v), *a], capture_output=True, text=True, env=env)  # noqa: E731
            git("init", "-q")
            git("add", "-A")
            git("commit", "-q", "-m", "seed")
            cfg = v / "_brain" / "config.json"   # a vault from before migrations: no schema
            cfg.write_text(json.dumps({k: x for k, x in json.loads(cfg.read_text(encoding="utf-8")).items()
                                       if k != "schema"}), encoding="utf-8")
            git("add", "-A")
            git("commit", "-q", "-m", "fossil")
            lines = cortex_hub.upgrade_engines(Path(tmp), want)
            self.assertEqual(lines, [f"Old Cortex: engine v2.0.0 -> v{want}"])
            self.assertIn(f'VERSION = "{want}"', core.read_text(encoding="utf-8"))
            self.assertEqual(git("log", "-1", "--format=%an <%ae>|%s").stdout.strip(),
                             f"Cortex hub <hub@cortex.local>|engine: v{want}")
            self.assertEqual(cortex_hub.upgrade_engines(Path(tmp), want), [], "current: nothing to do")
            moved = cortex_hub.migrate_vaults(Path(tmp))
            self.assertTrue(any(x.startswith("Old Cortex: applied 0001") for x in moved), moved)
            self.assertIn("Cortex hub|migration: 0001 baseline", git("log", "-3", "--format=%an|%s").stdout)
            self.assertIn("Cortex hub|migration: 0003 the vault states its number of layers", git("log", "-1", "--format=%an|%s").stdout)
            self.assertEqual(json.loads(cfg.read_text(encoding="utf-8"))["layers"], 3)
            self.assertEqual(cortex_hub.migrate_vaults(Path(tmp)), [], "migrated: nothing to do")
