"""the validator accepts sound Blueprints and rejects each defect class.

Run: python -I -B tests/test_blueprint.py   (from the skill's folder)
"""
import copy
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SKILL = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("vb", SKILL / "scripts/validate_blueprint.py")
vb = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vb)


def unit(uid, objective, deps=(), writes=(), evidence="path:line", risk="low"):
    return {"id": uid, "objective": objective, "outcome": f"{objective} done", "reads": [], "writes": list(writes),
            "depends_on": list(deps), "needs_history": False, "returns_result": True, "risk": risk,
            "acceptance": [{"id": f"AC-{uid}", "check": f"{objective} verified", "evidence": evidence}]}


BASE = {
    "protocol": "raphael.blueprint.v1", "run_id": "run-test", "intent": "Find why totals differ",
    "deliverable": "Root cause with references", "constraints": ["read-only"], "assumptions": [], "ambiguities": [],
    "units": [unit("U1", "Trace API total"), unit("U2", "Trace UI total"), unit("U3", "Compare both", deps=["U1", "U2"])],
    "parallel_groups": [["U1", "U2"]], "route_hint": "full",
}
SIMPLE = {**copy.deepcopy(BASE), "units": [unit("U1", "Answer the question")], "parallel_groups": [], "route_hint": "direct"}


def codes(bp, result=False):
    return {e["code"] for e in vb.validate(bp, result=result)}


def mutate(fn, base=BASE):
    bp = copy.deepcopy(base)
    fn(bp)
    return bp


class Valid(unittest.TestCase):
    def test_parallel_research(self):
        self.assertEqual(codes(BASE), set())

    def test_simple_direct(self):
        self.assertEqual(codes(SIMPLE), set())

    def test_safe_assumption_resolves_material_ambiguity(self):
        def f(bp):
            bp["ambiguities"] = [{"id": "A1", "question": "Which invoice?", "material": True, "resolution": "assume"}]
            bp["assumptions"] = [{"text": "Use the newest invoice; redo is cheap", "safe": True}]
        self.assertEqual(codes(mutate(f)), set())

    def test_material_ambiguity_marked_ask(self):
        def f(bp):
            bp["ambiguities"] = [{"id": "A1", "question": "Drop the old table?", "material": True, "resolution": "ask"}]
        self.assertEqual(codes(mutate(f)), set())


class Invalid(unittest.TestCase):
    def expect(self, bp, code):
        self.assertIn(code, codes(bp))

    def test_missing_field(self):
        self.expect(mutate(lambda bp: bp.pop("deliverable")), "SCHEMA")

    def test_unknown_field(self):
        self.expect(mutate(lambda bp: bp.update(extra=1)), "SCHEMA")

    def test_unit_without_acceptance(self):
        self.expect(mutate(lambda bp: bp["units"][0].update(acceptance=[])), "SCHEMA")

    def test_bad_risk_value(self):
        self.expect(mutate(lambda bp: bp["units"][0].update(risk="extreme")), "SCHEMA")

    def test_duplicate_unit_id(self):
        self.expect(mutate(lambda bp: bp["units"][1].update(id="U1")), "DUPLICATE_ID")

    def test_redundant_objective(self):
        self.expect(mutate(lambda bp: bp["units"][1].update(objective="Trace API total")), "REDUNDANT_UNIT")

    def test_unknown_dependency(self):
        self.expect(mutate(lambda bp: bp["units"][2].update(depends_on=["U9"])), "UNKNOWN_DEPENDENCY")

    def test_cycle(self):
        self.expect(mutate(lambda bp: bp["units"][0].update(depends_on=["U3"])), "CYCLE")

    def test_self_report_is_not_evidence(self):
        self.expect(mutate(lambda bp: bp["units"][0]["acceptance"][0].update(evidence="self-report")), "WEAK_EVIDENCE")

    def test_unresolved_material_ambiguity(self):
        def f(bp):
            bp["ambiguities"] = [{"id": "A1", "question": "Which DB?", "material": True, "resolution": "none"}]
        self.expect(mutate(f), "UNRESOLVED_AMBIGUITY")

    def test_assumed_without_safe_assumption(self):
        def f(bp):
            bp["ambiguities"] = [{"id": "A1", "question": "Which DB?", "material": True, "resolution": "assume"}]
            bp["assumptions"] = [{"text": "Production", "safe": False}]
        self.expect(mutate(f), "UNSAFE_ASSUMPTION")

    def test_parallel_units_share_writes(self):
        def f(bp):
            bp["units"][0]["writes"] = ["src/total.py"]
            bp["units"][1]["writes"] = ["src/total.py"]
        self.expect(mutate(f), "PARALLEL_CONFLICT")

    def test_parallel_units_depend_on_each_other(self):
        self.expect(mutate(lambda bp: bp.update(parallel_groups=[["U1", "U3"]])), "PARALLEL_CONFLICT")

    def test_direct_route_with_many_units(self):
        self.expect(mutate(lambda bp: bp.update(route_hint="direct")), "ROUTE_MISMATCH")


