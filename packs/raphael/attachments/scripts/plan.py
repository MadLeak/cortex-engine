#!/usr/bin/env python3
"""PARALLEL's planner: Blueprint + Routing Decisions -> Execution Plan (raphael.plan.v1).

Waves follow dependencies; at most max_concurrent delegated workers per wave; no two
writers on one path in a wave; read-only delegates get Explore; handoffs are compact.
A delegated unit that depends on others gets its handoff once their results are in: until then "handoff" is null and
"waits_for" names them. Run it again with --results after each wave.
Usage: plan.py <blueprint.json> <routing.json> [--max N] [--results DIR] [--models F]
  DIR: where intake.py --save left the records. Pass it only once the results have been verified.
  F: the model map, else this copy's own (scripts/models.py); it may name the agent that runs each tier.
"""
import importlib.util
import json
import os
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("vb", HERE / "validate_blueprint.py")
vb = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vb)
_spec = importlib.util.spec_from_file_location("mm", HERE / "models.py")
mm = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(mm)
# the 400 characters asked for in RETURN leave a margin under the 600 intake accepts: a model cannot count them
HANDOFF_MAX = 2400  # characters; a handoff is a contract, not a briefing


def _join(items):
    return "; ".join(items) if items else "none"


def root_of(paths):
    try:
        root = os.path.commonpath([p.rstrip("/\\") for p in paths]) if paths else ""
    except ValueError:
        return ""
    return root if os.path.isabs(root) else ""


def rel(paths, root):
    return [os.path.relpath(p, root).replace("\\", "/") if root and os.path.isabs(p) else p for p in paths]


def inputs(unit, results):
    return [f"INPUT {d}: {results[d]['r']}" + (f" (refs: {_join(results[d].get('refs', []))})" if results[d].get("refs") else "")
            for d in unit["depends_on"]]


def handoff(unit, decision, blueprint, results=None, isolated=False):
    acc = " | ".join(f"{a['id']}: {a['check']} (evidence: {a['evidence']})" for a in unit["acceptance"])
    root = root_of([os.path.dirname(p) if os.path.splitext(p)[1] else p for p in unit["reads"] + unit["writes"]])
    scope = f"read {_join(rel(unit['reads'], root))}; write {_join(rel(unit['writes'], root))}"
    lines = [f"ROOT: {root or 'the folder you start in'}"]
    if isolated:   # ROOT is the parent's checkout: a writer that used it would step out of its worktree
        lines.append("WORKTREE: you have your own copy of the repository; use the same folder inside it, never ROOT itself")
    if decision["mechanism"] == "fresh":
        # a fresh agent sees nothing else: give it the intent and the assumptions it relies on
        lines.append(f"CONTEXT: {blueprint['intent']}")
        safe = [a["text"] for a in blueprint.get("assumptions", []) if a.get("safe")]
        if safe:
            lines.append(f"ASSUME: {_join(safe)}")
    lines += [
        f"GOAL: {unit['objective']} -> {unit['outcome']}",
        f"APPLY: RAPHAEL worker, category {decision['category']}",
        f"SCOPE: {scope}",
        f"CONSTRAINTS: {_join(blueprint.get('constraints', []))}; do not spawn agents; touch nothing outside SCOPE",
        f"ACCEPT: {acc}",
        'RETURN: exactly one JSON object {"s":"PASS|FAIL|INCONCLUSIVE|BLOCKED|DONE","r":"<point result, max 400 chars>","refs":["path:line"]}; refs relative to ROOT; no prose, no logs',
        "STOP: when ACCEPT is met, or return BLOCKED with the reason in r; if any part of GOAL is left unchecked, s is INCONCLUSIVE and r says which",
    ]
    text = "\n".join(lines)
    if len(text) > HANDOFF_MAX:   # cutting it would drop RETURN and STOP, the part the parent depends on
        raise ValueError(f"{unit['id']}: handoff of {len(text)} characters (max {HANDOFF_MAX}); split the unit or shorten its contract")
    return "\n".join([text, *inputs(unit, results or {})])   # results have their own limit, set by intake


def call_for(unit, decision, models=None):
    if decision["mechanism"] == "fork":
        return {"subagent_type": "fork", "description": f"RAPHAEL {unit['id']}"[:60]}
    call = {"subagent_type": "general-purpose" if unit["writes"] else "Explore",
            "description": f"RAPHAEL {unit['id']}: {unit['objective']}"[:60]}
    if decision["model"] != "parent":
        call["model"] = decision["model"]
        worker = ((models or {}).get("tiers", {}).get(decision.get("tier")) or {}).get("worker")
        if worker:   # this runtime fixes the model in the agent's definition, so the call names that agent
            call["subagent_type"] = worker
    if decision["effort"] != "inherit":
        call["effort"] = decision["effort"]
    return call


