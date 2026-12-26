"""The skill builder: the same notes give the same folder for every agent, and nothing it did not write is overwritten.
Run: python3 -m unittest scripts/test_skills.py"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import packs  # noqa: E402
import skills  # noqa: E402

core = packs.core


class Base(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.base = Path(tempfile.mkdtemp(prefix="cortex-skills-"))
        cls.made = cls.base / "made"
        subprocess.run([sys.executable, str(HERE / "new_vault.py"), str(cls.made), "--name", "Test Cortex", "--no-git"], check=True,
                       capture_output=True, env={k: v for k, v in os.environ.items() if k != "CORTEX_STARTER_PACKS"})

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.base, ignore_errors=True)

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(dir=self.base))
        self.out = self.tmp / "out"
        self.root = self.tmp / "vault"
        shutil.copytree(self.made, self.root, ignore=shutil.ignore_patterns("state"))

    def build(self, target="claude-code", **kw):
        return "\n".join(skills.build(self.root, "raphael", target, self.out, **kw))

    def tree(self, root):
        return {p.relative_to(root).as_posix(): p.read_bytes() for p in root.rglob("*") if p.is_file()}

    def brain(self, *args):
        r = subprocess.run([sys.executable, str(self.root / "_brain/scripts/brain.py"), *args], capture_output=True, text=True, encoding="utf-8")
        self.assertEqual(r.returncode, 0, r.stderr)

    def edit(self, title, old, new):
        p = self.root / core.Vault(self.root).node(title).path
        text = p.read_text("utf-8")
        self.assertIn(old, text)
        p.write_text(text.replace(old, new, 1), "utf-8", newline="\n")


class Built(Base):
    def test_every_target_follows_the_standard(self):
        for target in skills.TARGETS:
            for split in (False, True):
                out = self.tmp / f"{target}-{split}"
                skills.build(self.root, "raphael", target, out, split=split)
                for f in out.glob("*/SKILL.md"):
                    with self.subTest(target=target, split=split, skill=f.parent.name):
                        text = f.read_text("utf-8")
                        front, body = text.split("---\n", 2)[1:]
                        fm = dict(x.split(": ", 1) for x in front.splitlines() if ": " in x and not x.startswith(" "))
                        self.assertEqual(fm["name"], f.parent.name)   # the standard: the name is the folder's
                        self.assertLessEqual(len(fm["name"]), 64)
                        self.assertTrue(0 < len(json.loads(fm["description"])) <= 1024)
                        self.assertEqual("user-invocable" in fm, target == "claude-code")
                        self.assertEqual("disable-slash-command" in fm, target == "antigravity")
                        self.assertNotIn("[[", body)

    def test_every_path_the_text_names_is_there(self):
        for split in (False, True):
            out = self.tmp / f"paths-{split}"
            skills.build(self.root, "raphael", "claude-code", out, split=split)
            for f in out.rglob("*.md"):
                for rel in re.findall(r"`((?:\.\./[\w-]+/|references/|scripts/|schemas/|policies/|tests/)[\w./-]*\.\w+)`", f.read_text("utf-8")):
                    home = f.parent if rel.startswith("../") else out / "raphael"
                    self.assertTrue((home / rel).is_file(), f"{f.relative_to(out)} names {rel}")

    def test_nothing_of_the_skill_is_lost(self):
        self.build()
        text = "\n".join(f.read_text("utf-8") for f in (self.out / "raphael").rglob("*.md"))
        s = skills.one(core.Vault(self.root), "raphael")
        for n in s.notes[1:]:
            self.assertRegex(text, rf"(?m)^#+ {re.escape(s.short(n))}$")
        held = set(self.tree(self.out / "raphael"))
        for p in packs.load_packs()["raphael"].files:
            self.assertIn(p.split("/raphael/", 1)[1], held)

    def test_the_copy_passes_the_skills_tests(self):
        self.build()
        for t in sorted((self.out / "raphael/tests").glob("test_*.py")):
            r = subprocess.run([sys.executable, "-I", "-B", str(t)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, f"{t.name}: {r.stderr[-800:]}")

    def test_the_blueprint_example_is_valid(self):
        self.build()
        text = (self.out / "raphael/references/insight.md").read_text("utf-8")
        f = self.tmp / "example.json"
        f.write_text(re.search(r"```json\n(.+?)```", text, re.S).group(1), "utf-8")
        r = subprocess.run([sys.executable, "-B", str(self.out / "raphael/scripts/validate_blueprint.py"), str(f)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)

    def test_a_skill_only_the_user_starts(self):
        self.edit("Raphael", "skill_invocation: hidden", "skill_invocation: user")
        self.build("codex")
        self.assertIn("allow_implicit_invocation: false", (self.out / "raphael/agents/openai.yaml").read_text("utf-8"))
        skills.build(self.root, "raphael", "claude-code", self.tmp / "cc")
        self.assertIn("disable-model-invocation: true", (self.tmp / "cc/raphael/SKILL.md").read_text("utf-8"))

    def test_export_is_the_pack_and_the_same_every_time(self):
        self.edit("Raphael Wave Rules", "At most 3 delegated workers", "At most 2 delegated workers")
        a, b = self.tmp / "a", self.tmp / "b"
        skills.export("raphael", "claude-code", a)
        skills.export("raphael", "claude-code", b)
        self.assertEqual(self.tree(a), self.tree(b))
        self.assertIn("At most 3", (a / "raphael/references/parallel.md").read_text("utf-8"))
        self.assertIn("includes text written in this cortex", self.build())
        self.assertIn("At most 2", (self.out / "raphael/references/parallel.md").read_text("utf-8"))
        with self.assertRaisesRegex(core.BrainError, "holds no skill"):
            skills.export("skills-core", "claude-code", a)


class Learned(Base):
    def test_a_lesson_is_built_only_once_confirmed(self):
        self.brain("learn", "--title", "Ask before a third worker", "--up", "Raphael Parallel", "--summary", "The owner wants two workers at most",
                   "--content", "Two at once is the limit here.", "--evidence", "The owner said so.", "--truth", "historical")
        self.assertIn("left out, not confirmed yet or obsolete: Ask before a third worker", self.build())
        ref = self.out / "raphael/references/parallel.md"
        self.assertNotIn("third worker", ref.read_text("utf-8"))
        self.edit("Ask before a third worker", "status: provisional", "status: seed")
        self.assertIn("includes text written in this cortex (export gives the pack alone): Ask before a third worker", self.build())
        self.assertIn("## Ask before a third worker\n\nTwo at once is the limit here.", ref.read_text("utf-8"))


class OnDisk(Base):
    def test_building_again_writes_only_what_changed(self):
        self.build()
        self.assertIn("current", self.build())
        before = self.tree(self.out)
        self.edit("Raphael Wave Rules", "At most 3 delegated", "At most 2 delegated")
        self.assertIn("would write 2 files", self.build(dry_run=True))
        self.assertEqual(self.tree(self.out), before)
        self.assertIn("wrote 2 files", self.build())
        self.assertEqual({k for k, x in self.tree(self.out).items() if before[k] != x}, {"raphael/BUILD.json", "raphael/references/parallel.md"})

    def test_what_it_did_not_write_stays(self):
        self.build()
        extra = self.out / "raphael/policies/history/old.json"
        extra.parent.mkdir()
        extra.write_text("{}", "utf-8")
        f = self.out / "raphael/references/parallel.md"
        f.write_text("mine\n", "utf-8")
        self.edit("Raphael", "Orchestrates complex work: decides", "Orchestrates hard work: decides")
        before = self.tree(self.out)
        with self.assertRaisesRegex(core.BrainError, "changed by hand: references/parallel.md"):
            self.build()
        self.assertEqual(self.tree(self.out), before)
        f.unlink()   # a lost file is only written again
        self.build()
        self.assertTrue(f.is_file() and extra.is_file())

    def test_a_folder_of_someone_else_is_refused(self):
        (self.out / "raphael").mkdir(parents=True)
        (self.out / "raphael/SKILL.md").write_text("another\n", "utf-8")
        with self.assertRaisesRegex(core.BrainError, "was not built here"):
            self.build()
        self.assertEqual((self.out / "raphael/SKILL.md").read_text("utf-8"), "another\n")

    def test_one_refusal_in_a_split_build_writes_nothing(self):
        (self.out / "raphael-insight").mkdir(parents=True)
        (self.out / "raphael-insight/SKILL.md").write_text("another\n", "utf-8")
        with self.assertRaises(core.BrainError):
            self.build(split=True)
        self.assertFalse((self.out / "raphael").exists())

    def test_from_split_to_one_folder(self):
        self.build(split=True)
        said = self.build()
        self.assertIn("raphael-insight: no longer built, remove it yourself", said)
        self.assertTrue((self.out / "raphael/references/insight.md").is_file())

    def test_a_record_that_points_outside_removes_nothing(self):
        self.build()
        victim = self.out / "victim.txt"
        victim.write_text("keep\n", "utf-8")
        f = self.out / "raphael" / skills.BUILT
        rec = json.loads(f.read_text("utf-8"))
        rec["files"]["../victim.txt"] = skills.sha(b"keep\n")
        f.write_text(json.dumps(rec), "utf-8")
        with self.assertRaisesRegex(core.BrainError, "outside its folder"):
            self.build()
        self.assertTrue(victim.is_file())

    def test_never_inside_a_vault(self):
        with self.assertRaisesRegex(core.BrainError, "inside a vault"):
            skills.build(self.root, "raphael", "claude-code", self.root / "built")
        self.assertFalse((self.root / "built").exists())


class Checked(Base):
    def test_check_passes_and_names_what_fails(self):
        self.assertEqual(skills.check(self.root), (True, ["raphael: PASS"]))
        f = self.root / "_attachments/skills/raphael/scripts/route.py"
        text = f.read_text("utf-8")
        f.write_text("raise SystemExit(3)\n", "utf-8")
        ok, said = skills.check(self.root, "raphael")
        self.assertFalse(ok)
        self.assertIn("is not the file this note sealed", said[0])
        with self.assertRaisesRegex(core.BrainError, "cannot be built"):
            self.build()
        self.assertFalse(self.out.exists())
        # sealed and broken: its test says so
        self.edit("Raphael Router", packs.hashlib.sha256(text.encode()).hexdigest(), core.artifact_digest(f))
        ok, said = skills.check(self.root, "raphael")
        self.assertFalse(ok)
        self.assertIn("tests/test_route.py fails", said[0])

    def test_a_secret_is_never_built(self):
        self.edit("Raphael Wave Rules", "1. A unit", "token = abcdefgh12345678ijkl\n1. A unit")
        with self.assertRaisesRegex(core.BrainError, "possible"):
            self.build()
        self.assertFalse(self.out.exists())

    def test_a_description_over_the_standard_is_refused(self):
        self.edit("Raphael", "Orchestrates complex work inside", "x" * 1000 + " inside")
        with self.assertRaisesRegex(core.BrainError, "over 1024"):
            self.build()

    def test_the_command_line(self):
        env = {**os.environ, "CORTEX_ROOT": str(self.tmp)}
        cli = [sys.executable, str(HERE / "cortex_cli.py"), "skill"]
        for args, want in ((["list", "vault"], "raphael"), (["check", "vault", "raphael"], "PASS"),
                           (["build", "vault", "raphael", "--target", "hermes"], "wrote"),
                           (["export", "raphael", "--target", "codex", "--dry-run"], "would write")):
            r = subprocess.run(cli + args, capture_output=True, text=True, encoding="utf-8", env=env)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertIn(want, r.stdout)
        self.assertTrue((self.tmp / ".cortex-skills/hermes/raphael/SKILL.md").is_file())
        self.assertFalse((self.tmp / ".cortex-skills/codex").exists())


if __name__ == "__main__":
    unittest.main()
