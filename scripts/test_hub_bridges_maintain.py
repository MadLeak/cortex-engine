"""Cortex combinations, phase 2: writes to a combined cortex, qualified credits, the cross-cortex Hebbian pairs and
what agents see of each other. Run: python3 -m unittest scripts/test_hub_bridges_maintain.py

Two vaults with the real engine (test_cortex_mcp.real_vault) and git: an agent called antigravity works in
"Antigravity Cortex" and reaches "Claude Cortex" through a combination, as the hub serves it.
"""
import json
import os
import shutil
import subprocess
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

import test_cortex_mcp as t   # real_vault, GIT_ID (sets CORTEX_UPDATE_CHECK=0)
import cortex_mcp
import hub_approvals
import hub_bridges

HOME, PEER = "Antigravity Cortex", "Claude Cortex"
SPEC = cortex_mcp.engine_spec(t.ENGINE.parent / "brain.py")
DAY = 86400


def learning(title: str, **more) -> dict:
    return dict({"up": "Water before 9 am", "title": title, "summary": "Compost is turned every week to keep it warm.",
                 "content": "Turn the compost every Sunday.", "evidence": "the owner said so on 2026-11-18",
                 "truth": "historical"}, **more)


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-maintain-"))
        self.home = t.real_vault(self.tmp, HOME)
        self.peer = t.real_vault(self.tmp, PEER)
        self.env = {**os.environ, **t.GIT_ID}
        for v in (self.home, self.peer):
            self.git(v, "init", "-q")
            self.git(v, "add", "-A")
            self.git(v, "commit", "-q", "-m", "seed")
        self.store = hub_bridges.Store(None)
        self.approvals = hub_approvals.Store(None)
        self.agent = self.server(self.home, "antigravity")
        self.owner_env = mock.patch.dict("os.environ", {"CORTEX_GIT_NAME": "Owner Name",
                                                        "CORTEX_GIT_EMAIL": "owner@example.com"})
        self.owner_env.start()

    def tearDown(self):
        self.owner_env.stop()
        cortex_mcp._CTX.allows = None
        shutil.rmtree(self.tmp, ignore_errors=True)

    def server(self, vault: Path, by: str):
        st = cortex_mcp.Server(vault, by, 60.0, bridges=self.store, approvals=self.approvals)
        st.spec = SPEC
        st.commit = True
        return st

    def git(self, v: Path, *args):
        return subprocess.run(["git", "-C", str(v), *args], capture_output=True, text=True, env=self.env)

    def group(self, mode="maintain", enabled=True):
        g = self.store.create([HOME, PEER], mode)
        self.store.set_enabled(g["id"], enabled)
        return g

    def run_tool(self, st, args):
        return cortex_mcp.run(st, args)

    def curate(self, args, st=None):
        msg = {"method": "tools/call", "id": 1, "params": {"name": "cortex_curate", "arguments": args}}
        r = cortex_mcp.answer(msg, st or self.agent)["result"]
        return not r["isError"], r["content"][0]["text"]

    def note(self, v: Path, title: str) -> str:
        found = list(v.rglob(f"{title}.md")) + list((v / "_inbox").glob(f"{title}.md"))
        return found[0].read_text(encoding="utf-8") if found else ""


