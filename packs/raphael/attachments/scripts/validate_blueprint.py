#!/usr/bin/env python3
"""Validate a RAPHAEL Task Blueprint (raphael.blueprint.v1) or a terse worker result.

Dependency-free: checks the JSON Schema subset the RAPHAEL schemas use, then the
semantic rules INSIGHT's quality bar requires. Prints one JSON line:
  {"ok": true|false, "errors": [{"code": ..., "msg": ...}]}
Exit code 0 when valid, 1 when invalid, 2 on usage or read errors.

Usage: validate_blueprint.py <file.json|-> [--result]
"""
import hashlib
import json
import os
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCHEMAS = HERE.parent / "schemas"
NOT_EVIDENCE = {"self-report", "worker says so", "worker claims", "trust me", "executor says"}
TYPES = {"object": dict, "array": list, "string": str, "boolean": bool, "null": type(None), "integer": int, "number": (int, float)}


def read(path):
    """JSON from a file, or from standard input for "-". A Windows shell may have saved it as UTF-16 or with a mark."""
    return json.loads(read_text(path))


def read_text(path):
    raw = sys.stdin.buffer.read() if str(path) == "-" else Path(path).read_bytes()
    return raw.decode("utf-16" if raw[:2] in (b"\xff\xfe", b"\xfe\xff") else "utf-8-sig")


def inventory_file(skill=HERE.parent):
    """Where this installed copy keeps what its runtime offers. Two agents on one machine have two copies of the skill,
    and what one of them can do says nothing about the other."""
    key = hashlib.sha256(os.path.normcase(os.path.realpath(skill)).encode("utf-8")).hexdigest()[:8]
    return Path.home() / f".raphael/runtime-inventory-{key}.json"


def split_args(argv, valued=()):
    """Positional arguments and options, in any order; the options in `valued` take the next argument."""
    args, opts, rest = [], {}, list(argv)
    while rest:
        a = rest.pop(0)
        if a in valued:
            if not rest:
                raise ValueError(f"{a} needs a value")
            opts[a] = rest.pop(0)
        elif a.startswith("--"):
            opts[a] = True
        else:
            args.append(a)
    return args, opts


def cli(main, doc):
    """Run a script's main: UTF-8 output on every system, --help, and one line instead of a traceback."""
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(encoding="utf-8")
    argv = sys.argv[1:]
    if "--help" in argv or "-h" in argv:
        print(doc)
        return 0
    try:
        return main(argv)
    except KeyError as e:
        print(f"refused: missing {e}", file=sys.stderr)
    except (OSError, ValueError, TypeError, AttributeError) as e:
        print(f"refused: {e}", file=sys.stderr)
    return 2


def overlap(a, b):
    """The paths of a and b that are the same or hold one another: src/ and src/app.py do, src/app and src/app2 do not."""
    def parts(p):
        return Path(os.path.normcase(os.path.normpath(p))).parts
    return sorted({x for x in a for y in b for p, q in [(parts(x), parts(y))] if p[:len(q)] == q or q[:len(p)] == p})


def is_type(value, name):
    if name in ("integer", "number", "string", "object", "array") and isinstance(value, bool):
        return False
    return isinstance(value, TYPES[name])


def schema_errors(value, schema, path="$"):
    errs = []
    if "const" in schema and value != schema["const"]:
        errs.append(("SCHEMA", f"{path}: must be {schema['const']!r}"))
    if "enum" in schema and value not in schema["enum"]:
        errs.append(("SCHEMA", f"{path}: must be one of {schema['enum']}"))
    t = schema.get("type")
    if t and not any(is_type(value, x) for x in (t if isinstance(t, list) else [t])):
        return errs + [("SCHEMA", f"{path}: must be {t}")]
    if value is None:
        return errs
    if isinstance(value, str):
        if len(value) < schema.get("minLength", 0):
            errs.append(("SCHEMA", f"{path}: empty"))
        if "maxLength" in schema and len(value) > schema["maxLength"]:
            errs.append(("SCHEMA", f"{path}: longer than {schema['maxLength']}"))
        if "pattern" in schema and not re.search(schema["pattern"], value):
            errs.append(("SCHEMA", f"{path}: not a valid name"))
    if isinstance(value, list):
        if len(value) < schema.get("minItems", 0):
            errs.append(("SCHEMA", f"{path}: needs at least {schema['minItems']} items"))
        if "maxItems" in schema and len(value) > schema["maxItems"]:
            errs.append(("SCHEMA", f"{path}: more than {schema['maxItems']} items"))
        for i, item in enumerate(value):
            errs += schema_errors(item, schema.get("items", {}), f"{path}[{i}]")
    if isinstance(value, dict):
        props = schema.get("properties", {})
        for key in schema.get("required", []):
            if key not in value:
                errs.append(("SCHEMA", f"{path}: missing {key}"))
        if schema.get("additionalProperties") is False:
            for key in value:
                if key not in props:
                    errs.append(("SCHEMA", f"{path}: unknown field {key}"))
        for key, sub in props.items():
            if key in value:
                errs += schema_errors(value[key], sub, f"{path}.{key}")
    return errs


