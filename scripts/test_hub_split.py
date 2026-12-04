"""Combinations phase 4: Smart Split (settlement preview, transfer notes, proposals, the hub's admin-only routes).
Run: python3 -m unittest scripts/test_hub_split.py

Telemetry is synthetic and the engine's `affinity` is faked, so every number below is exact.
"""
import json
import shutil
import tempfile
import threading
import unittest
from http.server import ThreadingHTTPServer
from pathlib import Path

import test_hub_bridges as tb
import cortex_hub
import cortex_mcp
import hub_bridges

T0 = 1_800_000_000.0   # events and "now" share this instant, so nothing decays


def node(w, syn=0.0, layer=3, up=None, leaf=True, path=None):
    return {"w": w, "syn": syn, "layer": layer, "up": up, "leaf": leaf, "path": path}


A_NODES = {
    "Tiny link": node(2, 0.5, path="L1/Tiny link.md"),
    "Mostly home": node(15, 5, path="L1/Mostly home.md"),
    "Shared idea": node(3, 1, leaf=False, layer=2, up="Dom", path="L1/Shared idea.md"),
    "Shared leaf": node(2, 1, path="L1/Shared leaf.md"),
    "Wanderer": node(1, 0, path="L1/Wanderer.md"),
}
B_NODES = {"Concept": node(5, layer=2, up="Dom"), "Detail": node(2, up="Concept"), "Other": node(1, up="Concept")}
PAIRS = [("Tiny link", "Detail", 1.0), ("Mostly home", "Detail", 3.0), ("Shared idea", "Concept", 5.0),
         ("Shared leaf", "Concept", 6.0), ("Shared leaf", "Detail", 3.0), ("Shared leaf", "Other", 0.5),
         ("Wanderer", "Concept", 4.0)]


def fake_affinity(name, path):
    return {"A Cortex": dict(A_NODES), "B Cortex": dict(B_NODES)}.get(name, {})


NOTE = """---
id: abc
layer: 3
type: decision
summary: "Shared leaf says it all"
up: "[[Shared idea]]"
status: seed
---

# Shared leaf

## Content
The body text.

## Connections
- related:: [[Mostly home]] — stays behind
"""


