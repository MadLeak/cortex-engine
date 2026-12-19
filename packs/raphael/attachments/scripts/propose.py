#!/usr/bin/env python3
"""ADAPTATION proposal: compare a candidate policy's telemetry with the baseline for one category.

Tolerance and minimum sample are given up front and written into the proposal (pre-registration).
Usage: propose.py <baseline.jsonl> <candidate.jsonl> --category C --tolerance T --min-n N --hypothesis "..." [--candidate-version V]
Prints a raphael.evolution.v1 record. It never changes the policy.
"""
import datetime
import importlib.util
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("mt", HERE / "metrics.py")
mt = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(mt)


def decide(base, cand, tolerance, min_n):
    if base["n"] < min_n or cand["n"] < min_n:
        return "insufficient_evidence", f"need n >= {min_n} per arm; have baseline {base['n']}, candidate {cand['n']}"
    non_inferior = cand["verified_pass_wilson_low"] >= base["verified_pass_rate"] - tolerance
    if not non_inferior:
        return "reject", "candidate quality is below the baseline beyond the tolerance"
    bt, ct = base["tokens_per_verified_unit"], cand["tokens_per_verified_unit"]
    if bt is None or ct is None:
        return "insufficient_evidence", "token usage unknown in one arm; savings cannot be shown"
    if ct >= bt:
        return "reject", "quality holds but the candidate is not cheaper per verified unit"
    return "promote_candidate", f"non-inferior quality and {round(100 * (1 - ct / bt), 1)}% fewer tokens per verified unit"


def propose(baseline, candidate, category, tolerance, min_n, hypothesis, candidate_version=None):
    b = mt.summarize([e for e in baseline if e["category"] == category])
    c = mt.summarize([e for e in candidate if e["category"] == category])
    decision, why = decide(b, c, tolerance, min_n)
    return {"protocol": "raphael.evolution.v1", "created": datetime.date.today().isoformat(), "category": category,
            "hypothesis": hypothesis, "preregistered": {"tolerance": tolerance, "min_n": min_n, "primary": "tokens_per_verified_unit",
                                                        "quality": "verified_pass_rate non-inferiority (Wilson 95% low)"},
            "baseline": b, "candidate": c, "candidate_version": candidate_version, "decision": decision, "reason": why,
            "applied": False, "rollback": "policy.py rollback <previous version> --approved-by <name>"}


def main(argv):
    args = [a for a in argv if not a.startswith("--")]

    def opt(name, cast=str, default=None):
        return cast(argv[argv.index(name) + 1]) if name in argv else default

    if len(args) < 2 or "--category" not in argv or "--tolerance" not in argv or "--min-n" not in argv:
        print(__doc__, file=sys.stderr)
        return 2
    rec = propose(mt.load(args[0]), mt.load(args[1]), opt("--category"), opt("--tolerance", float), opt("--min-n", int),
                  opt("--hypothesis", str, "unstated"), opt("--candidate-version"))
    print(json.dumps(rec, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(mt.vb.cli(main, __doc__))
