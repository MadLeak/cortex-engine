"""A model map says what each tier means in one agent; without one, nothing leaves the parent's model.

Run: python -I -B tests/test_models.py   (from the skill's folder)
"""
import copy
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

SKILL = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("mm", SKILL / "scripts/models.py")
mm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mm)
CLAUDE, AGY = (json.loads((SKILL / f"policies/models-{x}.json").read_text("utf-8")) for x in ("claude-code", "antigravity"))


class Maps(unittest.TestCase):
    def test_the_shipped_maps_are_valid(self):
        for m in (CLAUDE, AGY):
            self.assertEqual(mm.errors(m), [])

    def test_what_a_map_may_not_say(self):
        def wrong(change):
            m = copy.deepcopy(CLAUDE)
            change(m)
            return " ".join(mm.errors(m))
        self.assertIn("missing strong", wrong(lambda m: m["tiers"].pop("strong")))
        self.assertIn("costs less", wrong(lambda m: m["tiers"]["strong"].update(cost=0)))
        self.assertIn("not one of the available", wrong(lambda m: m["tiers"]["light"].update(model="other")))
        self.assertIn("not a valid name", wrong(lambda m: m["tiers"]["light"].update(model="haiku; rm")))
        self.assertIn("stays in the parent", wrong(lambda m: m.update(categories={"high_risk": {"tier": "light"}})))
        self.assertIn("must be one of", wrong(lambda m: m.update(categories={"debug": {"tier": "top"}})))

    def test_a_configured_name_is_read_as_its_tier(self):
        for name, tier in (("claude-opus-5-5", "strong"), ("opus[1m]", "strong"), ("haiku", "light"), ("other", None), (None, None)):
            self.assertEqual(mm.tier_of(CLAUDE, name), tier)
        self.assertEqual(mm.tier_of(AGY, "gemini-4-neon-high"), "strong")
        self.assertEqual(mm.tier_of(AGY, "gemini-4-hydrogen"), "light")

    def test_effort_is_the_nearest_one_the_model_takes(self):
        m = copy.deepcopy(CLAUDE)
        m["tiers"]["light"]["efforts"] = ["medium", "high"]
        self.assertEqual(mm.resolve(m, "light", "low"), ("haiku", "medium"))
        self.assertEqual(mm.resolve(m, "light", "max"), ("haiku", "high"))
        self.assertEqual(mm.resolve(AGY, "light", "low"), ("flash", "inherit"))

    def test_a_category_can_differ_in_one_agent(self):
        self.assertEqual((mm.table(AGY)["verify"], mm.table(AGY)["edit_isolated"]), ("inherit inherit", "flash inherit"))
        self.assertEqual((mm.table(CLAUDE)["debug"], mm.table(CLAUDE)["high_risk"]), ("opus medium", "parent"))

    def test_escalation_skips_a_tier_with_the_same_model(self):
        self.assertEqual([mm.next_model(CLAUDE, x) for x in ("haiku", "sonnet", "opus", "other")], ["sonnet", "opus", "parent", None])
        self.assertEqual([mm.next_model(AGY, x) for x in ("flash", "inherit")], ["inherit", "parent"])
        self.assertIsNone(mm.next_effort(AGY, "flash", "medium"))

    def test_an_agent_with_one_model_only_changes_effort(self):
        one = {"protocol": "raphael.models.v1", "harness": "x", "status": "proposed", "rated": "2026-12-25",
               "tiers": {t: {"model": "only", "cost": 1, "efforts": ["low", "high"]} for t in mm.ROUTED}}
        self.assertEqual(mm.errors(one), [])
        self.assertEqual(mm.table(one)["lookup"], "only low")
        self.assertEqual((mm.next_effort(one, "only", "low"), mm.next_model(one, "only")), ("high", "parent"))

    def test_saving_needs_the_owner_and_keeps_the_one_before(self):
        with tempfile.TemporaryDirectory() as d:
            src, dst = Path(d) / "new.json", Path(d) / "deep/models-x.json"
            src.write_text(json.dumps(AGY), "utf-8")
            with self.assertRaisesRegex(ValueError, "owner decides"):
                mm.save(src, None, dst)
            self.assertFalse(dst.exists())
            mm.save(src, "owner", dst)
            mm.save(src, "owner", dst)
            self.assertEqual(mm.load(dst)["status"], "approved")
            self.assertTrue(dst.with_suffix(".previous.json").is_file())

    def test_a_proposal_is_never_in_use_by_itself(self):
        was = mm.LOCAL, mm.HERE
        try:
            mm.LOCAL, mm.HERE = Path("nowhere.json"), Path("/x/.gemini/config/skills/raphael/scripts")
            self.assertIsNone(mm.load())
            mm.HERE = Path("/x/.claude/skills/raphael/scripts")
            self.assertEqual(mm.load()["harness"], "claude-code")
        finally:
            mm.LOCAL, mm.HERE = was


if __name__ == "__main__":
    unittest.main()
