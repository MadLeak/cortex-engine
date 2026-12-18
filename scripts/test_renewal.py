"""Renewal's read-only contract checks. Run: python3 -m unittest scripts/test_renewal.py

A check names a file or path that may hold spaces (C:/Dev/Hermes Signals/config.json), bare or in quotes.
"""
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import renewal  # noqa: E402


@unittest.skipUnless(__import__("importlib.util").util.find_spec("yaml"), "PyYAML is a host tool's dependency, not the image's")
class RunCheckTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.dir = self.tmp / "Hermes Signals"
        self.dir.mkdir()
        self.cfg = self.dir / "config.json"
        self.cfg.write_text('{"port": 8765, "host": "0.0.0.0"}\n', encoding="utf-8")
        self.p = self.cfg.as_posix()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def check(self, line):
        return renewal.run_check(line)[0]

    def test_key_in_a_path_with_spaces(self):
        self.assertIs(self.check(f"key port in {self.p} = 8765"), True)
        self.assertIs(self.check(f"key port in {self.p} = 9000"), False)
        self.assertIs(self.check(f"key port in {self.p}"), True)
        self.assertIs(self.check(f"nokey user in {self.p}"), True)
        self.assertIs(self.check(f'key host in "{self.p}" = 0.0.0.0'), True)
        self.assertIs(self.check(f"key port in '{self.p}' = 8765"), True)

    def test_path_with_spaces(self):
        self.assertIs(self.check(f"path {self.dir.as_posix()}"), True)
        self.assertIs(self.check(f'path "{self.p}"'), True)
        self.assertIs(self.check(f"nopath {self.dir.as_posix()}/missing file.json"), True)
        self.assertIs(self.check(f"path {self.dir.as_posix()}/missing file.json"), False)

    def test_grep_in_a_path_with_spaces(self):
        self.assertIs(self.check(f"grep \"port\": 8765 in {self.p}"), True)
        self.assertIs(self.check(f"grep 9999 in '{self.p}'"), False)
        self.assertIsNone(self.check(f"grep x in {self.dir.as_posix()}/no such.json"))

    def test_paths_without_spaces_still_work(self):
        plain = self.tmp / "plain.yaml"
        plain.write_text("a:\n  b: 1\n", encoding="utf-8")
        self.assertIs(self.check(f"key a.b in {plain.as_posix()} = 1"), True)
        self.assertIs(self.check(f"path {plain.as_posix()}"), True)


if __name__ == "__main__":
    unittest.main()
