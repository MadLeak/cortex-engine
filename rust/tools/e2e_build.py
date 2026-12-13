"""End-to-end check of build, hot memory, the activity feed and consolidation: runs the real `brain.py` (Python) and
`cortex` (Rust) on two identical temp copies of examples/fern-cortex and examples/kitchen-cortex with the same scenario
(recall, read, credit, learn, build, precommit, prepush on a non-forge URL, consolidate, external add, import-memory,
migrate), then diffs stdout, stderr (without argparse usage text), exit code and the whole trees after every step,
generated files (_brain/generated, Panel.*, MAP.md, hot.md) and activity.js included. Volatile parts are normalised
(ids, session ids, timestamps, git hashes, temp paths); CRLF becomes LF. Only the pickles, caches and Rust snapshot files
under _brain/state are not compared (each engine keeps its own).
Usage: python rust/tools/e2e_build.py   (needs `cargo build` first)"""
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
HM = re.compile(r"(\d{4}-\d\d-\d\d) \d{4}(?=[ .])")   # the minute in an _inbox capture name
TS = re.compile(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d")
HASH = re.compile(r"(`)[0-9a-f]{7}(`)|(\"hash\":\")[0-9a-f]{7}(\")")
ENV = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
ENV.pop("CORTEX_SYSTEM", None)


KEEP = ("_brain/state/usage.jsonl", "_brain/state/tokens_read.json", "_brain/state/hot.jsonl", "_brain/state/history.csv", "_brain/state/activity.js")


def norm(t, base=None, keep_crlf=False):
    if not keep_crlf:
        t = t.replace("\r\n", "\n")
    if base:
        for form in {str(base), str(base).replace("\\", "/")}:
            t = t.replace(form, "<BASE>")
        t = re.sub(r"<BASE>/([^\n]*)", lambda m: "<BASE>/" + m.group(1).replace("\\", "/"), t.replace("<BASE>\\", "<BASE>/"))
    t = STAMP.sub(lambda m: m.group(0)[:5] + ' "X"', t)
    t = HASH.sub(lambda m: (m.group(1) or m.group(3)) + "#######" + (m.group(2) or m.group(4)), t)
    t = TS.sub("<TS>", t)
    t = HM.sub(r"\1 ####", t)
    return SID.sub(r"\1-######-####", ID.sub(r"\1-######-########", t))


def tree(root, base):
    out = {}
    for p in sorted(Path(root).rglob("*")):
        rel = p.relative_to(root).as_posix()
        if not p.is_file() or rel.startswith((".git/", "_brain/scripts/")) or "__pycache__" in rel:
            continue
        if ".lock" in rel or rel.endswith((".tmp", ".pyc")):
            continue
        if rel.startswith("_brain/state/") and rel not in KEEP:
            continue
        out[HM.sub(r"\1 ####", rel)] = norm(p.read_bytes().decode("utf-8", "replace"), base, keep_crlf=rel.startswith("_inbox/"))   # _inbox: the platform newline, byte for byte
    return out


def run(cmd, base):
    r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", env=ENV)
    err = re.sub(r"(?s)^usage:.*?\n(?=\w+\.py: error)", "", r.stderr)
    return r.returncode, norm(r.stdout, base).strip(), norm(err, base).strip()


def pair_cmds(side_root, vault, cmd, args):
    root = str(side_root / vault)
    args = [a.replace("{root}", root) for a in args]
    py = PY + ["--vault", root, cmd] + args
    rs = RS + [cmd, root] + [a for a in args if not (cmd == "credit" and a == "--used")]
    return py, rs


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    tmp = Path(tempfile.mkdtemp(prefix="e2e-build-")).resolve()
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

        def mem(vault):
            def prep(root):
                for f, text in (("feedback_tests.md", "---\nname: Tests first\ndescription: write the test before the fix\ntype: feedback\n---\n\nWrite the test first.\n"),
                                ("project_fern.md", "---\nname: Fern app\ndescription: the fern tracking app\ntype: project\n---\n\nTracks ferns.\n")):
                    p = root.parent / "mem" / "-Users-me-Dev-garden" / "memory" / f
                    p.parent.mkdir(parents=True, exist_ok=True)
                    p.write_text(text, encoding="utf-8", newline="\n")
            return prep

        for v, q, used in ((fern, "when to water", ("Water before 9 am", "Soil pH is 6.4")),
                           (kitchen, "green tomatoes", ("Green tomatoes become chutney",))):
            both(v, "build")
            both(v, "session", "new", "--by", "claude-code")
            both(v, "recall", q, "--by", "claude-code")
            for t in used:
                both(v, "read", t, "--by", "claude-code")
            both(v, "read", used[0], "--by", "claude-code")
            both(v, "read", used[0], "--full", "--by", "claude-code")
            both(v, "read", used[0].lower() + "x", "--by", "claude-code")
            both(v, "read", "Nothing like this at all", "--by", "claude-code")
            both(v, "credit", "--used", *used, "--by", "claude-code")
            both(v, "build", "--quiet")
            both(v, "precommit")
            both(v, "consolidate")
        both(fern, "learn", "--up", "Water before 9 am", "--title", "Hose washers harden in frost", "--summary", "Rubber hose washers crack after a frost night.",
             "--content", "The hose washers cracked after the frost of March 3.", "--evidence", "Seen on the plot hose on March 4.", "--truth", "historical")
        both(fern, "credit", "--used", "Hose washers harden in frost", "Slugs are the main pest", "--by", "claude-code")
        both(fern, "build")
        both(fern, "consolidate")
        both(fern, "consolidate", "--apply")
        both(fern, "build")
        both(fern, "external", "add", "Soil pH is 6.4", "--in", "Kitchen Cortex", "--note", "Green tomatoes become chutney")
        both(fern, "external", "add", "Soil pH is 6.4", "--in", "Kitchen Cortex", "--note", "Green tomatoes become chutney")
        both(fern, "build")
        both(fern, "import-memory", "{root}/../mem/-Users-me-Dev-garden/memory", "--label", "garden", prep=mem(fern))
        both(fern, "import-memory", "{root}/../mem/-Users-me-Dev-garden/memory", "--label", "garden")
        both(fern, "import-memory", "{root}/../nowhere")
        both(fern, "build")
        both(fern, "migrate", "--dry-run")
        both(fern, "migrate")
        both(fern, "migrate")
        both(tpl, "migrate", "--dry-run")
        both(fern, "prepush", "origin", "https://example.com/me/repo.git")
        both(fern, "prepush", "origin", "ssh://host/me/repo.git")
        both(kitchen, "build")
        both(fern, "learn", "--up", "No such concept", "--title", "Loose washer idea", "--summary", "Washers harden.", "--content", "Line one.\nLine two.", "--evidence", "Seen once.", "--truth", "historical")
        both(fern, "read", "Stray idea", "--by", "claude-code", prep=write("_inbox/Stray idea.md", "A loose thought about hose washers.\n\nMore text.\n"))
        both(fern, "read", "Stray idea", "--cold", "", "--by", "claude-code")
        both(fern, "read", "Stray idea", "--cold", "checking an old capture", "--by", "claude-code")
        both(fern, "read", "Stray idea", "--cold", "again", "--by", "claude-code")
        both(fern, "read", "Old frost note", "--cold", "history", "--by", "claude-code", prep=write("_archive/Old frost note.md", "---\nsummary: an archived frost note\nup: \"[[Garden Plot]]\"\n---\n\nFrost came early in 2019.\n"))
        both(fern, "read", "MAP", "--cold", "x", "--by", "claude-code")
        both(fern, "read", "Water before 9 am", "--session", "s00000000-000000-0000")
        both(kitchen, "read", "Green tomatoes become chutney", "--by", "other-agent")
        print("RESULT:", "IDENTICAL" if not bad else f"{bad} differences")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
