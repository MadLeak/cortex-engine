#!/usr/bin/env python3
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
"""Cortex from the command line, inside the container: nothing but Docker on the host.

    ./cortex.sh <command> ...        (Windows: .\\cortex.ps1 <command> ...)
    docker compose run --rm cli <command> ...

    list                              the vaults under the vault folder, their engine and their token file
    new <folder> [--agent A] [--from EXAMPLE] [--name N]
                                      a new vault from the template (EXAMPLE: fern-cortex, kitchen-cortex)
    brain <vault> <engine args...>    one engine call: brain kitchen recall "what do we preserve"
    doctor [<vault>]                  the engine's doctor, on one vault or all of them
    upgrade                           every older vault on this engine and its data migrated, committed as the Cortex hub
    token <vault> [--rotate]          the vault's MCP token (a new one with --rotate: the old one stops working)
    commit <vault> -m MESSAGE         a commit of everything changed, as you (CORTEX_GIT_NAME / CORTEX_GIT_EMAIL)
    precommit <vault>                 the vault's pre-commit check (what its git hook runs)
    pack list | status|install|update|seal <vault> ...
                                      skill packs (scripts/packs.py): what ships, what a vault has, install and update;
                                      it does not commit: review the change, then commit <vault>
    skill list|check <vault> [<skill>] · skill build <vault> <skill> --target T · skill export <pack> --target T
                                      a skill as the folder an agent installs (scripts/skills.py), written to
                                      .cortex-skills/<target>/ in the vaults folder unless --out says otherwise
    ideas <vault> [--min-count N]     the ideas miner: candidate concepts and links as notes in the vault's _inbox for the
                                      curator (no model, nothing enters the graph), committed as you; also in Settings
    rem <vault> [--minutes N]         REM dreaming now: the questions each note answers, written by the local model
                                      server (CORTEX_STRATA) and committed as you; also on a schedule from Settings
    memories                          Claude Code's memory folders (~/.claude/projects/*/memory) and their notes
    import <vault> <project>...       those memories into the vault's graph, by rule (no model), committed as you;
                                      new <folder> --memory <project>... does it as the vault is made
    people                            the hub's accounts, their roles and the pending invitations
    invite [--name N] [--admin] [--role VAULT=ROLE]... [--reset NAME] [--base URL]
                                      a one-use link (48 hours) that makes an account on the hub's LAN page, or with
                                      --reset sets a new password; roles: viewer, reviewer, editor, admin. The first hub
                                      admin: invite --admin (the People page in the hub does the rest)

A vault is named by its folder or by the folder's first word (kitchen-cortex or kitchen). The vault folder is
/vaults inside the container: ~/Vaults on the host (CORTEX_VAULTS in .env).
"""
from __future__ import annotations

import argparse
import os
import secrets
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ENGINE = HERE.parent
sys.path.insert(0, str(HERE))
import cortex_mcp  # noqa: E402
import hub_users  # noqa: E402

ROOT = Path(os.environ.get("CORTEX_ROOT", "/vaults"))


def vaults() -> dict[str, Path]:
    out = {}
    if ROOT.is_dir():
        for v in sorted(ROOT.iterdir()):
            if (v / "_brain/scripts/brain.py").is_file() and not v.name.startswith("."):
                out.setdefault(v.name.split("-")[0].split()[0].lower(), v)
                out[v.name] = v
    return out


def vault(name: str) -> Path:
    v = vaults().get(name) or vaults().get(name.lower())
    if v is None:
        names = sorted({x.name for x in vaults().values()}) or ["none yet"]
        sys.exit(f"no vault {name} under {ROOT}; there are: {', '.join(names)}")
    return v


def owner_env() -> dict:
    """The human's identity for the commits this CLI makes on their behalf."""
    name, email = os.environ.get("CORTEX_GIT_NAME", ""), os.environ.get("CORTEX_GIT_EMAIL", "")
    if not name or not email:
        sys.exit("set CORTEX_GIT_NAME and CORTEX_GIT_EMAIL in .env: commits made here carry your name")
    return {**os.environ, "GIT_AUTHOR_NAME": name, "GIT_AUTHOR_EMAIL": email,
            "GIT_COMMITTER_NAME": name, "GIT_COMMITTER_EMAIL": email}


def import_into(v: Path, projects: list[str]) -> int:
    """Memory folders, by id or by label (see: memories), into the vault's graph, committed as the owner."""
    import cortex_hub
    found = cortex_hub.memory_folders()
    ids = []
    for p in projects:
        hit = [m["id"] for m in found if p in (m["id"], m["label"]) or p.lower() == m["label"].lower()]
        if not hit:
            sys.exit(f"no memory folder {p}; see: memories")
        ids += hit
    owner_env()   # the import commits as the owner: CORTEX_GIT_NAME / CORTEX_GIT_EMAIL must be set
    try:
        print(cortex_hub.import_memories(v, ids, os.environ.get("CORTEX_OWNER") or "owner"))
    except (ValueError, RuntimeError) as e:
        sys.exit(str(e))
    return 0


