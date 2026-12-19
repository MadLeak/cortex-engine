#!/usr/bin/env python3
"""What this machine's runtime offers, for route.py: the shipped defaults plus what a script can observe.

Observes: Claude Code version, the configured parent model, model and effort env overrides.
It cannot see the agent's tools: say with --fork / --no-fork whether the session can fork its conversation, and with
--worktree that a worker can be given its own worktree. What was said before is kept until said otherwise.
Usage: inventory.py [--fork|--no-fork] [--worktree] [--write] [--file F]
--write saves it in ~/.raphael/runtime-inventory.json (or F), never in the skill's own sealed files.
"""
import datetime
import importlib.util
import json
import os
import subprocess
import sys
from pathlib import Path

_spec = importlib.util.spec_from_file_location("vb", Path(__file__).resolve().parent / "validate_blueprint.py")
vb = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vb)

DEFAULTS = Path(__file__).resolve().parent.parent / "policies/runtime-inventory.json"
LOCAL = Path.home() / ".raphael/runtime-inventory.json"


def observe():
    seen = {"recorded": datetime.date.today().isoformat(), "source": "observed by scripts/inventory.py"}
    try:
        out = subprocess.run(["claude", "--version"], capture_output=True, text=True, timeout=20, shell=os.name == "nt")
        seen["claude_code"] = out.stdout.split()[0] if out.returncode == 0 and out.stdout else "unknown"
    except (OSError, subprocess.SubprocessError):
        seen["claude_code"] = "unknown"
    try:
        settings = json.loads((Path.home() / ".claude/settings.json").read_text("utf-8"))
        seen["parent_model_setting"] = settings.get("model", "unknown")
    except (OSError, ValueError):
        seen["parent_model_setting"] = "unknown"
    seen["model_force_env"] = os.environ.get("CLAUDE_CODE_SUBAGENT_MODEL_FORCE") == "1"
    seen["env_subagent_model"] = os.environ.get("CLAUDE_CODE_SUBAGENT_MODEL")
    seen["env_effort_level"] = os.environ.get("CLAUDE_CODE_EFFORT_LEVEL")
    return seen


def main(argv):
    target = Path(argv[argv.index("--file") + 1]) if "--file" in argv else LOCAL
    inv = json.loads(DEFAULTS.read_text("utf-8"))
    if target.is_file():
        inv.update(json.loads(target.read_text("utf-8")))
    inv.update(observe())
    if "--fork" in argv or "--no-fork" in argv:
        inv["fork"] = {"available": "--fork" in argv}
    if "--worktree" in argv:
        inv["isolation"] = ["worktree"]
    print(json.dumps(inv, indent=2))
    if "--write" in argv:
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(json.dumps(inv, indent=2) + "\n", "utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(vb.cli(main, __doc__))
