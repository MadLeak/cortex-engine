"""End-to-end check of the graph-writing commands: runs a multi-step scenario with `brain.py` (Python) and `cortex`
(Rust) on two identical temp copies of examples/fern-cortex and examples/kitchen-cortex (side by side, so the sibling
vaults resolve and `rename` rewrites the obsidian:// links of the other vault), then diffs the stdout, stderr and exit
code of every call and, at the end, the two trees. Volatile parts are normalised (ids' time and random hex, usage
timestamps); the files that only Python writes (_brain/generated, the pickles, caches and activity.js under
_brain/state) are not compared.
Usage: python rust/tools/e2e_curate.py   (needs `cargo build` first)"""
import difflib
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
F, K = "fern-cortex", "kitchen-cortex"


def norm(t):
    return STAMP.sub(lambda m: m.group(0)[:5] + ' "X"', ID.sub(r"\1-######-########", t.replace("\r\n", "\n")))


def tree(root):
    out = {}
    for p in sorted(Path(root).rglob("*")):
        rel = p.relative_to(root).as_posix()
        if not p.is_file() or "/_brain/generated/" in "/" + rel or ".lock" in rel or rel.endswith(".tmp"):
            continue
        if "/_brain/state/" in "/" + rel and not rel.endswith("/_brain/state/usage.jsonl"):
            continue
        out[rel] = norm(p.read_bytes().decode("utf-8"))
    return out


def run(cmd):
    r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8")
    return r.returncode, norm(r.stdout).strip(), norm(r.stderr).strip()


def cmds(base, vault, args):
    """(python argv, rust argv) for `brain.py --vault V <cmd> <args>` / `cortex <cmd> V <args>`."""
    py = PY + ["--vault", str(base / "py" / vault)] + args
    rs = RS + [args[0], str(base / "rs" / vault)] + args[1:]
    return py, rs


