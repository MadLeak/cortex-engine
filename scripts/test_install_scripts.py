"""The pieces an install and an update lean on. Run: python3 -m unittest scripts/test_install_scripts.py"""
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


@unittest.skipUnless(shutil.which("sh"), "needs a POSIX shell")
class VaultsInitTests(unittest.TestCase):
    """scripts/vaults_init.sh: copies the old place into an empty new one before the hub starts."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-init-"))
        self.old, self.new, self.bin = self.tmp / "old", self.tmp / "new", self.tmp / "bin"
        for d in (self.old, self.new, self.bin):
            d.mkdir()
        (self.old / "a").mkdir()
        (self.old / "a" / "note.md").write_text("a\n", encoding="utf-8")
        (self.old / "b").mkdir()
        (self.old / "b" / "note.md").write_text("b\n", encoding="utf-8")
        chown = self.bin / "chown"   # the container runs as root; a test does not
        chown.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        chown.chmod(chown.stat().st_mode | stat.S_IXUSR)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def run_init(self, extra_path=None):
        env = {**os.environ, "CORTEX_VAULTS_TO": self.new.as_posix(), "CORTEX_VAULTS_FROM_DIR": self.old.as_posix(),
               "PATH": self.bin.as_posix() + os.pathsep + os.environ["PATH"]}
        return subprocess.run(["sh", str(HERE / "vaults_init.sh")], capture_output=True, text=True, env=env)

    def test_an_empty_new_place_receives_the_old_vaults(self):
        r = self.run_init()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue((self.new / "a" / "note.md").exists() and (self.new / "b" / "note.md").exists())
        self.assertFalse((self.new / ".cortex-copy-unfinished").exists())

    def test_an_interrupted_copy_is_finished_by_the_next_start(self):
        (self.new / "a").mkdir()   # what a killed `cp` leaves: part of the vaults, and the marker
        (self.new / ".cortex-copy-unfinished").write_text("", encoding="utf-8")
        r = self.run_init()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue((self.new / "b" / "note.md").exists(), "the vault the first copy never reached arrived")
        self.assertFalse((self.new / ".cortex-copy-unfinished").exists())

    def test_a_place_that_already_holds_vaults_is_never_written_to(self):
        (self.new / "mine").mkdir()
        r = self.run_init()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse((self.new / "a").exists())


class NewVaultCleanupTests(unittest.TestCase):
    def test_a_failed_creation_leaves_nothing_behind_and_can_be_run_again(self):
        tmp = Path(tempfile.mkdtemp(prefix="cortex-new-"))
        try:
            dest = tmp / "Vault"
            bad = subprocess.run([sys.executable, "-I", str(HERE / "new_vault.py"), str(dest), "--no-git",
                                  "--from", str(tmp / "nowhere")], capture_output=True, text=True)
            self.assertNotEqual(bad.returncode, 0)
            self.assertFalse(dest.exists() and any(dest.iterdir()), "nothing half-made stays")
            self.assertIn("was emptied", bad.stderr)
            good = subprocess.run([sys.executable, "-I", str(HERE / "new_vault.py"), str(dest), "--no-git"],
                                  capture_output=True, text=True)
            self.assertEqual(good.returncode, 0, good.stderr)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