def engine(v: Path, *args: str) -> int:
    return subprocess.run([sys.executable, str(v / "_brain/scripts/brain.py"), "--vault", str(v), *args],
                          cwd=str(v.parent)).returncode


def people(a) -> int:
    """The hub's people, in DATA/users.json beside the access key (/vaults/.cortex-hub): the hub sees the change."""
    store = hub_users.Store(Path(os.environ.get("CORTEX_HUB_DATA", str(ROOT / ".cortex-hub"))) / "users.json")
    if a.cmd == "people":
        for u in store.list_users():
            roles = "hub admin" if u["admin"] else ", ".join(f"{v}: {r}" for v, r in u["roles"].items()) or "no cortex"
            print(f"{u['name']} · {roles} · {u['sessions']} sessions")
        for i in store.list_invites():
            print(f"invitation {i['id']} for {i['name'] or '(a name they pick)'}{' (new password)' if i['reset'] else ''}")
        return 0
    try:
        if a.reset:
            uid, _ = store.by_name(a.reset)
            if uid is None:
                sys.exit(f"no account named {a.reset}")
            token = store.invite("", False, {}, os.environ.get("CORTEX_OWNER") or "the owner", reset=uid)
        else:
            roles = {}
            for item in a.role:
                v, sep, r = item.rpartition("=")
                if not sep:
                    sys.exit(f"--role {item}: VAULT=ROLE")
                roles[vault(v).name] = r
            token = store.invite(a.name, a.admin, hub_users.clean_roles(roles), os.environ.get("CORTEX_OWNER") or "the owner")
    except ValueError as e:
        sys.exit(str(e))
    path = f"/invite?t={token}"
    print(f"{a.base.rstrip('/')}{path}" if a.base else f"open on the hub's LAN address: https://<hub>{path}")
    print(f"it works once, within {hub_users.INVITE_HOURS} hours")
    return 0


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="cortex", description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("list")
    p = sub.add_parser("new")
    p.add_argument("folder")
    p.add_argument("--name")
    p.add_argument("--agent", default="the agent")
    p.add_argument("--from", dest="overlay")
    p.add_argument("--memory", nargs="+", default=[], help="memory folders to import (see: memories)")
    p = sub.add_parser("brain")
    p.add_argument("vault")
    p.add_argument("args", nargs=argparse.REMAINDER)
    p = sub.add_parser("doctor")
    p.add_argument("vault", nargs="?")
    sub.add_parser("upgrade")
    p = sub.add_parser("token")
    p.add_argument("vault")
    p.add_argument("--rotate", action="store_true")
    p = sub.add_parser("commit")
    p.add_argument("vault")
    p.add_argument("-m", "--message", required=True)
    p = sub.add_parser("precommit")
    p.add_argument("vault")
    p = sub.add_parser("pack")
    p.add_argument("action", choices=["list", "status", "install", "update", "seal"])
    p.add_argument("vault", nargs="?")
    p.add_argument("args", nargs=argparse.REMAINDER)
    p = sub.add_parser("skill")
    p.add_argument("action", choices=["list", "check", "build", "export"])
    p.add_argument("name", help="the vault, or for export the pack")
    p.add_argument("skill", nargs="?")
    p.add_argument("--target", choices=["claude-code", "codex", "hermes", "antigravity", "agents-md"])
    p.add_argument("--out")
    p.add_argument("--split", action="store_true")
    p.add_argument("--dry-run", action="store_true")
    p = sub.add_parser("ideas")
    p.add_argument("vault")
    p.add_argument("--min-count", type=int, default=None)
    p = sub.add_parser("rem")
    p.add_argument("vault")
    p.add_argument("--minutes", type=float, default=None)
    sub.add_parser("memories")
    p = sub.add_parser("import")
    p.add_argument("vault")
    p.add_argument("projects", nargs="+")
    sub.add_parser("people")
    p = sub.add_parser("invite")
    p.add_argument("--name", default="")
    p.add_argument("--admin", action="store_true")
    p.add_argument("--role", action="append", default=[], metavar="VAULT=ROLE")
    p.add_argument("--reset", metavar="NAME")
    p.add_argument("--base", default="", help="the hub's LAN address, such as https://cortex.example.com")
    a = ap.parse_args(argv)

    if a.cmd in ("people", "invite"):
        return people(a)

    if a.cmd == "list":
        seen = set()
        for v in vaults().values():
            if v in seen:
                continue
            seen.add(v)
            m = cortex_mcp.VERSION_LINE.search((v / "_brain/scripts/brain_core.py").read_text(encoding="utf-8"))
            tok = "token" if cortex_mcp.token_path(v).is_file() else "no token yet"
            print(f"{v.name:28} engine v{m.group(1) if m else '?':8} {tok}")
        return 0
    if a.cmd == "new":
        dest = ROOT / a.folder
        if dest.exists():
            sys.exit(f"{dest} already exists")
        cmd = [sys.executable, str(ENGINE / "scripts/new_vault.py"), str(dest), "--agent", a.agent,
               "--owner", os.environ.get("CORTEX_OWNER", "the owner")]
        if a.name:
            cmd += ["--name", a.name]
        if a.overlay:
            src = ENGINE / "examples" / a.overlay
            if not src.is_dir():
                have = sorted(x.name for x in (ENGINE / "examples").iterdir()) if (ENGINE / "examples").is_dir() else []
                sys.exit(f"no example {a.overlay}; there are: {', '.join(have) or 'none'}")
            cmd += ["--from", str(src)]
        for flag, var in (("--git-name", "CORTEX_GIT_NAME"), ("--git-email", "CORTEX_GIT_EMAIL")):
            if os.environ.get(var):
                cmd += [flag, os.environ[var]]
        r = subprocess.run(cmd)
        if r.returncode == 0:
            cortex_mcp.ensure_token(dest)
            print(f"MCP token in {a.folder}/{cortex_mcp.TOKEN_IGNORE}")
            if a.memory:
                return import_into(dest, a.memory)
        return r.returncode
    if a.cmd == "brain":
        return engine(vault(a.vault), *a.args)
    if a.cmd == "doctor":
        targets = [vault(a.vault)] if a.vault else sorted(set(vaults().values()))
        return max([engine(v, "doctor") for v in targets] or [0])
    if a.cmd == "upgrade":
        import cortex_hub
        want = cortex_mcp.VERSION_LINE.search(
            (ENGINE / "template-vault/_brain/scripts/brain_core.py").read_text(encoding="utf-8")).group(1)
        lines = cortex_hub.upgrade_engines(ROOT, want) + cortex_hub.migrate_vaults(ROOT)
        print("\n".join(lines) or f"every vault already runs engine v{want}, its data on the current schema")
        return 0
    if a.cmd == "token":
        v = vault(a.vault)
        if a.rotate:
            cortex_mcp.token_path(v).parent.mkdir(parents=True, exist_ok=True)
            cortex_mcp.token_path(v).write_text(secrets.token_urlsafe(32) + "\n", encoding="utf-8")
        print(cortex_mcp.ensure_token(v))
        return 0
    if a.cmd == "commit":
        v, env = vault(a.vault), owner_env()
        if subprocess.run(["git", "-C", str(v), "rev-parse", "--git-dir"], capture_output=True).returncode != 0:
            sys.exit(f"{v.name} is not a git repository: create vaults with `new`, which makes one")
        cortex_mcp.fix_filemode(v)
        subprocess.run(["git", "-C", str(v), "add", "-A"], check=True)
        return subprocess.run(["git", "-C", str(v), "commit", "-m", a.message], env=env).returncode
    if a.cmd == "precommit":
        return engine(vault(a.vault), "precommit")
    if a.cmd == "pack":
        import packs
        if a.action == "list":
            return packs.main(["list"])
        if not a.vault:
            sys.exit(f"pack {a.action} <vault>")
        return packs.main([a.action, str(vault(a.vault)), *a.args])
    if a.cmd == "skill":
        import skills
        args = [a.action, a.name if a.action == "export" else str(vault(a.name)), *([a.skill] if a.skill else [])]
        if a.action in ("build", "export"):
            if not a.target:
                sys.exit(f"skill {a.action} needs --target")
            args += ["--target", a.target, "--out", a.out or str(ROOT / ".cortex-skills" / a.target)]
            args += ["--split"] * a.split + ["--dry-run"] * a.dry_run
        return skills.main(args)
    if a.cmd == "memories":
        import cortex_hub
        found = cortex_hub.memory_folders()
        for m in found:
            print(f"{m['notes']:3} notes  {m['label']:30}  {m['id']}")
        if not found:
            print(f"no Claude Code memory under {cortex_hub.MEMORY_ROOT} (CORTEX_CLAUDE_PROJECTS in .env)")
        return 0
    if a.cmd == "import":
        return import_into(vault(a.vault), a.projects)
    if a.cmd == "ideas":
        import hub_settings
        v = vault(a.vault)
        if a.min_count is not None:
            print(hub_settings.save(v, {"ideas_min_count": a.min_count}))
        try:
            print(hub_settings.find_ideas(v))
        except (ValueError, RuntimeError) as e:
            sys.exit(str(e))
        return 0
    if a.cmd == "rem":
        import hub_rem
        v = vault(a.vault)
        res = hub_rem.dream(v, a.minutes if a.minutes is not None else float(hub_rem.settings(v)["rem_budget_minutes"]))
        print(f"rem {v.name}: {res['result']}")
        return 0 if res.get("done") or res["result"].startswith("dreamed") else 1
    return 2


if __name__ == "__main__":
    sys.exit(main())
