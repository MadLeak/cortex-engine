"""The combined panel's hub side (phase 3): /v/<vault>/combined.json and combined-activity.json.
Run: python3 -m unittest scripts/test_hub_combined.py
"""
import json
import shutil
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlencode

import test_cortex_mcp   # noqa: F401  (sets CORTEX_UPDATE_CHECK=0)
import cortex_mcp
import cortex_hub
import hub_bridges
import hub_users

PREFIX = "window.BRAIN_ACTIVITY = "


def make(root: Path, name: str, titles, events=()):
    v = root / name
    (v / "_brain" / "scripts").mkdir(parents=True)
    (v / "_brain" / "scripts" / "brain.py").write_text("")
    (v / "_brain" / "config.json").write_text(json.dumps({"vault": name}))
    (v / "_brain" / "generated").mkdir()
    (v / "_brain" / "generated" / "graph.json").write_text(json.dumps({"nodes": [
        {"id": f"{name}-{i}", "title": t, "layer": 3, "type": "fact", "status": "seed", "up": "Root", "weight": 0.5,
         "path": "secret/path.md", "words": 9} for i, t in enumerate(titles)], "edges": []}))
    (v / "_brain" / "state").mkdir()
    (v / "_brain" / "state" / "activity.js").write_text(
        PREFIX + json.dumps({"vault": name, "events": list(events)}) + ";\n")
    return v


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-combined-"))
        t = "2026-12-04T10:00:0"
        make(self.tmp, "A Cortex", ["Alpha", "Apple"], [{"t": t + "1", "i": 1, "e": "recall", "q": "x"}])
        make(self.tmp, "B Cortex", ["Beta"], [{"t": t + "2", "i": 1, "e": "peer-read", "by": "claude", "from": "A Cortex",
                                               "title": "Beta"}, {"t": t + "3", "i": 2, "e": "used", "title": "Beta"}])
        make(self.tmp, "C Cortex", ["Gamma"])
        self.store = hub_bridges.Store(None)
        self.saved = (cortex_hub.Hub.root, cortex_hub.Hub.mcp_hub)
        cortex_hub.Hub.root = self.tmp
        cortex_hub.Hub.mcp_hub = cortex_mcp.Hub(self.tmp, 10.0, bridges=self.store)

    def tearDown(self):
        cortex_hub.Hub.root, cortex_hub.Hub.mcp_hub = self.saved
        shutil.rmtree(self.tmp, ignore_errors=True)

    def group(self, vaults, enabled=True):
        g = self.store.create(vaults, "read")
        self.store.set_enabled(g["id"], enabled)
        return g


class LocalTests(Base):
    def setUp(self):
        super().setUp()
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), cortex_hub.Hub)
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}"

    def tearDown(self):
        self.httpd.shutdown()
        self.httpd.server_close()
        super().tearDown()

    def get(self, path):
        try:
            with urllib.request.urlopen(self.base + path) as r:
                return r.status, r.read().decode()
        except urllib.error.HTTPError as e:
            with e:
                return e.code, ""

    def test_no_enabled_group_is_a_404(self):
        self.assertEqual(self.get("/v/A%20Cortex/combined.json")[0], 404)
        self.assertEqual(self.get("/v/A%20Cortex/combined-activity.json")[0], 404)
        g = self.group(["A Cortex", "B Cortex"], enabled=False)
        self.assertEqual(self.get("/v/A%20Cortex/combined.json")[0], 404, "a paused group draws nothing")
        self.store.set_enabled(g["id"], True)
        self.assertEqual(self.get("/v/A%20Cortex/combined.json")[0], 200)
        self.assertEqual(self.get("/v/C%20Cortex/combined.json")[0], 404, "C sits in no group")
        self.assertEqual(self.get("/v/nobody/combined.json")[0], 404)

    def test_members_graphs_and_only_what_the_panel_draws(self):
        self.group(["A Cortex", "B Cortex"])
        status, body = self.get("/v/A%20Cortex/combined.json")
        data = json.loads(body)
        self.assertEqual([m["name"] for m in data["members"]], ["A Cortex", "B Cortex"])
        self.assertEqual([n["title"] for n in data["members"][0]["nodes"]], ["Alpha", "Apple"])
        self.assertNotIn("path", data["members"][0]["nodes"][0], "no file path leaves the hub")
        self.assertEqual(data["groups"][0]["vaults"], ["A Cortex", "B Cortex"])
        self.assertEqual(json.loads(self.get("/v/b/combined.json")[1])["vault"], "B Cortex", "by agent label too")

    def test_pairs_only_from_enabled_groups_with_decayed_weights(self):
        g = self.group(["A Cortex", "B Cortex"])
        self.group(["A Cortex", "C Cortex"], enabled=False)
        tel = self.store.telemetry
        tel.add("A Cortex::Alpha", "B Cortex::Beta", 1.0, "used")
        tel.add("A Cortex::Apple", "B Cortex::Beta", 1.0, "used", t=time.time() - 30 * 86400)   # one half-life ago
        tel.add("A Cortex::Alpha", "C Cortex::Gamma", 5.0, "used")                            # a paused group's pair
        tel.add("B Cortex::Beta", "C Cortex::Gamma", 5.0, "used")                             # B and C are not combined
        data = json.loads(self.get("/v/A%20Cortex/combined.json")[1])
        got = {(p["an"], p["bn"]): p["w"] for p in data["pairs"]}
        self.assertEqual(set(got), {("Alpha", "Beta"), ("Apple", "Beta")})
        self.assertAlmostEqual(got[("Alpha", "Beta")], 1.0, places=2)
        self.assertAlmostEqual(got[("Apple", "Beta")], 0.5, places=2)
        self.assertTrue(all(p["a"] < p["b"] for p in data["pairs"]), "each pair once")
        self.assertEqual(data["pairs"][0]["an"], "Alpha", "strongest first")
        self.store.set_enabled(g["id"], False)
        self.assertEqual(self.get("/v/A%20Cortex/combined.json")[0], 404)

    def test_peer_events_and_the_merged_feed(self):
        self.group(["A Cortex", "B Cortex"])
        data = json.loads(self.get("/v/A%20Cortex/combined.json")[1])
        (ev,) = data["events"]
        self.assertEqual((ev["v"], ev["e"], ev["by"], ev["from"], ev["title"]), ("B Cortex", "peer-read", "claude", "A Cortex", "Beta"))
        feed = json.loads(self.get("/v/A%20Cortex/combined-activity.json")[1])
        self.assertEqual([(e["v"], e["e"]) for e in feed["events"]], [("A Cortex", "recall"), ("B Cortex", "peer-read"), ("B Cortex", "used")])
        late = json.loads(self.get("/v/A%20Cortex/combined-activity.json?since=2026-12-04T10:00:03")[1])
        self.assertEqual([e["e"] for e in late["events"]], ["used"])

    def test_the_feed_is_bounded(self):
        self.group(["A Cortex", "B Cortex"])
        many = [{"t": "2026-12-04T11:00:00", "i": i, "e": "recall", "q": "q"} for i in range(1, 401)]
        (self.tmp / "A Cortex" / "_brain" / "state" / "activity.js").write_text(PREFIX + json.dumps({"events": many}) + ";\n")
        feed = json.loads(self.get("/v/A%20Cortex/combined-activity.json")[1])
        self.assertEqual(len(feed["events"]), hub_bridges.MAX_FEED_EVENTS)

    def test_a_cortex_with_no_graph_yet_is_empty_not_an_error(self):
        self.group(["A Cortex", "B Cortex"])
        (self.tmp / "B Cortex" / "_brain" / "generated" / "graph.json").unlink()
        data = json.loads(self.get("/v/A%20Cortex/combined.json")[1])
        self.assertEqual(data["members"][1], {"name": "B Cortex", "nodes": []})


