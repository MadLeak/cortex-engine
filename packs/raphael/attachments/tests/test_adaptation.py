"""telemetry stays technical, metrics keep unknowns unknown, proposals never self-promote.

Run: python -I -B tests/test_adaptation.py   (from the skill's folder)
"""
import importlib.util
import json
import shutil
import tempfile
import unittest
from pathlib import Path

SKILL = Path(__file__).resolve().parent.parent


def load_module(name, rel):
    spec = importlib.util.spec_from_file_location(name, SKILL / rel)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


tm = load_module("tm", "scripts/telemetry.py")
mt = load_module("mt", "scripts/metrics.py")
pp = load_module("pp", "scripts/propose.py")
po = load_module("po", "scripts/policy.py")


def ev(status="PASS", tokens=1000, ms=1000, cat="research_read", first=None, esc=0):
    return {"protocol": "raphael.telemetry.v1", "ts": "2026-11-27T00:00:00+00:00", "run_id": "r", "unit_id": "U",
            "category": cat, "size": "large", "mechanism": "fresh", "model": "haiku", "effort": "medium",
            "first_status": first or status, "final_status": status, "escalations": esc, "retries": esc,
            "subagent_tokens": tokens, "duration_ms": ms, "human_correction": None, "policy_version": "0.1.0", "source": "runtime notice"}


class Telemetry(unittest.TestCase):
    def setUp(self):
        self.d = Path(tempfile.mkdtemp())

    def tearDown(self):
        shutil.rmtree(self.d)

    def test_add_fills_the_time_and_appends_one_line(self):
        buf = self.d / "buf.jsonl"
        e = ev()
        e.pop("ts")
        tm.add(e, buf)
        tm.add(ev(), buf)
        lines = [json.loads(x) for x in buf.read_text("utf-8").splitlines()]
        self.assertEqual(len(lines), 2)
        self.assertTrue(lines[0]["ts"])

    def test_conversation_text_is_refused(self):
        with self.assertRaises(ValueError):
            tm.add({**ev(), "prompt": "user said ..."}, self.d / "buf.jsonl")


class Metrics(unittest.TestCase):
    def test_rates_and_tokens_per_verified(self):
        s = mt.summarize([ev(), ev(), ev("FAIL", first="FAIL", esc=1)])
        self.assertEqual((s["verified_pass_rate"], s["escalation_rate"], s["tokens_per_verified_unit"]), (0.667, 0.333, 1500))

    def test_unknown_tokens_stay_unknown(self):
        self.assertIsNone(mt.summarize([ev(), ev(tokens=None)])["tokens_per_verified_unit"])

    def test_unknown_correction_rate(self):
        self.assertIsNone(mt.summarize([ev()])["human_correction_rate"])


class Proposals(unittest.TestCase):
    def test_small_sample_is_insufficient(self):
        r = pp.propose([ev()] * 3, [ev(tokens=500)] * 3, "research_read", 0.05, 30, "h")
        self.assertEqual((r["decision"], r["applied"]), ("insufficient_evidence", False))

    def test_cheaper_and_non_inferior_promotes_but_is_not_applied(self):
        r = pp.propose([ev()] * 60, [ev(tokens=600)] * 60, "research_read", 0.1, 30, "haiku is enough")
        self.assertEqual((r["decision"], r["applied"]), ("promote_candidate", False))
        self.assertEqual(r["preregistered"]["tolerance"], 0.1)

    def test_quality_drop_rejects(self):
        cand = [ev(tokens=300)] * 30 + [ev("FAIL", tokens=300)] * 30
        self.assertEqual(pp.propose([ev()] * 60, cand, "research_read", 0.05, 30, "h")["decision"], "reject")

    def test_not_cheaper_rejects(self):
        self.assertEqual(pp.propose([ev()] * 40, [ev(tokens=2000)] * 40, "research_read", 0.1, 30, "h")["decision"], "reject")


class PolicyVersions(unittest.TestCase):
    def setUp(self):
        self.d = Path(tempfile.mkdtemp())
        shutil.copy(SKILL / "policies/routing-policy.json", self.d / "routing-policy.json")

    def tearDown(self):
        shutil.rmtree(self.d)

    def test_promotion_needs_approver(self):
        cand = self.d / "cand.json"
        cand.write_text(json.dumps({"policy_version": "0.2.0"}), "utf-8")
        with self.assertRaises(PermissionError):
            po.promote(cand, None, self.d)

    def test_promote_then_rollback_restores(self):
        original = json.loads((self.d / "routing-policy.json").read_text("utf-8"))["policy_version"]
        cand = self.d / "cand.json"
        cand.write_text(json.dumps({"policy_version": "0.2.0-test"}), "utf-8")
        self.assertEqual(po.promote(cand, "the owner", self.d), "0.2.0-test")
        self.assertEqual(po.rollback(original, "the owner", self.d), original)
        self.assertTrue((self.d / "history" / "0.2.0-test.json").exists())
        self.assertEqual(len((self.d / "history" / "log.jsonl").read_text("utf-8").splitlines()), 2)


if __name__ == "__main__":
    unittest.main(verbosity=1)
