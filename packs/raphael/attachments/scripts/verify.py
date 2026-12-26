#!/usr/bin/env python3
"""VALIDATION's checker: execution record + per-criterion checks -> Verification Report (raphael.verify.v1).

checks.json: {"executor": "<worker id>", "attempt": 0, "root": "<ROOT from the handoff>", "scope": ["path prefix", ...],
              "model": "<as launched>", "effort": "medium",
              "criteria": {"AC1": [{"type": "refs_exist"} | {"type": "grep", "path": P, "pattern": RE, "min": 1, "absent": false}
                                   | {"type": "command", "argv": [...], "expect_exit": 0, "timeout": 120}
                                   | {"type": "verifier", "by": "<worker id>", "result": {"s": ..., "r": ..., "refs": [...]}}]}}
Usage: verify.py <unit_id> <exec_record.json> <checks.json> [--blueprint F] [--allow-commands] [--models F]
  --blueprint: a criterion of the unit that checks.json leaves out counts as unproven, not as absent
  --models: the model map to escalate by, else this copy's own (scripts/models.py)
"""
import importlib.util
import json
import os
import re
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("vb", HERE / "validate_blueprint.py")
vb = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vb)
_spec = importlib.util.spec_from_file_location("mm", HERE / "models.py")
mm = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(mm)
ORDER = ["PASS", "INCONCLUSIVE", "BLOCKED", "FAIL"]
MAX_AUTO = 1


def worst(states):
    return max(states, key=ORDER.index) if states else "INCONCLUSIVE"


def split_ref(ref):
    m = re.match(r"^(.*?):(\d+)(?:-\d+)?$", ref.strip())
    return (m.group(1), int(m.group(2))) if m else (ref.strip(), None)


def in_scope(path, scope, root=""):
    """Whole path parts are compared: src/app does not cover src/app2, and .. cannot climb out."""
    def parts(p):
        return Path(os.path.normcase(os.path.abspath(p))).parts
    p = parts(path)
    return not scope or any(p[:len(s)] == s for s in (parts(Path(root) / x) for x in scope))


def check_refs(refs, scope, root=""):
    if not refs:
        return "INCONCLUSIVE", ["no refs cited"], None
    ev, state, cause = [], "PASS", None
    for ref in refs:
        path, line = split_ref(ref)
        f = Path(path) if Path(path).is_absolute() or not root else Path(root) / path
        path = str(f)
        if not f.is_file():
            ev.append(f"missing: {ref}")
            state, cause = "FAIL", "IMPLEMENTATION_DEFECT"
            continue
        if not in_scope(path, scope, root):
            ev.append(f"out of scope: {ref}")
            state, cause = "FAIL", "SCOPE_VIOLATION"
            continue
        with f.open(encoding="utf-8", errors="replace") as lines:
            n = sum(1 for _ in lines)
        if line is not None and not 1 <= line <= n:
            ev.append(f"line beyond file ({n}): {ref}")
            state, cause = "FAIL", "IMPLEMENTATION_DEFECT"
        else:
            ev.append(f"ok: {ref}")
    return state, ev, cause


def run_check(spec, record, executor, scope, allow_commands, root=""):
    t = spec["type"]
    if t == "refs_exist":
        return check_refs(record.get("refs", []), scope, root)
    if t == "grep":
        f = Path(root) / spec["path"]   # an absolute path stays itself
        if not f.is_file():
            return "BLOCKED", [f"cannot read {f}"], "TOOL_OR_ENVIRONMENT_FAILURE"
        hits = len(re.findall(spec["pattern"], f.read_text("utf-8", errors="replace"), re.M))
        ok = hits == 0 if spec.get("absent") else hits >= spec.get("min", 1)
        return ("PASS" if ok else "FAIL"), [f"grep {spec['pattern']!r} in {f.name}: {hits} hit(s)"], None if ok else "IMPLEMENTATION_DEFECT"
    if t == "command":
        if not allow_commands:
            return "BLOCKED", ["commands not allowed in this run"], "PERMISSION_BLOCKED"
        try:
            p = subprocess.run(spec["argv"], capture_output=True, timeout=spec.get("timeout", 120),
                               cwd=root or None, encoding="utf-8", errors="replace")
        except (OSError, subprocess.SubprocessError) as e:
            return "BLOCKED", [f"command failed to run: {e}"], "TOOL_OR_ENVIRONMENT_FAILURE"
        ok = p.returncode == spec.get("expect_exit", 0)
        tail = (p.stdout or p.stderr).strip().splitlines()[-1:] or [""]
        return ("PASS" if ok else "FAIL"), [f"exit {p.returncode}: {tail[0][:160]}"], None if ok else "IMPLEMENTATION_DEFECT"
    if t == "verifier":
        if spec.get("by") == executor:
            return "INCONCLUSIVE", ["verifier is the executor: not independent"], "MISSING_EVIDENCE"
        s = spec["result"]["s"]
        mapped = {"PASS": "PASS", "DONE": "PASS", "FAIL": "FAIL", "BLOCKED": "BLOCKED"}.get(s, "INCONCLUSIVE")
        return mapped, [f"verifier {spec.get('by')}: {s}: {spec['result']['r'][:160]}"], {
            "PASS": None, "FAIL": "IMPLEMENTATION_DEFECT", "BLOCKED": "TOOL_OR_ENVIRONMENT_FAILURE"}.get(mapped, "MISSING_EVIDENCE")
    return "INCONCLUSIVE", [f"unknown check {t}"], "INSTRUCTION_DEFECT"