class LanTests(Base):
    PW = "correct horse battery"

    def setUp(self):
        super().setUp()
        data = self.tmp / ".cortex-hub"
        data.mkdir()
        for n in ("A Cortex", "B Cortex", "C Cortex"):
            cortex_hub.save_scope(data, n, "lan")
        self.users = hub_users.Store(data / "users.json")
        self.users.accept(self.users.invite("Ana", False, {"A Cortex": "viewer", "B Cortex": "viewer"}, "Owner"), "", self.PW)
        self.users.accept(self.users.invite("Bo", False, {"C Cortex": "viewer"}, "Owner"), "", self.PW)
        lan = type("LanHub", (cortex_hub.Hub,), {
            "root": self.tmp, "data": data, "scope": "lan", "domain": "athena.cortex.home", "key": "the-access-key",
            "allowed": {"athena.cortex.home", "127.0.0.1"}, "lan_domain": "athena.cortex.home", "lan_names": [],
            "users": self.users, "login_limiter": cortex_hub.hub_oauth.Limiter()})
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), lan)
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}"

    def tearDown(self):
        self.httpd.shutdown()
        self.httpd.server_close()
        super().tearDown()

    def call(self, path, data=None, headers=None):
        h = {"Host": "athena.cortex.home", "Origin": "https://athena.cortex.home", **(headers or {})}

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
        status, body, headers = self.call("/login", urlencode(form).encode())
        self.assertEqual(status, 302, body)
        return {"Cookie": headers["Set-Cookie"].split(";")[0]}

    def test_auth_and_scope(self):
        self.group(["A Cortex", "B Cortex", "C Cortex"])
        tel = self.store.telemetry
        tel.add("A Cortex::Alpha", "B Cortex::Beta", 1.0, "used")
        tel.add("A Cortex::Alpha", "C Cortex::Gamma", 4.0, "used")
        self.assertNotEqual(self.call("/v/A%20Cortex/combined.json")[0], 200, "no sign-in, no data")
        ana = self.sign_in(user="Ana", password=self.PW)
        status, body, _ = self.call("/v/A%20Cortex/combined.json", headers=ana)
        self.assertEqual(status, 200)
        data = json.loads(body)
        self.assertEqual([m["name"] for m in data["members"]], ["A Cortex", "B Cortex"], "C is outside Ana's scope")
        self.assertEqual([(p["an"], p["bn"]) for p in data["pairs"]], [("Alpha", "Beta")], "no weight that touches C")
        self.assertNotIn("Gamma", body)
        self.assertEqual(data["groups"][0]["vaults"], ["A Cortex", "B Cortex"])
        self.assertEqual(self.call("/v/C%20Cortex/combined.json", headers=ana)[0], 404, "a cortex she cannot see")
        feed = self.call("/v/A%20Cortex/combined-activity.json", headers=ana)[1]
        self.assertNotIn("Gamma", feed)
        admin = self.sign_in(key="the-access-key")
        full = json.loads(self.call("/v/A%20Cortex/combined.json", headers=admin)[1])
        self.assertEqual(len(full["members"]), 3)
        self.assertEqual(len(full["pairs"]), 2)
        bo = self.sign_in(user="Bo", password=self.PW)   # sees C alone: no peer to draw, so no combined panel
        self.assertEqual(self.call("/v/C%20Cortex/combined.json", headers=bo)[0], 404)


if __name__ == "__main__":
    unittest.main()
