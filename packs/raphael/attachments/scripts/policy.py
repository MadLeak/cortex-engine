#!/usr/bin/env python3
"""Versioned routing policy: promote a candidate or roll back, only with a named approver.

Usage:
  policy.py promote <candidate.json> --approved-by NAME [--policies DIR]
  policy.py rollback <version> --approved-by NAME [--policies DIR]
  policy.py list [--policies DIR]
The current policy is archived under <DIR>/history/<its version>.json before any change; nothing is deleted.
"""
import datetime
import importlib.util
import json
import sys
from pathlib import Path

_spec = importlib.util.spec_from_file_location("vb", Path(__file__).resolve().parent / "validate_blueprint.py")
vb = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vb)

DEFAULT_DIR = Path(__file__).resolve().parent.parent / "policies"


def _archive(d):
    cur = json.loads((d / "routing-policy.json").read_text("utf-8"))
    hist = d / "history"
    hist.mkdir(exist_ok=True)
    target = hist / f"{cur['policy_version']}.json"
    if not target.exists():
        target.write_text(json.dumps(cur, indent=2) + "\n", "utf-8")
    return cur["policy_version"]


def _install(d, policy, approver, action, previous):
    policy = {**policy, "approved_by": approver, "installed": datetime.date.today().isoformat(), "previous_version": previous}
    (d / "routing-policy.json").write_text(json.dumps(policy, indent=2) + "\n", "utf-8")
    with (d / "history" / "log.jsonl").open("a", encoding="utf-8") as f:
        f.write(json.dumps({"action": action, "version": policy["policy_version"], "previous": previous,
                            "approved_by": approver, "date": policy["installed"]}) + "\n")
    return policy["policy_version"]


def promote(candidate_path, approver, d=DEFAULT_DIR):
    if not approver:
        raise PermissionError("promotion needs --approved-by")
    cand = json.loads(Path(candidate_path).read_text("utf-8"))
    if "policy_version" not in cand:
        raise ValueError("candidate has no policy_version")
    return _install(d, cand, approver, "promote", _archive(d))


def rollback(version, approver, d=DEFAULT_DIR):
    if not approver:
        raise PermissionError("rollback needs --approved-by")
    src = d / "history" / f"{version}.json"
    if not src.exists():
        raise FileNotFoundError(f"no archived policy {version}")
    return _install(d, json.loads(src.read_text("utf-8")), approver, "rollback", _archive(d))


def main(argv):
    d = Path(argv[argv.index("--policies") + 1]) if "--policies" in argv else DEFAULT_DIR
    who = argv[argv.index("--approved-by") + 1] if "--approved-by" in argv else None
    try:
        if argv[:1] == ["promote"] and len(argv) > 1:
            print(promote(argv[1], who, d))
        elif argv[:1] == ["rollback"] and len(argv) > 1:
            print(rollback(argv[1], who, d))
        elif argv[:1] == ["list"]:
            print(json.dumps(sorted(p.stem for p in (d / "history").glob("*.json")) if (d / "history").exists() else []))
        else:
            print(__doc__, file=sys.stderr)
            return 2
    except (PermissionError, ValueError, FileNotFoundError) as e:
        print(f"refused: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(vb.cli(main, __doc__))
