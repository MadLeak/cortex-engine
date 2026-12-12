"""Golden fixture for the hub's what's-new posts (rust/crates/cortex-hub, whatsnew.rs). Builds a folder of post files
(a few real ones from whats-new/ plus hand-made good and bad ones), runs scripts/hub_whatsnew.py (the PYTHON code) over it
with a fixed clock and counting ids, and stores the files, parse/problems/load/publish results and the forum.json that
publish left on disk. The Rust test (rust/crates/cortex-hub/tests/whatsnew.rs) replays the same folder.

Usage: python rust/tools/gen_golden_whatsnew.py
"""
import json
import shutil
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import hub_forum  # noqa: E402
import hub_whatsnew  # noqa: E402

OUT = ROOT / "rust" / "fixtures" / "golden" / "whatsnew.json"
T0 = 1700000000.0

SECTIONS = "## What changed\n\nA thing.\n\n## What you can do now\n\nDo it.\n\n## Limits and rules\n\n- none\n\n## Requires\n\nCortex engine 1.0.0 or newer.\n"


def post(version, kind="feature", title="a title", date="2026-01-02", body=SECTIONS, extra=""):
    return f"---\nversion: {version}\ndate: {date}\nkind: {kind}\ntitle: {title}\n{extra}---\n\n{body}"


def files():
    f = {}
    real = sorted((ROOT / "whats-new").glob("*.md"))
    for p in real[:3] + real[-2:]:
        f[p.name] = p.read_text(encoding="utf-8")
    f["2.9.0-older-than-two-ten.md"] = post("2.9.0", "fix", "nine")
    f["2.10.0-ten.md"] = post("2.10.0", "change", "ten: a colon, here")
    f["9.0.0-from-the-future.md"] = post("9.0.0", "feature", "future")
    f["3.0.0-crlf.md"] = post("3.0.0", "feature", "crlf").replace("\n", "\r\n")
    f["3.0.1-unicode.md"] = post("3.0.1", "fix", "ñandú 日本語", body=SECTIONS.replace("A thing.", "ñandú 日本語 ✓"))
    f["3.0.2-extra-fields.md"] = post("3.0.2", "fix", "extras", extra="author: someone\nnote with no colon\n: no key\n")
    f["3.0.3-too-long.md"] = post("3.0.3", "fix", "too long", body=SECTIONS.replace("A thing.", "word " * 1000))
    f["3.0.4-secret.md"] = post("3.0.4", "fix", "secret",
                                body=SECTIONS.replace("A thing.", "password: hunter2hunter2hunter2"))
    f["3.0.5-trailing-space-heads.md"] = post("3.0.5", "fix", "heads", body=SECTIONS.replace("## Requires", "## Requires   "))
    # the broken ones
    f["bad name.md"] = post("1.0.0")
    f["1.0-short.md"] = post("1.0")
    f["1.0.0-UPPER.md"] = post("1.0.0")
    f["4.0.0-no-front.md"] = SECTIONS
    f["4.0.1-mismatch.md"] = post("4.0.2")
    f["4.0.3-kind.md"] = post("4.0.3", kind="rant")
    f["4.0.4-date.md"] = post("4.0.4", date="12/04/2026")
    f["4.0.5-no-title.md"] = post("4.0.5", title="")
    f["4.0.6-missing-section.md"] = post("4.0.6", body=SECTIONS.replace("## Requires\n\nCortex engine 1.0.0 or newer.\n", ""))
    f["4.0.7-empty-section.md"] = post("4.0.7", body=SECTIONS.replace("- none", ""))
    f["4.0.8-unclosed.md"] = "---\nversion: 4.0.8\ndate: 2026-01-01\n" + SECTIONS
    f["notes.txt"] = "not a post"
    return f


class Ids:
    def __init__(self):
        self.n = 0

    def token_hex(self, k=4):
        self.n += 1
        return f"{self.n:08x}"


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    tmp = Path(tempfile.mkdtemp(prefix="whatsnew-golden-"))
    try:
        fs = files()
        folder = tmp / "whats-new"
        folder.mkdir()
        for name, text in fs.items():
            (folder / name).write_bytes(text.encode("utf-8"))
        hub_forum.secrets = Ids()
        clock = {"now": T0}
        printed = []
        import builtins
        real_print = builtins.print
        hub_whatsnew.print = lambda *a, **k: printed.append(" ".join(str(x) for x in a))
        parse_cases = ["", "no front matter", "---\na: b\n---\nbody", "---\na: b\n---\n\n  body  \n\n", "---\nk: v: w\n  s :  t  \n---\nx",
                       "---\r\na: b\r\n---\r\nbody\r\n", "---\n---\nx", "---\na: b\n---", "---\nA: 1\n---\n\x1cbody\x1d\n"]
        out = {"files": fs, "parse": [[c, list(hub_whatsnew.parse(c))] for c in parse_cases],
               "vkeys": [[v, list(hub_whatsnew.vkey(v))] for v in ["1.2.3", "10.0.0", "2.9.0", "0.0.0", "1.2", "x"]],
               "problems": {n: hub_whatsnew.problems(folder / n) for n in sorted(fs)},
               "load": hub_whatsnew.load(folder), "load_missing_dir": hub_whatsnew.load(tmp / "nope")}
        out["titles"] = [[hub_whatsnew.thread_title(p), hub_whatsnew.thread_text(p)] for p in out["load"]]
        runs = []
        for label, engine, fresh in (("all", None, True), ("again", None, False), ("engine-2.30.0", "2.30.0", True),
                                     ("engine-2.30.0-then-all", None, False), ("engine-100", "100.0.0", True)):
            path = tmp / "data" / "forum.json"
            if fresh and path.exists():
                path.unlink()
            store = hub_forum.Store(path, clock=lambda: clock["now"])
            hub_forum.secrets = Ids()
            printed.clear()
            opened = hub_whatsnew.publish(store, folder, engine)
            runs.append({"label": label, "engine": engine, "fresh": fresh, "opened": opened, "printed": list(printed),
                         "forum": path.read_bytes().decode("utf-8") if path.exists() else None})
        out["publish"] = runs
        OUT.write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
        print(f"{len(fs)} files -> {OUT}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
