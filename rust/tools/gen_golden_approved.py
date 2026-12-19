"""Golden fixture for a write that waits for its owner, from the agent's side (rust/crates/cortex-mcp, actions.rs,
tests/approved.rs): scripts/cortex_mcp.py's `curate` and `finish` run by PYTHON on one copy of examples/fern-cortex, in a
git repository, with an approvals store and commits on, as the hub runs them. It covers what no single module's golden
does: an approval held only while the node is unchanged, given back when the engine refuses the write, a denial returned
again, the commit after a curator's write, and a finish that stores some learnings and not others.

Each step records the answer (dates, ids, request ids and commit hashes normalised), and the subject and files of the
commit it made. The Rust test replays the steps on its own copy.

Usage: python rust/tools/gen_golden_approved.py
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import cortex_mcp  # noqa: E402
import hub_approvals  # noqa: E402

OUT = ROOT / "rust" / "fixtures" / "golden" / "approved.json"
IDENT = {"GIT_AUTHOR_NAME": "Base", "GIT_AUTHOR_EMAIL": "base@x.test", "GIT_COMMITTER_NAME": "Base", "GIT_COMMITTER_EMAIL": "base@x.test"}
NORMALIZE = [
    [r"\d{8}-\d{6}-[0-9a-f]+", "<id>"],
    [r"\d{4}-\d{2}-\d{2}", "<date>"],
    [r"[Rr]equest [0-9a-f]{8}\b", "request <id>"],
    [r"approval=\"[0-9a-f]{8}\"", "approval=<id>"],
    [r"committed [0-9a-f]+ as", "committed <H> as"],
    [r"\(\d+ (chars|tokens)[^)]*\)", "(<size>)"],
]
PH = "Soil pH is 6.4"
STATUS = {"title": PH, "status": "provisional"}
LEAF = {"layer": 3, "type": "fact", "up": "Water before 9 am", "title": "Rain counts as watering",
        "summary": "A day with over 10 mm of rain needs no watering.", "verify_intent": "behavior",
        "verify_keywords": ["rain", "watering", "skip"]}


def learning(title, **kw):
    return dict({"title": title, "summary": f"{title}, seen on the plot this autumn.", "up": "Water before 9 am",
                 "content": "Seen twice this week.", "evidence": "Looked at both beds.", "truth": "historical"}, **kw)


def cur(name, verb, args, **kw):
    return {"name": name, "tool": "curate", "args": {"verb": verb, "args": args}, **kw}


# approval: the saved request id to pass · save: keep the request id of the answer · decide: [saved id, decision]
# append: [file, text], a hand edit of the owner, committed
STEPS = [
    cur("a status change waits", "status", STATUS, save="A"),
    cur("asked again, the same request", "status", STATUS, save="A2"),
    cur("still pending", "status", STATUS, approval="A"),
    {"name": "approve", "decide": ["A", "approve"]},
    {"name": "the owner edits the node", "append": ["Garden Plot/Soil pH is 6.4.md", "\nMeasured again.\n"]},
    cur("the node changed after the approval", "status", STATUS, approval="A"),
    cur("asked again for what it says now", "status", STATUS, save="B"),
    {"name": "approve", "decide": ["B", "approve"]},
    cur("written and committed", "status", STATUS, approval="B"),
    cur("an approval is used once", "status", STATUS, approval="B"),
    cur("a link the engine will refuse", "link", {"source": PH, "target": "No such node", "type": "causes", "reason": "r"}, save="C"),
    {"name": "approve", "decide": ["C", "approve"]},
    cur("refused by the engine", "link", {"source": PH, "target": "No such node", "type": "causes", "reason": "r"}, approval="C"),
    cur("the approval was given back", "link", {"source": PH, "target": "No such node", "type": "causes", "reason": "r"}, approval="C"),
    cur("a rename waits", "rename", {"old": "Pests", "new": "Pests and slugs"}, save="D"),
    {"name": "deny", "decide": ["D", "deny"]},
    cur("a denied request", "rename", {"old": "Pests", "new": "Pests and slugs"}, approval="D"),
    cur("asked again, the same denial", "rename", {"old": "Pests", "new": "Pests and slugs"}),
    cur("a new node waits", "create", dict(LEAF, links=[{"target": PH, "type": "related", "reason": "both beds"}]), save="E"),
    {"name": "approve", "decide": ["E", "approve"]},
    cur("created, linked and committed", "create", dict(LEAF, links=[{"target": PH, "type": "related", "reason": "both beds"}]), approval="E"),
    cur("the same title again", "create", LEAF, save="F"),
    {"name": "approve", "decide": ["F", "approve"]},
    cur("refused: it exists", "create", LEAF, approval="F"),
    cur("the approval of a create was given back", "create", LEAF, approval="F"),
    cur("a verb that writes nothing", "lint", {"quiet": True}),
    {"name": "finish stores one learning of two", "tool": "run", "args": {"action": "finish", "used": [PH], "learnings": [
        learning("Cold nights stall the ferns"), learning(PH)]}},
    {"name": "finish with nothing learned", "tool": "run", "args": {"action": "finish", "used": [PH]}},
]


def git(repo, *args):
    r = subprocess.run(["git", "-C", str(repo), *args], capture_output=True, text=True, encoding="utf-8", env={**os.environ, **IDENT})
    assert r.returncode == 0, r.stderr
    return r.stdout


def norm(text):
    for pat, to in NORMALIZE:
        text = re.sub(pat, to, text.replace("\r\n", "\n"))
    return text


def main():
    for k in ("CORTEX_GIT_NAME", "CORTEX_GIT_EMAIL"):
        os.environ.pop(k, None)
    tmp = Path(tempfile.mkdtemp(prefix="approved-golden-"))
    try:
        vault = tmp / "vaults" / "fern-cortex"
        shutil.copytree(ROOT / "examples" / "fern-cortex", vault)
        shutil.copytree(ROOT / "template-vault" / "_brain" / "scripts", vault / "_brain" / "scripts",
                        ignore=shutil.ignore_patterns("tests", "__pycache__", "migrations"))
        (vault / ".gitignore").write_text("__pycache__/\n_brain/state/\n_brain/scripts/\n", encoding="utf-8", newline="\n")
        git(vault, "init", "-q")
        git(vault, "config", "core.autocrlf", "false")
        git(vault, "add", "-A")
        git(vault, "commit", "-q", "-m", "baseline")
        store = hub_approvals.Store(tmp / "approvals.json")
        st = cortex_mcp.Server(vault, "tester", 60.0, "learner", approvals=store)
        st.commit = True
        saved, out = {}, []
        for s in STEPS:
            want, head = {}, git(vault, "rev-parse", "HEAD")
            if "decide" in s:
                store.decide(saved[s["decide"][0]], s["decide"][1], "owner")
            elif "append" in s:
                with open(vault / s["append"][0], "a", encoding="utf-8", newline="\n") as f:
                    f.write(s["append"][1])
                git(vault, "commit", "-q", "-am", "by hand")
            else:
                args = dict(s["args"])
                if "approval" in s:
                    args["approval"] = saved[s["approval"]]
                ok, text = getattr(cortex_mcp, s["tool"])(st, args)
                assert "save" not in s or "equest " in text, (s["name"], text)
                if "save" in s:
                    saved[s["save"]] = re.search(r"[Rr]equest ([0-9a-f]{8})\b", text).group(1)
                want = {"ok": ok, "text": norm(text)}
                if git(vault, "rev-parse", "HEAD") != head:
                    want["subject"] = git(vault, "log", "-1", "--format=%an|%s").strip()
                    want["files"] = sorted(f for f in git(vault, "show", "--name-only", "--format=", "-z", "HEAD").split("\0") if f)
            out.append({**s, "want": want})
        same = [["A", "A2"]]
        assert all(saved[a] == saved[b] for a, b in same)
        requests = [{k: v for k, v in r.items() if k in ("verb", "status", "layer", "node", "by", "summary")}
                    for r in store.listing([vault.name]) if r]
        OUT.write_text(json.dumps({"note": "generated by rust/tools/gen_golden_approved.py", "normalize": NORMALIZE,
                                   "same": same, "steps": out, "requests": requests}, ensure_ascii=False, indent=1) + "\n",
                       encoding="utf-8", newline="\n")
        print(len(out), "steps ->", OUT)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
