"""Golden fixture for the hub's git commit of a finished task (rust/crates/cortex-mcp, gitcommit.rs, tests/gitcommit.rs):
scripts/cortex_mcp.py's `git_dirty` and `agent_commit` run by PYTHON on real temporary repositories, in the scenarios
below (a baseline commit, changes made before the task, the task's own changes, the identity, a hook that refuses). Each
scenario records what `agent_commit` says (the commit hash normalised), the author and committer, the subject and body,
the files of the new commit, and what git still sees afterwards. The Rust test builds the same repositories and compares.

Usage: python rust/tools/gen_golden_gitcommit.py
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

OUT = ROOT / "rust" / "fixtures" / "golden" / "gitcommit.json"
IDENT = {"GIT_AUTHOR_NAME": "Base", "GIT_AUTHOR_EMAIL": "base@x.test", "GIT_COMMITTER_NAME": "Base", "GIT_COMMITTER_EMAIL": "base@x.test"}
LONG = "A very long learning title that goes on and on, then some more words to pass the limit"
# ops: detach (check out the commit, no branch) · write {path, text} · stage {path} · commit_all · hook {text} (a pre-commit hook; exit 1) · git_init False: no repository
SCENARIOS = [
    {"name": "a learning is committed under the agent's name", "by": "claude-code", "titles": ["Fern care"],
     "prepare": [{"write": ["notes/a.md", "a\n"]}, {"write": [".gitignore", "x\n"]}, "commit_all"],
     "task": [{"write": ["notes/b.md", "b\n"]}, {"write": ["_brain/state/activity.js", "e\n"]}]},
    {"name": "the owner's identity signs it", "by": "Hermes Agent", "titles": ["One", "Two"], "env": {"CORTEX_GIT_NAME": "Ada Owner", "CORTEX_GIT_EMAIL": "ada@owner.test"},
     "prepare": [{"write": ["a.md", "a\n"]}, "commit_all"], "task": [{"write": ["b.md", "b\n"]}]},
    {"name": "no agent name: cortex-agent", "by": None, "titles": ["T"],
     "prepare": [{"write": ["a.md", "a\n"]}, "commit_all"], "task": [{"write": ["b.md", "b\n"]}]},
    {"name": "what was changed before the task is left alone", "by": "claude-code", "titles": ["Fern"],
     "prepare": [{"write": ["a.md", "a\n"]}, {"write": ["_brain/state/s.json", "1\n"]}, "commit_all"],
     "dirty": [{"write": ["a.md", "a edited by the owner\n"]}, {"write": ["_brain/state/s.json", "2\n"]}, {"write": ["mine.md", "m\n"]}],
     "task": [{"write": ["c.md", "c\n"]}, {"write": ["_brain/state/s.json", "3\n"]}]},
    {"name": "nothing changed", "by": "claude-code", "titles": ["T"], "prepare": [{"write": ["a.md", "a\n"]}, "commit_all"], "task": []},
    {"name": "not a repository", "by": "claude-code", "titles": ["T"], "git_init": False, "prepare": [], "task": [{"write": ["b.md", "b\n"]}]},
    {"name": "something else is staged", "by": "claude-code", "titles": ["T"],
     "prepare": [{"write": ["a.md", "a\n"]}, "commit_all"], "dirty": [{"write": ["staged.md", "s\n"]}, {"stage": "staged.md"}],
     "task": [{"write": ["b.md", "b\n"]}]},
    {"name": "a long subject is cut", "by": "claude-code", "titles": [LONG, "Second"],
     "prepare": [{"write": ["a.md", "a\n"]}, "commit_all"], "task": [{"write": ["b.md", "b\n"]}]},
    {"name": "a hook that refuses", "by": "claude-code", "titles": ["T"],
     "prepare": [{"write": ["a.md", "a\n"]}, "commit_all", {"hook": "echo 'lint says no' >&2\nexit 1\n"}], "task": [{"write": ["b.md", "b\n"]}]},
    {"name": "files with spaces and accents", "by": "claude-code", "titles": ["Ñandú"],
     "prepare": [{"write": ["a.md", "a\n"]}, "commit_all"], "task": [{"write": ["L2/Ñandú nota.md", "n\n"]}, {"write": ["L1/dir with space/x.md", "x\n"]}]},
    {"name": "more than five left alone", "by": "claude-code", "titles": ["T"],
     "prepare": [{"write": [f"f{i}.md", "a\n"] } for i in range(7)] + ["commit_all"],
     "dirty": [{"write": [f"f{i}.md", "edited\n"]} for i in range(7)], "task": [{"write": ["new.md", "n\n"]}]},
    {"name": "what a credit confirmed", "by": "claude-code", "titles": ["Fern"], "kind": "confirmed",
     "prepare": [{"write": ["a.md", "a\n"]}, "commit_all"], "task": [{"write": ["a.md", "b\n"]}]},
    {"name": "a token is never committed", "by": "claude-code", "titles": ["T"],
     "prepare": [{"write": ["a.md", "a\n"]}, "commit_all"],
     "task": [{"write": ["b.md", "b\n"]}, {"write": ["_brain/state/some.token", "not a real one\n"]}]},
    {"name": "a rebase in progress", "by": "claude-code", "titles": ["T"],
     "prepare": [{"write": ["a.md", "a\n"]}, "commit_all"], "task": [{"write": ["b.md", "b\n"]}, {"write": [".git/rebase-apply/next", "1\n"]}]},
    {"name": "no branch checked out", "by": "claude-code", "titles": ["T"],
     "prepare": [{"write": ["a.md", "a\n"]}, "commit_all", "detach"], "task": [{"write": ["b.md", "b\n"]}]},
    {"name": "more paths than a command line holds", "by": "claude-code", "titles": ["T"],
     "prepare": [{"write": ["a.md", "a\n"]}, "commit_all"],
     "task": [{"write": [f"L2/{i:03d} {'long name ' * 12}.md", "n\n"]} for i in range(300)]},
]


def git(repo, *args, env=None):
    return subprocess.run(["git", "-C", str(repo), *args], capture_output=True, text=True, encoding="utf-8", env={**os.environ, **IDENT, **(env or {})})


def apply(repo: Path, ops):
    for op in ops:
        if op == "commit_all":
            git(repo, "add", "-A")
            r = git(repo, "commit", "-q", "-m", "baseline")
            assert r.returncode == 0, r.stderr
        elif op == "detach":
            git(repo, "checkout", "-q", "--detach")
        elif "write" in op:
            p = repo / op["write"][0]
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(op["write"][1], encoding="utf-8", newline="\n")
        elif "stage" in op:
            git(repo, "add", op["stage"])
        elif "hook" in op:
            h = repo / ".git" / "hooks" / "pre-commit"
            h.write_text("#!/bin/sh\n" + op["hook"], encoding="utf-8", newline="\n")
            h.chmod(0o755)


def run_scenario(base: Path, sc: dict) -> dict:
    repo = base / re.sub(r"\W+", "-", sc["name"])
    repo.mkdir()
    if sc.get("git_init", True):
        assert git(repo, "init", "-q").returncode == 0
        git(repo, "config", "core.autocrlf", "false")
    apply(repo, sc["prepare"])
    apply(repo, sc.get("dirty", []))
    before = cortex_mcp.git_dirty(repo)
    apply(repo, sc["task"])
    for k in ("CORTEX_GIT_NAME", "CORTEX_GIT_EMAIL"):
        os.environ.pop(k, None)
    os.environ.update(sc.get("env", {}))
    try:
        out = cortex_mcp.agent_commit(repo, sc["by"], sc["titles"], before if before is not None else set(),
                                      sc.get("kind", "learning"))
    finally:
        for k in sc.get("env", {}):
            os.environ.pop(k, None)
    rec = {"result": re.sub(r"committed [0-9a-f]+ as", "committed <H> as", out)}
    if sc.get("git_init", True):
        log = git(repo, "log", "-1", "--format=%an|%ae|%cn|%ce|%s|%b").stdout.strip()
        rec["log"] = log
        rec["files"] = sorted(git(repo, "show", "--name-only", "--format=", "HEAD", "-z", "--no-renames").stdout.split("\0"))
        rec["files"] = [f for f in rec["files"] if f]
        rec["after"] = sorted(cortex_mcp.git_dirty(repo) or [])
        rec["staged"] = git(repo, "diff", "--cached", "--name-only").stdout.strip()
    return rec


def main():
    base = Path(tempfile.mkdtemp(prefix="gitcommit-golden-"))
    try:
        steps = []
        for sc in SCENARIOS:
            steps.append({"scenario": sc, "want": run_scenario(base, sc)})
        OUT.write_text(json.dumps({"steps": steps}, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
        print(len(steps), "scenarios ->", OUT)
    finally:
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