class MaintainLearnTests(Base):
    def test_a_learning_in_a_maintain_cortex_lands_provisional_under_the_agent_and_is_committed_as_the_owner(self):
        self.group("maintain")
        ok, got = self.run_tool(self.agent, {"action": "finish", "learnings": [
            learning("Compost is turned weekly", vault=PEER)]})
        self.assertTrue(ok, got)
        body = self.note(self.peer, "Compost is turned weekly")
        self.assertIn("status: provisional", body)
        self.assertRegex(body, r"learned_by:\s*\"?antigravity")
        self.assertEqual(self.note(self.home, "Compost is turned weekly"), "", "nothing in the agent's own cortex")
        self.assertIn(f"## learn 1: Compost is turned weekly in {PEER}", got)
        self.assertIn(f"## commit in {PEER}", got)
        log = self.git(self.peer, "log", "-1", "--format=%an <%ae>|%s|%b").stdout
        self.assertTrue(log.startswith("Owner Name <owner@example.com>|learning: Compost is turned weekly|by antigravity"),
                        log)
        self.assertEqual(self.git(self.peer, "status", "--porcelain").stdout.strip(), "", "the peer ends clean")
        self.assertEqual(self.git(self.home, "log", "-1", "--format=%s").stdout.strip(), "seed")

    def test_learn_with_vault_does_the_same_and_the_agent_cannot_sign_as_another(self):
        self.group("maintain")
        ok, got = self.run_tool(self.agent, {"action": "learn", "vault": PEER, "by": "someone-else",
                                             **learning("Ferns like shade")})
        self.assertTrue(ok, got)
        body = self.note(self.peer, "Ferns like shade")
        self.assertRegex(body, r"learned_by:\s*\"?antigravity")
        self.assertNotIn("someone-else", body)
        self.assertIn(f"## commit in {PEER}", got)

    def test_read_mode_and_no_group_refuse_every_write_there(self):
        for mode in (None, "read"):
            with self.subTest(mode=mode):
                self.store = hub_bridges.Store(None)
                self.agent = self.server(self.home, "antigravity")
                if mode:
                    self.group(mode)
                for args in ({"action": "learn", "vault": PEER, **learning("Refused one")},
                             {"action": "finish", "vault": PEER, "learnings": [learning("Refused two")]},
                             {"action": "finish", "learnings": [learning("Refused three", vault=PEER)]}):
                    ok, got = self.run_tool(self.agent, args)
                    self.assertFalse(ok)
                    self.assertIn("read mode" if mode else "no vault named", got)
                    self.assertEqual(self.git(self.peer, "status", "--porcelain").stdout.strip(), "")
                ok, got = self.curate({"verb": "new", "vault": PEER, "args": {"layer": 1, "title": "Nope", "summary": "s"}})
                self.assertFalse(ok)
                self.assertNotIn("Request", got)
                self.assertEqual(self.approvals.listing({PEER}), [], "no request is even queued")
        self.store = hub_bridges.Store(None)
        self.agent = self.server(self.home, "antigravity")
        ok, got = self.run_tool(self.agent, {"action": "learn", "vault": PEER, **learning("Third")})
        self.assertIn("no vault named", got, "without a group nothing says the cortex exists")

    def test_a_disabled_maintain_group_refuses_too(self):
        self.group("maintain", enabled=False)
        ok, got = self.run_tool(self.agent, {"action": "learn", "vault": PEER, **learning("Quiet")})
        self.assertFalse(ok)
        self.assertIn("no vault named", got)


class CurateTests(Base):
    ARGS = {"layer": 2, "up": "Garden", "title": "Mulch keeps beds damp", "summary": "Mulch keeps the soil damp longer."}

    def test_a_graph_write_in_another_cortex_waits_for_its_owner_and_names_both(self):
        self.group("maintain")
        call = {"verb": "new", "vault": PEER, "args": self.ARGS}
        ok, got = self.curate(call)
        self.assertFalse(ok)
        self.assertIn(f"antigravity → {PEER}", got)
        self.assertIn("needs its owner's approval", got)
        self.assertEqual(self.note(self.peer, "Mulch keeps beds damp"), "")
        [req] = self.approvals.listing({PEER})
        self.assertEqual((req["vault"], req["by"], req["origin"], req["verb"], req["layer"]),
                         (PEER, "antigravity", HOME, "new", "L2"))
        rid = req["id"]
        ok, got = self.curate(dict(call, approval=rid))
        self.assertFalse(ok)
        self.assertIn("still waiting", got)
        self.approvals.decide(rid, "approve", "Owner")
        ok, got = self.curate(dict(call, approval=rid))
        self.assertTrue(ok, got)
        self.assertNotEqual(self.note(self.peer, "Mulch keeps beds damp"), "")
        self.assertEqual(self.note(self.home, "Mulch keeps beds damp"), "")
        ok, got = self.curate(dict(call, approval=rid))
        self.assertFalse(ok, "an approval works once")
        ev = [e for e in cortex_mcp.feed_events(self.peer) if e.get("e") == "peer-wrote"]
        self.assertEqual((ev[-1]["by"], ev[-1]["from"], ev[-1]["title"]), ("antigravity", HOME, "Mulch keeps beds damp"))

    def test_an_approval_for_the_agents_own_cortex_does_not_open_the_other_one(self):
        self.group("maintain")
        ok, got = self.curate({"verb": "new", "args": self.ARGS})   # a write in its own cortex: its own request
        rid = self.approvals.listing({HOME})[0]["id"]
        self.approvals.decide(rid, "approve", "Owner")
        ok, got = self.curate({"verb": "new", "vault": PEER, "args": self.ARGS, "approval": rid})
        self.assertFalse(ok)
        self.assertIn("there is no write request", got)
        self.assertEqual(self.note(self.peer, "Mulch keeps beds damp"), "")


