#!/usr/bin/env python3
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
"""Installs this repository's engine into existing vaults, then runs each vault's doctor.

    python3 scripts/upgrade_engine.py ~/vaults/agent-a-cortex ~/vaults/agent-b-cortex [--dry-run]

Copies brain.py, brain_core.py, snowball.py, panel.html, lexicon_es.tsv, synonyms_en.tsv and tests/ into <vault>/_brain/scripts/.
Also migrations/. Content, config, glossary, templates and state are left alone: `brain.py migrate` brings the data
up to the engine's schema afterwards (the Cortex hub runs it on start). Upgrade every sibling vault together: doctor fails
when siblings run different engine versions. Commit each vault afterwards with `engine: vX.Y.Z`.
"""
import argparse
import shutil
import subprocess
import sys
from pathlib import Path

SRC = Path(__file__).resolve().parents[1] / "template-vault" / "_brain" / "scripts"
FILES = ("brain.py", "brain_core.py", "snowball.py", "panel.html", "lexicon_es.tsv", "synonyms_en.tsv")

ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
ap.add_argument("vaults", nargs="+")
ap.add_argument("--dry-run", action="store_true")
a = ap.parse_args()

failed = 0
copy_failed = 0   # a vault whose copy stopped halfway: exit code 3, whatever the doctor says
for raw in a.vaults:
    dest = Path(raw).expanduser().resolve() / "_brain" / "scripts"
    if not (dest / "brain.py").is_file():
        print(f"skip   {raw}: no _brain/scripts/brain.py (create vaults with scripts/new_vault.py)")
        failed += 1
        continue
    changed = [f for f in FILES if not (dest / f).exists() or (dest / f).read_bytes() != (SRC / f).read_bytes()]
    print(f"{'would update' if a.dry_run else 'update'} {raw}: {', '.join(changed) or 'already current'}")
    if a.dry_run:
        continue
    try:
        for f in changed:
            shutil.copy2(SRC / f, dest / f)
        shutil.copytree(SRC / "tests", dest / "tests", dirs_exist_ok=True, ignore=shutil.ignore_patterns("__pycache__"))
        shutil.copytree(SRC / "migrations", dest / "migrations", dirs_exist_ok=True,
                        ignore=shutil.ignore_patterns("__pycache__"))   # the vault's data catches up with `migrate`
        hooks = dest.parents[1] / ".githooks"
        for hook in (SRC.parents[1] / ".githooks").iterdir():
            target = hooks / hook.name
            if not target.exists() or target.read_bytes() != hook.read_bytes():
                hooks.mkdir(exist_ok=True)
                shutil.copy2(hook, target)
                target.chmod(target.stat().st_mode | 0o111)
                print(f"       hook {hook.name} installed")
    except (OSError, shutil.Error) as e:   # a half-copied engine is said, never passed off as an update
        print(f"FAILED {raw}: the engine was only partly copied ({e}); run the update again once the cause is fixed")
        copy_failed += 1
for raw in ([] if a.dry_run else a.vaults):
    brain = Path(raw).expanduser().resolve() / "_brain" / "scripts" / "brain.py"
    if brain.is_file():
        r = subprocess.run([sys.executable, str(brain), "doctor"], capture_output=True, text=True)
        print(f"doctor {raw}: {(r.stdout.strip().splitlines() or ['?'])[-1]}")
        failed += r.returncode != 0
sys.exit(3 if copy_failed else 1 if failed else 0)
