#!/usr/bin/env python3
"""PARALLEL's planner: Blueprint + Routing Decisions -> Execution Plan (raphael.plan.v1).

Waves follow dependencies; at most max_concurrent delegated workers per wave; no two
writers on one path in a wave; read-only delegates get Explore; handoffs are compact.
Usage: plan.py <blueprint.json> <routing.json> [--max N]
"""
import json
import os
import sys
from pathlib import Path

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


def handoff(unit, decision, blueprint):
    acc = " | ".join(f"{a['id']}: {a['check']} (evidence: {a['evidence']})" for a in unit["acceptance"])
    root = root_of([os.path.dirname(p) if os.path.splitext(p)[1] else p for p in unit["reads"] + unit["writes"]])
    scope = f"read {_join(rel(unit['reads'], root))}; write {_join(rel(unit['writes'], root))}"
    lines = [f"ROOT: {root}"] if root else []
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
        'RETURN: exactly one JSON object {"s":"PASS|FAIL|INCONCLUSIVE|BLOCKED|DONE","r":"<point result, max 600 chars>","refs":["path:line"]}; refs relative to ROOT; no prose, no logs',
        "STOP: when ACCEPT is met, or return BLOCKED with the reason in r",
    ]
    text = "\n".join(lines)
    if len(text) > HANDOFF_MAX:   # cutting it would drop RETURN and STOP, the part the parent depends on
        raise ValueError(f"{unit['id']}: handoff of {len(text)} characters (max {HANDOFF_MAX}); split the unit or shorten its contract")
    return text


def call_for(unit, decision):
    if decision["mechanism"] == "fork":
        return {"subagent_type": "fork", "description": f"RAPHAEL {unit['id']}"[:60]}
    call = {"subagent_type": "general-purpose" if unit["writes"] else "Explore",
            "description": f"RAPHAEL {unit['id']}: {unit['objective']}"[:60]}
    if decision["model"] != "parent":
        call["model"] = decision["model"]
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
                if set(units[other]["writes"]) & set(units[uid]["writes"]):
                    base = max(base, level(other, seen + (uid,)) + 1)
        lvl[uid] = base
        return base

    for uid in order:
        level(uid)
    return lvl


def build(blueprint, routing, max_concurrent=3):
    units = {u["id"]: u for u in blueprint["units"]}
    decisions = {d["unit_id"]: d for d in routing}
    lvl = levels(blueprint, decisions)
    waves = []
    for level_no in sorted(set(lvl.values())):
        pending = [uid for uid in units if lvl[uid] == level_no]
        while pending:
            wave, writes, delegated, rest = [], set(), 0, []
            for uid in pending:
                u, d = units[uid], decisions[uid]
                mech = "direct" if d["mechanism"] == "serialize" else d["mechanism"]
                is_delegated = mech in ("fork", "fresh")
                if set(u["writes"]) & writes or (is_delegated and delegated >= max_concurrent):
                    rest.append(uid)
                    continue
                writes |= set(u["writes"])
                delegated += is_delegated
                wave.append({"unit_id": uid, "mechanism": mech,
                             "call": call_for(u, d) if is_delegated else None,
                             "handoff": handoff(u, d, blueprint) if is_delegated else None})
            writers = [i for i in wave if i["call"] and units[i["unit_id"]]["writes"]]
            if len(writers) > 1:
                for i in writers:
                    i["call"]["isolation"] = "worktree"
            waves.append(wave)
            pending = rest
    return {"protocol": "raphael.plan.v1", "run_id": blueprint["run_id"], "max_concurrent": max_concurrent, "waves": waves}


def main(argv):
    args = [a for a in argv if not a.startswith("--")]
    if len(args) < 2:
        print(__doc__, file=sys.stderr)
        return 2
    mx = int(argv[argv.index("--max") + 1]) if "--max" in argv else 3
    bp = json.loads(Path(args[0]).read_text("utf-8"))
    rt = json.loads(Path(args[1]).read_text("utf-8"))
    try:
        print(json.dumps(build(bp, rt, mx), indent=1, ensure_ascii=False))
    except ValueError as e:
        print(f"refused: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
