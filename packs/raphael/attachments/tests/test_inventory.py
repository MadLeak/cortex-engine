"""The inventory belongs to one copy of the skill: it keeps what the agent said and never writes inside the skill's sealed files.

Run: python -I -B tests/test_inventory.py   (from the skill's folder)
"""
import contextlib
import importlib.util
import io
import json
import tempfile
import unittest
from pathlib import Path

SKILL = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("inv", SKILL / "scripts/inventory.py")
inv = importlib.util.module_from_spec(spec)
spec.loader.exec_module(inv)


class Inventory(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.file = Path(self.tmp.name) / "deep" / "inventory.json"
        self.observe, inv.observe = inv.observe, lambda: {"parent_model_setting": "opus"}   # no look at the real machine

    def tearDown(self):
        inv.observe = self.observe
        self.tmp.cleanup()

    def run_inv(self, *args):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(inv.main([*args, "--file", str(self.file)]), 0)
        return json.loads(out.getvalue())

    def test_printing_writes_nothing(self):
        self.assertFalse(self.run_inv()["fork"]["available"])
        self.assertFalse(self.file.exists())

    def test_what_the_agent_said_is_kept_until_said_otherwise(self):
        shipped = inv.DEFAULTS.read_bytes()
        self.run_inv("--write", "--fork", "--worktree")
        got = self.run_inv("--write")
        self.assertEqual((got["fork"]["available"], got["isolation"], got["parent_model_setting"]), (True, ["worktree"], "opus"))
        self.assertFalse(self.run_inv("--no-fork")["fork"]["available"])
        self.assertEqual(inv.DEFAULTS.read_bytes(), shipped)

    def test_a_copy_outside_claude_code_never_reports_claude_code(self):
        inv.observe, was = self.observe, inv.IN_CLAUDE_CODE
        try:
            inv.IN_CLAUDE_CODE = False
            got = self.run_inv()
            self.assertEqual((got["parent_model_setting"], "claude_code" in got), ("unknown", False))
            self.run_inv("--write", "--model", "sonnet")
            self.assertEqual(self.run_inv()["parent_model_setting"], "sonnet")
        finally:
            inv.IN_CLAUDE_CODE = was

    def test_two_copies_never_share_a_file(self):
        with tempfile.TemporaryDirectory() as d:
            one, two = (inv.vb.inventory_file(Path(d) / x / "skills/raphael") for x in (".claude", ".agents"))
        self.assertNotEqual(one, two)
        self.assertEqual(inv.LOCAL, inv.vb.inventory_file(SKILL))


if __name__ == "__main__":
    unittest.main(verbosity=1)
