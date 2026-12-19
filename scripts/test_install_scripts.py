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

    def test_the_old_place_and_the_new_one_being_the_same_folder_is_not_a_copy(self):
        """CORTEX_VAULTS=cortex-vaults with no CORTEX_VAULTS_FROM: /from and /vaults are one volume, holding only .cortex-hub."""
        (self.new / ".cortex-hub").mkdir()
        env = {**os.environ, "CORTEX_VAULTS_TO": self.new.as_posix(),
               "CORTEX_VAULTS_FROM_DIR": (self.new / ".." / "new").as_posix(),   # another name for the same folder
               "PATH": self.bin.as_posix() + os.pathsep + os.environ["PATH"]}
        r = subprocess.run(["sh", str(HERE / "vaults_init.sh")], capture_output=True, text=True, env=env)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("vaults: ready", r.stdout)
        self.assertNotIn("copying", r.stdout)

    def test_a_place_that_already_holds_vaults_is_never_written_to(self):
        (self.new / "mine").mkdir()
        r = self.run_init()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse((self.new / "a").exists())


@unittest.skipUnless(shutil.which("sh") and shutil.which("awk"), "needs a POSIX shell and awk")
@unittest.skipUnless((HERE.parent / "install.sh").is_file(), "the image holds the engine, not its installers: this checks the repository")
class InstallShTests(unittest.TestCase):
    """install.sh with a stub docker: what it writes to .env and creates before the container starts."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-install-"))
        (self.tmp / "bin").mkdir()
        for f in ("install.sh", ".env.example", "compose.yaml"):
            shutil.copy(HERE.parent / f, self.tmp / f)
        docker = self.tmp / "bin" / "docker"
        docker.write_text('#!/bin/sh\ncase "$*" in *logs*) echo "MCP at http://x" ;; esac\nexit 0\n', encoding="utf-8")
        docker.chmod(docker.stat().st_mode | stat.S_IXUSR)
        self.cfg = self.tmp / "gitconfig"

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def install(self, *args, identity=("Ann & Bob/Co", "ann@example.com")):
        self.cfg.write_text(f"[user]\n\tname = {identity[0]}\n\temail = {identity[1]}\n" if identity[0] else "", encoding="utf-8")
        env = {**os.environ, "PATH": str(self.tmp / "bin") + os.pathsep + os.environ["PATH"], "HOME": str(self.tmp / "home"),
               "GIT_CONFIG_GLOBAL": str(self.cfg)}
        return subprocess.run(["sh", "install.sh", *args], cwd=self.tmp, env=env, capture_output=True, text=True, timeout=120)

    def env_lines(self):
        return (self.tmp / ".env").read_text(encoding="utf-8").splitlines()

    def test_a_git_name_with_special_characters_is_written_as_it_is(self):
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("CORTEX_OWNER=Ann & Bob/Co", self.env_lines())
        self.assertIn("CORTEX_GIT_NAME=Ann & Bob/Co", self.env_lines())
        self.assertIn("CORTEX_GIT_EMAIL=ann@example.com", self.env_lines())
        self.assertFalse((self.tmp / ".env.new").exists())

    def test_the_sync_token_file_is_made_before_docker_can_make_a_folder_of_it(self):
        self.assertEqual(self.install().returncode, 0)
        token = self.tmp / "home" / ".cortex-secrets" / "push.token"
        self.assertTrue(token.is_file())

    def test_a_missing_git_identity_is_said(self):
        r = self.install(identity=("", ""))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("git has no global user.name", r.stdout)

    def test_trusted_is_refused_when_the_env_only_shows_it_in_a_comment(self):
        self.assertEqual(self.install().returncode, 0)   # a default .env: compose.trusted.yaml appears only in comments
        r = self.install("--trusted")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("has no compose.trusted.yaml", r.stdout)

    def test_lan_with_an_existing_env_says_it_was_not_applied(self):
        self.assertEqual(self.install().returncode, 0)
        r = self.install("--lan")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("already existed", r.stdout)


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
