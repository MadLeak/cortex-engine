"""plans respect dependencies, concurrency, write safety, least privilege and terse results.

Run: python -I -B tests/test_parallel.py   (from the skill's folder)
"""
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

SKILL = Path(__file__).resolve().parent.parent


def load_module(name, rel):
    spec = importlib.util.spec_from_file_location(name, SKILL / rel)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


pl = load_module("pl", "scripts/plan.py")
rt = load_module("rt", "scripts/route.py")
ik = load_module("ik", "scripts/intake.py")
vb = load_module("vb", "scripts/validate_blueprint.py")
POLICY = json.loads((SKILL / "policies/routing-policy.json").read_text("utf-8"))
CLAUDE = json.loads((SKILL / "policies/models-claude-code.json").read_text("utf-8"))
AGY = json.loads((SKILL / "policies/models-antigravity.json").read_text("utf-8"))
INV = {"parent_model_setting": "opus", "fork": {"available": True}, "model_force_env": False}   # a machine that can fork
PLAN_SCHEMA = json.loads((SKILL / "schemas/execution-plan.schema.json").read_text("utf-8"))


def unit(uid, deps=(), writes=(), history=False, risk="low"):
    return {"id": uid, "objective": f"do {uid}", "outcome": f"{uid} done", "reads": ["src/"], "writes": list(writes),
            "depends_on": list(deps), "needs_history": history, "returns_result": True, "risk": risk,
            "acceptance": [{"id": "AC-" + uid, "check": f"{uid} ok", "evidence": "path:line"}]}


def blueprint(*units, groups=()):
    return {"protocol": "raphael.blueprint.v1", "run_id": "run-p", "intent": "Test intent", "deliverable": "d",
            "constraints": ["read-only outside SCOPE"], "assumptions": [{"text": "repo is clean", "safe": True}],
            "ambiguities": [], "units": list(units), "parallel_groups": [list(g) for g in groups], "route_hint": "full"}


def plan(bp, est, mx=3):
    p = pl.build(bp, rt.route(bp, est, POLICY, INV, models=CLAUDE), mx)
    assert vb.schema_errors(p, PLAN_SCHEMA) == [], vb.schema_errors(p, PLAN_SCHEMA)
    return p


def ids(p):
    return [[i["unit_id"] for i in w] for w in p["waves"]]


LARGE_READ = {"category": "research_read", "size": "large"}