class QualifiedCreditTests(Base):
    def test_a_qualified_title_is_credited_in_its_own_cortex_and_marked_for_that_cortex(self):
        self.group("read")   # crediting is bookkeeping: it works in a read group too
        ok, got = self.run_tool(self.agent, {"action": "finish", "used": [f"{PEER}::Water before 9 am"]})
        self.assertTrue(ok, got)
        self.assertIn(f"## credit in {PEER}", got)
        self.assertIn("credited 1 nodes", got)
        usage = (self.peer / "_brain" / "state" / "usage.jsonl").read_text(encoding="utf-8")
        self.assertIn('"used"', usage)
        self.assertFalse((self.home / "_brain" / "state" / "usage.jsonl").exists() and
                         '"used"' in (self.home / "_brain" / "state" / "usage.jsonl").read_text(encoding="utf-8"),
                         "nothing was credited at home")
        ev = [e for e in cortex_mcp.feed_events(self.peer) if e.get("e") == "peer-used"]
        self.assertEqual((ev[-1]["by"], ev[-1]["from"], ev[-1]["title"]), ("antigravity", HOME, "Water before 9 am"))

    def test_a_cortex_that_is_not_combined_is_refused_and_a_bad_form_too(self):
        ok, got = self.run_tool(self.agent, {"action": "finish", "used": [f"{PEER}::Water before 9 am"]})
        self.assertFalse(ok)
        self.assertIn("no vault named", got)
        self.group("read")
        for bad in ("::Water", f"{PEER}::"):
            ok, got = self.run_tool(self.agent, {"action": "finish", "used": [bad]})
            self.assertFalse(ok)
            self.assertIn("Vault::Title", got)