class SplitBase(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-split-"))
        self.a, self.b = tb.vault(self.tmp, "A Cortex"), tb.vault(self.tmp, "B Cortex")
        (self.a / "L1").mkdir()
        for t in A_NODES:
            (self.a / "L1" / f"{t}.md").write_text(NOTE.replace("Shared leaf", t) if t != "Shared leaf" else NOTE, encoding="utf-8")
        self.visible = {"A Cortex": self.a, "B Cortex": self.b}
        self.store = hub_bridges.Store(None)
        self.g = self.store.create(["A Cortex", "B Cortex"], "read")
        self.store.set_enabled(self.g["id"], True)
        for n, m, w in PAIRS:
            self.store.telemetry.add(f"A Cortex::{n}", f"B Cortex::{m}", w, "co", t=T0)
        self.commits = []

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def commit(self, v, paths, msg):
        self.commits.append((v.name, paths, msg))
        return "committed as the owner"

    def preview(self):
        return hub_bridges.settlement(self.store, self.g["id"], self.visible, T0, fake_affinity)

    def item(self, node, peer="B Cortex", vault="A Cortex"):
        return next(i for i in self.preview()["items"] if i["id"] == f"{vault}::{node}->{peer}")


class SettlementTests(SplitBase):
    def test_the_three_classifications(self):
        self.assertEqual(self.item("Tiny link")["action"], "keep", "below the Hebbian threshold")
        low = self.item("Mostly home")
        self.assertEqual((low["action"], low["w_ext"], low["w_local"]), ("keep", 3.0, 20.0))
        self.assertLess(low["share"], 0.25)
        self.assertEqual(self.item("Shared idea")["action"], "copy")
        self.assertEqual(self.item("Shared leaf")["action"], "migrate", "9.5 external > 2 x 3 local, and a leaf")
        wander = self.item("Wanderer")
        self.assertEqual((wander["action"], wander["leaf"]), ("migrate", True))

    def test_a_node_with_children_is_copied_not_migrated(self):
        A_NODES["Shared leaf"]["leaf"] = False
        try:
            self.assertEqual(self.item("Shared leaf")["action"], "copy")
        finally:
            A_NODES["Shared leaf"]["leaf"] = True

    def test_up_candidate_is_the_strongest_peer_or_its_parent(self):
        self.assertEqual(self.item("Shared idea")["up"], "Concept", "the strongest peer is an L2: itself")
        self.assertEqual(self.item("Mostly home")["up"], "Concept", "the strongest peer is an L3: its up")
        self.assertEqual(self.item("Shared leaf")["up"], "Concept")
        top = self.item("Shared leaf")["top"]
        self.assertEqual([t["node"] for t in top], ["Concept", "Detail", "Other"])
        self.assertEqual(top[0]["w"], 6.0)

    def test_it_is_deterministic_and_sorted_strongest_first(self):
        first, second = self.preview(), self.preview()
        self.assertEqual(first, second)
        w = [i["w_ext"] for i in first["items"]]
        self.assertEqual(w, sorted(w, reverse=True))
        self.assertEqual(len({i["id"] for i in first["items"]}), len(first["items"]))
        self.assertIn("A Cortex::Shared leaf->B Cortex", {i["id"] for i in first["items"]})

    def test_it_counts_a_disabled_group_and_is_read_only(self):
        self.store.set_enabled(self.g["id"], False)
        self.assertEqual(len(self.preview()["items"]), 8, "five nodes of A toward B, three of B toward A")
        self.assertEqual(list((self.b).rglob("*.md")), [])

    def test_pairs_decay_with_the_members_half_life(self):
        got = hub_bridges.settlement(self.store, self.g["id"], self.visible, T0 + 30 * 86400, fake_affinity)
        wander = next(i for i in got["items"] if i["node"] == "Wanderer")
        self.assertAlmostEqual(wander["w_ext"], 2.0, places=3)
        self.assertEqual(wander["action"], "keep")

    def test_engine_failure_falls_back_to_graph_json(self):
        g = self.a / "_brain" / "generated"
        g.mkdir(parents=True)
        (g / "graph.json").write_text(json.dumps({"nodes": [
            {"id": "1", "title": "Wanderer", "layer": 3, "up": "[[Shared idea]]", "weight": 0.5},
            {"id": "2", "title": "Shared idea", "layer": 2, "up": "[[Dom]]", "weight": 1}]}), encoding="utf-8")
        got = hub_bridges.settlement(self.store, self.g["id"], self.visible, T0)   # the stub engine fails `affinity`
        wander = next(i for i in got["items"] if i["node"] == "Wanderer")
        self.assertEqual((wander["w_local"], wander["leaf"]), (0.5, True))
        self.assertEqual(next(i for i in got["items"] if i["node"] == "Shared idea")["leaf"], False)
        self.assertNotIn("Tiny link", {i["node"] for i in got["items"]}, "not in the graph: nothing to settle")


class ApplyTests(SplitBase):
    def apply(self, ids, **kw):
        return hub_bridges.apply_split(self.store, self.g["id"], self.visible, ids, self.commit, T0, fake_affinity, **kw)

    def test_a_migrate_writes_a_transfer_note_a_proposal_a_commit_and_disables_the_group(self):
        out = self.apply(["A Cortex::Shared leaf->B Cortex", "A Cortex::Shared idea->B Cortex"])
        self.assertEqual(len(out["written"]), 2)
        notes = sorted((self.b / "_inbox").glob("*.md"))
        self.assertEqual(len(notes), 2)
        text = next(p for p in notes if "Shared leaf" in p.name).read_text(encoding="utf-8")
        self.assertIn('origin: "A Cortex::Shared leaf"', text)
        self.assertIn('source: "smart split from A Cortex"', text)
        self.assertIn('wanted_up: "Concept"', text)
        self.assertIn("type: decision", text)
        self.assertIn('summary: "Shared leaf says it all"', text)
        self.assertIn("# Shared leaf\n\n## Content\nThe body text.\n\n## Synapses", text)
        self.assertNotIn("Connections", text)
        self.assertNotIn("[[", text)
        self.assertIn("- Concept (weight 6.0)", text)
        prop = (self.a / "_brain" / "proposals.md").read_text(encoding="utf-8")
        self.assertIn("- [ ] archive :: [[Shared leaf]]", prop)
        self.assertNotIn("Shared idea", prop, "a copy proposes no archive")
        self.assertEqual([p["node"] for p in out["proposals"]], ["Shared leaf"])
        self.assertTrue((self.a / "L1" / "Shared leaf.md").is_file(), "nothing is ever deleted")
        self.assertEqual(set(out["commits"]), {"A Cortex", "B Cortex"})
        self.assertEqual(len(self.commits), 2)
        self.assertFalse(self.store.get(self.g["id"])["enabled"])
        self.assertEqual(self.store.telemetry.events().__len__(), len(PAIRS), "the telemetry stays")

    def test_it_never_overwrites_a_note_of_the_same_name(self):
        self.apply(["A Cortex::Shared idea->B Cortex"])
        self.store.set_enabled(self.g["id"], True)
        first = (self.b / "_inbox").glob("*.md").__next__()
        first.write_text("mine", encoding="utf-8")
        self.apply(["A Cortex::Shared idea->B Cortex"])
        names = sorted(p.name for p in (self.b / "_inbox").glob("*.md"))
        self.assertEqual(len(names), 2)
        self.assertEqual(first.read_text(encoding="utf-8"), "mine")
        self.assertTrue(any("(2)" in n for n in names))
        props = (self.a / "_brain" / "proposals.md") if (self.a / "_brain" / "proposals.md").exists() else None
        self.assertIsNone(props, "a copy writes no proposal")

    def test_the_same_proposal_is_not_written_twice(self):
        self.apply(["A Cortex::Wanderer->B Cortex"])
        self.store.set_enabled(self.g["id"], True)
        self.apply(["A Cortex::Wanderer->B Cortex"])
        prop = (self.a / "_brain" / "proposals.md").read_text(encoding="utf-8")
        self.assertEqual(prop.count("[[Wanderer]]"), 1)

    def test_unknown_ids_are_refused_and_nothing_is_written(self):
        for bad in (["A Cortex::Ghost->B Cortex"], ["A Cortex::Shared leaf->B Cortex", "x"], "all", [3]):
            with self.assertRaises(ValueError):
                self.apply(bad)
        self.assertFalse((self.b / "_inbox").exists())
        self.assertEqual(self.commits, [])
        self.assertTrue(self.store.get(self.g["id"])["enabled"])

    def test_a_keep_item_is_skipped_not_written(self):
        out = self.apply(["A Cortex::Tiny link->B Cortex"])
        self.assertEqual((out["written"], out["skipped"]), ([], ["A Cortex::Tiny link->B Cortex"]))
        self.assertFalse((self.b / "_inbox").exists())
        self.assertFalse(self.store.get(self.g["id"])["enabled"])

    def test_no_items_just_switches_the_group_off(self):
        self.assertEqual(self.apply([])["commits"], {})
        self.assertFalse(self.store.get(self.g["id"])["enabled"])


class SplitApiTests(unittest.TestCase):
    """The hub's routes, with the admin-only and CSRF rules of every other /api/bridges action."""

    setUp, tearDown, call = tb.HubApiTests.setUp, tb.HubApiTests.tearDown, tb.HubApiTests.call

    def prepare(self):
        gid = self.call("/api/bridges/create", {"vaults": ["A Cortex", "B Cortex"]})[1]["id"]
        for n, c in (("A Cortex", "Mover"), ("B Cortex", "Anchor")):
            d = self.tmp / n / "_brain" / "generated"
            d.mkdir(parents=True, exist_ok=True)
            (d / "graph.json").write_text(json.dumps({"nodes": [
                {"id": n, "title": c, "layer": 3 if c == "Mover" else 2, "up": "[[Dom]]", "weight": 1}]}), encoding="utf-8")
        (self.tmp / "A Cortex" / "Mover.md").write_text(NOTE, encoding="utf-8")
        self.store.telemetry.add("A Cortex::Mover", "B Cortex::Anchor", 8.0, "joint")
        return gid

    def test_preview_then_split(self):
        gid = self.prepare()
        code, got = self.call("/api/bridges/split-preview", {"id": gid})
        self.assertEqual(code, 200)
        self.assertEqual([(i["id"], i["action"], i["up"]) for i in got["items"] if i["vault"] == "A Cortex"],
                         [("A Cortex::Mover->B Cortex", "migrate", "Anchor")])
        self.assertEqual(len(got["items"]), 2, "the pair is seen from both cortexes")
        self.assertEqual(self.call("/api/bridges/split", {"id": gid, "items": ["ghost"]})[0], 400)
        self.assertEqual(self.call("/api/bridges/split-preview", {"id": "nope"})[0], 404)
        self.assertEqual(self.call("/api/bridges/split", {"id": gid, "items": ["A Cortex::Mover->B Cortex"]}, csrf=False)[0], 403)
        self.call("/api/bridges/enabled", {"id": gid, "enabled": True})
        code, got = self.call("/api/bridges/split", {"id": gid, "items": ["A Cortex::Mover->B Cortex"]})
        self.assertEqual((code, len(got["written"]), got["enabled"]), (200, 1, False))
        self.assertEqual(len(list((self.tmp / "B Cortex" / "_inbox").glob("*.md"))), 1)
        self.assertFalse(self.store.get(gid)["enabled"])
        self.assertEqual(self.store.peers("A Cortex"), {})
        cfg = json.loads((self.tmp / "A Cortex" / "_brain" / "config.json").read_text(encoding="utf-8"))
        self.assertEqual(cfg["siblings"], {}, "the siblings follow the switch-off")

    def test_only_a_hub_admin_splits(self):
        g = self.store.create(["A Cortex", "B Cortex"])
        for path, body in (("/api/bridges/split-preview", {"id": g["id"]}), ("/api/bridges/split", {"id": g["id"], "items": []})):
            self.assertIn(self.call(path, body, base=self.lan_base)[0], (401, 403), path)
        self.assertEqual(self.call("/api/bridges/split-preview", {"id": g["id"]}, csrf=False)[0], 403)


if __name__ == "__main__":
    unittest.main()
