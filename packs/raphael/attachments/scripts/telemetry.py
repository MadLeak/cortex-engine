#!/usr/bin/env python3
"""ADAPTATION telemetry: append validated technical events to a buffer on this machine.

Usage:
  telemetry.py add '<event json>' [--buffer F]        append one raphael.telemetry.v1 event (ts filled if missing)
Default buffer: ~/.raphael/telemetry.jsonl. Events never carry conversation text.
"""
import datetime
import importlib.util
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("vb", HERE / "validate_blueprint.py")
vb = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vb)
SCHEMA = json.loads((HERE.parent / "schemas/telemetry-event.schema.json").read_text("utf-8"))
BUFFER = Path.home() / ".raphael/telemetry.jsonl"


def check(event):
    return [m for _, m in vb.schema_errors(event, SCHEMA)]


def add(event, buffer=BUFFER):
    event = {"ts": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"), **event}
    errors = check(event)
    if errors:
        raise ValueError("; ".join(errors))
    buffer.parent.mkdir(parents=True, exist_ok=True)
    with buffer.open("a", encoding="utf-8") as f:
        f.write(json.dumps(event, separators=(",", ":")) + "\n")
    return event


def main(argv):
    buf = Path(argv[argv.index("--buffer") + 1]) if "--buffer" in argv else BUFFER
    if len(argv) >= 2 and argv[0] == "add":
        print(json.dumps(add(json.loads(argv[1]), buf)))
        return 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(vb.cli(main, __doc__))