L3 = "Copper tape kept slugs off bed B"
STEPS = [
    (F, ["new", "--layer", "1", "--title", "Roses", "--summary", "The rose bed and what ails it."]),
    (F, ["new", "--layer", "2", "--title", "Aphids on roses", "--summary", "Aphids come in June.", "--up", "Roses",
         "--aliases", "Greenfly", "Plant lice", "--source", "Sam 2026-11-01"]),
    (F, ["new", "--layer", "3", "--type", "procedure", "--title", "Soap spray works", "--summary", "Soapy water clears them.",
         "--up", "Greenfly", "--verify-intent", "behavior", "--verify-keywords", "soap", "aphid",
         "--verify", "path Garden Plot/Soil pH is 6.4.md", "--verify", "grep soap in notes.txt", "--system", "Linux", "Windows"]),
    (F, ["new", "--layer", "3", "--title", "Soap spray works", "--summary", "Duplicate title.", "--up", "Greenfly"]),
    (F, ["new", "--layer", "2", "--title", "Lost", "--summary", "No parent."]),
    (F, ["new", "--layer", "4", "--title", "Deep", "--summary", "Too deep.", "--up", "Soap spray works"]),
    (F, ["new", "--layer", "3", "--title", "Bad contract", "--summary", "x", "--up", "Greenfly", "--verify", "no form"]),
    (F, ["link", "Aphids on roses", "Pests", "--type", "related", "--reason", "Both are plot pests."]),
    (F, ["link", "Soap spray works", "Slugs are the main pest", "--type", "example_of", "--reason", "  Soap also stops slugs.  "]),
    (F, ["link", "Aphids on roses", "Pests", "--type", "causes", "--reason", "again"]),
    (F, ["link", "Aphids on roses", "aphids on roses", "--type", "related", "--reason", "self"]),
    (F, ["link", "Aphids on roses", "Pestz", "--type", "related", "--reason", "x"]),
    (F, ["link", "Aphids on roses", "Pests", "--type", "related", "--reason", "   "]),
    (F, ["unlink", "Aphids on roses", "pests"]),
    (F, ["unlink", "Aphids on roses", "Pests"]),
    (F, ["status", "Soap spray works", "consolidated"]),
    (F, ["status", "Soap spray works", "obsolete"]),
    (F, ["status", "Nothing here", "seed"]),
    (F, ["edit", L3, "--section", "Content", "--text", "A fresh first line.\nAnd a second."]),
    (F, ["edit", L3, "--section", "Evidence", "--append", "Confirmed in July."]),
    (F, ["edit", L3, "--section", "Notes", "--append", "A new section."]),
    (F, ["edit", L3, "--summary", "Copper tape stopped slug damage on bed B."]),
    (F, ["edit", L3, "--summary", "Copper tape stopped slug damage on bed B."]),
    (F, ["edit", "Slugs are the main pest", "--section", "Details", "--text", "x"]),
    (F, ["edit", L3, "--section", "Content", "--text", "See [[Pests]]"]),
    (F, ["edit", L3, "--section", "Content", "--text", "El riego de la mañana"]),
    (F, ["edit", L3, "--section", "Content", "--text", "password: hunter2x"]),
    (F, ["edit", L3, "--section", "Content", "--text", "a", "--append", "b"]),
    (F, ["edit", L3]),
    (F, ["edit", L3, "--section", "Content", "--text", " ".join(["word"] * 400)]),
    (F, ["move", "Aphids on roses", "--up", "Pests"]),
    (F, ["move", L3, "--up", "Water before 9 am"]),
    (F, ["move", "Pests", "--up", "Garden Plot"]),
    (F, ["move", "Garden Plot", "--up", "Pests"]),
    (F, ["move", "Soil pH is 6.4", "--up", "MAP"]),
    (F, ["move", "Pests", "--up", "MAP"]),
    (F, ["promote", L3]),
    (F, ["promote", "Aphids on roses"]),
    (F, ["promote", "Pests"]),
    (F, ["demote", "Aphids on roses", "--up", "Soil pH is 6.4"]),
    (F, ["demote", "Ask Sam before buying supplies", "--up", "Soil pH is 6.4", "--type", "decision"]),
    (F, ["demote", "Soil pH is 6.4", "--up", "Water before 9 am"]),
    (F, ["rename", "Soap spray works", "Soapy water works"]),
    (F, ["rename", "Soapy water works", "Pests"]),
    (F, ["rename", "Surplus harvest goes to the kitchen", "Gluts go to the kitchen"]),
    (F, ["rename", "Garden Plot", "The plot"]),
    (F, ["rename", "Pests", "Überschuss & Café (100%)"]),
    (K, ["rename", "Green tomatoes become chutney", "Chutney from green tomatoes"]),
    (K, ["new", "--layer", "3", "--title", "Jars need a hot bath", "--summary", "Seal jars in hot water.",
         "--up", "Chutney from green tomatoes"]),
    (K, ["link", "Jars need a hot bath", "The household avoids cilantro", "--type", "related", "--reason", "Taste rules."]),
    (K, ["status", "Preserving", "consolidated"]),
    (K, ["promote", "Chutney from green tomatoes"]),
    (K, ["edit", "Jars need a hot bath", "--section", "Content", "--append", "Use new lids."]),
    (K, ["rename", "Jars need a hot bath", "Jars are sealed in a hot bath"]),
]


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    tmp = Path(tempfile.mkdtemp(prefix="e2e-curate-"))
    bad = 0
    try:
        for side in ("py", "rs"):
            for name in (F, K):
                shutil.copytree(ROOT / "examples" / name, tmp / side / name)
        for vault, args in STEPS:
            py, rs = cmds(tmp, vault, args)
            a, b = run(py), run(rs)
            a = (a[0], a[1].replace(str(tmp / "py"), "<T>"), a[2].replace(str(tmp / "py"), "<T>"))
            b = (b[0], b[1].replace(str(tmp / "rs"), "<T>"), b[2].replace(str(tmp / "rs"), "<T>"))
            same = a == b
            bad += not same
            print(("OK  " if same else "DIFF"), vault.split("-")[0], args[0], "|", a[0], "|", (a[1] or a[2])[:100].replace("\n", " / "))
            if not same:
                print("  python:", a, "\n  rust  :", b)
        for name in (F, K):
            ta, tb = tree(tmp / "py" / name), tree(tmp / "rs" / name)
            for k in sorted(set(ta) | set(tb)):
                if ta.get(k) != tb.get(k):
                    bad += 1
                    print("TREE DIFF", name, k)
                    print("".join(difflib.unified_diff((ta.get(k) or "").splitlines(1), (tb.get(k) or "").splitlines(1),
                                                       "python", "rust")))
            print(f"tree {name}: {len(ta)} files compared, identical = {ta == tb}")
        dirs = {s: sorted(p.relative_to(tmp / s).as_posix() for p in (tmp / s).rglob("*") if p.is_dir()
                          and "/_brain" not in "/" + p.relative_to(tmp / s).as_posix()) for s in ("py", "rs")}
        if dirs["py"] != dirs["rs"]:
            bad += 1
            print("FOLDER DIFF", set(dirs["py"]) ^ set(dirs["rs"]))
        print("RESULT:", "IDENTICAL" if not bad else f"{bad} differences")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