class PairTests(Base):
    def test_reads_and_credits_across_two_combined_cortexes_make_weighted_pairs(self):
        self.group()
        self.run_tool(self.agent, {"action": "brief"})
        ok, got = self.run_tool(self.agent, {"action": "read", "title": "Slugs are the main pest"})
        self.assertTrue(ok, got)
        self.assertEqual(self.store.telemetry.events(), [], "one cortex alone pairs nothing")
        ok, got = self.run_tool(self.agent, {"action": "read", "title": "Water before 9 am", "vault": PEER})
        self.assertTrue(ok, got)
        [e] = self.store.telemetry.events()
        self.assertEqual((e["a"], e["b"], e["w"], e["k"], e["by"]),
                         (f"{HOME}::Slugs are the main pest", f"{PEER}::Water before 9 am", 0.25, "co", "antigravity"))
        ok, got = self.run_tool(self.agent, {"action": "read", "title": "Water before 9 am", "vault": PEER})
        self.assertEqual(len(self.store.telemetry.events()), 1, "the same body twice counts once")
        ok, got = self.run_tool(self.agent, {"action": "finish", "used": ["Slugs are the main pest",
                                                                           f"{PEER}::Water before 9 am"]})
        self.assertTrue(ok, got)
        kinds = sorted((e["k"], e["w"]) for e in self.store.telemetry.events())
        self.assertEqual(kinds, [("co", 0.25), ("used", 1.0)])
        pairs = self.store.cross_pairs(HOME)
        self.assertEqual(len(pairs), 1)
        self.assertEqual((pairs[0]["node"], pairs[0]["peer"], pairs[0]["peer_node"], pairs[0]["w"]),
                         ("Slugs are the main pest", PEER, "Water before 9 am", 1.25))
        self.assertEqual(self.store.cross_pairs(PEER)[0]["peer"], HOME, "both sides see the same pair")

    def test_the_weight_halves_every_half_life_like_the_engines(self):
        tel = self.store.telemetry
        t0 = 1_000_000.0
        tel.add("A::x", "B::y", 1.0, "used", "m", t=t0)
        tel.add("A::x", "B::y", 0.25, "co", "m", t=t0 + 30 * DAY)
        g = self.store.create(["A", "B"], "maintain")
        self.store.set_enabled(g["id"], True)
        self.assertAlmostEqual(self.store.cross_pairs("A", 30, now=t0 + 30 * DAY)[0]["w"], 0.75, places=3)
        self.assertAlmostEqual(self.store.cross_pairs("A", 30, now=t0 + 60 * DAY)[0]["w"], 0.375, places=3)
        self.assertAlmostEqual(self.store.cross_pairs("A", 10, now=t0 + 30 * DAY)[0]["w"], 0.125 + 0.25, places=3)
        self.assertEqual(self.store.cross_pairs("A", 30, now=t0 - 5 * DAY)[0]["w"], 1.25, "never more than the sum")

    def test_disabling_a_group_freezes_its_pairs_and_enabling_it_again_resumes_them(self):
        g = self.group()
        self.run_tool(self.agent, {"action": "brief"})
        self.run_tool(self.agent, {"action": "read", "title": "Slugs are the main pest"})
        self.run_tool(self.agent, {"action": "read", "title": "Water before 9 am", "vault": PEER})
        self.assertEqual(len(self.store.cross_pairs(HOME)), 1)
        self.store.set_enabled(g["id"], False)
        self.assertEqual(self.store.cross_pairs(HOME), [], "kept, not used")
        self.assertEqual(len(self.store.telemetry.events()), 1, "kept")
        self.run_tool(self.agent, {"action": "brief"})
        self.run_tool(self.agent, {"action": "read", "title": "Water before 9 am"})
        self.assertEqual(len(self.store.telemetry.events()), 1, "nothing is recorded while the group is off")
        self.store.set_enabled(g["id"], True)
        self.assertEqual(len(self.store.cross_pairs(HOME)), 1)
        self.store.delete(g["id"])
        self.assertEqual(self.store.cross_pairs(HOME), [], "a deleted group has no peers")

    def test_a_task_starts_afresh_at_brief(self):
        self.group()
        self.run_tool(self.agent, {"action": "brief"})
        self.run_tool(self.agent, {"action": "read", "title": "Slugs are the main pest"})
        self.run_tool(self.agent, {"action": "finish", "used": ["Slugs are the main pest"]})
        self.run_tool(self.agent, {"action": "brief"})
        self.run_tool(self.agent, {"action": "read", "title": "Water before 9 am", "vault": PEER})
        self.assertEqual(self.store.telemetry.events(), [], "bodies of two tasks never pair")


class TelemetryFileTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-tel-"))

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_the_log_sits_beside_bridges_json_persists_and_has_lf_endings(self):
        s = hub_bridges.Store(self.tmp / "bridges.json")
        s.telemetry.add("B::y", "A::x", 0.25, "co", "claude")
        f = self.tmp / "bridge_telemetry.jsonl"
        self.assertTrue(f.is_file())
        self.assertNotIn(b"\r", f.read_bytes())
        again = hub_bridges.Store(self.tmp / "bridges.json")
        [e] = again.telemetry.events()
        self.assertEqual((e["a"], e["b"]), ("A::x", "B::y"), "a pair is stored in one order")
        f.write_text(f.read_text(encoding="utf-8") + "not json\n", encoding="utf-8")
        self.assertEqual(len(again.telemetry.events()), 1, "a broken line is skipped")

    def test_the_log_is_bounded_old_lines_and_the_excess_go(self):
        tel = hub_bridges.Telemetry(self.tmp / "bridge_telemetry.jsonl")
        with mock.patch.object(hub_bridges, "TEL_MAX_BYTES", 2000), mock.patch.object(hub_bridges, "TEL_MAX_LINES", 5):
            old = time.time() - (hub_bridges.TEL_MAX_AGE_DAYS + 5) * DAY
            tel.add("A::old", "B::old", 1.0, "used", t=old)
            for i in range(60):
                tel.add(f"A::n{i}", "B::m", 0.25, "co")
        ev = tel.events()
        self.assertLessEqual(len(ev), 5 + 60 % 5 + 20, "rotated")
        self.assertNotIn("A::old", [e["a"] for e in ev])
        self.assertLess((self.tmp / "bridge_telemetry.jsonl").stat().st_size, 4000)
        mem = hub_bridges.Telemetry(None)
        mem.add("A::x", "A::x", 1.0, "co")
        self.assertEqual(mem.events(), [], "a node pairs with nothing but another")


