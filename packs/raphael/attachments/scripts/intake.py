#!/usr/bin/env python3
"""PARALLEL's intake: check a worker's raw reply and record it (raphael.exec.v1).

A reply that is not exactly one terse result object becomes INCONCLUSIVE; it is never done. One code fence around
the object is taken off, since it changes nothing the worker said.
Usage: intake.py <unit_id> <reply.txt|-> [--tokens N] [--ms N] [--save DIR]
Prints the record; with --save writes DIR/<unit_id>.json verbatim.
"""
import importlib.util
import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("vb", HERE / "validate_blueprint.py")
vb = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vb)


def take(unit_id, raw, tokens=None, ms=None):
    usage = {"subagent_tokens": tokens, "duration_ms": ms, "source": "runtime notice" if tokens is not None else "unknown"}
    rec = {"protocol": "raphael.exec.v1", "unit_id": unit_id, "accepted_format": False, "usage": usage}
    try:
        fenced = re.fullmatch(r"```(?:json)?\s*\n(.*?)\n?```", raw.strip(), re.S)
        data = json.loads(fenced.group(1) if fenced else raw)
    except ValueError:
        return {**rec, "s": "INCONCLUSIVE", "r": "worker reply is not one JSON object", "refs": []}
    errors = vb.validate(data, result=True) if isinstance(data, dict) else [{"msg": "not an object"}]
    if errors:
        return {**rec, "s": "INCONCLUSIVE", "r": "worker reply breaks the result contract: " + "; ".join(e["msg"] for e in errors)[:500], "refs": []}
    return {**rec, "accepted_format": True, "s": data["s"], "r": data["r"], "refs": data.get("refs", [])}


def main(argv):
    args, opts = vb.split_args(argv, ("--tokens", "--ms", "--save"))
    if len(args) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    rec = take(args[0], vb.read_text(args[1]), *(int(opts[k]) if k in opts else None for k in ("--tokens", "--ms")))
    out = json.dumps(rec, ensure_ascii=False)
    if "--save" in opts:
        folder = Path(opts["--save"])
        folder.mkdir(parents=True, exist_ok=True)
        (folder / f"{args[0]}.json").write_text(out + "\n", "utf-8")
    print(out)
    return 0 if rec["accepted_format"] else 1


if __name__ == "__main__":
    sys.exit(vb.cli(main, __doc__))
