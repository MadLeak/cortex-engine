#!/usr/bin/env python3
"""ADAPTATION metrics over raphael.telemetry.v1 events. Unknown inputs give unknown outputs.

Usage: metrics.py <telemetry.jsonl> [--by category|mechanism|model]
"""
import importlib.util
import json
import math
import sys
from collections import defaultdict
from pathlib import Path

_spec = importlib.util.spec_from_file_location("vb", Path(__file__).resolve().parent / "validate_blueprint.py")
vb = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vb)


def pct(values, q):
    if not values:
        return None
    s = sorted(values)
    k = (len(s) - 1) * q
    lo, hi = math.floor(k), math.ceil(k)
    return s[lo] if lo == hi else round(s[lo] + (s[hi] - s[lo]) * (k - lo))


def wilson_low(passed, n, z=1.96):
    if n == 0:
        return None
    p = passed / n
    return (p + z * z / (2 * n) - z * math.sqrt(p * (1 - p) / n + z * z / (4 * n * n))) / (1 + z * z / n)


def summarize(events):
    n = len(events)
    if n == 0:
        return {"n": 0}
    verified = [e for e in events if e["final_status"] == "PASS"]
    tokens = [e["subagent_tokens"] for e in events]
    known_tokens = None if any(t is None for t in tokens) else sum(tokens)
    durations = [e["duration_ms"] for e in events if e["duration_ms"] is not None]
    corrections = [e.get("human_correction") for e in events]
    return {
        "n": n,
        "first_pass_rate": round(sum(e["first_status"] == "PASS" for e in events) / n, 3),
        "verified_pass_rate": round(len(verified) / n, 3),
        "verified_pass_wilson_low": None if not n else round(wilson_low(len(verified), n), 3),
        "escalation_rate": round(sum(e["escalations"] > 0 for e in events) / n, 3),
        "retries_per_unit": round(sum(e["retries"] for e in events) / n, 3),
        "human_correction_rate": None if any(c is None for c in corrections) else round(sum(corrections) / n, 3),
        "tokens_per_verified_unit": None if known_tokens is None or not verified else round(known_tokens / len(verified)),
        "latency_ms_p50": pct(durations, 0.5),
        "latency_ms_p95": pct(durations, 0.95),
        "latency_known": len(durations),
    }


def load(path):
    return [json.loads(line) for line in Path(path).read_text("utf-8").splitlines() if line.strip()]


def main(argv):
    if not argv:
        print(__doc__, file=sys.stderr)
        return 2
    events = load(argv[0])
    out = {"all": summarize(events)}
    if "--by" in argv:
        key = argv[argv.index("--by") + 1]
        groups = defaultdict(list)
        for e in events:
            groups[e[key]].append(e)
        out[f"by_{key}"] = {k: summarize(v) for k, v in sorted(groups.items())}
    print(json.dumps(out, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(vb.cli(main, __doc__))
