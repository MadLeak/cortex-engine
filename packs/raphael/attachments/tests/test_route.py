"""APPRAISAL's router justifies mechanism, model and effort per unit and keeps hard rules.

Run: python -I -B tests/test_route.py   (from the skill's folder)
"""
import copy
import importlib.util
import json
import os
import unittest
from pathlib import Path

SKILL = Path(__file__).resolve().parent.parent


def load_module(name, rel):
    spec = importlib.util.spec_from_file_location(name, SKILL / rel)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


rt = load_module("rt", "scripts/route.py")
vb = load_module("vb", "scripts/validate_blueprint.py")
CLAUDE = json.loads((SKILL / "policies/models-claude-code.json").read_text("utf-8"))
POLICY = json.loads((SKILL / "policies/routing-policy.json").read_text("utf-8"))
INV = {"parent_model_setting": "opus", "fork": {"available": True}, "model_force_env": False}   # a machine that can fork
SCHEMA = json.loads((SKILL / "schemas/routing-decision.schema.json").read_text("utf-8"))


def unit(uid, risk="low", history=False, writes=()):
    return {"id": uid, "objective": uid, "outcome": uid, "reads": [], "writes": list(writes), "depends_on": [],
            "needs_history": history, "returns_result": True, "risk": risk,
            "acceptance": [{"id": "AC-" + uid, "check": "c", "evidence": "path:line"}]}


def bp(*units, groups=(), ambiguities=()):
    return {"units": list(units), "parallel_groups": [list(g) for g in groups], "ambiguities": list(ambiguities)}


def one(u, category, size, inventory=INV, prefs=None, blueprint=None, models=CLAUDE):
    d = rt.decide(u, {"category": category, "size": size}, blueprint or bp(u), POLICY, inventory, prefs, models=models)
    errs = vb.schema_errors(d, SCHEMA)
    assert not errs, errs
    return d


class Rules(unittest.TestCase):
    def test_high_risk_stays_in_parent_and_is_blocked_by_questions(self):
        u = unit("U", risk="high", writes=["db"])
        b = bp(u, ambiguities=[{"id": "A1", "question": "q", "material": True, "resolution": "ask"}])
        d = one(u, "high_risk", "large", blueprint=b)
        self.assertEqual((d["mechanism"], d["model"], d["blocked_by"]), ("direct", "parent", ["A1"]))

    def test_history_small_goes_direct_not_fork(self):
        self.assertEqual(one(unit("U", history=True), "debug", "small")["rule"], "R3-direct")

    def test_history_large_forks_with_inherited_model(self):
        d = one(unit("U", history=True), "debug", "large")
        self.assertEqual((d["mechanism"], d["model"], d["effort"]), ("fork", "parent", "inherit"))

    def test_history_without_fork_never_goes_fresh(self):
        inv = copy.deepcopy(INV)
        inv["fork"]["available"] = False
        d = one(unit("U", history=True), "research_read", "large", inventory=inv)
        self.assertEqual((d["mechanism"], d["rule"]), ("direct", "R3-no-fork"))

    def test_large_read_goes_fresh_on_haiku(self):
        d = one(unit("U"), "research_read", "large")
        self.assertEqual((d["mechanism"], d["model"], d["effort"]), ("fresh", "haiku", "medium"))

    def test_synthesis_goes_fresh_on_sonnet(self):
        d = one(unit("U"), "research_synthesis", "large")
        self.assertEqual((d["mechanism"], d["model"], d["effort"], d["verify"]), ("fresh", "sonnet", "medium", "refs"))

    def test_debug_goes_to_opus_and_stays_home_when_the_parent_is_opus_too(self):
        d = one(unit("U"), "debug", "large")
        self.assertEqual((d["mechanism"], d["model"], d["effort"]), ("fresh", "opus", "medium"))
        self.assertEqual(one(unit("U"), "debug", "medium")["rule"], "R5-direct")

    def test_small_stays_direct_because_of_floor(self):
        self.assertEqual(one(unit("U"), "lookup", "small")["rule"], "R6-small")

    def test_medium_goes_fresh_only_when_cheaper(self):
        self.assertEqual(one(unit("U"), "edit_isolated", "medium")["model"], "sonnet")
        inv = copy.deepcopy(INV)
        inv["parent_model_setting"] = "sonnet"
        self.assertEqual(one(unit("U"), "edit_isolated", "medium", inventory=inv)["mechanism"], "direct")

    def test_preference_breaks_tie_toward_direct(self):
        d = one(unit("U"), "edit_isolated", "medium", prefs={"when.prefer_direct": 0.6})
        self.assertEqual(d["mechanism"], "direct")

    def test_preference_cannot_override_high_risk(self):
        d = one(unit("U", risk="high"), "debug", "large", prefs={"when.prefer_direct": -1})
        self.assertEqual(d["rule"], "R1-high-risk")

    def test_non_delegable_category_stays_home(self):
        self.assertEqual(one(unit("U"), "edit_coupled", "large")["mechanism"], "direct")

    def test_forced_model_env_keeps_parent_model(self):
        inv = copy.deepcopy(INV)
        inv["model_force_env"] = True
        d = one(unit("U"), "research_read", "large", inventory=inv)
        self.assertEqual((d["mechanism"], d["model"]), ("fresh", "parent"))
        self.assertEqual(one(unit("U"), "edit_isolated", "medium", inventory=inv)["mechanism"], "direct")

    def test_unknown_cost_model_never_auto_selected(self):
        self.assertIsNone(CLAUDE["tiers"]["top"]["cost"])
        self.assertNotIn("top", {c["tier"] for c in POLICY["categories"].values()})
        self.assertEqual((POLICY["on_owner_request"]["tier"], POLICY["on_owner_request"]["effort"]), ("top", "high"))

    def test_policy_names_no_model(self):
        text = json.dumps(POLICY).lower()
        for name in ("haiku", "sonnet", "opus", "fable", "gemini", "gpt"):
            self.assertNotIn(name, text)

    def test_without_a_map_no_unit_leaves_the_parents_model(self):
        for cat in POLICY["categories"]:
            for size in ("small", "medium", "large"):
                self.assertEqual(one(unit("U"), cat, size, models=None)["model"], "parent")
        self.assertEqual(one(unit("U"), "lookup", "large", models=None)["mechanism"], "fresh")
        self.assertEqual(one(unit("U"), "lookup", "medium", models=None)["mechanism"], "direct")

    def test_unknown_parent_model_is_never_a_saving(self):
        for name in (None, "unknown", "some-new-model", "fable"):
            d = one(unit("U"), "edit_isolated", "medium", inventory={**INV, "parent_model_setting": name})
            self.assertEqual((d["mechanism"], d["rule"]), ("direct", "R5-direct"), name)

    def test_full_model_names_are_understood(self):
        for name in ("claude-opus-5-5", "opus[1m]"):
            self.assertEqual(one(unit("U"), "edit_isolated", "medium", inventory={**INV, "parent_model_setting": name})["mechanism"], "fresh")

    def test_shipped_defaults_route_without_a_fork(self):
        shipped = json.loads((SKILL / "policies/runtime-inventory.json").read_text("utf-8"))
        self.assertEqual(one(unit("U", history=True), "debug", "large", inventory=shipped)["rule"], "R3-no-fork")

    def test_confidence_stays_null(self):
        self.assertIsNone(one(unit("U"), "lookup", "large")["confidence"])