class Planning(unittest.TestCase):
    def test_dependencies_make_waves(self):
        bp = blueprint(unit("A"), unit("B"), unit("C", deps=["A", "B"]), groups=[("A", "B")])
        est = {"A": LARGE_READ, "B": LARGE_READ, "C": {"category": "research_read", "size": "small"}}
        self.assertEqual(ids(plan(bp, est)), [["A", "B"], ["C"]])

    def test_concurrency_cap_splits_wave(self):
        us = [unit(x) for x in "ABCDE"]
        bp = blueprint(*us, groups=[tuple("ABCDE")])
        p = plan(bp, {x: LARGE_READ for x in "ABCDE"})
        self.assertEqual(ids(p), [["A", "B", "C"], ["D", "E"]])
        self.assertTrue(all(sum(1 for i in w if i["call"]) <= 3 for w in p["waves"]))

    def test_cap_of_one(self):
        bp = blueprint(unit("A"), unit("B"), groups=[("A", "B")])
        self.assertEqual(ids(plan(bp, {"A": LARGE_READ, "B": LARGE_READ}, mx=1)), [["A"], ["B"]])

    def test_read_only_delegate_gets_explore_and_cheap_model(self):
        p = plan(blueprint(unit("A")), {"A": LARGE_READ})
        self.assertEqual(p["waves"][0][0]["call"]["subagent_type"], "Explore")
        self.assertEqual(p["waves"][0][0]["call"]["model"], "haiku")

    def test_parallel_writers_get_worktrees(self):
        bp = blueprint(unit("A", writes=["a.py"]), unit("B", writes=["b.py"]), groups=[("A", "B")])
        est = {x: {"category": "edit_isolated", "size": "large"} for x in "AB"}
        calls = [i["call"] for i in plan(bp, est)["waves"][0]]
        self.assertEqual([c["subagent_type"] for c in calls], ["general-purpose"] * 2)
        self.assertEqual([c.get("isolation") for c in calls], ["worktree"] * 2)

    def test_same_path_writers_never_share_a_wave(self):
        bp = blueprint(unit("A", writes=["x.py"]), unit("B", writes=["x.py"]))
        est = {x: {"category": "edit_isolated", "size": "large"} for x in "AB"}
        self.assertEqual(ids(plan(bp, est)), [["A"], ["B"]])

    def test_a_folder_and_a_file_inside_it_never_share_a_wave(self):
        bp = blueprint(unit("A", writes=["src/"]), unit("B", writes=["src/x.py"]), unit("C", writes=["src2/x.py"]))
        self.assertEqual(ids(plan(bp, {x: {"category": "edit_isolated", "size": "large"} for x in "ABC"})), [["A", "C"], ["B"]])

    def test_a_map_may_name_the_agent_that_runs_a_tier(self):
        bp, est = blueprint(unit("A")), {"A": {"category": "lookup", "size": "large"}}
        p = pl.build(bp, rt.route(bp, est, POLICY, INV, models=AGY), 3, models=AGY)
        self.assertEqual(vb.schema_errors(p, PLAN_SCHEMA), [])
        call = p["waves"][0][0]["call"]
        self.assertEqual((call["subagent_type"], call["model"], "effort" in call), ("raphael-flash", "flash", False))

    def test_fork_call_carries_no_model(self):
        p = plan(blueprint(unit("A", history=True)), {"A": {"category": "debug", "size": "large"}})
        self.assertEqual(p["waves"][0][0]["call"], {"subagent_type": "fork", "description": "RAPHAEL A"})

    def test_direct_units_have_no_call(self):
        p = plan(blueprint(unit("A")), {"A": {"category": "lookup", "size": "small"}})
        self.assertEqual((p["waves"][0][0]["call"], p["waves"][0][0]["handoff"]), (None, None))


