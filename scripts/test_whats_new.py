"""What's new: every release has a post, every post is well formed, and the hub opens each as one forum thread.
Run: python3 -m unittest scripts/test_whats_new.py"""
import re
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_hub_forum as tf  # noqa: E402  (the stub engine and the fake vault; sets CORTEX_UPDATE_CHECK=0)
import cortex_hub  # noqa: E402
import hub_forum  # noqa: E402
import hub_whatsnew  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
FOLDER = ROOT / "whats-new"
CORE = ROOT / "template-vault" / "_brain" / "scripts" / "brain_core.py"


def engine_version() -> str:
    return re.search(r'^VERSION = "([^"]+)"', CORE.read_text(encoding="utf-8"), re.M).group(1)


class PostsTest(unittest.TestCase):
    def test_the_engine_version_has_a_post(self):
        v = engine_version()
        have = sorted(p["version"] for p in hub_whatsnew.load(FOLDER))
        self.assertIn(v, have, f"VERSION {v} has no valid post: add whats-new/{v}-<slug>.md "
                               "(front matter version, date, kind, title; sections What changed, What you can do now, "
                               "Limits and rules, Requires)")

    def test_every_post_is_well_formed(self):
        files = sorted(FOLDER.glob("*.md"))
        self.assertTrue(files)
        for f in files:
            with self.subTest(post=f.name):
                self.assertEqual(hub_whatsnew.problems(f), [])

    def test_every_post_fits_the_forum(self):
        store = hub_forum.Store(None)
        for p in hub_whatsnew.load(FOLDER):
            with self.subTest(version=p["version"]):
                self.assertIsNotNone(store.create("hub", "whats-new", hub_whatsnew.thread_title(p),
                                                  hub_whatsnew.thread_text(p), agent=False))

    def test_versions_are_unique_and_the_backfill_is_there(self):
        vs = [p["version"] for p in hub_whatsnew.load(FOLDER)]
        self.assertEqual(len(vs), len(set(vs)))
        for v in ("2.28.0", "2.29.1", "2.30.0", "2.31.0", "2.32.0", "2.33.0", "2.34.0", "2.35.0", "2.36.0", "2.37.0"):
            self.assertIn(v, vs)

    def test_a_missing_post_or_section_is_caught(self):
        tmp = Path(tempfile.mkdtemp(prefix="cortex-wn-"))
        try:
            good = (FOLDER / "2.31.0-edit.md").read_text(encoding="utf-8")
            (tmp / "9.9.9-ok.md").write_text(good.replace("version: 2.31.0", "version: 9.9.9"), encoding="utf-8")
            bad = {"9.9.8-nosection.md": good.replace("version: 2.31.0", "version: 9.9.8").replace("## Requires", "## Needs"),
                   "9.9.7-nokind.md": good.replace("version: 2.31.0", "version: 9.9.7").replace("kind: feature\n", ""),
                   "9.9.6-wrongkind.md": good.replace("version: 2.31.0", "version: 9.9.6").replace("kind: feature", "kind: big"),
                   "9.9.5-mismatch.md": good,
                   "notes.md": good}
            for name, text in bad.items():
                (tmp / name).write_text(text, encoding="utf-8")
            self.assertEqual(hub_whatsnew.problems(tmp / "9.9.9-ok.md"), [])
            for name in bad:
                with self.subTest(name=name):
                    self.assertTrue(hub_whatsnew.problems(tmp / name))
            self.assertEqual([p["version"] for p in hub_whatsnew.load(tmp)], ["9.9.9"])
        finally:
            shutil.rmtree(tmp, ignore_errors=True)