def next_step(status, cause, attempt, model, effort, models=None):
    if status == "PASS":
        return {"action": "accept"}
    if attempt >= MAX_AUTO:
        return {"action": "parent_decides"}
    if models and cause in ("EFFORT_INSUFFICIENT", "CAPABILITY_INSUFFICIENT"):
        more = mm.next_effort(models, model, effort) if cause == "EFFORT_INSUFFICIENT" else None
        if more:
            return {"action": "raise_effort", "effort": more}
        up = mm.next_model(models, model)   # also when this model takes no more effort
        if up:
            return {"action": "raise_model", "model": up}
    return {"action": {
        "INSTRUCTION_DEFECT": "fix_handoff", "CONTEXT_INSUFFICIENT": "fix_handoff",
        "TOOL_OR_ENVIRONMENT_FAILURE": "resolve_environment", "PERMISSION_BLOCKED": "ask_user",
        "REQUIREMENT_AMBIGUITY": "back_to_insight", "MISSING_EVIDENCE": "get_evidence",
        "SCOPE_VIOLATION": "fix_handoff", "IMPLEMENTATION_DEFECT": "fix_handoff"}.get(cause, "parent_decides")}


def verify(unit_id, record, checks, allow_commands=False, models=None):
    attempt = checks.get("attempt", 0)
    criteria, causes = [], []
    if not record.get("accepted_format", False):
        # the worker broke the result contract: nothing it says is usable evidence
        for cid in checks.get("criteria", {}):
            criteria.append({"id": cid, "status": "INCONCLUSIVE", "evidence": ["worker result rejected at intake"]})
        status, cause = "INCONCLUSIVE", "INSTRUCTION_DEFECT"
    elif record.get("s") == "BLOCKED":
        for cid in checks.get("criteria", {}):
            criteria.append({"id": cid, "status": "BLOCKED", "evidence": [f"worker blocked: {record.get('r', '')[:160]}"]})
        status = "BLOCKED"
        cause = "PERMISSION_BLOCKED" if re.search(r"permission|denied|not allowed", record.get("r", ""), re.I) else "TOOL_OR_ENVIRONMENT_FAILURE"
    else:
        for cid, specs in checks.get("criteria", {}).items():
            if not specs:
                criteria.append({"id": cid, "status": "INCONCLUSIVE", "evidence": ["no check defined"]})
                causes.append("MISSING_EVIDENCE")
                continue
            states, ev = [], []
            for spec in specs:
                st, e, c = run_check(spec, record, checks.get("executor"), checks.get("scope", []), allow_commands, checks.get("root", ""))
                states.append(st)
                ev += e
                if c and st != "PASS":
                    causes.append(c)
            criteria.append({"id": cid, "status": worst(states), "evidence": ev})
        status = worst([c["status"] for c in criteria])
        if record.get("s") == "FAIL" and status == "PASS":
            status, causes = "FAIL", causes + ["IMPLEMENTATION_DEFECT"]
        if record.get("s") == "INCONCLUSIVE" and status == "PASS":   # the worker itself says it is not settled
            status, causes = "INCONCLUSIVE", causes + ["MISSING_EVIDENCE"]
        cause = None if status == "PASS" else (causes[0] if causes else "MISSING_EVIDENCE")
    step = next_step(status, cause, attempt, checks.get("model"), checks.get("effort"), models)
    if not record.get("accepted_format", False) and step["action"] == "fix_handoff":
        step = {"action": "ask_again"}   # the work may be good: the same worker resends it, nothing is run again
    return {"protocol": "raphael.verify.v1", "unit_id": unit_id, "status": status, "criteria": criteria, "cause": cause,
            "next": step, "attempt": attempt}


def cover(unit_id, checks, blueprint):
    """The checks, with an empty list for every criterion of the Blueprint's unit they leave out."""
    unit = next((u for u in blueprint["units"] if u["id"] == unit_id), None)
    if unit is None:
        raise ValueError(f"the Blueprint has no unit {unit_id}")
    ids = [a["id"] for a in unit["acceptance"]]
    unknown = [c for c in checks.get("criteria", {}) if c not in ids]
    if unknown:
        raise ValueError(f"{unit_id} has no criterion {', '.join(unknown)}; it has {', '.join(ids)}")
    return {**checks, "criteria": {i: checks.get("criteria", {}).get(i, []) for i in ids}}


def main(argv):
    args, opts = vb.split_args(argv, ("--blueprint", "--models"))
    if len(args) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    record, checks = vb.read(args[1]), vb.read(args[2])
    if record.get("unit_id", args[0]) != args[0]:
        raise ValueError(f"the record is of {record['unit_id']}, not of {args[0]}")
    if "--blueprint" in opts:
        checks = cover(args[0], checks, vb.read(opts["--blueprint"]))
    rep = verify(args[0], record, checks, "--allow-commands" in opts, mm.load(opts.get("--models")))
    print(json.dumps(rep, ensure_ascii=False))
    return 0 if rep["status"] == "PASS" else 1


if __name__ == "__main__":
    sys.exit(vb.cli(main, __doc__))
