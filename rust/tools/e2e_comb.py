"""End-to-end check of `recall --all` (the sibling sections): runs `brain.py recall --all` (Python) and
`cortex recall --all` (Rust) on two identical temp copies of examples/fern-cortex + examples/kitchen-cortex, with the
siblings configured in several ways (the vaults' own names, a folder that is not there, two siblings), and diffs the
stdout/stderr/exit code of every call. Only temp copies are written; examples/ never is.
Usage: python rust/tools/e2e_comb.py   (needs `cargo build` first)"""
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
SID = re.compile(r"s\d{8}-\d{6}-[0-9a-f]{4}")
PATH = re.compile(r"does not exist at [^\n]*")


def norm(t):
    return PATH.sub("does not exist at <path>", SID.sub("s########-######-####", t.replace("\r\n", "\n")))


def run(cmd):
    env = {**os.environ, "PYTHONUTF8": "1", "CORTEX_SYSTEM": "windows"}
    r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", env=env)
    return r.returncode, norm(r.stdout).strip(), norm(r.stderr).strip()


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    tmp = Path(tempfile.mkdtemp(prefix="e2e-comb-"))
    bad = 0
    configs = {
        "own names": {"Kitchen Cortex": "../kitchen-cortex"},
        "folder names": {"kitchen-cortex": "../kitchen-cortex"},
        "a folder that is not there": {"Nowhere": "../nowhere", "Kitchen Cortex": "../kitchen-cortex"},
        "no siblings": {},
    }
    queries = ["green tomatoes chutney", "cilantro parsley", "preserving jars", "slugs in bed B", "zzqqxx"]
    try:
        for label, sibs in configs.items():
            for side in ("py", "rs"):
                for name in ("fern-cortex", "kitchen-cortex"):
                    shutil.copytree(ROOT / "examples" / name, tmp / label / side / name)
                cfg = tmp / label / side / "fern-cortex" / "_brain" / "config.json"
                data = json.loads(cfg.read_text(encoding="utf-8"))
                data["siblings"] = sibs
                cfg.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8", newline="\n")
                shutil.copytree(ROOT / "template-vault" / "_brain" / "scripts",
                                tmp / label / side / "fern-cortex" / "_brain" / "scripts",
                                ignore=shutil.ignore_patterns("tests", "__pycache__", "migrations"))
            for q in queries:
                for extra in ([], ["--no-body"]):
                    py = PY + ["--vault", str(tmp / label / "py" / "fern-cortex"), "recall", q, "--all"] + extra
                    rs = RS + ["recall", str(tmp / label / "rs" / "fern-cortex"), q, "--all"] + extra
                    a, b = run(py), run(rs)
                    # the budget line carries token counts only the engine that read them states the same way
                    same = a == b
                    bad += not same
                    print(("OK  " if same else "DIFF"), f"[{label}] {q!r} {' '.join(extra)}",
                          "->", a[0], a[1].count("\n") + 1, "lines")
                    if not same:
                        print("  python:", a, "\n  rust  :", b)
        print("RESULT:", "IDENTICAL" if not bad else f"{bad} differences")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