class AwarenessTests(Base):
    def test_brief_shows_what_other_agents_lately_did_here_and_in_the_combined_cortexes(self):
        self.group()
        claude = self.server(self.peer, "claude")
        self.run_tool(self.agent, {"action": "brief"})
        ok, got = self.run_tool(self.agent, {"action": "read", "title": "Water before 9 am", "vault": PEER})
        self.assertTrue(ok, got)
        self.run_tool(self.agent, {"action": "credit", "used": ["Slugs are the main pest"], "vault": PEER})
        self.run_tool(self.agent, {"action": "learn", "vault": PEER, **learning("Compost is turned weekly")})
        ok, got = self.run_tool(claude, {"action": "brief"})
        self.assertTrue(ok, got)
        self.assertIn("## combined", got)
        self.assertIn("### other agents in this cortex lately", got)
        self.assertIn(f"- antigravity ({HOME}) read [[Water before 9 am]]", got)
        self.assertIn(f"- antigravity ({HOME}) credited [[Slugs are the main pest]]", got)
        self.assertIn(f"- antigravity ({HOME}) wrote [[Compost is turned weekly]]", got)
        self.assertIn("min ago", got)
        ok, got = self.run_tool(self.agent, {"action": "brief"})
        self.assertIn(f"### {PEER} (maintain)", got)
        self.assertIn("lately here:", got)
        self.assertNotIn("other agents in this cortex lately", got, "nobody else touched the agent's own cortex")

    def test_the_feed_is_the_engines_own_file_and_stays_out_of_git(self):
        self.group()
        self.run_tool(self.agent, {"action": "read", "title": "Water before 9 am", "vault": PEER})
        feed = self.peer / "_brain" / "state" / "activity.js"
        raw = feed.read_text(encoding="utf-8")
        self.assertTrue(raw.startswith("window.BRAIN_ACTIVITY = {"))
        data = json.loads(raw[len("window.BRAIN_ACTIVITY = "):].rstrip().rstrip(";"))
        ev = [e for e in data["events"] if e["e"] == "peer-read"]
        self.assertEqual(len(ev), 1)
        self.assertEqual(sorted(ev[0]), ["by", "e", "from", "i", "t", "title"])
        self.assertEqual(self.git(self.peer, "check-ignore", "_brain/state/activity.js").returncode, 0, "gitignored")
        self.assertNotIn(b"\r", feed.read_bytes())
        engine_seq = [e["i"] for e in data["events"]]
        self.assertEqual(engine_seq, sorted(set(engine_seq)), "sequence numbers stay unique and rising")

    def test_a_cortex_that_is_not_combined_gets_no_event_and_the_agents_own_reads_make_none(self):
        self.group()
        self.run_tool(self.agent, {"action": "read", "title": "Water before 9 am"})
        self.assertEqual([e for e in cortex_mcp.feed_events(self.home) if str(e.get("e")).startswith("peer-")], [])

    def test_the_instructions_say_what_maintain_allows(self):
        self.group("read")
        self.assertIn("refused while the mode is read", cortex_mcp.server_instructions(self.agent))
        self.group_maintain = self.store.create([HOME, "Third Cortex"], "maintain")
        self.store.set_enabled(self.group_maintain["id"], True)
        shutil.copytree(self.peer, self.tmp / "Third Cortex")
        text = cortex_mcp.server_instructions(self.agent)
        self.assertIn("Where the mode is maintain you may also store a learning there", text)
        self.assertIn("Vault::Title", text)


if __name__ == "__main__":
    unittest.main()