def find_cycle(deps):
    state = {}

    def visit(n, trail):
        if state.get(n) == 1:
            return trail[trail.index(n):] + [n]
        if state.get(n) == 2:
            return None
        state[n] = 1
        for d in deps.get(n, []):
            if d in deps:
                found = visit(d, trail + [n])
                if found:
                    return found
        state[n] = 2
        return None

    for n in deps:
        found = visit(n, [])
        if found:
            return found
    return None


def reachable(deps, start):
    seen, stack = set(), list(deps.get(start, []))
    while stack:
        n = stack.pop()
        if n not in seen:
            seen.add(n)
            stack += deps.get(n, [])
    return seen


def semantic_errors(bp):
    errs = []
    units = bp["units"]
    ids = [u["id"] for u in units]
    by_id = {u["id"]: u for u in units}
    if len(ids) != len(set(ids)):
        errs.append(("DUPLICATE_ID", "unit ids repeat"))
    ac_ids = [a["id"] for u in units for a in u["acceptance"]]
    if len(ac_ids) != len(set(ac_ids)):
        errs.append(("DUPLICATE_ID", "acceptance ids repeat"))
    objectives = [u["objective"].strip().lower() for u in units]
    if len(objectives) != len(set(objectives)):
        errs.append(("REDUNDANT_UNIT", "two units share the same objective"))

    deps = {u["id"]: u["depends_on"] for u in units}
    for uid, ds in deps.items():
        for d in ds:
            if d not in by_id:
                errs.append(("UNKNOWN_DEPENDENCY", f"{uid} depends on unknown {d}"))
            if d == uid:
                errs.append(("CYCLE", f"{uid} depends on itself"))
    cycle = find_cycle(deps)
    if cycle:
        errs.append(("CYCLE", " -> ".join(cycle)))

    for u in units:
        for a in u["acceptance"]:
            if a["evidence"].strip().lower() in NOT_EVIDENCE:
                errs.append(("WEAK_EVIDENCE", f"{u['id']}/{a['id']}: the executor's word is not evidence"))

    for amb in bp["ambiguities"]:
        if amb["material"] and amb["resolution"] == "none":
            errs.append(("UNRESOLVED_AMBIGUITY", f"{amb['id']}: material ambiguity left unresolved"))
        if amb["material"] and amb["resolution"] == "assume" and not any(a["safe"] for a in bp["assumptions"]):
            errs.append(("UNSAFE_ASSUMPTION", f"{amb['id']}: assumed without a safe assumption recorded"))

    grouped = set()
    for g in bp["parallel_groups"]:
        for uid in g:
            if uid not in by_id:
                errs.append(("UNKNOWN_DEPENDENCY", f"parallel group names unknown {uid}"))
            if uid in grouped:
                errs.append(("PARALLEL_CONFLICT", f"{uid} is in two parallel groups"))
            grouped.add(uid)
        members = [x for x in g if x in by_id]
        for i, a in enumerate(members):
            for b in members[i + 1:]:
                if b in reachable(deps, a) or a in reachable(deps, b):
                    errs.append(("PARALLEL_CONFLICT", f"{a} and {b} depend on each other"))
                shared = overlap(by_id[a]["writes"], by_id[b]["writes"])
                if shared:
                    errs.append(("PARALLEL_CONFLICT", f"{a} and {b} both write {shared}"))

    if bp["route_hint"] == "direct" and len(units) > 1:
        errs.append(("ROUTE_MISMATCH", "direct route with more than one unit"))
    return errs


def validate(data, result=False):
    schema = json.loads((SCHEMAS / ("worker-result.schema.json" if result else "task-blueprint.schema.json")).read_text("utf-8"))
    errs = schema_errors(data, schema)
    if not errs and not result:
        errs = semantic_errors(data)
    return [{"code": c, "msg": m} for c, m in errs]


def main(argv):
    args = [a for a in argv if not a.startswith("--")]
    if len(args) != 1:
        print(__doc__, file=sys.stderr)
        return 2
    try:
        data = read(args[0])
    except (OSError, ValueError) as e:
        print(json.dumps({"ok": False, "errors": [{"code": "READ", "msg": str(e)}]}))
        return 2
    if isinstance(data, dict):
        data.pop("_expect", None)
    errors = validate(data, result="--result" in argv)
    print(json.dumps({"ok": not errors, "errors": errors}))
    return 0 if not errors else 1


if __name__ == "__main__":
    sys.exit(cli(main, __doc__))
