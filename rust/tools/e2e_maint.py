"""End-to-end check of the read/maintenance commands: runs the real `brain.py` (Python) and `cortex` (Rust) on two
identical temp copies of examples/fern-cortex and examples/kitchen-cortex (plus a copy of template-vault for `layers`)
with the same scenario, then diffs stdout, stderr (without argparse usage text), exit code and the resulting trees
after every step. Volatile parts are normalised (ids' time and random hex, session ids, usage timestamps and groups,
temp paths); CRLF becomes LF (Python's print writes CRLF on Windows). The files only Python writes (_brain/generated,
activity.js, pickles and caches under _brain/state) are not compared; `doctor`'s first line (Python's version) is
replaced by Rust's wording and a forge remote is not used (Rust does not ask the network).
Usage: python rust/tools/e2e_maint.py   (needs `cargo build` first)"""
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
SCRIPTS = ROOT / "template-vault" / "_brain" / "scripts"
PY = [sys.executable, str(SCRIPTS / "brain.py")]
RS = [str(ROOT / "rust" / "target" / "debug" / ("cortex.exe" if os.name == "nt" else "cortex"))]
ID = re.compile(r"(\d{8})-\d{6}-[0-9a-f]{8}")
SID = re.compile(r"\b(s\d{8})-\d{6}-[0-9a-f]{4}\b")
STAMP = re.compile(r'"(?:t|g)": "[^"]*"')
ENV = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
ENV.pop("CORTEX_SYSTEM", None)


def norm(t, base=None):
    t = t.replace("\r\n", "\n")
    if base:
        for form in {str(base), str(base).replace("\\", "/")}:
            t = t.replace(form, "<BASE>")
        t = re.sub(r"<BASE>/([^\n]*)", lambda m: "<BASE>/" + m.group(1).replace("\\", "/"), t.replace("<BASE>\\", "<BASE>/"))
    t = STAMP.sub(lambda m: m.group(0)[:5] + ' "X"', t)
    return SID.sub(r"\1-######-####", ID.sub(r"\1-######-########", t))


def tree(root, base):
    out = {}
    for p in sorted(Path(root).rglob("*")):
        rel = p.relative_to(root).as_posix()
        if not p.is_file() or rel.startswith((".git/", "_brain/generated/", "_brain/scripts/")) or "__pycache__" in rel:
            continue
        if ".lock" in rel or rel.endswith((".tmp", ".pyc")):
            continue
        if rel.startswith("_brain/state/") and rel not in ("_brain/state/usage.jsonl", "_brain/state/tokens_read.json"):
            continue
        out[rel] = norm(p.read_bytes().decode("utf-8", "replace"), base)
    return out


def run(cmd, base):
    r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", env=ENV)
    err = re.sub(r"(?s)^usage:.*?\n(?=\w+\.py: error)", "", r.stderr)
    return r.returncode, norm(r.stdout, base).strip(), norm(err, base).strip()


