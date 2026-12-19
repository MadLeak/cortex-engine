"""Skill packs: what a new vault starts with, and that installing, updating and sealing never lose what was written here.
Run: python3 -m unittest scripts/test_packs.py"""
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

core = packs.core
NODES, FILES = "Skills/Demo", "_attachments/skills/demo"
TEST = """import unittest
from pathlib import Path
class T(unittest.TestCase):
    def test_says(self):
        self.assertIn("hello", (Path(__file__).resolve().parents[1] / "say.py").read_text("utf-8"))
if __name__ == "__main__":
    unittest.main()
"""


def note(layer, typ, up, summary, body, *extra):
    return "---\n" + "\n".join([f"layer: {layer}", f"type: {typ}", f'summary: "{summary}"', f'up: "[[{up}]]"', *extra]) + f"\n---\n\n{body}\n"


class Base(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.base = Path(tempfile.mkdtemp(prefix="cortex-packs-"))
        cls.made = {}
        for name, args in (("plain", ["--no-packs"]), ("started", [])):
            cls.made[name] = cls.base / name
            subprocess.run([sys.executable, str(HERE / "new_vault.py"), str(cls.made[name]), "--name", "Test Cortex", "--no-git", *args],
                           check=True, capture_output=True, env={k: v for k, v in os.environ.items() if k != "CORTEX_STARTER_PACKS"})

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.base, ignore_errors=True)

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(dir=self.base))
        self.saved = packs.PACKS

    def tearDown(self):
        packs.PACKS = self.saved

    def vault(self, kind):
        dest = self.tmp / "vault"
        shutil.copytree(self.made[kind], dest, ignore=shutil.ignore_patterns("state"))
        return dest

    def errors(self, root):
        return [f"{lv} {p}: {m}" for lv, p, m in core.audit(core.Vault(root))]

    def tree(self, root):
        return {p.relative_to(root).as_posix(): p.read_bytes() for p in root.rglob("*") if p.is_file() and "state" not in p.parts}


