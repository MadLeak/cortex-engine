"""End-to-end check of the write path: runs `brain.py learn/credit` (Python) and `cortex learn/credit` (Rust) on two
identical temp copies of examples/*-cortex with the same arguments, then diffs the resulting trees and the
stdout/stderr/exit code of every call. Volatile parts are normalised (ids' time and random hex, usage timestamps and groups); the files
that only Python writes (_brain/generated, activity.js, the pickles and caches under _brain/state) are not compared.
Usage: python rust/tools/e2e_write.py   (needs `cargo build` first)"""
import difflib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PY = [sys.executable, str(ROOT / "template-vault" / "_brain" / "scripts" / "brain.py")]
RS = [str(ROOT / "rust" / "target" / "debug" / ("cortex.exe" if os.name == "nt" else "cortex"))]
ID = re.compile(r"(\d{8})-\d{6}-[0-9a-f]{8}")
STAMP = re.compile(r'"(?:t|g)": "[^"]*"')


def norm(t):
    return STAMP.sub(lambda m: m.group(0)[:5] + ' "X"', ID.sub(r"\1-######-########", t.replace("\r\n", "\n")))


def tree(root):
    out = {}
    for p in sorted(Path(root).rglob("*")):
        rel = p.relative_to(root).as_posix()
        if not p.is_file() or rel.startswith("_brain/generated/") or ".lock" in rel or rel.endswith(".tmp"):
            continue
        if rel.startswith("_brain/state/") and rel != "_brain/state/usage.jsonl":
            continue
        out[rel] = norm(p.read_bytes().decode("utf-8"))
    return out


def run(cmd, env=None):
    r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", env={**os.environ, **(env or {})})
    return r.returncode, norm(r.stdout).strip(), norm(r.stderr).strip()


def learn_cmds(vault, spec):
    """(python argv, rust argv) for one learn spec: a dict of flag -> value or list."""
    py, rs = PY + ["--vault", vault, "learn"], RS + ["learn", vault]
    for flag, val in spec.items():
        vals = val if isinstance(val, list) else [val]
        if flag == "--verify":
            for x in vals:
                py += [flag, x]
                rs += [flag, x]
        else:
            py += [flag] + vals
            rs += [flag] + vals
    return py, rs


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    tmp = Path(tempfile.mkdtemp(prefix="e2e-write-"))
    bad = 0
    try:
        for name in ("fern-cortex", "kitchen-cortex"):
            for side in ("py", "rs"):
                shutil.copytree(ROOT / "examples" / name, tmp / side / name)
        base = {"--title": "Hose washers harden in frost", "--summary": "Rubber hose washers crack after a frost night.",
                "--up": "Water before 9 am", "--content": "The hose washers cracked after the frost of March 3.",
                "--evidence": "Seen on the plot hose on March 4.", "--truth": "historical"}
        steps = [
            ("fern-cortex", base),
            ("fern-cortex", {**base, "--title": "Evening watering also works",
                             "--summary": "Evening is fine for ferns in July.", "--contradicts": "Water before 9 am",
                             "--type": "procedure", "--by": "tester"}),
            ("fern-cortex", {**base, "--title": "Sprinkler heads clog with lime",
                             "--summary": "Lime scale blocks the sprinkler nozzles each spring.", "--truth": "current", "--verify-intent": "behavior",
                             "--verify-keywords": ["hose", "clamp", "rust"],
                             "--verify": ["path Garden Plot/Water before 9 am.md", 'key a.b in c.json = "x"'],
                             "--system": ["Linux", "Windows"]}),
            ("fern-cortex", {**base, "--title": "Naive gardeners overwater ferns", "--up": "Compost Heap",
                             "--summary": "Naïve gardeners overwater \"ferns\"."}),
            ("fern-cortex", {**base, "--up": "Pests", "--title": "Second note into inbox"}),
            ("fern-cortex", {**base, "--title": "Spanish el jardin de la casa"}),
            ("fern-cortex", {**base, "--content": "token: abcdefgh12345678"}),
            ("fern-cortex", {**base, "--truth": "current"}),
            ("kitchen-cortex", {**base, "--up": "Green tomatoes become chutney", "--title": "Jars need a hot bath",
                                "--summary": "Chutney jars are sealed in a hot water bath."}),
        ]
        for vault, spec in steps:
            py, rs = learn_cmds(str(tmp / "py" / vault), spec)
            rs_cmd = RS + ["learn", str(tmp / "rs" / vault)] + rs[3:]
            a, b = run(py), run(rs_cmd)
            same = a == b
            bad += not same
            print(("OK  " if same else "DIFF"), spec["--title"], "->", a[0], "|", a[1][:90] or a[2][:90])
            if not same:
                print("  python:", a, "\n  rust  :", b)
        # confirm_provisional through credit: back-date the notes in both copies, then three sessions of use
        for side in ("py", "rs"):
            for p in (tmp / side / "fern-cortex").rglob("*.md"):
                t = p.read_bytes().decode("utf-8")
                if "status: provisional" in t:
                    p.write_bytes(re.sub(r"created: \d{4}-\d\d-\d\d", "created: 2026-01-01", t).encode("utf-8"))
        for s in ("s1", "s2", "s3"):
            py = PY + ["--vault", str(tmp / "py" / "fern-cortex"), "credit", "--used", "Hose washers harden in frost",
                       "Sprinkler heads clog with lime", "--session", s]
            rs = RS + ["credit", str(tmp / "rs" / "fern-cortex"), "Hose washers harden in frost", "Sprinkler heads clog with lime",
                       "--session", s]
            a, b = run(py), run(rs)
            same = a == b
            bad += not same
            print(("OK  " if same else "DIFF"), "credit", s, "->", a[1].replace("\n", " / ")[:120])
            if not same:
                print("  python:", a, "\n  rust  :", b)
        for name in ("fern-cortex", "kitchen-cortex"):
            ta, tb = tree(tmp / "py" / name), tree(tmp / "rs" / name)
            for k in sorted(set(ta) | set(tb)):
                if ta.get(k) != tb.get(k):
                    bad += 1
                    print("TREE DIFF", name, k)
                    print("".join(difflib.unified_diff((ta.get(k) or "").splitlines(1), (tb.get(k) or "").splitlines(1),
                                                       "python", "rust")))
            print(f"tree {name}: {len(ta)} files compared, identical = {ta == tb}")
        print("RESULT:", "IDENTICAL" if not bad else f"{bad} differences")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