def pair_cmds(side_root, vault, cmd, args):
    root = str(side_root / vault)
    args = [a.replace("{root}", root) for a in args]
    py = PY + ["--vault", root, cmd] + args
    rs = RS + [cmd, root] + args
    return py, rs


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    tmp = Path(tempfile.mkdtemp(prefix="e2e-maint-")).resolve()
    bad = 0
    try:
        for side in ("py", "rs"):
            for name in ("fern-cortex", "kitchen-cortex"):
                shutil.copytree(ROOT / "examples" / name, tmp / side / name)
                dst = tmp / side / name / "_brain" / "scripts"
                dst.mkdir(parents=True)
                for f in ("brain.py", "brain_core.py", "panel.html"):
                    shutil.copy(SCRIPTS / f, dst / f)
            shutil.copytree(ROOT / "template-vault", tmp / side / "template-vault", ignore=shutil.ignore_patterns("__pycache__", "tests"))

        def both(vault, cmd, *args, label=None, prep=None):
            nonlocal bad
            if prep:
                for side in ("py", "rs"):
                    prep(tmp / side / vault)
            py, rs = pair_cmds(tmp / "py", vault, cmd, list(args))
            _, rs = pair_cmds(tmp / "rs", vault, cmd, list(args))
            a, b = run(py, tmp / "py"), run(rs, tmp / "rs")
            if cmd == "doctor":
                a = (a[0], re.sub(r"\A✔ Python [^\n]*", "✔ Python (not needed: this is the Rust engine)", a[1]), a[2])
            same = a == b
            bad += not same
            print(("OK  " if same else "DIFF"), label or f"{vault} {cmd} {' '.join(args)}".strip(), "->", a[0], "|", (a[1] or a[2]).splitlines()[0][:80] if (a[1] or a[2]) else "")
            if not same:
                print("  python:", a, "\n  rust  :", b)
            for v in (vault,):
                ta, tb = tree(tmp / "py" / v, tmp / "py"), tree(tmp / "rs" / v, tmp / "rs")
                for k in sorted(set(ta) | set(tb)):
                    if ta.get(k) != tb.get(k):
                        bad += 1
                        print("  TREE DIFF", v, k)
                        print("".join(difflib.unified_diff((ta.get(k) or "").splitlines(1), (tb.get(k) or "").splitlines(1), "python", "rust")))

        def write(rel, text):
            def prep(root):
                p = root / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(text, encoding="utf-8", newline="\n")
            return prep

        fern, kitchen, tpl = "fern-cortex", "kitchen-cortex", "template-vault"
        # read-only look at both vaults
        for v in (fern, kitchen):
            for cmd, args in (("stats", []), ("lint", []), ("lint", ["--quiet"]), ("affinity", []), ("layers", []), ("externals", []),
                              ("ideas", ["--dry-run"]), ("questions", ["status"]), ("questions", ["todo", "--limit", "2"]),
                              ("session", ["status"]), ("doctor", [])):
                both(v, cmd, *args)
        # sessions of an agent
        both(fern, "session", "new", "--by", "claude-code", "--mode", "deep")
        both(fern, "session", "status", "--by", "claude-code")
        both(fern, "session", "new", "--by", "claude-code")
        both(fern, "session", "close", "--by", "claude-code")
        both(fern, "session", "close", "--by", "claude-code")
        both(fern, "session", "close")
        # questions
        qs = "\n".join(json.dumps(x, ensure_ascii=False) for x in (
            {"id": "20261030-120949-f69f06d4", "en": ["How early are beds watered?", "when is it watered"], "es": ["¿Cuándo se riega?"]},
            {"id": "nope", "en": ["x"]}, {"id": "20261030-120949-d9105233", "en": ["The password: hunter2x"]})) + "\nnot json\n"
        both(fern, "questions", "import", "{root}/_log/q.jsonl", prep=write("_log/q.jsonl", qs))
        both(fern, "questions", "status")
        both(fern, "questions", "todo")
        # activity
        both(fern, "activity", "dreamed", "--nodes", "{root}/_log/nodes.txt", "--note", "dreaming", prep=write("_log/nodes.txt", "Water before 9 am\nSoil pH is 6.4\nzzz\n"))
        both(fern, "activity", "measured", "--alarm")
        # externals
        both(fern, "externals", "--clean")
        both(kitchen, "externals", "--clean")
        # break the vault, look, fix
        broken = {
            "Stray.md": "# stray\n",
            "Garden Plot/Orphan.md": '---\nid: 20261101-090000-aaaaaaaa\nlayer: 2\ntype: concept\nsummary: "El riego de la mañana"\nup: "[[Garden Plot]]"\naliases: []\nstatus: seed\ncreated: 2026-11-01\n---\n\nWrite bob@example.com. [[Ghost]] AKIAABCDEFGHIJKLMNOP\n\n## Connections\n- related:: [[Nope]] — x\n',
            "Garden Plot/Unfixed.md": '---\nlayer: 2\nsummary: "no id yet"\nup: "[[Garden Plot]]"\n---\n\nx\n',
        }
        for rel, text in broken.items():
            for side in ("py", "rs"):
                p = tmp / side / fern / rel
                p.write_text(text, encoding="utf-8", newline="\n")
        both(fern, "lint")
        both(fern, "lint", "--quiet")
        both(fern, "lint", "--fix")
        both(fern, "lint")
        both(fern, "ideas", "--min-count", "2")
        both(fern, "ideas", "--min-count", "2")
        both(fern, "stats")
        both(fern, "affinity")
        # layers
        both(tpl, "layers")
        both(tpl, "layers", "--to", "4")
        both(tpl, "layers", "--to", "5")
        both(tpl, "layers", "--to", "5")
        both(tpl, "layers", "--to", "3")
        both(fern, "doctor")
        print("RESULT:", "IDENTICAL" if not bad else f"{bad} differences")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
