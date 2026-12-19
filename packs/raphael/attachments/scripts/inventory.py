#!/usr/bin/env python3
"""What the agent running this copy of the skill offers, for route.py: the shipped defaults plus what can be observed.

A copy installed under a .claude folder observes Claude Code: its version, configured model, and model and effort env
overrides. Any other copy observes nothing: say the parent's model with --model, if it is one of the policy's tiers.
It cannot see the agent's tools: say with --fork / --no-fork whether the session can fork its conversation, and with
--worktree that a worker can be given its own worktree. What was said before is kept until said otherwise.
Usage: inventory.py [--fork|--no-fork] [--worktree] [--model NAME] [--write] [--file F]
--write saves it in ~/.raphael, in a file of this copy's own (or F), never in the skill's sealed files.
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
LOCAL = vb.inventory_file()
IN_CLAUDE_CODE = ".claude" in Path(__file__).resolve().parts


def observe():
    seen = {"recorded": datetime.date.today().isoformat(), "source": "observed by scripts/inventory.py"}
    if not IN_CLAUDE_CODE:
        return {**seen, "source": "said by the agent: nothing here observes its runtime"}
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
    args, opts = vb.split_args(argv, ("--file", "--model"))
    if args:
        raise ValueError(f"unexpected {args[0]}")
    target = Path(opts.get("--file", LOCAL))
    inv = json.loads(DEFAULTS.read_text("utf-8"))
    if target.is_file():
        inv.update(json.loads(target.read_text("utf-8")))
    inv.update(observe())
    if "--model" in opts:
        inv["parent_model_setting"] = opts["--model"]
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