class ShippedPacks(Base):
    def test_a_new_vault_holds_the_region_and_is_clean(self):
        root = self.made["started"]
        self.assertEqual(self.errors(root), [])
        v = core.Vault(root)
        self.assertEqual(v.node("Raphael").up, "Skills")
        self.assertEqual({n.status for n in v.net.values()}, {"seed"})
        self.assertIn("[[Skills]]", (root / "MAP.md").read_text("utf-8"))
        self.assertFalse([x for x in packs.status(root) if x.startswith("  ")])

    def test_no_packs_and_examples_start_without_them(self):
        self.assertEqual(len(core.Vault(self.made["plain"]).net), 0)
        dest = self.tmp / "fern"
        subprocess.run([sys.executable, str(HERE / "new_vault.py"), str(dest), "--from", str(packs.REPO / "examples/fern-cortex"), "--no-git"],
                       check=True, capture_output=True)
        self.assertFalse((dest / packs.LOCK_FILE).exists())

    def test_every_file_is_specified_by_a_note_and_every_note_names_files_that_exist(self):
        for p in packs.load_packs().values():
            named = {str(e) for n in p.nodes.values() for k in packs.ARTIFACT_KEYS for e in n.fm.get(k, [])}
            self.assertEqual(named, set(p.files), p.name)

    def test_every_script_names_the_tests_that_prove_it(self):
        for p in packs.load_packs().values():
            for n in p.nodes.values():
                if n.fm.get("artifacts"):
                    self.assertTrue(n.fm.get("artifact_tests"), n.title)

    def test_the_order_names_notes_of_the_pack(self):
        for p in packs.load_packs().values():
            order = json.loads((p.folder / "pack.json").read_text("utf-8")).get("order", [])
            self.assertEqual([t for t in order if t not in p.nodes], [], p.name)

    def test_the_skill_version_is_the_pack_version(self):
        p = packs.load_packs()["raphael"]
        self.assertEqual(p.nodes["Raphael"].fm["skill_version"], p.version)

    def test_the_installed_tests_pass_from_the_vault(self):
        root = self.made["started"]
        for t in sorted((root / "_attachments/skills/raphael/tests").glob("test_*.py")):
            r = subprocess.run([sys.executable, "-I", "-B", str(t)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, f"{t.name}: {r.stderr[-800:]}")

    def test_lint_sees_a_file_changed_or_lost(self):
        root = self.vault("started")
        f = root / "_attachments/skills/raphael/scripts/route.py"
        f.write_bytes(f.read_bytes().replace(b"\n", b"\r\n"))
        self.assertEqual(self.errors(root), [])   # line endings are not a change
        f.write_text("x = 1\n", "utf-8")
        self.assertIn("is not the file this note sealed", "\n".join(self.errors(root)))
        f.unlink()
        self.assertIn("is missing", "\n".join(self.errors(root)))


class DemoPack(Base):
    """A small pack in two versions."""

    def setUp(self):
        super().setUp()
        packs.PACKS = self.tmp / "packs"
        shutil.copytree(self.saved / "skills-core", packs.PACKS / "skills-core")
        self.ship("1.0.0")
        self.root = self.vault("plain")
        packs.install(self.root, ["demo"])

    def ship(self, version, rule="Say hello first.", summary="How to greet", code='print("hello")\n', more=None):
        d = packs.PACKS / "demo"
        shutil.rmtree(d, ignore_errors=True)
        files = {"nodes/Skills/Demo/Demo.md": note(1, "domain", "Skills", "A demo skill", "## Synthesis\nGreets people.",
                                                   "skill: demo", f"skill_version: {version}", "skill_invocation: hidden",
                                                   "skill_description: Greets people"),
                 "nodes/Skills/Demo/Demo Greeting.md": note(2, "concept", "Demo", "Greeting people", "## Idea\nBe kind.\n\n## Why it matters\nIt helps.",
                                                            "skill_load: core"),
                 "nodes/Skills/Demo/Demo Greeting/Demo Rule.md": note(
                     3, "procedure", "Demo Greeting", summary,
                     f"## Content\n{rule}\n\n## Evidence\nThe test.\n\n## Connections\n- related:: [[Demo]] — its skill",
                     "artifacts:", f"  - {FILES}/say.py", "artifact_tests:", f"  - {FILES}/tests/test_say.py"),
                 "attachments/say.py": code, "attachments/tests/test_say.py": TEST, **(more or {}),
                 "pack.json": json.dumps({"name": "demo", "version": version, "engine": "2.39.0", "summary": "demo",
                                          "requires": ["skills-core"], "starter": False})}
        for rel, text in files.items():
            (d / rel).parent.mkdir(parents=True, exist_ok=True)
            (d / rel).write_text(text, "utf-8", newline="\n")

    def edit(self, title, old, new):
        n = core.Vault(self.root).node(title)
        p = self.root / n.path
        text = p.read_text("utf-8")
        self.assertIn(old, text)
        p.write_text(text.replace(old, new), "utf-8", newline="\n")

    def text(self, title):
        v = core.Vault(self.root)
        return (self.root / v.node(title).path).read_text("utf-8")

    def brain(self, *args):
        r = subprocess.run([sys.executable, str(self.root / "_brain/scripts/brain.py"), *args], capture_output=True, text=True, encoding="utf-8")
        self.assertEqual(r.returncode, 0, r.stderr)

    def inbox(self):
        return sorted((self.root / "_inbox").glob("*.md"))

    def test_install_brings_what_it_requires_and_twice_changes_nothing(self):
        self.assertEqual(self.errors(self.root), [])
        self.assertEqual(set(json.loads((self.root / packs.LOCK_FILE).read_text("utf-8"))), {"demo", "skills-core"})
        before = self.tree(self.root)
        self.assertIn("already installed", packs.install(self.root, ["demo"])[0])
        self.assertEqual(self.tree(self.root), before)

    def test_a_clash_writes_nothing(self):
        root = self.tmp / "other"
        shutil.copytree(self.made["plain"], root, ignore=shutil.ignore_patterns("state"))
        subprocess.run([sys.executable, str(root / "_brain/scripts/brain.py"), "new", "--layer", "1", "--title", "Demo", "--summary", "Mine"],
                       check=True, capture_output=True)
        before = self.tree(root)
        with self.assertRaisesRegex(core.BrainError, 'already has a note named "Demo"'):
            packs.install(root, ["demo"])
        self.assertEqual(self.tree(root), before)

    def test_an_error_halfway_is_undone(self):
        root = self.tmp / "other"
        shutil.copytree(self.made["plain"], root, ignore=shutil.ignore_patterns("state"))
        self.ship("1.0.0", rule="token = abcdefgh12345678ijkl")   # lint refuses it once it is written
        before = self.tree(root)
        with self.assertRaisesRegex(core.BrainError, "possible secret"):
            packs.install(root, ["demo"])
        self.assertEqual(self.tree(root), before)
        self.assertFalse((root / "Skills").exists())

    def test_an_older_engine_is_refused(self):
        p = self.root / "_brain/scripts/brain_core.py"
        p.write_text(re.sub(r'^VERSION = "[^"]+"', 'VERSION = "2.38.2"', p.read_text("utf-8"), flags=re.M), "utf-8")
        self.ship("1.1.0")
        with self.assertRaisesRegex(core.BrainError, "needs engine"):
            packs.update(self.root)

    def test_update_replaces_what_nobody_touched(self):
        self.ship("1.1.0", rule="Say hello twice.", summary="How to greet well", code='print("hello hello")\n')
        dry = self.tree(self.root)
        self.assertIn("dry run: nothing was changed", packs.update(self.root, dry_run=True))
        self.assertEqual(self.tree(self.root), dry)
        packs.update(self.root)
        self.assertIn("Say hello twice.", self.text("Demo Rule"))
        self.assertIn("[[Demo Rule]] — How to greet well", self.text("Demo Greeting"))
        self.assertIn("hello hello", (self.root / FILES / "say.py").read_text("utf-8"))
        self.assertEqual((self.errors(self.root), self.inbox()), ([], []))
        self.assertEqual(packs.update(self.root), ["every installed pack is current"])

    def test_learnings_links_and_status_survive_an_update(self):
        self.brain("learn", "--title", "Morning greetings work best", "--up", "Demo Greeting", "--summary", "Greet early in the day",
                   "--content", "People answer more in the morning.", "--evidence", "Seen twice.", "--truth", "historical")
        self.brain("link", "Demo Rule", "Skill Nodes", "--type", "related", "--reason", "how it is kept")
        self.assertFalse([x for x in packs.status(self.root) if "edited here" in x])   # growth is not an edit
        self.ship("1.1.0", rule="Say hello twice.")
        packs.update(self.root)
        rule = self.text("Demo Rule")
        self.assertIn("Say hello twice.", rule)
        self.assertIn("[[Skill Nodes]] — how it is kept", rule)
        self.assertEqual(rule.count("[[Demo]]"), 1)
        self.assertIn("[[Morning greetings work best]]", self.text("Demo Greeting"))
        self.assertEqual(self.errors(self.root), [])

    def test_an_edited_note_is_kept_and_the_new_text_waits_in_inbox(self):
        self.edit("Demo Rule", "Say hello first.", "Say good morning first.")
        self.assertIn("  note edited here: Demo Rule", packs.status(self.root))
        self.ship("1.1.0", rule="Say hello twice.")
        packs.update(self.root)
        self.assertIn("Say good morning first.", self.text("Demo Rule"))
        self.assertEqual(len(self.inbox()), 1)
        self.assertIn("Say hello twice.", self.inbox()[0].read_text("utf-8"))
        self.assertEqual(self.errors(self.root), [])
        self.ship("1.2.0", rule="Say hello twice.")   # nothing newer for that note: it is not raised again
        packs.update(self.root)
        self.assertEqual(len(self.inbox()), 1)

    def test_a_renamed_note_is_followed_and_a_removed_one_stays_removed(self):
        self.brain("rename", "Demo", "Greeter")
        self.ship("1.1.0", rule="Say hello twice.")
        packs.update(self.root)
        self.assertIn("[[Greeter]]", self.text("Demo Rule"))
        self.assertEqual(self.errors(self.root), [])
        v = core.Vault(self.root)
        (self.root / v.node("Demo Rule").path).unlink()
        self.edit("Demo Greeting", "- [[Demo Rule]] — How to greet\n", "")
        self.ship("1.2.0", rule="Say hello three times.")
        self.assertIn("  note left out, removed here: Demo Rule", packs.update(self.root))
        self.assertFalse(core.Vault(self.root).exists("Demo Rule"))

    def test_new_notes_arrive_and_dropped_ones_stay_as_the_owners(self):
        extra = {"nodes/Skills/Demo/Demo Greeting/Demo Extra.md":
                 note(3, "fact", "Demo Greeting", "One more thing", "## Content\nSmile.\n\n## Evidence\nCommon sense.")}
        self.ship("1.1.0", more=extra)
        self.assertIn("  note added: Demo Extra", packs.update(self.root))
        self.ship("1.2.0")
        self.assertIn("  note no longer in the pack, kept as yours: Demo Extra", packs.update(self.root))
        self.assertTrue(core.Vault(self.root).exists("Demo Extra"))
        self.assertEqual(self.errors(self.root), [])

    def test_seal_needs_passing_tests(self):
        f = self.root / FILES / "say.py"
        f.write_text('print("bye")\n', "utf-8")
        with self.assertRaisesRegex(core.BrainError, "not sealed"):
            packs.seal(self.root, f"{FILES}/say.py")
        self.assertTrue(self.errors(self.root))
        f.write_text('print("hello there")\n', "utf-8")
        self.assertIn("sealed", packs.seal(self.root, f"{FILES}/say.py")[0])
        self.assertEqual(self.errors(self.root), [])

    def test_seal_runs_nothing_outside_the_skills_folder(self):
        (self.root / "evil.py").write_text("from pathlib import Path\nPath('ran').write_text('x')\n", "utf-8")
        n = core.Vault(self.root).node("Demo Rule")
        p = self.root / n.path
        for bad in ("evil.py", "_attachments/skills/../../evil.py"):
            p.write_text(re.sub(r"_attachments/skills/\S*(?:test_say|evil)\.py|evil\.py", bad, p.read_text("utf-8")), "utf-8", newline="\n")
            with self.assertRaisesRegex(core.BrainError, "outside"):
                packs.seal(self.root, f"{FILES}/say.py")
        self.assertFalse((self.root / "ran").exists())

    def test_a_file_changed_here_is_kept_and_an_update_never_seals_it(self):
        f = self.root / FILES / "say.py"
        f.write_text('print("hello from here")\n', "utf-8")
        packs.seal(self.root, f"{FILES}/say.py")
        self.ship("1.1.0", code='print("hello from the pack")\n')
        packs.update(self.root)
        self.assertIn("from here", f.read_text("utf-8"))
        self.assertIn("hello from the pack", self.inbox()[0].read_text("utf-8"))
        self.assertEqual(self.errors(self.root), [])
        f.write_text('print("hello, not sealed")\n', "utf-8")
        self.ship("1.2.0", code='print("hello from the pack, again")\n', rule="Say hello twice.")
        packs.update(self.root)
        self.assertIn("is not the file this note sealed", "\n".join(self.errors(self.root)))


class SkillLint(Base):
    def test_each_misplaced_key_is_an_error(self):
        root = self.vault("started")
        v = core.Vault(root)
        sha = "0" * 64
        cases = [("Skills", {"skill": "x", "skill_version": "1", "skill_invocation": "auto", "skill_description": "d"}, "subdomain"),
                 ("Raphael", {"skill": "Raphael X"}, "lowercase"), ("Raphael", {"skill_invocation": "always"}, "skill_invocation"),
                 ("Raphael", {"skill_description": None}, "needs skill_description"),
                 ("Raphael Gate", {"skill_load": "later"}, "core or on-demand"), ("Raphael Router", {"skill_load": "core"}, "L2"),
                 ("Raphael Gate", {"artifacts": [f"_attachments/skills/raphael/scripts/route.py {sha}"]}, "L3"),
                 ("Raphael Router", {"artifacts": ["_attachments/skills/raphael/scripts/route.py"]}, "sha256"),
                 ("Raphael Router", {"artifacts": [f"_attachments/skills/raphael/../../../x {sha}"]}, "sha256"),
                 ("Raphael Router", {"artifacts": [f"../x.py {sha}"]}, "sha256")]
        for title, keys, want in cases:
            with self.subTest(title=title, keys=keys):
                n = v.node(title)
                saved, n.fm = n.fm, {**n.fm, **keys}
                self.assertIn(want, "\n".join(core.skill_errors(v, n)))
                n.fm = saved
                self.assertEqual(core.skill_errors(v, n), [])


if __name__ == "__main__":
    unittest.main()