def levels(blueprint, decisions):
    units = {u["id"]: u for u in blueprint["units"]}
    order = [u["id"] for u in blueprint["units"]]
    lvl = {}

    def level(uid, seen=()):
        if uid in lvl:
            return lvl[uid]
        if uid in seen:
            raise ValueError(f"dependency cycle at {uid}")
        base = max((level(d, seen + (uid,)) + 1 for d in units[uid]["depends_on"]), default=0)
        if decisions[uid]["mechanism"] == "serialize":
            for other in order[: order.index(uid)]:
                if vb.overlap(units[other]["writes"], units[uid]["writes"]):
                    base = max(base, level(other, seen + (uid,)) + 1)
        lvl[uid] = base
        return base

    for uid in order:
        level(uid)
    return lvl


def build(blueprint, routing, max_concurrent=3, results=None, models=None):
    results = results or {}
    units = {u["id"]: u for u in blueprint["units"]}
    decisions = {d["unit_id"]: d for d in routing}
    missing = [uid for uid in units if uid not in decisions]
    if missing:
        raise ValueError(f"no routing decision for {', '.join(missing)}")
    if max_concurrent < 1:
        raise ValueError("--max must be at least 1")
    asked = sorted({q for d in routing for q in d["blocked_by"]})
    if asked:
        raise ValueError(f"ask the owner first: {', '.join(asked)}; then record the answer and route again")
    lvl = levels(blueprint, decisions)
    waves = []
    for level_no in sorted(set(lvl.values())):
        pending = [uid for uid in units if lvl[uid] == level_no]
        while pending:
            wave, writes, delegated, rest = [], [], 0, []
            for uid in pending:
                u, d = units[uid], decisions[uid]
                mech = "direct" if d["mechanism"] == "serialize" else d["mechanism"]
                is_delegated = mech in ("fork", "fresh")
                if vb.overlap(u["writes"], writes) or (is_delegated and delegated >= max_concurrent):
                    rest.append(uid)
                    continue
                writes += u["writes"]
                delegated += is_delegated
                wave.append({"unit_id": uid, "mechanism": mech,
                             "call": call_for(u, d, models) if is_delegated else None, "handoff": None})
            writers = [i for i in wave if i["call"] and units[i["unit_id"]]["writes"]]
            if len(writers) > 1:
                for i in writers:
                    i["call"]["isolation"] = "worktree"
            for i in wave:
                if i["call"]:
                    u, d = units[i["unit_id"]], decisions[i["unit_id"]]
                    text = handoff(u, d, blueprint, {x: results.get(x, {"r": ""}) for x in u["depends_on"]}, "isolation" in i["call"])
                    waits = [x for x in u["depends_on"] if x not in results]
                    if waits:   # written anyway above, so one that is too long is refused now and not after the first wave
                        i["waits_for"] = waits
                    else:
                        i["handoff"] = text
            waves.append(wave)
            pending = rest
    return {"protocol": "raphael.plan.v1", "run_id": blueprint["run_id"], "max_concurrent": max_concurrent, "waves": waves}


def saved_results(folder, blueprint):
    """The accepted records in a folder, by unit. One that says it failed or was refused is not a result to build on."""
    out = {}
    for u in blueprint["units"]:
        f = Path(folder) / f"{u['id']}.json"
        if f.is_file():
            rec = vb.read(f)
            if rec.get("accepted_format") and rec.get("s") in ("PASS", "DONE"):
                out[u["id"]] = rec
    return out


def main(argv):
    args, opts = vb.split_args(argv, ("--max", "--results", "--models"))
    if len(args) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    bp, routing = vb.read(args[0]), vb.read(args[1])
    mx = int(opts["--max"]) if "--max" in opts else vb.read(HERE.parent / "policies/routing-policy.json")["max_concurrent_workers"]
    results = saved_results(opts["--results"], bp) if "--results" in opts else {}
    try:
        print(json.dumps(build(bp, routing, mx, results, mm.load(opts.get("--models"))), indent=1, ensure_ascii=False))
    except ValueError as e:
        print(f"refused: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(vb.cli(main, __doc__))