class PublishTest(tf.McpBase):
    def test_starting_twice_opens_each_thread_once_and_a_deleted_one_stays_gone(self):
        f = self.tmp / "forum.json"
        n = len(hub_whatsnew.load(FOLDER))
        first = hub_whatsnew.publish(hub_forum.Store(f), FOLDER)
        self.assertEqual(len(first), n)
        again = hub_forum.Store(f)                                  # the hub restarts
        self.assertEqual(hub_whatsnew.publish(again, FOLDER), [])
        rows = again.listing("whats-new")
        self.assertEqual(len(rows), n)
        self.assertEqual({r["author"] for r in rows}, {"hub"})
        gone = rows[0]["id"]
        again.delete(gone, hub_forum.OWNER)
        self.assertEqual(hub_whatsnew.publish(hub_forum.Store(f), FOLDER), [])   # not opened again
        self.assertEqual(len(hub_forum.Store(f).listing("whats-new")), n - 1)

    def test_a_post_ahead_of_the_engine_waits_for_its_release(self):
        f = self.tmp / "forum.json"
        vs = [p["version"] for p in hub_whatsnew.load(FOLDER)]
        opened = hub_whatsnew.publish(hub_forum.Store(f), FOLDER, "2.35.0")
        self.assertNotIn("2.36.0", opened)
        self.assertNotIn("2.37.0", opened)
        self.assertEqual(opened, [v for v in vs if hub_whatsnew.vkey(v) <= (2, 35, 0)])
        self.assertEqual(hub_whatsnew.publish(hub_forum.Store(f), FOLDER, "2.35.0"), [])
        self.assertEqual(hub_whatsnew.publish(hub_forum.Store(f), FOLDER, "2.36.0"), ["2.36.0"])
        self.assertEqual(hub_whatsnew.publish(hub_forum.Store(f), FOLDER, "2.37.0"), ["2.37.0"])
        self.assertEqual(hub_whatsnew.publish(hub_forum.Store(f), FOLDER, "2.37.0"), [])
        self.assertEqual(len(hub_forum.Store(f).listing("whats-new")), len([v for v in vs if hub_whatsnew.vkey(v) <= (2, 37, 0)]))

    def test_versions_compare_as_numbers(self):
        self.assertEqual(hub_whatsnew.publish(hub_forum.Store(None), FOLDER, "2.4.0"), [])   # 2.27.0 is not below 2.4.0

    def test_a_new_release_adds_only_its_own_thread(self):
        tmp = Path(tempfile.mkdtemp(prefix="cortex-wn-"))
        try:
            for f in list(FOLDER.glob("2.3[0-1]*.md")):
                shutil.copy(f, tmp / f.name)
            f = self.tmp / "forum.json"
            self.assertEqual(len(hub_whatsnew.publish(hub_forum.Store(f), tmp)), 3)
            shutil.copy(FOLDER / "2.35.0-review-bulk.md", tmp / "2.35.0-review-bulk.md")
            self.assertEqual(hub_whatsnew.publish(hub_forum.Store(f), tmp), ["2.35.0"])
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    def test_agents_hear_the_threads_in_brief_once_and_may_reply_but_not_open_one(self):
        saved = tf.cortex_mcp.has_sessions
        tf.cortex_mcp.has_sessions = lambda v: False
        try:
            hub_whatsnew.publish(self.forum, FOLDER)
            claude = self.agent("claude")
            _, b1 = self.call(claude, action="brief")
            self.assertIn("## forum", b1)
            self.assertIn("(whats-new)", b1)
            self.assertEqual(b1.count("(whats-new)"), hub_forum.BRIEF_LIMIT)
            self.assertIn("2.27.0", b1)                              # oldest first: the backfill reads in order
            tid = self.forum.listing("whats-new")[-1]["id"]
            ok, got = self.call(claude, action="forum", op="read", id=tid)
            self.assertTrue(ok, got)
            self.assertIn("What you can do now", got)
            self.assertIn("Requires", got)
            self.assertTrue(self.call(claude, action="forum", op="reply", id=tid, text="used it, works")[0])
            self.assertFalse(self.call(claude, action="forum", op="post", category="whats-new", title="t", text="x")[0])
            seen = set()
            for _ in range(5):
                _, b = self.call(claude, action="brief")
                for m in re.findall(r"\[([0-9a-f]{8})\] \(whats-new\)", b):
                    self.assertNotIn(m, seen)
                    seen.add(m)
            self.assertGreaterEqual(len(seen), len(hub_whatsnew.load(FOLDER)) - hub_forum.BRIEF_LIMIT - 1)
        finally:
            tf.cortex_mcp.has_sessions = saved

    def test_the_instructions_tell_agents_to_read_whats_new(self):
        text = tf.cortex_mcp.server_instructions(self.agent("claude"))
        self.assertIn("whats-new", text)


@unittest.skipUnless((ROOT / "Dockerfile").is_file() and (ROOT / ".dockerignore").is_file(),
                     "the image holds the engine, not its Dockerfile: this checks the repository")
class WiringTest(unittest.TestCase):
    def test_the_nav_the_route_and_the_image(self):
        self.assertIn("/whats-new", cortex_hub.VIEWS)
        self.assertIn('href="/whats-new"', cortex_hub.NAV)
        docker = (ROOT / "Dockerfile").read_text(encoding="utf-8")
        self.assertIn("COPY whats-new/ whats-new/", docker)
        ignored = (ROOT / ".dockerignore").read_text(encoding="utf-8").split()
        self.assertNotIn("whats-new", ignored)


if __name__ == "__main__":
    unittest.main()
