"""Golden fixture for the hub's background jobs and settings (rust/crates/cortex-mcp: settings.rs, sync.rs, update.rs, rem.rs;
tests/hubjobs.rs). Runs PYTHON's scripts/hub_settings.py, hub_sync.py, hub_update.py and hub_rem.py in this process on real
temporary repositories (a local bare repository stands in for the remote: hub_sync.REQUIRE_HTTPS is switched off, so no
network is touched) and records what each action answers, with the instants, hashes and paths normalised. The Rust test builds
the same repositories, runs the same actions and compares.

An action is one of:
  {"save": {...}} {"read": scope} {"remote": url} {"token": text} {"push": 1} {"delete": typed}   (hub_settings)
  {"cycle": push} {"stale": 1} {"pull": 1} {"due": last-result-or-null}                           (hub_sync)
  {"brief": 1}                                                                                      (hub_update.on_brief)
  {"status": "sync"|"rem"}                                                                          (the schedulers' status)
A setup op is: init, write, commit_all, bare (origin = a local bare repository), peer (a second clone commits and pushes),
newvault (scripts/new_vault.py), engine_version (the vault's brain_core.py says another version), config (keys into
_brain/config.json), sync_state / rem_state (a result n minutes ago), lock (.git/index.lock), update_state (latest, checked).

Usage: python rust/tools/gen_golden_hubjobs.py
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timedelta
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
os.environ["CORTEX_STARTER_PACKS"] = "0"   # these recordings are of empty vaults
sys.path.insert(0, str(ROOT / "scripts"))
import hub_rem  # noqa: E402
import hub_settings  # noqa: E402
import hub_sync  # noqa: E402
import hub_update  # noqa: E402

OUT = ROOT / "rust" / "fixtures" / "golden" / "hubjobs.json"
IDENT = {"GIT_AUTHOR_NAME": "Base", "GIT_AUTHOR_EMAIL": "base@x.test", "GIT_COMMITTER_NAME": "Base", "GIT_COMMITTER_EMAIL": "base@x.test"}
OWNER = {"CORTEX_GIT_NAME": "Ada Owner", "CORTEX_GIT_EMAIL": "ada@owner.test"}
TOKEN = "gen-" + "x" * 12   # a generated push token, never a real one
HOOK_REFUSES = "echo 'lint says no' >&2\nexit 1\n"

BASE = [{"init": 1}, {"write": ["_brain/config.json", '{"vault": "x", "schema": 3}\n']}, {"write": ["a.md", "a\n"]}, "commit_all"]
WITH_REMOTE = BASE + ["bare"]
SYNC_ON = {"config": {"sync_enabled": True, "sync_interval_minutes": 10, "sync_idle_minutes": 30}}

SCENARIOS = [
    # ---- settings
    {"name": "read a git cortex", "setup": WITH_REMOTE, "actions": [{"read": "local"}]},
    {"name": "read a folder that is no repository", "setup": [{"write": ["_brain/config.json", '{"layers": 4, "schema": 2, "learner": "bo"}\n']}], "actions": [{"read": "lan"}]},
    {"name": "read without config", "setup": [{"write": ["note.md", "n\n"]}], "actions": [{"read": "local"}]},
    {"name": "idea notes waiting", "setup": BASE + [{"write": ["_inbox/i1.md", '---\nidea: "x"\n---\n']}, {"write": ["_inbox/i2.md", "plain\n"]}, {"write": ["_inbox/i3.txt", '\nidea: "n"\n']}],
     "actions": [{"read": "local"}]},
    {"name": "save: values, owner commit", "setup": BASE, "env": OWNER,
     "actions": [{"save": {"half_life_days": 45, "rem_enabled": "on", "learner": "bo-1", "vault": "Fern 2"}}, {"save": {"half_life_days": "45"}},
                 {"save": {"sync_enabled": 1, "confirm_min_days": 0}}, {"read": "local"}]},
    {"name": "save: nothing changed", "setup": BASE, "env": OWNER, "actions": [{"save": {"half_life_days": 30, "sync_enabled": False}}, {"save": {}}]},
    {"name": "save: bad values", "setup": BASE, "env": OWNER,
     "actions": [{"save": {"nope": 1}}, {"save": {"half_life_days": 0}}, {"save": {"half_life_days": "abc"}}, {"save": {"half_life_days": None}},
                 {"save": {"rem_enabled": "maybe"}}, {"save": {"learner": ""}}, {"save": {"learner": "a b"}}, {"save": {"vault": "-x"}},
                 {"save": {"vault": "x" * 49}}, {"save": {"auto_idle_minutes": 4.9}}, {"save": {"auto_idle_minutes": 5.9}},
                 {"save": {"sync_interval_minutes": True}}, {"save": {"learner": 5}}, {"read": "local"}]},
    {"name": "save without the owner's identity", "setup": BASE, "env": {}, "actions": [{"save": {"half_life_days": 12}}, {"read": "local"}]},
    {"name": "save while config.json has edits", "setup": BASE + [{"write": ["_brain/config.json", '{"vault": "x", "schema": 3, "edit": 1}\n']}], "env": OWNER,
     "actions": [{"save": {"half_life_days": 12}}]},
    {"name": "save while something is staged", "setup": BASE + [{"write": ["s.md", "s\n"]}, {"stage": "s.md"}], "env": OWNER, "actions": [{"save": {"half_life_days": 12}}]},
    {"name": "save refused by the hook", "setup": BASE + [{"hook": HOOK_REFUSES}], "env": OWNER, "actions": [{"save": {"half_life_days": 12}}]},
    {"name": "remote: set, change, remove", "setup": BASE,
     "actions": [{"remote": "https://git.example.test/ana/fern.git"}, {"remote": "git@git.example.test:ana/fern"}, {"remote": "https://tok@git.example.test/a/b"},
                 {"remote": "http://git.example.test/a/b"}, {"remote": "https://git.example.test:8443/a/b.git"}, {"remote": "ssh://x/y"}, {"remote": "  "}, {"remote": ""}, {"read": "local"}]},
    {"name": "remote in a folder that is no repository", "setup": [{"write": ["a.md", "a\n"]}], "actions": [{"remote": "https://git.example.test/a/b.git"}]},
    {"name": "push token: set, bad, removed", "setup": BASE,
     "actions": [{"token": TOKEN}, {"read": "local"}, {"token": "has space"}, {"token": "x" * 513}, {"token": "ñandú"}, {"token": ""}, {"read": "local"}]},
    {"name": "push refusals", "setup": BASE,
     "actions": [{"push": 1}, {"remote": "git@git.example.test:a/b.git"}, {"push": 1}, {"remote": "https://git.example.test/a/b.git"}, {"push": 1}]},
    {"name": "delete needs the exact name", "setup": BASE, "actions": [{"delete": "nope"}, {"delete": ""}, {"delete": "<NAME>"}]},
    # ---- sync
    {"name": "sync: not enabled", "setup": WITH_REMOTE, "env": OWNER, "actions": [{"stale": 1}, {"pull": 1}, {"due": None}]},
    {"name": "sync: no remote", "setup": BASE + [SYNC_ON], "env": OWNER, "actions": [{"stale": 1}, {"pull": 1}, {"stale": 1}, {"cycle": True}]},
    {"name": "sync: enabled and fresh", "setup": WITH_REMOTE + [SYNC_ON, {"sync_state": [5, "ok"]}], "env": OWNER,
     "actions": [{"stale": 1}, {"pull": 1}, {"due": {"min": 5, "result": "ok"}}, {"due": {"min": 11, "result": "ok"}}, {"due": {"min": 1, "result": "fetch failed"}},
                 {"due": {"min": 3, "result": "fetch failed"}}, {"due": {"min": 3, "result": None}}, {"due": None}]},
    {"name": "sync: stale pulls what the remote has", "setup": WITH_REMOTE + [SYNC_ON, {"sync_state": [40, "ok"]}, {"peer": ["p.md", "from the peer\n"]}], "env": OWNER,
     "actions": [{"stale": 1}, {"pull": 1}, {"stale": 1}, {"pull": 1}]},
    {"name": "sync: no state yet pulls", "setup": WITH_REMOTE + [SYNC_ON, {"peer": ["p.md", "x\n"]}, {"peer": ["q.md", "y\n"]}], "env": OWNER, "actions": [{"pull": 1}]},
    {"name": "sync: a cycle commits, pushes", "setup": WITH_REMOTE + [SYNC_ON, {"write": ["n1.md", "1\n"]}, {"write": ["n2.md", "2\n"]}, {"write": [".claude/x.md", "agent\n"]}], "env": OWNER,
     "actions": [{"cycle": True}, {"cycle": True}]},
    {"name": "sync: one change is singular", "setup": WITH_REMOTE + [SYNC_ON, {"write": ["n1.md", "1\n"]}], "env": OWNER, "actions": [{"cycle": True}]},
    {"name": "sync: rebase local commits on a moved remote", "setup": WITH_REMOTE + [SYNC_ON, {"write": ["mine.md", "m\n"]}, "commit_all", {"peer": ["p.md", "peer\n"]}], "env": OWNER,
     "actions": [{"cycle": True}, {"cycle": True}]},
    {"name": "sync: diverged and conflicting is left alone", "setup": WITH_REMOTE + [SYNC_ON, {"write": ["a.md", "mine\n"]}, "commit_all", {"peer": ["a.md", "theirs\n"]}], "env": OWNER,
     "actions": [{"cycle": True}]},
    {"name": "sync: pull only", "setup": WITH_REMOTE + [SYNC_ON, {"write": ["n1.md", "1\n"]}, {"peer": ["p.md", "peer\n"]}], "env": OWNER, "actions": [{"cycle": False}, {"cycle": True}]},
    {"name": "sync: no owner identity", "setup": WITH_REMOTE + [SYNC_ON, {"write": ["n1.md", "1\n"]}], "env": {}, "actions": [{"cycle": True}]},
    {"name": "sync: something is staged", "setup": WITH_REMOTE + [SYNC_ON, {"write": ["n1.md", "1\n"]}, {"stage": "n1.md"}], "env": OWNER, "actions": [{"cycle": True}]},
    {"name": "sync: the hook refuses", "setup": WITH_REMOTE + [SYNC_ON, {"hook": HOOK_REFUSES}, {"write": ["n1.md", "1\n"]}], "env": OWNER, "actions": [{"cycle": True}, {"read": "local"}]},
    {"name": "sync: a git operation is in flight", "setup": WITH_REMOTE + [SYNC_ON, "lock"], "env": OWNER, "actions": [{"cycle": True}, {"pull": 1}]},
    {"name": "sync: detached head", "setup": WITH_REMOTE + [SYNC_ON, "detach"], "env": OWNER, "actions": [{"cycle": True}]},
    {"name": "sync: first push of a new branch", "setup": WITH_REMOTE + [SYNC_ON, "branch_new", {"write": ["n1.md", "1\n"]}], "env": OWNER, "actions": [{"cycle": True}]},
    {"name": "sync: https only and a token", "setup": WITH_REMOTE + [SYNC_ON], "env": OWNER, "https": True,
     "actions": [{"cycle": True}, {"remote": "https://git.example.test/a/b.git"}, {"cycle": True}]},
    {"name": "sync: status", "setup": WITH_REMOTE + [SYNC_ON, {"sync_state": [3, "ok"]}], "env": OWNER, "actions": [{"status": "sync"}, {"token": TOKEN}, {"status": "sync"}]},
    {"name": "rem: status and due", "setup": BASE + [{"config": {"rem_enabled": True, "rem_interval_minutes": 60}}, {"rem_state": 30}], "env": OWNER,
     "actions": [{"status": "rem"}, {"rem_due": 30}, {"rem_due": 61}, {"rem_due": None}]},
    {"name": "rem: not enabled", "setup": BASE + [{"rem_state": 5000}], "env": OWNER, "actions": [{"status": "rem"}, {"rem_due": 5000}]},
    # ---- update
    {"name": "update: a vault on the hub's engine says nothing", "setup": [{"newvault": 1}], "env": OWNER, "actions": [{"brief": 1}]},
    {"name": "update: an older engine is brought current", "setup": [{"newvault": 1}, {"engine_version": "2.0.0"}], "env": OWNER, "actions": [{"brief": 1}, {"brief": 1}]},
    {"name": "update: a newer engine is left alone", "setup": [{"newvault": 1}, {"engine_version": "99.1.0"}], "env": OWNER, "actions": [{"brief": 1}]},
    {"name": "update: no engine in the vault", "setup": [{"newvault": 1}, "no_engine"], "env": OWNER, "actions": [{"brief": 1}]},
    {"name": "update: a newer Cortex is published", "setup": [{"newvault": 1}, {"update_state": ["99.1.0", 0]}], "env": OWNER, "actions": [{"brief": 1}]},
    {"name": "update: the same Cortex is published", "setup": [{"newvault": 1}, {"update_state": ["HUB", 0]}], "env": OWNER, "actions": [{"brief": 1}]},
    {"name": "update: an older Cortex is published", "setup": [{"newvault": 1}, {"update_state": ["1.0.0", 0]}], "env": OWNER, "actions": [{"brief": 1}]},
    {"name": "update: an older engine and a newer Cortex", "setup": [{"newvault": 1}, {"engine_version": "2.30.0"}, {"update_state": ["99.1.0", 0]}], "env": OWNER, "actions": [{"brief": 1}]},
    {"name": "update: the vault's data is behind", "setup": [{"newvault": 1}, {"config": {"schema": 0}}], "env": OWNER, "actions": [{"brief": 1}]},
]


def git(repo, *args, env=None, check=False):
    return subprocess.run(["git", "-C", str(repo), *args], capture_output=True, text=True, encoding="utf-8", env={**os.environ, **IDENT, **(env or {})}, check=check)


def minutes_ago(m):
    return (datetime.now().astimezone() - timedelta(minutes=m)).isoformat(timespec="seconds")


def apply(base: Path, repo: Path, op, sc: dict):
    root = repo.parent
    if op == "commit_all":
        git(repo, "add", "-A")
        r = git(repo, "commit", "-q", "-m", "baseline")
        assert r.returncode == 0, r.stderr
    elif op == "bare":
        bare = base / "remote.git"
        subprocess.run(["git", "init", "-q", "--bare", "-b", "main", str(bare)], check=True)
        git(repo, "remote", "add", "origin", str(bare))
        git(repo, "push", "-q", "-u", "origin", "HEAD", check=True)
    elif op == "lock":
        (repo / ".git" / "index.lock").write_text("", encoding="utf-8")
    elif op == "detach":
        git(repo, "checkout", "-q", "--detach")
    elif op == "branch_new":
        git(repo, "checkout", "-q", "-b", "feature")
    elif op == "no_engine":
        shutil.rmtree(repo / "_brain" / "scripts")
    elif "init" in op:
        repo.mkdir(parents=True, exist_ok=True)
        git(repo, "init", "-q", "-b", "main", check=True)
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
    elif "peer" in op:
        peer = base / "peer"
        if not peer.exists():
            subprocess.run(["git", "clone", "-q", str(base / "remote.git"), str(peer)], check=True)
        (peer / op["peer"][0]).write_text(op["peer"][1], encoding="utf-8", newline="\n")
        git(peer, "add", "-A")
        git(peer, "commit", "-q", "-m", f"peer: {op['peer'][0]}", check=True)
        git(peer, "push", "-q", "origin", "HEAD", check=True)
    elif "config" in op:
        p = repo / "_brain" / "config.json"
        cfg = json.loads(p.read_text(encoding="utf-8")) if p.exists() else {}
        cfg.update(op["config"])
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps(cfg, indent=2) + "\n", encoding="utf-8")
        if (repo / ".git").exists():
            git(repo, "add", "-A")
            git(repo, "commit", "-q", "-m", "config", check=False)
    elif "sync_state" in op:
        st = {repo.name: {"t": minutes_ago(op["sync_state"][0]), "committed": False, "pulled": 0, "pushed": 0, "result": op["sync_state"][1]}}
        hub_sync.write_state(root, st)
    elif "rem_state" in op:
        hub_rem.write_state(root, {repo.name: {"t": minutes_ago(op["rem_state"]), "done": 3, "left": 1, "result": "dreamed 3 notes, 1 left", "manual": False}})
    elif "newvault" in op:
        r = subprocess.run([sys.executable, str(ROOT / "scripts" / "new_vault.py"), str(repo), "--name", repo.name, "--agent", "tester", "--owner", "Ada",
                            "--learner", "tester", "--git-name", "Base", "--git-email", "base@x.test"], capture_output=True, text=True, encoding="utf-8")
        assert r.returncode == 0, r.stdout + r.stderr
    elif "engine_version" in op:
        core = repo / "_brain" / "scripts" / "brain_core.py"
        text = re.sub(r'(?m)^VERSION = "[^"]+"', f'VERSION = "{op["engine_version"]}"', core.read_text(encoding="utf-8"), count=1)
        core.write_text(text, encoding="utf-8", newline="\n")
        git(repo, "add", "-A")
        git(repo, "commit", "-q", "--no-verify", "-m", "older engine")
    elif "update_state" in op:
        latest = hub_update.hub_version() if op["update_state"][0] == "HUB" else op["update_state"][0]
        d = root / ".cortex-hub"
        d.mkdir(parents=True, exist_ok=True)
        (d / "update-state.json").write_text(json.dumps({"latest": latest, "checked": time.time(), "error": ""}), encoding="utf-8")
    else:
        raise ValueError(op)


def norm(text, base: Path) -> str:
    text = text.replace(str(base), "<tmp>").replace(str(base).replace("\\", "/"), "<tmp>")
    text = re.sub(r"(?:[A-Za-z]:)?[^\s\"']*remote\.git", "<tmp>/remote.git", text)   # a short or long form of the same temporary folder
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:[+-]\d\d:\d\d|Z)?", "<T>", text)
    text = re.sub(r"\b[0-9a-f]{7,40}\b", "<H>", text)
    text = re.sub(r"\d+ (?:second|minute|hour|day)s? ago", "<ago>", text)
    return text


def act(base: Path, repo: Path, a: dict, sc: dict):
    if "save" in a:
        try:
            return hub_settings.save(repo, a["save"])
        except ValueError as e:
            return f"ValueError: {e}"
    if "read" in a:
        return hub_settings.read(repo, a["read"])
    if "remote" in a:
        try:
            return hub_settings.set_remote(repo, a["remote"])
        except ValueError as e:
            return f"ValueError: {e}"
    if "token" in a:
        try:
            return hub_settings.set_push_token(repo, a["token"])
        except ValueError as e:
            return f"ValueError: {e}"
    if "push" in a:
        try:
            return hub_settings.push(repo)
        except ValueError as e:
            return f"ValueError: {e}"
        except RuntimeError as e:
            return f"RuntimeError: {e}"
    if "delete" in a:
        typed = repo.name if a["delete"] == "<NAME>" else a["delete"]
        try:
            return hub_settings.delete(repo, typed)
        except ValueError as e:
            return f"ValueError: {e}"
    if "cycle" in a:
        return hub_sync.cycle(repo, push=a["cycle"])
    if "stale" in a:
        return hub_sync.stale(repo)
    if "pull" in a:
        return hub_sync.pull_if_stale(repo)
    if "due" in a:
        sch = hub_sync.Scheduler(repo.parent, lambda: {repo.name: repo})
        last = None if a["due"] is None else {"t": minutes_ago(a["due"]["min"]), "result": a["due"]["result"]}
        return sch.due(repo, last)
    if "rem_due" in a:
        sch = hub_rem.Scheduler(repo.parent, lambda: {repo.name: repo})
        return sch.due(repo, None if a["rem_due"] is None else minutes_ago(a["rem_due"]))
    if "status" in a:
        if a["status"] == "sync":
            return hub_sync.Scheduler(repo.parent, lambda: {repo.name: repo}).status(repo)
        s = hub_rem.Scheduler(repo.parent, lambda: {repo.name: repo}).status(repo)
        s["model"] = "<model>"
        return s
    if "brief" in a:
        hub_update.UPSTREAM = hub_update.Upstream()
        os.environ["CORTEX_UPDATE_CHECK"] = "1"
        return hub_update.on_brief(repo)
    raise ValueError(a)


def after(repo: Path):
    out = {}
    if (repo / ".git").exists():
        out["log"] = git(repo, "log", "--format=%an|%s").stdout.strip().splitlines()
        out["status"] = git(repo, "status", "--porcelain").stdout.strip().splitlines()
        out["ahead"] = git(repo, "rev-list", "--count", "origin/main..HEAD").stdout.strip() if git(repo, "remote").stdout.strip() else ""
        out["files"] = sorted(p.relative_to(repo).as_posix() for p in repo.rglob("*") if p.is_file() and ".git" not in p.parts and "__pycache__" not in p.parts
                              and "generated" not in p.parts and "state" not in p.parts and p.suffix in (".md", ".json"))[:40]
    return out


def run(sc: dict) -> dict:
    base = Path(tempfile.mkdtemp(prefix="hubjobs-"))
    saved = {k: os.environ.get(k) for k in ("CORTEX_GIT_NAME", "CORTEX_GIT_EMAIL", "CORTEX_UPDATE_CHECK", "CORTEX_PUSH_TOKEN_FILE")}
    try:
        for k in ("CORTEX_GIT_NAME", "CORTEX_GIT_EMAIL"):
            os.environ.pop(k, None)
        os.environ.update(sc.get("env", {}))
        os.environ["CORTEX_PUSH_TOKEN_FILE"] = str(base / "no-such-token")
        hub_sync.REQUIRE_HTTPS = bool(sc.get("https"))
        vaults = base / "vaults"
        repo = vaults / "Fern"
        vaults.mkdir()
        for op in sc["setup"]:
            apply(base, repo, op, sc)
        results = []
        for a in sc["actions"]:
            r = act(base, repo, a, sc)
            if isinstance(r, str):
                r = norm(r, base)
            else:
                r = json.loads(norm(json.dumps(r, ensure_ascii=False), base)) if r is not None else None
            results.append(r)
        return {"scenario": sc, "want": {"results": results, "after": json.loads(norm(json.dumps(after(repo) if repo.exists() else {}), base)),
                                         "state": json.loads(norm(json.dumps({k: json.loads(p.read_text(encoding='utf-8')) for k, p in
                                                                              (("sync", vaults / ".cortex-hub" / "sync-state.json"),) if p.exists()}), base))}}
    finally:
        for k, v in saved.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        subprocess.run(["git", "config", "--global", "--unset-all", "x.never"], capture_output=True)
        shutil.rmtree(base, ignore_errors=True)


def main():
    steps = [run(sc) for sc in SCENARIOS]
    OUT.write_text(json.dumps({"steps": steps}, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
    print(len(steps), "scenarios ->", OUT)


if __name__ == "__main__":
    main()