class Result(unittest.TestCase):
    def test_terse_result_ok(self):
        self.assertEqual(codes({"s": "PASS", "r": "total computed in api/invoice.py:88", "refs": ["api/invoice.py:88"]}, True), set())

    def test_result_rejects_narrative_field(self):
        self.assertIn("SCHEMA", codes({"s": "PASS", "r": "ok", "log": "I first looked at..."}, True))

    def test_result_rejects_long_text(self):
        self.assertIn("SCHEMA", codes({"s": "DONE", "r": "x" * 601}, True))

    def test_result_rejects_unknown_status(self):
        self.assertIn("SCHEMA", codes({"s": "MOSTLY", "r": "ok"}, True))



class CommandLine(unittest.TestCase):
    """Every script, run as an agent runs it from a shell that is not set to UTF-8."""

    def run_it(self, name, *args):
        env = {k: v for k, v in os.environ.items() if k not in ("PYTHONUTF8", "PYTHONIOENCODING")}
        return subprocess.run([sys.executable, "-B", str(SKILL / "scripts" / name), *map(str, args)], capture_output=True,
                              env={**env, "PYTHONIOENCODING": "cp1252"}, encoding="utf-8")

    def test_help_everywhere(self):
        for f in sorted((SKILL / "scripts").glob("*.py")):
            r = self.run_it(f.name, "--help")
            self.assertEqual((r.returncode, "Usage" in r.stdout), (0, True), f.name + r.stderr)

    def test_a_mistake_is_one_line(self):
        for name, args in (("route.py", ["no.json", "no.json"]), ("plan.py", ["no.json", "no.json"]), ("intake.py", ["U", "no.txt"]),
                           ("verify.py", ["U", "no.json", "no.json"]), ("metrics.py", ["no.jsonl"]), ("telemetry.py", ["add", "{}"]),
                           ("plan.py", ["a", "b", "--max"])):
            r = self.run_it(name, *args)
            self.assertEqual(r.returncode, 2, name)
            self.assertTrue(r.stderr.startswith("refused: "), name + r.stderr)
            self.assertEqual(r.stderr.count("\n"), 1, name + r.stderr)

    def test_any_text_and_any_shell_encoding(self):
        u = {"id": "U1", "objective": "Revisión → cálculo", "outcome": "línea", "reads": ["src/"], "writes": [], "depends_on": [],
             "needs_history": False, "returns_result": True, "risk": "low", "acceptance": [{"id": "AC1", "check": "c", "evidence": "path:line"}]}
        bp = {"protocol": "raphael.blueprint.v1", "run_id": "r", "intent": "i → ñ", "deliverable": "d", "constraints": [],
              "assumptions": [], "ambiguities": [], "units": [u], "parallel_groups": [], "route_hint": "direct"}
        with tempfile.TemporaryDirectory() as d:
            b, e, r = (Path(d) / x for x in ("b.json", "e.json", "r.json"))
            for enc in ("utf-8", "utf-8-sig", "utf-16"):
                b.write_text(json.dumps(bp, ensure_ascii=False), enc)
                e.write_text('{"U1": {"category": "research_read", "size": "large"}}', enc)
                self.assertEqual(self.run_it("validate_blueprint.py", b).returncode, 0, enc)
                r.write_text(self.run_it("route.py", b, e).stdout, enc)
                out = self.run_it("plan.py", "--max", 2, b, r)
                self.assertIn("Revisión → cálculo", json.loads(out.stdout)["waves"][0][0]["handoff"], enc + out.stderr)

    def test_paths_that_hold_one_another_overlap(self):
        for a, b, want in (("src/", "src/app.py", True), ("./src", "src", True), ("src/app", "src/app2", False), ("a.py", "b.py", False), (".", "a", True)):
            self.assertEqual(bool(vb.overlap([a], [b])), want, (a, b))


if __name__ == "__main__":
    unittest.main(verbosity=1)