class Handoff(unittest.TestCase):
    def test_sections_present_and_bounded(self):
        bp = blueprint(unit("A"))
        h = plan(bp, {"A": LARGE_READ})["waves"][0][0]["handoff"]
        for key in ("CONTEXT:", "ASSUME:", "GOAL:", "APPLY:", "SCOPE:", "CONSTRAINTS:", "ACCEPT:", "RETURN:", "STOP:"):
            self.assertIn(key, h)
        self.assertLessEqual(len(h), pl.HANDOFF_MAX)
        self.assertIn("do not spawn agents", h)

    def test_fork_handoff_omits_context(self):
        p = plan(blueprint(unit("A", history=True)), {"A": {"category": "debug", "size": "large"}})
        self.assertNotIn("CONTEXT:", p["waves"][0][0]["handoff"])

    def test_too_long_is_refused_never_cut(self):
        bp = blueprint(unit("A"))
        bp["constraints"] = ["x" * pl.HANDOFF_MAX]
        with self.assertRaises(ValueError):
            plan(bp, {"A": LARGE_READ})


    def test_the_length_asked_for_is_under_the_length_accepted(self):
        h = plan(blueprint(unit("A")), {"A": LARGE_READ})["waves"][0][0]["handoff"]
        limit = json.loads((SKILL / "schemas/worker-result.schema.json").read_text("utf-8"))["properties"]["r"]["maxLength"]
        self.assertLess(int(h.split("max ")[1].split(" chars")[0]), limit)

    def test_unfinished_work_is_told_to_say_so(self):
        self.assertIn("left unchecked, s is INCONCLUSIVE", plan(blueprint(unit("A")), {"A": LARGE_READ})["waves"][0][0]["handoff"])

    def test_the_root_is_always_said(self):
        self.assertIn("ROOT: the folder you start in", plan(blueprint(unit("A")), {"A": LARGE_READ})["waves"][0][0]["handoff"])

    def test_a_writer_in_a_worktree_is_kept_out_of_the_parents_checkout(self):
        est = {x: {"category": "edit_isolated", "size": "large"} for x in "AB"}
        both = plan(blueprint(unit("A", writes=["a.py"]), unit("B", writes=["b.py"])), est)
        self.assertTrue(all("WORKTREE:" in i["handoff"] for i in both["waves"][0]))
        self.assertNotIn("WORKTREE:", plan(blueprint(unit("A", writes=["a.py"])), {"A": est["A"]})["waves"][0][0]["handoff"])

    def test_a_dependant_waits_for_the_result_it_needs(self):
        bp, est = blueprint(unit("A"), unit("B", deps=["A"])), {"A": LARGE_READ, "B": LARGE_READ}
        item = plan(bp, est)["waves"][1][0]
        self.assertEqual((item["handoff"], item["waits_for"]), (None, ["A"]))
        done = pl.build(bp, rt.route(bp, est, POLICY, INV), 3, {"A": {"r": "total() computes it", "refs": ["a.py:3"]}})["waves"][1][0]
        self.assertEqual(vb.schema_errors(done, PLAN_SCHEMA["properties"]["waves"]["items"]["items"]), [])
        self.assertIn("INPUT A: total() computes it (refs: a.py:3)", done["handoff"])
        self.assertNotIn("waits_for", done)

    def test_only_a_usable_record_is_an_input(self):
        with tempfile.TemporaryDirectory() as d:
            for uid, s, ok in (("A", "DONE", True), ("B", "FAIL", True), ("C", "DONE", False)):
                (Path(d) / f"{uid}.json").write_text(json.dumps({"s": s, "r": "x", "accepted_format": ok}), "utf-8")
            self.assertEqual(list(pl.saved_results(d, blueprint(*(unit(x) for x in "ABCD")))), ["A"])

    def test_an_open_question_stops_the_plan(self):
        bp = blueprint(unit("A"))
        bp["ambiguities"] = [{"id": "Q1", "question": "q", "material": True, "resolution": "ask"}]
        with self.assertRaisesRegex(ValueError, "Q1"):
            plan(bp, {"A": LARGE_READ})


class Intake(unittest.TestCase):
    def test_a_single_code_fence_is_taken_off(self):
        body = '{"s":"DONE","r":"ok"}'
        self.assertTrue(ik.take("U1", f"```json\n{body}\n```\n")["accepted_format"])
        self.assertFalse(ik.take("U1", f"Here it is:\n```json\n{body}\n```")["accepted_format"])

    def test_terse_result_accepted(self):
        r = ik.take("U1", '{"s":"PASS","r":"found at a.py:3","refs":["a.py:3"]}', 71000, 12000)
        self.assertEqual((r["accepted_format"], r["s"], r["usage"]["source"]), (True, "PASS", "runtime notice"))

    def test_prose_is_inconclusive(self):
        r = ik.take("U1", "I looked at the files and everything passes.")
        self.assertEqual((r["accepted_format"], r["s"]), (False, "INCONCLUSIVE"))

    def test_extra_fields_are_inconclusive(self):
        self.assertEqual(ik.take("U1", '{"s":"PASS","r":"ok","notes":"long story"}')["s"], "INCONCLUSIVE")

    def test_unknown_usage_stays_unknown(self):
        self.assertEqual(ik.take("U1", '{"s":"DONE","r":"ok"}')["usage"], {"subagent_tokens": None, "duration_ms": None, "source": "unknown"})


if __name__ == "__main__":
    unittest.main(verbosity=1)
