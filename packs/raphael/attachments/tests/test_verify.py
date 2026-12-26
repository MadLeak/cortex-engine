"""no critical output is accepted without evidence tied to its criteria.

Run: python -I -B tests/test_verify.py   (from the skill's folder)
"""
import importlib.util
import json
import sys
import tempfile
import unittest
from pathlib import Path

SKILL = Path(__file__).resolve().parent.parent


def load_module(name, rel):
    spec = importlib.util.spec_from_file_location(name, SKILL / rel)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


vf = load_module("vf", "scripts/verify.py")
vb = load_module("vb", "scripts/validate_blueprint.py")
SCHEMA = json.loads((SKILL / "schemas/verification-report.schema.json").read_text("utf-8"))


class Env(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        (self.root / "a.py").write_text("def total():\n    return 1\n", "utf-8")

    def tearDown(self):
        self.tmp.cleanup()

    def rec(self, s="PASS", refs=("a.py:1",), ok=True):
        return {"protocol": "raphael.exec.v1", "unit_id": "U", "accepted_format": ok, "s": s, "r": "x", "refs": list(refs)}

    def run_v(self, rec, criteria, **kw):
        checks = {"executor": "W1", "attempt": 0, "root": str(self.root), "scope": [str(self.root)], "model": "haiku",
                  "effort": "medium", "criteria": criteria, **kw}
        rep = vf.verify("U", rec, checks, allow_commands=kw.pop("allow", False))
        self.assertEqual(vb.schema_errors(rep, SCHEMA), [])
        return rep


class Verify(Env):
    def test_pass_needs_real_evidence(self):
        rep = self.run_v(self.rec(), {"AC1": [{"type": "refs_exist"}, {"type": "grep", "path": str(self.root / "a.py"), "pattern": "def total"}]})
        self.assertEqual((rep["status"], rep["next"]["action"]), ("PASS", "accept"))

    def test_worker_saying_pass_without_checks_is_inconclusive(self):
        rep = self.run_v(self.rec(), {"AC1": []})
        self.assertEqual((rep["status"], rep["cause"]), ("INCONCLUSIVE", "MISSING_EVIDENCE"))

    def test_invented_reference_fails(self):
        rep = self.run_v(self.rec(refs=["ghost.py:3"]), {"AC1": [{"type": "refs_exist"}]})
        self.assertEqual(rep["status"], "FAIL")

    def test_line_beyond_file_fails(self):
        self.assertEqual(self.run_v(self.rec(refs=["a.py:99"]), {"AC1": [{"type": "refs_exist"}]})["status"], "FAIL")

    def test_out_of_scope_reference(self):
        other = tempfile.NamedTemporaryFile("w", suffix=".py", delete=False)
        other.write("x\n")
        other.close()
        rep = self.run_v(self.rec(refs=[other.name + ":1"]), {"AC1": [{"type": "refs_exist"}]})
        Path(other.name).unlink()
        self.assertEqual(rep["cause"], "SCOPE_VIOLATION")

    def test_scope_compares_whole_folders(self):
        for d in ("app", "app2"):
            (self.root / d).mkdir()
            (self.root / d / "x.py").write_text("x\n", "utf-8")
        ok = {"scope": ["app"]}
        self.assertEqual(self.run_v(self.rec(refs=["app/x.py:1"]), {"AC1": [{"type": "refs_exist"}]}, **ok)["status"], "PASS")
        for ref in ("app2/x.py:1", "app/../app2/x.py:1"):
            self.assertEqual(self.run_v(self.rec(refs=[ref]), {"AC1": [{"type": "refs_exist"}]}, **ok)["cause"], "SCOPE_VIOLATION")

    def test_grep_path_is_relative_to_root(self):
        rep = self.run_v(self.rec(), {"AC1": [{"type": "grep", "path": "a.py", "pattern": "def total"}]})
        self.assertEqual(rep["status"], "PASS")

    def test_rejected_format_is_inconclusive_instruction_defect(self):
        rep = self.run_v(self.rec(ok=False), {"AC1": [{"type": "refs_exist"}]})
        self.assertEqual((rep["status"], rep["cause"], rep["next"]["action"]), ("INCONCLUSIVE", "INSTRUCTION_DEFECT", "ask_again"))
        again = self.run_v(self.rec(ok=False), {"AC1": [{"type": "refs_exist"}]}, attempt=1)
        self.assertEqual(again["next"]["action"], "parent_decides")

    def test_blocked_worker_maps_permission(self):
        rec = self.rec(s="BLOCKED")
        rec["r"] = "permission denied writing db"
        rep = self.run_v(rec, {"AC1": [{"type": "refs_exist"}]})
        self.assertEqual((rep["status"], rep["cause"], rep["next"]["action"]), ("BLOCKED", "PERMISSION_BLOCKED", "ask_user"))

    def test_self_verification_does_not_count(self):
        rep = self.run_v(self.rec(), {"AC1": [{"type": "verifier", "by": "W1", "result": {"s": "PASS", "r": "looks good"}}]})
        self.assertEqual(rep["status"], "INCONCLUSIVE")

    def test_independent_verifier_counts(self):
        rep = self.run_v(self.rec(), {"AC1": [{"type": "verifier", "by": "W2", "result": {"s": "PASS", "r": "reproduced"}}]})
        self.assertEqual(rep["status"], "PASS")

    def test_commands_need_permission(self):
        rep = self.run_v(self.rec(), {"AC1": [{"type": "command", "argv": ["python", "-c", "pass"]}]})
        self.assertEqual((rep["status"], rep["cause"]), ("BLOCKED", "PERMISSION_BLOCKED"))

    def test_command_exit_code_checked(self):
        checks = {"executor": "W1", "root": str(self.root), "criteria": {"AC1": [{"type": "command", "argv": ["python", "-c", "import sys; sys.exit(3)"]}]}}
        self.assertEqual(vf.verify("U", self.rec(), checks, allow_commands=True)["status"], "FAIL")

    def test_worst_status_wins(self):
        rep = self.run_v(self.rec(), {"AC1": [{"type": "refs_exist"}], "AC2": [{"type": "grep", "path": str(self.root / "a.py"), "pattern": "nope"}]})
        self.assertEqual(rep["status"], "FAIL")


    def test_a_command_runs_in_root(self):
        checks = {"executor": "W1", "root": str(self.root),
                  "criteria": {"AC1": [{"type": "command", "argv": [sys.executable, "-c", "open('a.py')"]}]}}
        self.assertEqual(vf.verify("U", self.rec(), checks, allow_commands=True)["status"], "PASS")

    def test_a_worker_that_is_not_sure_never_passes(self):
        rep = self.run_v(self.rec(s="INCONCLUSIVE"), {"AC1": [{"type": "refs_exist"}]})
        self.assertEqual((rep["status"], rep["cause"]), ("INCONCLUSIVE", "MISSING_EVIDENCE"))

    def test_a_verifier_without_an_answer_is_not_a_defect(self):
        rep = self.run_v(self.rec(), {"AC1": [{"type": "verifier", "by": "W2", "result": {"s": "INCONCLUSIVE", "r": "no access"}}]})
        self.assertEqual((rep["status"], rep["cause"]), ("INCONCLUSIVE", "MISSING_EVIDENCE"))

    def test_a_criterion_left_out_is_unproven(self):
        blue = {"units": [{"id": "U", "acceptance": [{"id": "AC1"}, {"id": "AC2"}]}]}
        checks = vf.cover("U", {"root": str(self.root), "criteria": {"AC1": [{"type": "refs_exist"}]}}, blue)
        rep = vf.verify("U", self.rec(), checks)
        self.assertEqual([c["status"] for c in rep["criteria"]], ["PASS", "INCONCLUSIVE"])
        self.assertEqual(rep["status"], "INCONCLUSIVE")
        with self.assertRaisesRegex(ValueError, "AC9"):
            vf.cover("U", {"criteria": {"AC9": []}}, blue)


CLAUDE = json.loads((SKILL / "policies/models-claude-code.json").read_text("utf-8"))


class Escalation(unittest.TestCase):
    def test_without_a_map_the_parent_decides(self):
        for cause in ("EFFORT_INSUFFICIENT", "CAPABILITY_INSUFFICIENT"):
            self.assertEqual(vf.next_step("FAIL", cause, 0, "haiku", "medium"), {"action": "parent_decides"})

    def test_effort_then_model_then_parent(self):
        self.assertEqual(vf.next_step("FAIL", "EFFORT_INSUFFICIENT", 0, "haiku", "medium", CLAUDE), {"action": "raise_effort", "effort": "high"})
        self.assertEqual(vf.next_step("FAIL", "CAPABILITY_INSUFFICIENT", 0, "haiku", "medium", CLAUDE), {"action": "raise_model", "model": "sonnet"})
        self.assertEqual(vf.next_step("FAIL", "CAPABILITY_INSUFFICIENT", 1, "sonnet", "medium", CLAUDE), {"action": "parent_decides"})

    def test_tool_failure_never_changes_model(self):
        self.assertEqual(vf.next_step("BLOCKED", "TOOL_OR_ENVIRONMENT_FAILURE", 0, "haiku", "low", CLAUDE), {"action": "resolve_environment"})

    def test_ambiguity_goes_back_to_insight(self):
        self.assertEqual(vf.next_step("FAIL", "REQUIREMENT_AMBIGUITY", 0, "haiku", "low", CLAUDE), {"action": "back_to_insight"})


if __name__ == "__main__":
    unittest.main(verbosity=1)