class Estimates(unittest.TestCase):
    def test_every_mistake_is_named_at_once(self):
        with self.assertRaises(ValueError) as e:
            rt.route(bp(unit("A"), unit("B")), {"A": {"category": "reading", "size": "big"}, "Z": {}}, POLICY, INV)
        for said in ("A: category 'reading'", "research_read", "A: size 'big'", "B: no estimate", "Z: no such unit"):
            self.assertIn(said, str(e.exception))


class Plan(unittest.TestCase):
    def test_a_file_inside_a_folder_being_written_serializes(self):
        a, b = unit("A", writes=["src/"]), unit("B", writes=["src/x.py"])
        est = {x: {"category": "edit_isolated", "size": "large"} for x in "AB"}
        self.assertEqual([d["mechanism"] for d in rt.route(bp(a, b, groups=[("A", "B")]), est, POLICY, INV, models=CLAUDE)], ["fresh", "serialize"])

    def test_parallel_siblings_with_shared_writes_serialize(self):
        a, b = unit("A", writes=["src/x.py"]), unit("B", writes=["src/x.py"])
        blue = bp(a, b, groups=[("A", "B")])
        est = {"A": {"category": "edit_isolated", "size": "large"}, "B": {"category": "edit_isolated", "size": "large"}}
        ds = rt.route(blue, est, POLICY, INV, models=CLAUDE)
        self.assertEqual([d["mechanism"] for d in ds], ["fresh", "serialize"])

    def test_two_readers_and_a_join_route_cleanly(self):
        blue = bp(unit("U1"), unit("U2"), unit("U3"), groups=[("U1", "U2")])
        est = {"U1": {"category": "research_read", "size": "large"},
               "U2": {"category": "research_read", "size": "large"},
               "U3": {"category": "research_read", "size": "small"}}
        ds = rt.route(blue, est, POLICY, INV, models=CLAUDE)
        self.assertEqual([(d["mechanism"], d["model"]) for d in ds], [("fresh", "haiku"), ("fresh", "haiku"), ("direct", "parent")])
        for d in ds:
            self.assertEqual(vb.schema_errors(d, SCHEMA), [])


if __name__ == "__main__":
    os.environ.pop("CLAUDE_CODE_SUBAGENT_MODEL_FORCE", None)
    unittest.main(verbosity=1)
