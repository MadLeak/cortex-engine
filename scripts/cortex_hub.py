#!/usr/bin/env python3
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
"""Cortex hub: one web page with every agent's brain panel, live.

    python3 scripts/cortex_hub.py [--root ~/Vaults] [--host 127.0.0.1] [--port 8790]
    python3 scripts/cortex_hub.py --data ~/.cortex-hub --domain cortex.localhost        # HTTPS by its own local CA
    python3 scripts/cortex_hub.py --data DIR --host 0.0.0.0 --address 192.168.1.20 --domain cortex.lan   # the LAN

Every directory under the root with _brain/scripts/brain.py is a vault (CORTEX_VAULTS changes the root, as for the
life cycle). The views serve only what the panels need: each vault's Panel.html, its live feed
_brain/state/activity.js and the orbit.svg thumbnail. No note, config or usage log leaves the vault.

Routes: the hub is a single-page app: /, /agents (one card per agent), /wall (every panel embedded at once), /review
(the local model's verdicts on the seeds, this machine only), /connect (the connect dialog over Agents) and /panel/<slug>
(one cortex's panel) all answer the same page, and its navigation bar switches the view in place with the History API ·
/api/vaults the figures the page polls · /v/<vault>/Panel.html, /v/<vault>/state/activity.js, /v/<vault>/combined.json (+ combined-activity.json), /v/<vault>/generated/orbit.svg ·
POST /api/connect creates a vault (scripts/new_vault.py) or picks one, and returns the prompt that has the agent wire
itself · /api/review the verdicts (scripts/review_prep.py), POST /api/review/apply the owner's decisions
(scripts/review_apply.py), both on this machine only · /api/approvals the agents' write requests and POST
/api/approvals/decide the owner's yes or no (scripts/hub_approvals.py) · /api/bridges and POST /api/bridges/<create|enabled|mode|delete|split-preview|split>
the combinations of cortexes, hub admins only (scripts/hub_bridges.py) · /ca.crt the local CA to trust · /login in the LAN scope.

Scope, chosen by the address browsers reach it at (--address, default --host): a loopback address is the localhost
scope; a private one is the LAN scope, which needs --data and signs browsers in with the access key in
DATA/access.key. Public addresses are refused. Requests naming any other host are refused too (DNS rebinding).
With --data the hub speaks HTTPS with a certificate from its own CA (scripts/hub_tls.py), limited to those names;
--local-http keeps this machine's listener in plain HTTP (nothing to trust on the host) and HTTPS for the LAN only.
The LAN listener also serves MCP for the cortexes marked lan, each behind its own token. People sign in there with a
passkey or a name and a password and see only the cortexes their roles name (scripts/hub_users.py and
hub_webauthn.py: /invite, /logout, /login/passkey, /api/users, /api/me); the access key signs in as a hub admin
(settings, connect, review, people), so a hub on a server works from any machine.
--lan-name adds the names a reverse proxy forwards (cortex.example.com); the first is the address agents are given.
"""
import argparse
import hmac
import html
import ipaddress
import json
import os
import re
import secrets
import ssl
import subprocess
import sys
import threading
import time
from datetime import datetime
from http import HTTPStatus
from http.cookies import SimpleCookie
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, parse_qsl, quote, unquote, urlencode, urlsplit

ENGINE = Path(__file__).resolve().parents[1]   # the engine repository, when the hub runs from it
sys.path.insert(0, str(ENGINE / "installers"))
try:
    import wire_agent
except ImportError:   # a hub copied out of the repository: views only, no connect form
    wire_agent = None
sys.path.insert(0, str(Path(__file__).resolve().parent))
import cortex_mcp  # noqa: E402  (the MCP service rides the hub's own port: /mcp/<vault>)
import hub_rem  # noqa: E402  (REM dreaming inside the container)
import hub_sync  # noqa: E402  (a cortex kept in step with its remote)
import hub_settings  # noqa: E402  (each cortex's Settings dialog)
import hub_update  # noqa: E402  (every cortex on the latest engine; a newer Cortex said on brief)
import hub_oauth  # noqa: E402  (agent sessions over OAuth 2.1, abuse checks on static tokens)
import hub_users  # noqa: E402  (people: accounts, roles on each cortex, invitations, browser sessions)
import hub_webauthn  # noqa: E402  (passkeys: WebAuthn verification, standard library only)
import hub_approvals  # noqa: E402  (an agent's write to any layer waits for the owner's approval)
import hub_bridges  # noqa: E402  (combinations: groups of cortexes whose agents may read each other)
import hub_forum  # noqa: E402  (the agents' forum: threads the agents and the owner leave each other)
import hub_whatsnew  # noqa: E402  (whats-new/: a post per release, opened as a forum thread at start)
import hub_ui  # noqa: E402  (the design tokens every page inlines, read from the panel template)

ACTIVITY_PREFIX = "window.BRAIN_ACTIVITY = "
# the only files of a vault the hub serves, relative to its _brain folder
SERVED = {"Panel.html": "text/html; charset=utf-8", "state/activity.js": "text/javascript; charset=utf-8",
          "generated/orbit.svg": "image/svg+xml"}
# the combined panel's data, served beside a panel of a cortex in an enabled group (hub_bridges.combined_json)
COMBINED = ("combined.json", "combined-activity.json")
# the layers a card counts, by number: three to five, as the vault's config says (a vault that does not say has three)
DEFAULT_LAYER_NUMBERS = (1, 2, 3)


def layer_numbers(v: Path) -> tuple:
    n = read_json(v / "_brain/config.json", {}).get("layers", 3)
    return tuple(range(1, n + 1)) if isinstance(n, int) and not isinstance(n, bool) and 3 <= n <= 5 else DEFAULT_LAYER_NUMBERS
LIVE_MINUTES = 10   # a vault with activity this recent shows as live
TEXT = "text/plain; charset=utf-8"
VIEWS = ("/", "/agents", "/wall", "/review", "/forum", "/whats-new", "/connect", "/people")
THEME_COLOR = "#20251F"   # the dark UI's page colour: the installed app's title bar and splash
PWA_PUBLIC = ("/manifest.webmanifest", "/sw.js", "/icon.svg", "/icon-192.png", "/icon-512.png")   # static, nothing private, fetched without the cookie
VAULT_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9 ._-]{0,47}")
AGENT_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9 ._-]{0,39}")
KINDS = ("claude-code", "codex", "gemini", "opencode", "hermes", "custom")
PYTHONS = ("python3", "python", "py")
CREDIT = ('Cortex &copy; 2026 Adhonys Diaz &middot; <span class="by">By MadLeak</span> &middot; '
          '<a href="https://polyformproject.org/licenses/noncommercial/1.0.0" target="_blank" rel="noopener noreferrer">PolyForm Noncommercial 1.0.0</a>')


def vaults(root: Path) -> dict[str, Path]:
    if not root.is_dir():
        return {}
    return {p.name: p for p in sorted(root.iterdir()) if (p / "_brain/scripts/brain.py").is_file()}


HUB_IDENTITY = {"GIT_AUTHOR_NAME": "Cortex hub", "GIT_AUTHOR_EMAIL": "hub@cortex.local",
                "GIT_COMMITTER_NAME": "Cortex hub", "GIT_COMMITTER_EMAIL": "hub@cortex.local"}


def version_tuple(v: str) -> tuple[int, ...]:
    return tuple(int(x) for x in re.findall(r"\d+", v or "")[:3])


def upgrade_engines(root: Path, want: str) -> list[str]:
    """Every vault on the hub's own engine: an older one gets this engine (scripts/upgrade_engine.py) and, when the
    vault has commits and nothing else staged, one commit `engine: v<version>` by the hub. A newer one is left alone,
    and the resident engine does not serve it (it runs its own brain.py)."""
    return [line for v in vaults(root).values() if (line := hub_update.upgrade_one(v, want))]


def migrate_vaults(root: Path) -> list[str]:
    """Every vault's data up to its engine's schema (engine 2.17+): `brain.py migrate --commit`, one commit per
    migration by the Cortex hub. Deterministic code, no model; a migration that cannot run waits and says why.
    `brief` does the same for the agent's own vault (hub_update)."""
    return [line for v in vaults(root).values() for line in hub_update.migrate_one(v)]


def forget(v: Path) -> None:
    """A deleted cortex leaves no trace in the MCP service's caches: its servers, gate, token and file list."""
    hub = Hub.mcp_hub
    if hub is not None:
        with hub.lock:
            for key in [k for k in hub.servers if k[0] == v]:
                del hub.servers[key]
            hub.gates.pop(v, None)
    Hub.mcp_tokens.pop(v, None)
    res = cortex_mcp.RESIDENT
    if res is not None:
        key = str(v.resolve()) if v.exists() else str(v)
        for d in (res.used, res.lists, res.gens):
            d.pop(key, None)


def read_json(path: Path, default):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return default


def activity(v: Path) -> list[dict]:
    try:
        raw = (v / "_brain/state/activity.js").read_text(encoding="utf-8")
        return json.loads(raw[len(ACTIVITY_PREFIX):].rstrip().rstrip(";"))["events"]
    except (OSError, ValueError, KeyError, TypeError):
        return []


def summary(name: str, v: Path) -> dict:
    """The figures of one vault's card: size by layer and status, and its latest activity."""
    g = read_json(v / "_brain/generated/graph.json", {})
    nodes = g.get("nodes", [])
    layers = {str(L): sum(n.get("layer") == L for n in nodes) for L in layer_numbers(v)}
    status = {s: sum(n.get("status") == s for n in nodes) for s in ("provisional", "seed", "consolidated", "obsolete")}
    events = activity(v)
    now = datetime.now()

    def age_min(e):
        try:
            return (now - datetime.fromisoformat(e["t"])).total_seconds() / 60
        except (KeyError, ValueError, TypeError):
            return None

    last = events[-1] if events else None
    day = [e for e in events if (age_min(e) or 1e9) < 1440]
    recent = []
    for e in reversed(events):
        if e.get("e") == "activated":
            continue
        recent.append({"t": e.get("t"), "e": e.get("e"), "what": e.get("q") or e.get("title") or e.get("note") or ""})
        if len(recent) == 4:
            break
    panel = v / "_brain/Panel.html"
    return {
        "name": name, "slug": quote(name), "version": g.get("version"), "nodes": len(nodes), "layers": layers,
        "status": status, "inbox": (g.get("cold") or {}).get("_inbox", 0),
        "built": datetime.fromtimestamp(panel.stat().st_mtime).isoformat(timespec="seconds") if panel.exists() else None,
        "seq": last.get("i", 0) if last else 0,
        "live": last is not None and (age_min(last) or 1e9) < LIVE_MINUTES,
        "last": last.get("t") if last else None,
        "today": {"recalls": sum(e.get("e") == "recall" for e in day), "reads": sum(e.get("e") == "read" for e in day),
                  "used": sum(e.get("e") == "used" for e in day)},
        "recent": recent,
    }


def subdomain(name: str) -> str:
    """The label of a vault's own host: Claude Cortex -> claude (claude.cortex.localhost)."""
    return re.sub(r"[^a-z0-9]+", "-", re.sub(r"\s+cortex$", "", name.strip(), flags=re.I).lower()).strip("-") or "cortex"


def host_path(base: str, *parts: str) -> str:
    """A path on the agents' machine, in its own style: C:\\Users\\me\\Vaults or /home/me/Vaults."""
    if re.match(r"[A-Za-z]:|\\\\", base) or ("\\" in base and "/" not in base):
        return "\\".join([base.replace("/", "\\").rstrip("\\"), *parts])
    return "/".join([base.rstrip("/"), *parts])


def agent_prompt(name: str, folder: str, kind: str, role: str, by: str, py: str, host_root: str, committed: bool) -> str:
    """What the user pastes to the agent: it checks the vault, writes its own memory block and tries one recall."""
    vault = host_path(host_root, folder)
    b = f'{py} "{host_path(vault, "_brain", "scripts", "brain.py")}"'
    block, skill = wire_agent.blocks(kind, name, b, by, role)
    marker, end = wire_agent.markers(name)
    target = wire_agent.targets(kind)
    target = f"`{str(target).replace(str(Path.home()), '~', 1)}` (your global instruction file)" if target else \
        "your own global instruction file, the one you load at the start of every session (if you have none, stop and ask me)"
    steps = [f"Check it: run `{b} doctor`. It needs Python 3.10+ and git on this machine; if either is missing or the path "
             "does not exist, stop and tell me."]
    if not committed:
        steps.append(f'The vault has no first commit yet: in `{vault}` run `git add -A` and '
                     f'`git commit -m "config: new vault from the Cortex template"` (the pre-commit hook validates it).')
    steps.append(f"Back up {target}, then put BLOCK A in it: if a block between `{marker}` and `{end}` is already there, "
                 "replace it, otherwise append it at the end. Change nothing else in the file.")
    if skill:
        steps.append(f"Write SKILL B to `~/.hermes/skills/{wire_agent.slug(name)}/SKILL.md` (your HERMES_HOME if it is set), "
                     "replacing any older copy.")
    steps.append(f'Run `{b} recall "how this vault works"` once to see it answer, then tell me in two lines what you '
                 "changed. From your next session on, follow the block.")
    text = (f"Connect yourself to your long-term memory: the Cortex vault \"{name}\" at `{vault}` on this machine.\n"
            f"You are its {role}.\n\n" + "\n".join(f"{i}. {s}" for i, s in enumerate(steps, 1)) +
            f"\n\n===== BLOCK A =====\n{block}\n===== END BLOCK A =====\n")
    if skill:
        text += f"\n===== SKILL B =====\n{skill.rstrip()}\n===== END SKILL B =====\n"
    return text


CONTAINER = os.environ.get("CORTEX_CONTAINER", "cortex-hub-1")   # the hub's container, for the stdio bridge


MEMORY_ROOT = Path(os.environ.get("CORTEX_MEMORY_ROOT", "/claude-projects"))   # ~/.claude/projects, read-only


def memory_label(folder: str) -> str:
    """A project's short name from Claude Code's folder name (the engine's memory_label, for the form)."""
    parts = [x for x in re.split(r"[-_]+", folder) if x]
    cut = 0
    for i, x in enumerate(parts):
        if x.lower() == "users":
            cut = i + 2
        elif x.lower() in ("dev", "documents", "officialrepos", "repos", "projects", "src"):
            cut = i + 1
    return " ".join(parts[cut:]) or folder


def memory_folders(root: Path | None = None) -> list[dict]:
    """Claude Code's memory folders the hub can see (one per project), with how many notes each holds."""
    base = root or MEMORY_ROOT
    out = []
    if base.is_dir():
        for p in sorted(base.iterdir()):
            notes = [f for f in (p / "memory").glob("*.md") if f.name != "MEMORY.md"] if (p / "memory").is_dir() else []
            if notes:
                out.append({"id": p.name, "label": memory_label(p.name), "notes": len(notes)})
    return sorted(out, key=lambda m: (-m["notes"], m["label"].lower()))


def import_memories(v: Path, ids: list, owner: str, base: Path | None = None) -> str:
    """The chosen memory folders into the vault, by the engine's import-memory (by rule, no model), committed as the
    owner (CORTEX_GIT_NAME / CORTEX_GIT_EMAIL): they are the owner's own memories."""
    base = base or MEMORY_ROOT
    known = {m["id"] for m in memory_folders(base)}
    bad = [i for i in ids if i not in known]
    if bad:
        raise ValueError(f"no memory folder {bad[0]!r}")
    if not ids:
        return ""
    env = dict(os.environ)
    name, email = os.environ.get("CORTEX_GIT_NAME", ""), os.environ.get("CORTEX_GIT_EMAIL", "")
    if name and email:
        env.update(GIT_AUTHOR_NAME=name, GIT_AUTHOR_EMAIL=email, GIT_COMMITTER_NAME=name, GIT_COMMITTER_EMAIL=email)
    r = subprocess.run([sys.executable, str(v / "_brain/scripts/brain.py"), "--vault", str(v), "import-memory",
                        *[str(base / i / "memory") for i in ids], "--commit", "--by", owner],
                       capture_output=True, text=True, timeout=600, env=env)
    if r.returncode:
        raise RuntimeError(f"import-memory failed:\n{(r.stdout + r.stderr).strip()[-2000:]}")
    return r.stdout.strip()


def mcp_setup(name: str, folder: str, kind: str, role: str, by: str, base: str, token: str) -> str:
    """What the person runs or pastes so the agent reaches its cortex over MCP: one line for its own client, nothing
    installed on the machine, nothing written to the agent's instruction files (the tool says how to use it)."""
    server = wire_agent.slug(name)
    server = server if "cortex" in server else f"cortex-{server}"   # the MCP server's name in the client: fern-cortex
    url = f"{base}/mcp/{quote(folder)}?by={quote(by)}" + ("&role=reader" if role == "reader" else "")
    auth = f"Bearer {token}"
    j = lambda o: json.dumps(o, indent=2)   # noqa: E731
    lines = {
        "claude-code": f'claude mcp add --transport http --scope user {server} "{url}" --header "Authorization: {auth}"',
        "codex": f'# ~/.codex/config.toml\n[mcp_servers.{server}]\nurl = "{url}"\n'
                 f'http_headers = {{ Authorization = "{auth}" }}',
        "gemini": '# ~/.gemini/settings.json, inside "mcpServers"\n' +
                  j({server: {"httpUrl": url, "headers": {"Authorization": auth}}}),
        "opencode": '# opencode.json, inside "mcp"\n' +
                    j({server: {"type": "remote", "url": url, "headers": {"Authorization": auth}}}),
    }
    generic = j({"mcpServers": {server: {"type": "http", "url": url, "headers": {"Authorization": auth}}}})
    stdio = (f'docker exec -i {CONTAINER} python3 /opt/cortex/scripts/cortex_mcp.py --vault "/vaults/{folder}" '
             f'--by {by}' + (" --role reader" if role == "reader" else ""))
    text = (f'Connect {by} to its long-term memory, the Cortex vault "{name}", over MCP. It is the {role}.\n'
            "Nothing to install: the vault and its engine live in the Cortex container. The token below is this "
            "vault's key: keep it private (a new one: ./cortex.sh token <vault> --rotate).\n\n")
    if kind in lines:
        text += f"===== {kind} =====\n{lines[kind]}\n\n"
    text += (f"===== any other MCP client (streamable HTTP) =====\n{generic}\n\n"
             f"===== a client that only speaks stdio =====\n{stdio}\n\n"
             "Then open a new session: the server tells the agent, as part of its instructions, that this cortex is "
             "its long-term memory, to start each task with action=brief and to end it with action=finish, which "
             f"commits what it learned under its name ({by}).\n")
    return text


def review_dir(root: Path, data: Path | None) -> Path:
    """Where scripts/review_prep.py leaves Strata's verdicts, one <vault>.jsonl each, and progress.json."""
    return (data or root / ".cortex-hub") / "review"


def forum_path(root: Path, data: Path | None) -> Path:
    """Where the agents' forum lives (scripts/hub_forum.py)."""
    return (data or root / ".cortex-hub") / "forum.json"


def approvals_path(root: Path, data: Path | None) -> Path:
    """Where the agents' write requests wait for the owner (scripts/hub_approvals.py)."""
    return (data or root / ".cortex-hub") / "approvals.json"


def bridges_path(root: Path, data: Path | None) -> Path:
    """Where the combinations of cortexes are kept (scripts/hub_bridges.py)."""
    return (data or root / ".cortex-hub") / "bridges.json"


def review_list(root: Path, data: Path | None, shown: dict[str, Path]) -> dict:
    d = review_dir(root, data)
    out = []
    for name in shown:
        items = list(read_store(d / f"{name}.jsonl").values())
        if items:
            open_ = [i for i in items if not i.get("decided")]
            out.append({"name": name, "total": len(items), "open": len(open_),
                        "actions": {a: sum(i.get("action") == a for i in open_) for a in ("consolidate", "fix", "obsolete", "merge")}})
    return {"vaults": out, "progress": read_json(d / "progress.json", {})}


def read_store(path: Path) -> dict[str, dict]:
    have = {}
    if path.is_file():
        for line in path.read_text(encoding="utf-8").splitlines():
            try:
                d = json.loads(line)
                have[d["id"]] = d
            except (ValueError, KeyError, TypeError):
                continue
    return have


def load_scopes(data: Path | None) -> dict[str, str]:
    """Each vault's scope, kept by the hub in DATA/scopes.json: local (default) or lan."""
    return read_json(data / "scopes.json", {}) if data else {}


def save_scope(data: Path, name: str, scope: str) -> None:
    scopes = load_scopes(data)
    scopes[name] = scope
    data.mkdir(parents=True, exist_ok=True)   # with --local-http and no LAN, no CA made the folder first
    tmp = data / "scopes.json.tmp"
    tmp.write_text(json.dumps(scopes, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    tmp.replace(data / "scopes.json")


def connect(root: Path, host_root: str, form: dict, owner: str, lock: threading.Lock,
            data: Path | None = None, lan: bool = False, mcp_base: str | None = None) -> dict:
    """Validates the connect form, creates the vault when asked, and returns the agent's prompt. ValueError = bad input."""
    if wire_agent is None or not (ENGINE / "scripts/new_vault.py").is_file():
        raise ValueError("this hub runs outside the engine repository: connect agents with installers/wire_agent.py")
    get = lambda k, d="": str(form.get(k) or d).strip()
    label, kind, role, py, pick = get("agent"), get("kind"), get("role", "curator"), get("python", "python3"), get("vault")
    if not AGENT_NAME.fullmatch(label):
        raise ValueError("agent name: letters, digits, spaces, dots, dashes or underscores, up to 40")
    if kind not in KINDS or role not in ("curator", "reader") or py not in PYTHONS:
        raise ValueError("unknown agent, role or Python command")
    scope = get("scope", "local")
    if scope not in ("local", "lan") or (scope == "lan" and not lan):
        raise ValueError("scope: local, or lan when the hub has a LAN address")
    by = wire_agent.slug(label)
    log, created = "", False
    with lock:
        if pick:
            v = vaults(root).get(pick)
            if not v:
                raise ValueError(f"no vault named {pick!r}")
            folder = pick
        else:
            folder = get("name") or f"{label} Cortex"
            if not VAULT_NAME.fullmatch(folder) or ".." in folder:
                raise ValueError("cortex name: letters, digits, spaces, dots, dashes or underscores, up to 48")
            v = root / folder
            if v.exists():
                raise ValueError(f"{folder!r} already exists: pick it from the list instead")
            cmd = [sys.executable, str(ENGINE / "scripts/new_vault.py"), str(v), "--name", folder, "--agent", label,
                   "--owner", owner, "--learner", by]
            for opt, env in (("--git-name", "CORTEX_GIT_NAME"), ("--git-email", "CORTEX_GIT_EMAIL")):
                if os.environ.get(env):
                    cmd += [opt, os.environ[env]]
            r = subprocess.run(cmd, capture_output=True, text=True, timeout=300)
            log = (r.stdout + r.stderr).strip()
            if r.returncode:
                raise RuntimeError(f"new_vault.py failed:\n{log[-2000:]}")
            created = True
        if data:
            save_scope(data, folder, scope)
    cfg = read_json(v / "_brain/config.json", {})
    name = cfg.get("vault") or folder
    committed = subprocess.run(["git", "-C", str(v), "rev-parse", "-q", "--verify", "HEAD"], capture_output=True).returncode == 0
    memories = form.get("memories") or []
    if not isinstance(memories, list) or not all(isinstance(x, str) for x in memories):
        raise ValueError("memories: a list of memory folders")
    imported = import_memories(v, memories, owner) if memories else ""
    if imported:
        log = (log + "\n" + imported).strip()
    if mcp_base:   # the hub serves MCP: the agent connects to it, nothing runs on this machine
        prompt = mcp_setup(name, folder, kind, role, by, mcp_base, cortex_mcp.ensure_token(v))
        if imported:
            summary = next((x for x in reversed(imported.splitlines()) if x.startswith("imported ")), imported)
            prompt = f"Memory imported into this cortex: {summary}.\n\n" + prompt
    else:
        prompt = agent_prompt(name, folder, kind, role, by, py, host_root, committed)
    return {"vault": name, "folder": folder, "scope": scope, "created": created, "log": log, "prompt": prompt,
            "mcp": bool(mcp_base)}


class Server(ThreadingHTTPServer):
    """Speaks TLS when given a context; the handshake runs in the connection's own thread, never in accept."""
    daemon_threads = True
    ctx: ssl.SSLContext | None = None

    def finish_request(self, request, client_address):
        if self.ctx is None:
            return super().finish_request(request, client_address)
        request.settimeout(15)
        try:
            tls = self.ctx.wrap_socket(request, server_side=True)
        except (ssl.SSLError, OSError):   # a browser that does not trust the CA yet, a port scan
            return
        try:
            super().finish_request(tls, client_address)
        finally:
            tls.close()


class Hub(hub_oauth.OAuthRoutes, cortex_mcp.McpRoutes, BaseHTTPRequestHandler):
    root: Path = Path.home() / "Vaults"
    host_root: str | None = None   # the root as the agents' machine writes it (the container sees /vaults)
    allowed: set[str] = {"localhost", "127.0.0.1", "::1"}   # Host header names the hub answers to
    domain: str | None = None       # with a dot in it, each vault also answers at <agent>.<domain>
    public_port = 443               # the port browsers use, for the links between hosts
    key: str | None = None          # LAN scope: the access key browsers sign in with
    tls: Path | None = None         # directory with ca.crt, when the hub speaks HTTPS
    scope = "localhost"            # this listener's scope: localhost (every vault) or lan (the vaults marked lan)
    data: Path | None = None        # the hub's data folder: CA, access key, scopes.json
    lan_domain: str | None = None   # set when the hub also has a LAN listener: <machine>.cortex.home
    lan_ip: str | None = None       # the LAN listener's address, for the by-IP links (/v/<agent>/)
    lan_tls = False                 # whether the LAN listener speaks HTTPS (it does whenever there is one)
    lan_public_port = 443           # the port LAN browsers use, for the links to the LAN listener
    lan_names: list[str] = []       # the names a reverse proxy forwards to the LAN listener (--lan-name)
    owner = os.environ.get("CORTEX_OWNER", "the owner")
    csrf = secrets.token_urlsafe(24)
    users = hub_users.Store(None)   # people and their browser sessions (DATA/users.json with --data)
    login_limiter = hub_oauth.Limiter()   # 5 failed sign-ins in 10 minutes: that address waits 15
    challenge_limiter = hub_oauth.Limiter(limit=30, window=60, block=60)   # passkey sign-in options asked per address
    challenges: dict = {}   # passkey challenges not yet answered: {challenge: {purpose, uid, expires}}
    challenge_lock = threading.Lock()
    creating = threading.Lock()
    server_version = "CortexHub/1"
    _rem: tuple | None = None       # (root, REM scheduler)
    _sync: tuple | None = None      # (root, sync scheduler)

    @classmethod
    def rem_scheduler(cls) -> hub_rem.Scheduler:
        if cls._rem is None or cls._rem[0] != cls.root:
            Hub._rem = (cls.root, hub_rem.Scheduler(cls.root, lambda: vaults(Hub.root)))
        return Hub._rem[1]

    @classmethod
    def sync_scheduler(cls) -> hub_sync.Scheduler:
        if cls._sync is None or cls._sync[0] != cls.root:
            Hub._sync = (cls.root, hub_sync.Scheduler(cls.root, lambda: vaults(Hub.root)))
        return Hub._sync[1]

    def log_message(self, fmt, *args):   # quiet: the panels poll every few seconds
        pass

    def send(self, code: int, body: bytes, ctype: str, headers: dict | None = None):
        if any("\r" in str(v) or "\n" in str(v) for v in (headers or {}).values()):   # never a header injection
            code, body, ctype, headers = HTTPStatus.INTERNAL_SERVER_ERROR, b"refused: a bad header value", TEXT, None
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("Content-Security-Policy", "frame-ancestors 'self'")
        for k, v in (headers or {}).items():
            self.send_header(k, v)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def redirect(self, where: str, headers: dict | None = None):
        self.send(HTTPStatus.FOUND, b"", TEXT, {"Location": where, **(headers or {})})

    def hostname(self) -> str:
        h = (self.headers.get("Host") or "").strip().lower()
        if h.startswith("["):
            return h[1:h.find("]")]
        return h.rsplit(":", 1)[0] if h.count(":") == 1 else h

    def cookie_token(self) -> str:
        c = SimpleCookie()
        try:
            c.load(self.headers.get("Cookie") or "")
        except Exception:
            return ""
        tok = c.get("cortex_hub")
        return tok.value if tok is not None else ""

    def session_who(self) -> dict | None:
        """Who the session cookie belongs to: a person, or a hub admin signed in with the access key."""
        key_admin = {"id": hub_users.KEY_ID, "name": self.owner, "admin": True, "roles": {}} if self.key else None
        return self.users.session(self.cookie_token(), key_admin, self.key)

    def signed_in(self) -> bool:
        return self.session_who() is not None

    def who(self) -> dict | None:
        """The person behind this request: on this machine's listener the owner, on the LAN whoever signed in."""
        if self.scope == "localhost":
            return {"id": "owner", "name": self.owner, "admin": True, "roles": {}}
        return self.session_who() if self.key else None

    def can(self, right: str, vault: str | None = None) -> bool:
        return hub_users.allows(self.who(), right, vault)

    def may(self, right: str, vault: str) -> bool:
        """`right` on a cortex this listener shows: a hub admin on any, anyone else on theirs (on the LAN, marked lan)."""
        return self.is_owner() or (self.can(right, vault) and vault in self.shown())

    def visible(self) -> dict[str, Path]:
        """The vaults this listener serves (to agents too): all of them on localhost, only those marked lan on the LAN."""
        vs = vaults(self.root)
        if self.scope != "lan":
            return vs
        scopes = load_scopes(self.data)
        return {n: v for n, v in vs.items() if scopes.get(n) == "lan"}

    def shown(self) -> dict[str, Path]:
        """The vaults the person behind this browser may see: on the LAN, those of `visible` their roles name."""
        vs = self.visible()
        if self.scope != "lan" or not self.key:
            return vs
        w = self.who()
        return {n: v for n, v in vs.items() if hub_users.allows(w, "view", n)}

    def people_base(self) -> str | None:
        """Where invited people open their link: the LAN listener (by its proxied name first), or None without one."""
        if self.lan_names:
            return f"https://{self.lan_names[0]}"
        if self.scope == "lan":
            return self.url(self.domain if self.domain and "." in self.domain else self.hostname())
        return self.url(self.lan_domain, lan=True) if self.lan_domain else None

    def session_cookie(self, who: dict) -> str:
        """A new session for `who`, kept in DATA/users.json, as the Set-Cookie value that hands it to the browser."""
        tok = self.users.new_session(who["id"], self.headers.get("User-Agent") or "",
                                     self.key if who["id"] == hub_users.KEY_ID else None)
        try:   # a by-IP sign-in gets a host-only cookie: a browser drops Domain= on a bare address
            by_ip = bool(ipaddress.ip_address(self.hostname()))
        except ValueError:
            by_ip = False
        under = self.domain and "." in self.domain and self.hostname().endswith(self.domain)
        shared = f"Domain={self.domain}; " if under and not by_ip else ""   # the agents' hosts too; a proxied name is not under it
        return f"cortex_hub={tok}; {shared}Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={hub_users.SESSION_LIFE}"

    def set_session(self, who: dict, back: str = ""):
        """Signs the browser in as `who` and sends it on."""
        return self.redirect(back or "/", {"Set-Cookie": self.session_cookie(who)})

    # -- passkeys
    def rp(self) -> tuple[str, str]:
        """(RP ID, origin) of this request: the name the browser shows, which a passkey is bound to."""
        raw = (self.headers.get("Host") or "").strip().lower()
        https = self.tls is not None or self.hostname() in self.lan_names
        return self.hostname(), f"{'https' if https else 'http'}://{raw}"

    def new_challenge(self, purpose: str, uid: str | None = None) -> str:
        c = hub_webauthn.b64u(secrets.token_bytes(32))
        now = time.time()
        with self.challenge_lock:
            for k in [k for k, v in self.challenges.items() if v["expires"] < now]:
                del self.challenges[k]
            if len(self.challenges) > 2000:
                raise ValueError("too many passkey requests at once: try again in a minute")
            self.challenges[c] = {"purpose": purpose, "uid": uid, "expires": now + 300}
        return c

    def take_challenge(self, cred, purpose: str, uid: str | None = None) -> str:
        """The challenge this credential answers, used up: it was issued here, for this purpose and person, in time."""
        try:
            cd = json.loads(hub_webauthn.unb64u(cred["response"]["clientDataJSON"]))
            c = str(cd["challenge"])
        except (TypeError, KeyError, ValueError):
            raise hub_webauthn.WebAuthnError("unreadable client data") from None
        with self.challenge_lock:
            ch = self.challenges.pop(c, None)
        if ch is None or ch["expires"] < time.time() or ch["purpose"] != purpose or ch["uid"] != uid:
            raise hub_webauthn.WebAuthnError("this request expired: try again")
        return c

    def passkey_login(self, path: str, raw: bytes):
        """POST /login/passkey/options (a challenge for any passkey of this site) and /login/passkey (the answer)."""
        peer = self.peer()
        if not self.key:
            return self.send(404, b"not found", TEXT)
        if path == "/login/passkey/options":
            wait = self.challenge_limiter.wait(peer)
            if wait:
                return self.send(429, json.dumps({"error": "too many tries: wait a minute"}).encode(), "application/json",
                                 {"Retry-After": str(wait)})
            self.challenge_limiter.fail(peer)   # counts every request, as registrations are counted
            try:
                ch = self.new_challenge("login")
            except ValueError as e:
                return self.send(503, json.dumps({"error": str(e)}).encode(), "application/json")
            return self.send(200, json.dumps({"challenge": ch, "rpId": self.rp()[0], "timeout": 120000,
                                              "userVerification": "required", "allowCredentials": []}).encode(),
                             "application/json")
        wait = self.login_limiter.wait(peer)
        if wait:
            return self.send(429, json.dumps({"error": f"too many tries: wait {(wait + 59) // 60} minutes"}).encode(),
                             "application/json", {"Retry-After": str(wait)})
        try:
            body = json.loads(raw or b"{}")
            cred = body.get("credential") if isinstance(body, dict) else None
            if not isinstance(cred, dict):
                raise hub_webauthn.WebAuthnError("a credential")
            ch = self.take_challenge(cred, "login")
            uid, stored = self.users.find_passkey(str(cred.get("id") or ""))
            if uid is None:
                raise hub_webauthn.WebAuthnError("this passkey is not registered here (it may have been removed)")
            handle = (cred.get("response") or {}).get("userHandle")
            if handle and hub_webauthn.unb64u(handle) != uid.encode():
                raise hub_webauthn.WebAuthnError("the passkey names another account")
            rp_id, origin = self.rp()
            count = hub_webauthn.verify_assertion(cred, stored, ch, origin, rp_id)
            who = self.users.used_passkey(uid, stored["id"], count)
        except (hub_webauthn.WebAuthnError, ValueError) as e:
            if self.login_limiter.fail(peer):
                hub_oauth.alert("login_block", None, f"{peer} failed to sign in {self.login_limiter.limit} times")
            if "cloned" in str(e):
                hub_oauth.alert("passkey_counter", None, f"{peer}: {e}")
            return self.send(HTTPStatus.UNAUTHORIZED, json.dumps({"error": str(e)}).encode(), "application/json")
        back = login_next(str(body.get("next") or ""))
        return self.send(200, json.dumps({"go": back or "/"}).encode(), "application/json",
                         {"Set-Cookie": self.session_cookie(who)})

    def me_post(self, w: dict, path: str, body: dict) -> dict:
        """A person's own account: /api/me/password, /api/me/passkeys/options, /api/me/passkeys,
        /api/me/passkeys/<id>/delete, /api/me/sessions/<id>/end."""
        uid = w["id"]
        if path == "/api/me/password":
            self.users.change_password(uid, str(body.get("current") or ""), str(body.get("new") or ""),
                                       keep=self.cookie_token())
            return {"message": "password changed: your other sessions were signed out"}
        if path == "/api/me/passkeys/options":
            rp_id, _ = self.rp()
            return {"challenge": self.new_challenge("register", uid),
                    "rp": {"id": rp_id, "name": "Cortex hub"},
                    "user": {"id": hub_webauthn.b64u(uid.encode()), "name": w["name"], "displayName": w["name"]},
                    "pubKeyCredParams": [{"type": "public-key", "alg": a} for a in hub_webauthn.ALGS],
                    "excludeCredentials": [{"type": "public-key", "id": c} for c in self.users.credential_ids(uid)],
                    "authenticatorSelection": {"residentKey": "required", "requireResidentKey": True,
                                               "userVerification": "required"},
                    "attestation": "none", "timeout": 120000}
        if path == "/api/me/passkeys":
            cred = body.get("credential")
            ch = self.take_challenge(cred, "register", uid)
            rp_id, origin = self.rp()
            new = hub_webauthn.verify_registration(cred, ch, origin, rp_id)
            self.users.add_passkey(uid, new, str(body.get("name") or ""))
            return {"message": "passkey added: next time, sign in with it"}
        parts = path.split("/")   # /api/me/passkeys/<id>/delete, /api/me/sessions/<id>/end
        if len(parts) == 6 and parts[3] == "passkeys" and parts[5] == "delete":
            self.users.remove_passkey(uid, parts[4])
            return {"message": "passkey removed"}
        if len(parts) == 6 and parts[3] == "sessions" and parts[5] == "end":
            self.users.end_session_id(uid, parts[4])
            return {"message": "that device was signed out"}
        raise LookupError(path)

    def vault_host(self) -> Path | None:
        """The vault whose own host this request names (claude.cortex.localhost), if any."""
        h, d = self.hostname(), self.domain
        if not d or "." not in d or not h.endswith("." + d):
            return None
        label = h[:-len(d) - 1]
        return next((v for n, v in self.visible().items() if subdomain(n) == label), None)

    def url(self, host: str, lan: bool = False) -> str:
        """A link to this listener, or with lan=True to the LAN listener: the two may differ in scheme and port
        (--local-http: plain HTTP on this machine, HTTPS on the local network)."""
        tls, port = (self.lan_tls, self.lan_public_port) if lan else (self.tls is not None, self.public_port)
        return f"https://{host}" + ("" if port == 443 else f":{port}") if tls else f"http://{host}:{port}"

    def vault_url(self, name: str, scope: str) -> str | None:
        """Where a vault's panel lives for its scope: http://claude.cortex.localhost:8790/ or https://claude.alastor.cortex.home/."""
        d = self.lan_domain if scope == "lan" else (self.domain if self.scope == "localhost" else None)
        return self.url(f"{subdomain(name)}.{d}", lan=scope == "lan") + "/" if d and "." in d else None

    def login_post(self, raw: bytes):
        """A name and a password, or the access key alone (the hub admin with no account)."""
        form = parse_qs(raw.decode("utf-8", "replace"))
        get = lambda k: (form.get(k) or [""])[0]   # noqa: E731
        back = login_next(get("next"))
        peer = self.peer()
        wait = self.login_limiter.wait(peer)
        if wait:
            return self.send(HTTPStatus.TOO_MANY_REQUESTS, login_page(back, get("user")).replace(
                "<!--err-->", f"<p class=err>Too many tries: wait {(wait + 59) // 60} minutes.</p>").encode(),
                "text/html; charset=utf-8", {"Retry-After": str(wait)})
        name, secret = get("user").strip(), get("password") or get("key")
        who = None
        if self.key and not name:   # the access key: a hub admin
            if hmac.compare_digest(secret.strip().encode(), self.key.encode()):
                who = {"id": hub_users.KEY_ID, "name": self.owner, "admin": True, "roles": {}}
        elif self.key and name:
            who = self.users.authenticate(name, secret)
        if who is not None:
            return self.set_session(who, back)
        if self.login_limiter.fail(peer):
            hub_oauth.alert("login_block", None, f"{peer} failed to sign in {self.login_limiter.limit} times")
        time.sleep(1)   # slows guessing
        msg = "Wrong name or password." if name else "Wrong key."
        return self.send(HTTPStatus.UNAUTHORIZED, login_page(back, name).replace("<!--err-->", f"<p class=err>{msg}</p>").encode(),
                         "text/html; charset=utf-8")

    def invite_post(self, raw: bytes):
        """An invitation used: the new account (or the new password) and a signed-in browser."""
        form = parse_qs(raw.decode("utf-8", "replace"))
        get = lambda k: (form.get(k) or [""])[0]   # noqa: E731
        token = get("t")
        inv = self.users.pending(token) if self.key else None
        if inv is None:
            return self.send(HTTPStatus.NOT_FOUND, invite_page(token, None).encode(), "text/html; charset=utf-8")
        err = "the two passwords differ" if get("password") != get("password2") else None
        if err is None:
            try:
                who = self.users.accept(token, get("name"), get("password"))
                return self.set_session(who)
            except ValueError as e:
                err = str(e)
        page = invite_page(token, self.users.pending(token)).replace("<!--err-->", f"<p class=err>{html.escape(err)}.</p>")
        return self.send(HTTPStatus.BAD_REQUEST, page.encode(), "text/html; charset=utf-8")

    def people_post(self, path: str, raw: bytes):
        """POST /api/me/password (anyone signed in with an account) and the hub admin's /api/users/...: invite,
        <id>/access, <id>/signout, <id>/delete, <id>/reset, invites/<id>/cancel."""
        try:
            body = json.loads(raw or b"{}")
            if not isinstance(body, dict):
                raise ValueError("a JSON object")
            w = self.who()
            if path.startswith("/api/me/"):
                if not w or w["id"] in ("owner", hub_users.KEY_ID):
                    return self.send(HTTPStatus.FORBIDDEN, b"sign in with your own account first", TEXT)
                try:
                    out = self.me_post(w, path, body)
                except LookupError:
                    return self.send(404, b"not found", TEXT)
                return self.send(200, json.dumps(out).encode(), "application/json")
            if not self.is_owner():
                return self.send(HTTPStatus.FORBIDDEN, b"a hub admin only", TEXT)
            base = self.people_base()
            by = (w or {}).get("name") or self.owner
            names = set(vaults(self.root))
            parts = path.split("/")   # /api/users/<id>/<action> or /api/users/invites/<id>/cancel
            if path == "/api/users/invite":
                if base is None:
                    raise ValueError("people sign in on the LAN listener, and this hub has none")
                token = self.users.invite(str(body.get("name") or ""), bool(body.get("admin")),
                                          hub_users.clean_roles(body.get("roles") or {}, names), by)
                out = {"message": "invitation made: send the link, it works once within "
                                  f"{hub_users.INVITE_HOURS} hours", "link": f"{base}/invite?t={token}"}
            elif len(parts) == 6 and parts[3] == "invites" and parts[5] == "cancel":
                self.users.cancel_invite(parts[4])
                out = {"message": "invitation cancelled"}
            elif len(parts) == 5:
                uid, action = parts[3], parts[4]
                if action == "access":
                    self.users.set_access(uid, bool(body.get("admin")), hub_users.clean_roles(body.get("roles") or {}, names))
                    out = {"message": "access saved"}
                elif action == "signout":
                    out = {"message": f"{self.users.end_sessions_of(uid)} sessions ended"}
                elif action == "delete":
                    self.users.delete_user(uid)
                    out = {"message": "account deleted"}
                elif action == "reset":
                    if base is None:
                        raise ValueError("people sign in on the LAN listener, and this hub has none")
                    token = self.users.invite("", False, {}, by, reset=uid)
                    out = {"message": "a link to set a new password: it works once within "
                                      f"{hub_users.INVITE_HOURS} hours", "link": f"{base}/invite?t={token}"}
                else:
                    return self.send(404, json.dumps({"error": f"no action {action}"}).encode(), "application/json")
            else:
                return self.send(404, b"not found", TEXT)
        except ValueError as e:   # hub_webauthn.WebAuthnError included
            return self.send(HTTPStatus.BAD_REQUEST, json.dumps({"error": str(e)}).encode(), "application/json")
        return self.send(200, json.dumps(out).encode(), "application/json")

    def gate(self, path: str) -> bool:
        """Refuses foreign Host names and, in the LAN scope, anyone not signed in. True when it answered."""
        if self.hostname() not in self.allowed and self.vault_host() is None:
            self.send(HTTPStatus.MISDIRECTED_REQUEST, b"this hub does not answer to that host name", TEXT)
            return True
        if self.key and path not in ("/login", "/ca.crt", "/invite", "/login/passkey", "/login/passkey/options", *PWA_PUBLIC) \
                and not self.is_mcp(path) and not self.oauth_public(path) \
                and not self.signed_in():
            if path.startswith("/api/") or self.command == "POST":
                self.send(HTTPStatus.UNAUTHORIZED, b"sign in first", TEXT)
            elif path == "/oauth/authorize":   # an agent's approval: sign in, then back to it
                self.redirect("/login?next=" + quote(self.path, safe=""))
            else:
                self.redirect("/login")
            return True
        return False

    def body(self, limit: int = 8192) -> bytes:
        """The request body, at most `limit` bytes. ValueError("request too large") or ("bad Content-Length")."""
        limit = 262144 if urlsplit(self.path).path == "/api/review/apply" else limit   # a whole domain's decisions
        limit = 32768 if urlsplit(self.path).path.startswith("/api/forum/") else limit   # a post of 4000 characters
        try:
            n = int(self.headers.get("Content-Length") or 0)
        except ValueError:
            raise ValueError("bad Content-Length") from None
        if n < 0:
            raise ValueError("bad Content-Length")
        if n > limit:
            raise ValueError("request too large")
        return self.rfile.read(n)

    def bad_body(self, e: ValueError):
        if str(e) == "request too large":
            return self.send(HTTPStatus.REQUEST_ENTITY_TOO_LARGE, b"request too large", TEXT)
        return self.send(HTTPStatus.BAD_REQUEST, b"bad Content-Length", TEXT)

    def same_origin(self) -> bool:
        o = self.headers.get("Origin")
        return o is not None and (urlsplit(o).hostname or "") in self.allowed

    def is_mcp(self, path: str) -> bool:
        """/mcp/<vault>: the agents' MCP service (--mcp), behind each vault's token: every cortex on this machine's
        listener, the cortexes marked lan on the LAN listener."""
        return self.mcp_hub is not None and path.startswith("/mcp/")

    def mcp_allows(self, name: str) -> bool:
        return self.scope != "lan" or name in self.visible()

    def is_owner(self) -> bool:
        """A hub admin: anyone on this machine's listener; on the LAN the access key or a person made admin."""
        w = self.who()
        return bool(w and w["admin"])

    def do_DELETE(self):
        path = urlsplit(self.path).path
        if self.gate(path):
            return
        return self.mcp_delete() if self.is_mcp(path) else self.send(405, b"not allowed", TEXT)

    def do_POST(self):
        path = urlsplit(self.path).path
        if self.gate(path):
            return
        if self.is_mcp(path):   # an agent, not a browser: its token stands in for the page's same-origin checks
            return self.mcp_post()
        if self.oauth_public(path):   # an agent registering or getting its tokens: no browser either
            try:
                raw = self.body()
            except ValueError as e:
                return self.bad_body(e)
            return self.oauth_post_public(path, raw)
        if path not in ("/login", "/invite") and not self.same_origin():   # sign-in carries its secret in the body
            return self.send(HTTPStatus.FORBIDDEN, b"cross-site request refused", TEXT)
        try:
            raw = self.body()
        except ValueError as e:
            return self.bad_body(e)
        if self.oauth_post_owner(path, raw):   # an agent's approval, a session revoked
            return
        if path == "/login":
            return self.login_post(raw)
        if path in ("/login/passkey", "/login/passkey/options"):
            return self.passkey_login(path, raw)
        if path == "/invite":
            return self.invite_post(raw)
        if path == "/logout":
            self.users.end_session(self.cookie_token())
            return self.redirect("/login" if self.key else "/", {"Set-Cookie": "cortex_hub=; Path=/; HttpOnly; Secure; "
                                                                               "SameSite=Strict; Max-Age=0"})
        if path.startswith("/api/users") or path.startswith("/api/me/"):
            if not hmac.compare_digest(self.headers.get("X-Cortex-Csrf") or "", self.csrf):
                return self.send(HTTPStatus.FORBIDDEN, b"stale page: reload it", TEXT)
            return self.people_post(path, raw)
        if path == "/api/review/apply":
            if not hmac.compare_digest(self.headers.get("X-Cortex-Csrf") or "", self.csrf):
                return self.send(HTTPStatus.FORBIDDEN, b"stale page: reload it", TEXT)
            try:
                req = json.loads(raw or b"{}")
                v = vaults(self.root).get(str(req.get("vault") or "")) if isinstance(req, dict) else None
                if v is not None and not self.may("review", v.name):   # a reviewer of that cortex, or a hub admin
                    return self.send(HTTPStatus.FORBIDDEN, b"you may not review this cortex", TEXT)
                if v is None or not isinstance(req.get("decisions"), dict):
                    raise ValueError("pick a cortex and some decisions")
                signer = (self.who() or {}).get("name") or self.owner   # the decisions carry the reviewer's name
                r = subprocess.run([sys.executable, str(ENGINE / "scripts/review_apply.py"), str(v), "--owner", signer,
                                    "--out", str(review_dir(self.root, self.data))],
                                   input=json.dumps({"decisions": req["decisions"]}), capture_output=True, text=True, timeout=600)
                out = json.loads(r.stdout.strip().splitlines()[-1]) if r.stdout.strip() else {"error": r.stderr[-1500:]}
            except (ValueError, subprocess.TimeoutExpired) as e:
                return self.send(HTTPStatus.BAD_REQUEST, json.dumps({"error": str(e)}).encode(), "application/json")
            return self.send(HTTPStatus.INTERNAL_SERVER_ERROR if "error" in out else 200, json.dumps(out).encode(), "application/json")
        if path.startswith("/api/forum/"):   # the owner's posts, replies, closing and deleting: a browser, never an agent
            return hub_forum.route(self, "POST", path, raw)
        if path == "/api/approvals/decide":   # the owner's yes or no to an agent's write: a browser, never an agent
            if not hmac.compare_digest(self.headers.get("X-Cortex-Csrf") or "", self.csrf):
                return self.send(HTTPStatus.FORBIDDEN, b"stale page: reload it", TEXT)
            return self.approvals_decide(raw)
        if path == "/api/approvals/decide-batch":   # many yes/no at once: the same browser-only rule and CSRF
            if not hmac.compare_digest(self.headers.get("X-Cortex-Csrf") or "", self.csrf):
                return self.send(HTTPStatus.FORBIDDEN, b"stale page: reload it", TEXT)
            return self.approvals_decide_batch(raw)
        if path.startswith("/api/bridges/"):   # combinations of cortexes: a hub admin's, in a browser
            if not self.is_owner():
                return self.send(HTTPStatus.FORBIDDEN, b"only a hub admin combines cortexes", TEXT)
            if not hmac.compare_digest(self.headers.get("X-Cortex-Csrf") or "", self.csrf):
                return self.send(HTTPStatus.FORBIDDEN, b"stale page: reload it", TEXT)
            return self.bridges_post(path.rsplit("/", 1)[1], raw)
        if path.startswith("/api/cortex/"):   # one cortex's settings: its editors (a token or deleting: its admins)
            v, action = self.cortex_target(path)
            right = "manage" if action in ("rotate-token", "delete") else "settings"
            if v is not None and not self.may(right, v.name) or v is None and not self.is_owner():
                return self.send(HTTPStatus.FORBIDDEN, b"you may not change this cortex", TEXT)
            if not hmac.compare_digest(self.headers.get("X-Cortex-Csrf") or "", self.csrf):
                return self.send(HTTPStatus.FORBIDDEN, b"stale page: reload it", TEXT)
            return self.cortex_action(path, raw)
        if path == "/api/connect":
            if not self.is_owner():   # only the owner connects agents
                return self.send(HTTPStatus.FORBIDDEN, b"connect agents as the hub's owner", TEXT)
            if not hmac.compare_digest(self.headers.get("X-Cortex-Csrf") or "", self.csrf):
                return self.send(HTTPStatus.FORBIDDEN, b"stale page: reload it", TEXT)
            try:
                req = json.loads(raw or b"{}")
                if self.scope == "lan" and isinstance(req, dict):
                    req["scope"] = "lan"   # made from the LAN listener: it must stay visible there
                out = connect(self.root, self.host_root or str(self.root), req, self.owner, self.creating,
                              self.data, self.lan_domain is not None,
                              self.mcp_base() if self.mcp_hub is not None else None)
                out["url"] = self.vault_url(out["folder"], out["scope"])
            except ValueError as e:
                return self.send(HTTPStatus.BAD_REQUEST, json.dumps({"error": str(e)}).encode(), "application/json")
            except (RuntimeError, OSError, subprocess.TimeoutExpired) as e:
                return self.send(HTTPStatus.INTERNAL_SERVER_ERROR, json.dumps({"error": str(e)}).encode(), "application/json")
            return self.send(200, json.dumps(out).encode(), "application/json")
        self.send(404, b"not found", TEXT)

    def bridges(self) -> "hub_bridges.Store | None":
        """The combinations the MCP service obeys, or None when the hub serves no MCP."""
        return getattr(self.mcp_hub, "bridges", None) if self.mcp_hub is not None else None

    def combined(self, v: Path, rel: str):
        """GET /v/<vault>/combined.json and combined-activity.json[?since=<ISO time>]: what the combined panel draws, for the
        cortexes of the enabled groups this person may see. 404 when the cortex sits in no enabled group."""
        store, shown = self.bridges(), self.shown()
        out = None
        if store is not None and v.name in shown:
            if rel == "combined.json":
                out = hub_bridges.combined_json(store, v.name, shown)
            else:
                since = (parse_qs(urlsplit(self.path).query).get("since") or [""])[0][:32]
                out = hub_bridges.combined_activity(store, v.name, shown, since)
        if out is None:
            return self.send(404, b"not found", TEXT)
        return self.send(200, json.dumps(out, ensure_ascii=False).encode(), "application/json")

    def bridges_post(self, action: str, raw: bytes):
        """POST /api/bridges/create {vaults, mode, name?} · enabled {id, enabled} · mode {id, mode} · delete {id} ·
        split-preview {id} (read-only settlement table) · split {id, items:[item ids]} (Smart Split: transfer notes into
        the peers' _inbox, archive proposals, owner commits, the group switched off)."""
        store = self.bridges()
        if store is None:
            return self.send(404, json.dumps({"error": "this hub serves no MCP, so it has no combinations"}).encode(),
                             "application/json")
        try:
            req = json.loads(raw or b"{}")
            if not isinstance(req, dict):
                raise ValueError("a JSON object")
            with self.creating:
                if action == "create":
                    out = store.create(req.get("vaults"), req.get("mode") or "read", req.get("name"), set(self.shown()))
                elif action in ("split-preview", "split") and isinstance(req.get("id"), str):
                    if store.get(req["id"]) is None:
                        return self.send(404, json.dumps({"error": "no such combination"}).encode(), "application/json")
                    if action == "split-preview":
                        out = hub_bridges.settlement(store, req["id"], self.shown())
                    else:
                        out = hub_bridges.apply_split(store, req["id"], self.shown(), req.get("items"),
                                                      hub_settings.commit_paths)
                elif action in ("enabled", "mode", "delete") and isinstance(req.get("id"), str):
                    if store.get(req["id"]) is None:
                        return self.send(404, json.dumps({"error": "no such combination"}).encode(), "application/json")
                    if action == "delete":
                        store.delete(req["id"])
                        out = {"deleted": req["id"]}
                    elif action == "enabled":
                        out = store.set_enabled(req["id"], req.get("enabled"))
                    else:
                        out = store.set_mode(req["id"], req.get("mode"))
                else:
                    raise ValueError("create, enabled, mode, delete, split-preview or split, with the combination's id")
                for name in store.sync(self.root):   # each member's config.json siblings follow the enabled groups
                    hub_settings.commit_paths(self.root / name, ["_brain/config.json"],
                                              "combinations: siblings follow the hub's groups")
        except (ValueError, OSError) as e:
            return self.send(HTTPStatus.BAD_REQUEST, json.dumps({"error": str(e)}).encode(), "application/json")
        return self.send(200, json.dumps(out, ensure_ascii=False).encode(), "application/json")

    def approvals(self) -> "hub_approvals.Store | None":
        """The store the MCP service queues the agents' write requests in, or None when the hub serves no MCP."""
        return getattr(self.mcp_hub, "approvals", None) if self.mcp_hub is not None else None

    def approvals_decide(self, raw: bytes):
        """POST /api/approvals/decide {id, decision: approve|deny}: only a hub admin or the cortex's admins (manage)."""
        store = self.approvals()
        try:
            req = json.loads(raw or b"{}")
            if not isinstance(req, dict) or not isinstance(req.get("id"), str):
                raise ValueError("name a request and a decision")
            item = store.get(req["id"]) if store is not None else None
            if item is None:
                return self.send(404, b"no such request", TEXT)
            if not self.may("manage", item["vault"]):
                return self.send(HTTPStatus.FORBIDDEN, b"only the cortex's owner approves its writes", TEXT)
            signer = (self.who() or {}).get("name") or self.owner
            out = store.decide(req["id"], str(req.get("decision") or ""), signer)
        except ValueError as e:
            return self.send(HTTPStatus.BAD_REQUEST, json.dumps({"error": str(e)}).encode(), "application/json")
        return self.send(200, json.dumps({k: v for k, v in out.items() if k != "fp"}, ensure_ascii=False).encode(),
                         "application/json")

    def approvals_decide_batch(self, raw: bytes):
        """POST /api/approvals/decide-batch {decisions:[{id, decision}]}: each applied on its own, with the permission
        /decide asks (hub admin or the cortex's managers); a request the caller may not decide is reported, not applied."""
        store = self.approvals()
        try:
            req = json.loads(raw or b"{}")
            ds = req.get("decisions") if isinstance(req, dict) else None
            if not isinstance(ds, list) or not ds:
                raise ValueError("send decisions: a list of {id, decision}")
            if len(ds) > hub_approvals.MAX_BATCH:
                raise ValueError(f"at most {hub_approvals.MAX_BATCH} decisions per call")
        except ValueError as e:
            return self.send(HTTPStatus.BAD_REQUEST, json.dumps({"error": str(e)}).encode(), "application/json")
        signer = (self.who() or {}).get("name") or self.owner
        results = store.decide_many(ds, signer, lambda vault: self.may("manage", vault)) if store is not None else \
            [{"id": d.get("id") if isinstance(d, dict) else None, "result": "error", "detail": "this hub serves no approvals"} for d in ds]
        counts: dict[str, int] = {}
        for r in results:
            counts[r["result"]] = counts.get(r["result"], 0) + 1
        return self.send(200, json.dumps({"results": results, "counts": counts}, ensure_ascii=False).encode(), "application/json")

    def cortex_target(self, path: str) -> tuple[Path | None, str]:
        parts = path.split("/")   # /api/cortex/<folder>/<action>
        if len(parts) != 5:
            return None, ""
        return vaults(self.root).get(unquote(parts[3])), parts[4]

    def mcp_base(self) -> str:
        if self.scope == "lan" and self.lan_names:   # behind a reverse proxy: the name agents reach it at
            return f"https://{self.lan_names[0]}"
        return self.url(self.domain if self.domain and "." in self.domain else "localhost")

    def cortex_action(self, path: str, raw: bytes):
        v, action = self.cortex_target(path)
        if v is None:
            return self.send(404, json.dumps({"error": "no such cortex"}).encode(), "application/json")
        try:
            body = json.loads(raw or b"{}")
            if not isinstance(body, dict):
                raise ValueError("a JSON object")
            with self.creating:   # one change to the cortexes at a time
                if action == "settings":
                    msgs = [hub_settings.save(v, body.get("config") or {})]
                    if body.get("scope") and body["scope"] != load_scopes(self.data).get(v.name, "local"):
                        if not self.is_owner():   # who reaches a cortex from the network is the hub admin's call
                            raise ValueError("only a hub admin changes where a cortex is reachable")
                        if body["scope"] not in ("local", "lan") or (body["scope"] == "lan" and not self.lan_domain):
                            raise ValueError("scope: local, or lan when the hub has a LAN address")
                        if self.data:
                            save_scope(self.data, v.name, body["scope"])
                            msgs.append(f"scope {body['scope']}")
                    out = {"message": "; ".join(msgs)}
                elif action == "remote":
                    out = {"message": hub_settings.set_remote(v, str(body.get("url") or ""))}
                elif action == "push-token":
                    out = {"message": hub_settings.set_push_token(v, str(body.get("token") or ""))}
                elif action == "push":
                    out = {"message": hub_settings.push(v)}
                elif action == "rotate-token":
                    token = cortex_mcp.rotate_token(v)
                    learner = hub_settings.read_config(v).get("learner") or "agent"
                    out = {"message": "new MCP token: the old one no longer works",
                           "token": token, "url": f"{self.mcp_base()}/mcp/{quote(v.name)}?by={quote(learner)}"}
                elif action == "ideas":
                    out = {"message": hub_settings.find_ideas(v)}
                elif action == "rem-run":
                    if not self.rem_scheduler().start_now(v):
                        raise ValueError("this cortex is already dreaming")
                    out = {"message": "dreaming started: the result shows here when it ends"}
                elif action == "sync-run":
                    if not self.sync_scheduler().start_now(v):
                        raise ValueError("this cortex is already syncing")
                    out = {"message": "sync started: the result shows here when it ends"}
                elif action == "delete":
                    out = {"message": hub_settings.delete(v, str(body.get("confirm") or ""))}
                    if self.data:
                        scopes = load_scopes(self.data)
                        if scopes.pop(v.name, None) is not None:
                            self.data.mkdir(parents=True, exist_ok=True)
                            (self.data / "scopes.json").write_text(json.dumps(scopes, indent=1) + "\n", encoding="utf-8")
                    forget(v)
                else:
                    return self.send(404, json.dumps({"error": f"no action {action}"}).encode(), "application/json")
        except ValueError as e:
            return self.send(HTTPStatus.BAD_REQUEST, json.dumps({"error": str(e)}).encode(), "application/json")
        except (RuntimeError, OSError, subprocess.TimeoutExpired) as e:
            return self.send(HTTPStatus.INTERNAL_SERVER_ERROR, json.dumps({"error": str(e)}).encode(), "application/json")
        return self.send(200, json.dumps(out).encode(), "application/json")

    def do_HEAD(self):
        self.do_GET()

    def do_GET(self):
        path = urlsplit(self.path).path
        if self.gate(path):
            return
        if self.is_mcp(path):
            return self.mcp_get()
        if self.oauth_get(path):   # discovery, an agent's approval page, the owner's list of sessions
            return
        own = self.vault_host()
        if own is not None and own.name not in self.shown():   # a cortex this person was given no role on
            return self.send(404, b"not found", TEXT)
        if own is not None:   # an agent's own host: its panel at the root
            rel = "Panel.html" if path in ("/", "/Panel.html") else path.lstrip("/")
            if rel in COMBINED:
                return self.combined(own, rel)
            if rel in SERVED:
                f = own / "_brain" / rel
                if f.is_file():
                    return self.send(200, f.read_bytes(), SERVED[rel])
                if rel == "state/activity.js":
                    return self.send(200, b"", SERVED[rel])
            if path == "/login" and self.key:
                return self.redirect(self.url(self.domain) + "/login")
            return self.send(404, b"not found", TEXT)
        if path in PWA_FILES:
            body, ctype = PWA_FILES[path]
            return self.send(200, body, ctype)
        if path == "/login":
            back = login_next((parse_qs(urlsplit(self.path).query).get("next") or [""])[0])
            return self.send(200, login_page(back).encode(), "text/html; charset=utf-8") if self.key else self.redirect(back or "/")
        if path == "/invite":
            token = (parse_qs(urlsplit(self.path).query).get("t") or [""])[0]
            inv = self.users.pending(token) if self.key else None
            if inv is None:
                return self.send(HTTPStatus.NOT_FOUND, invite_page(token, None).encode(), "text/html; charset=utf-8")
            return self.send(200, invite_page(token, inv).encode(), "text/html; charset=utf-8")
        if path == "/api/me":
            w = self.who()
            if not w or w["id"] in ("owner", hub_users.KEY_ID):
                return self.send(HTTPStatus.FORBIDDEN, b"sign in with your own account first", TEXT)
            return self.send(200, json.dumps({"name": w["name"], "passkeys": self.users.passkeys_of(w["id"]),
                                              "sessions": self.users.sessions_of(w["id"], self.cookie_token())}).encode(),
                             "application/json")
        if path == "/api/users":
            if not self.is_owner():
                return self.send(HTTPStatus.FORBIDDEN, b"a hub admin only", TEXT)
            return self.send(200, json.dumps({"users": self.users.list_users(), "invites": self.users.list_invites(),
                                              "vaults": sorted(vaults(self.root)), "roles": list(hub_users.ROLES),
                                              "base": self.people_base()}).encode(), "application/json")
        if path == "/ca.crt" and self.tls:
            return self.send(200, (self.tls / "ca.crt").read_bytes(), "application/x-x509-ca-cert",
                             {"Content-Disposition": 'attachment; filename="cortex-hub-ca.crt"'})
        if path in VIEWS or path.startswith("/panel/"):   # one shell; the client picks the view
            return self.send(200, PAGE.replace("__CSRF__", self.csrf).replace("__CREDIT__", CREDIT).encode("utf-8"),
                             "text/html; charset=utf-8")
        if path == "/api/forum" or path == "/api/forum/thread":
            return hub_forum.route(self, "GET", path)
        if path == "/api/approvals":
            store = self.approvals()
            mine = {n for n in vaults(self.root) if self.may("manage", n)}
            if store is None or not mine:
                return self.send(200, json.dumps({"items": []}).encode(), "application/json")
            return self.send(200, json.dumps({"items": store.listing(mine)}, ensure_ascii=False).encode(),
                             "application/json")
        if path == "/api/bridges":
            if not self.is_owner():
                return self.send(HTTPStatus.FORBIDDEN, b"only a hub admin combines cortexes", TEXT)
            store = self.bridges()
            return self.send(200, json.dumps({"groups": store.list() if store else [], "vaults": sorted(self.shown()),
                                              "available": store is not None}, ensure_ascii=False).encode(),
                             "application/json")
        if path == "/api/review":
            mine = {n: v for n, v in vaults(self.root).items() if self.may("review", n)}
            if not mine:
                return self.send(HTTPStatus.FORBIDDEN, b"you review no cortex", TEXT)
            name = (parse_qs(urlsplit(self.path).query).get("vault") or [""])[0]
            if not name:
                return self.send(200, json.dumps(review_list(self.root, self.data, mine)).encode(), "application/json")
            if name not in mine:
                return self.send(404, b"no such cortex", TEXT)
            items = list(read_store(review_dir(self.root, self.data) / f"{name}.jsonl").values())
            return self.send(200, json.dumps({"vault": name, "items": items}, ensure_ascii=False).encode(), "application/json")
        if path.startswith("/api/cortex/") and path.endswith("/settings"):
            v, _ = self.cortex_target(path)
            if v is None or not self.may("settings", v.name):
                return self.send(HTTPStatus.FORBIDDEN if v is not None or not self.is_owner() else 404,
                                 b"no such cortex, or not yours to change", TEXT)
            out = hub_settings.read(v, load_scopes(self.data).get(v.name, "local"))
            out["lan"] = bool(self.lan_domain)
            out["rem"] = self.rem_scheduler().status(v)
            out["sync"] = self.sync_scheduler().status(v)
            return self.send(200, json.dumps(out, ensure_ascii=False).encode(), "application/json")
        if path == "/api/memories":   # the owner's Claude Code memory folders, for Connect an agent
            if not self.is_owner():
                return self.send(HTTPStatus.FORBIDDEN, b"the hub's owner only", TEXT)
            return self.send(200, json.dumps({"folders": memory_folders()}).encode(), "application/json")
        if path == "/api/vaults":
            scopes = load_scopes(self.data)
            data = [summary(n, v) for n, v in self.shown().items()]
            for d in data:
                d["scope"] = scopes.get(d["name"], "local")
                if self.domain and "." in self.domain:
                    d["url"] = self.url(f"{subdomain(d['name'])}.{self.domain}") + "/"
                if d["scope"] == "lan" and self.lan_domain:
                    d["lan_url"] = self.vault_url(d["name"], "lan")
                if self.lan_ip and d["scope"] == "lan":
                    d["ip_url"] = self.url(self.lan_ip, lan=True) + f"/v/{subdomain(d['name'])}/"
                if self.scope == "lan" and self.hostname() in self.lan_names:
                    # behind a reverse proxy only its own name resolves: every panel by path on it (no by-IP link)
                    d["url"] = d["lan_url"] = f"https://{self.hostname()}/v/{subdomain(d['name'])}/"
                    d.pop("ip_url", None)
            owner, w = self.is_owner(), self.who()
            for d in data:   # what this person may do on each cortex: the page shows only those buttons
                d["can"] = [r for r in hub_users.RIGHTS if hub_users.allows(w, r, d["name"])]
            hub = {"scope": self.scope, "tls": self.tls is not None, "login": self.key is not None, "domain": self.domain,
                   "owner": owner, "lan": self.lan_domain if owner and self.scope == "localhost" else None,
                   "connect": owner and wire_agent is not None and (ENGINE / "scripts/new_vault.py").is_file(),
                   "mcp": owner and self.mcp_hub is not None,
                   "combine": owner and self.bridges() is not None,
                   "review": owner or any("review" in d["can"] for d in data),
                   "forum": owner and hub_forum.store_of(self) is not None,
                   "people": owner and self.data is not None and self.people_base() is not None,
                   "user": {"name": w["name"], "admin": w["admin"], "account": w["id"] not in ("owner", hub_users.KEY_ID)}
                   if w and self.scope == "lan" else None}
            return self.send(200, json.dumps({"vaults": data, "hub": hub, "t": datetime.now().isoformat(timespec="seconds")}).encode(),
                             "application/json")
        if re.fullmatch(r"/v/[^/]+", path):
            return self.redirect(path + "/")
        m = re.fullmatch(r"/v/([^/]+)/(.*)", path)
        if m:   # /v/<vault name or agent label>/: every panel by address alone, for a network that does not resolve names
            name, rel = unquote(m.group(1)), m.group(2) or "Panel.html"
            shown = self.shown()
            v = shown.get(name) or next((v for n, v in shown.items() if subdomain(n) == name), None)
            if v and rel in COMBINED:
                return self.combined(v, rel)
            if v and rel in SERVED:
                f = v / "_brain" / rel
                if f.is_file():
                    return self.send(200, f.read_bytes(), SERVED[rel])
                if rel == "state/activity.js":   # no activity yet: an empty feed, not an error the panel would report
                    return self.send(200, b"", SERVED[rel])
        self.send(404, b"not found", "text/plain; charset=utf-8")


# ---------- installable app: a manifest, a service worker that caches nothing private, and the icon ----------
MANIFEST = json.dumps({
    "name": "Cortex hub", "short_name": "Cortex", "description": "The hub for your agents' graph-memory cortexes",
    "start_url": "/agents", "scope": "/", "id": "/", "display": "standalone", "orientation": "any",
    "background_color": THEME_COLOR, "theme_color": THEME_COLOR,
    "icons": [{"src": "/icon-192.png", "sizes": "192x192", "type": "image/png", "purpose": "any maskable"},
              {"src": "/icon-512.png", "sizes": "512x512", "type": "image/png", "purpose": "any maskable"},
              {"src": "/icon.svg", "sizes": "any", "type": "image/svg+xml"}]})
ICON_SVG = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512"><rect width="512" height="512" fill="{THEME_COLOR}"/>'
            '<circle cx="256" cy="256" r="150" fill="none" stroke="#7FB88A" stroke-width="22"/>'
            '<circle cx="256" cy="256" r="56" fill="#E8A33D"/></svg>')
# The worker answers a page navigation from the network and, only when the network is gone, with an offline note. Nothing else
# passes through it: no API, no panel data, no page behind the login is ever stored, so it can leak nothing.
SERVICE_WORKER = r"""'use strict';
const OFFLINE = '<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">' +
  '<title>Cortex hub</title><body style="font:16px system-ui;background:#20251F;color:#E9ECE4;display:grid;place-content:center;height:100vh;margin:0;text-align:center">' +
  '<div><h1 style="font-size:20px">Cortex hub is offline</h1><p>Reconnect and reload.</p></div>';
self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', e => e.waitUntil(caches.keys().then(ks => Promise.all(ks.map(k => caches.delete(k)))).then(() => self.clients.claim())));
self.addEventListener('fetch', e => {
  if (e.request.mode !== 'navigate') return;
  e.respondWith(fetch(e.request).catch(() => new Response(OFFLINE, { status: 503, headers: { 'Content-Type': 'text/html; charset=utf-8' } })));
});
"""


def _png(size: int) -> bytes:
    """The icon as a PNG, drawn pixel by pixel (no image library): the dark square, a ring and a dot."""
    import struct
    import zlib
    bg, ring, dot = (0x20, 0x25, 0x1F), (0x7F, 0xB8, 0x8A), (0xE8, 0xA3, 0x3D)
    c, k = size / 2, size / 512
    rows = bytearray()
    for y in range(size):
        rows.append(0)
        for x in range(size):
            d = ((x + .5 - c) ** 2 + (y + .5 - c) ** 2) ** .5 / k
            rows += bytes(dot if d <= 56 else ring if 139 <= d <= 161 else bg)
    chunk = lambda t, b: struct.pack(">I", len(b)) + t + b + struct.pack(">I", zlib.crc32(t + b))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b""))


PWA_FILES = {"/manifest.webmanifest": (MANIFEST.encode(), "application/manifest+json"),
             "/sw.js": (SERVICE_WORKER.encode(), "text/javascript; charset=utf-8"),
             "/icon.svg": (ICON_SVG.encode(), "image/svg+xml"),
             "/icon-192.png": (_png(192), "image/png"), "/icon-512.png": (_png(512), "image/png")}


# the bar every hub page shares: each route one click away, the cortexes' panels in a menu
# the hub's bar: each view one click away, the cortexes' panels in a menu; the page's script fills it
NAV = r"""<nav class="topnav" aria-label="Hub">
  <a class="home" href="/" data-link>Cortex hub <span class="brand">By MadLeak</span></a>
  <div class="links">
    <a href="/agents" id="m-grid" data-nav="agents" data-link>Agents</a>
    <a href="/wall" id="m-wall" data-nav="wall" data-link>Wall</a>
    <a href="/forum" data-nav="forum" id="nav-forum" data-link hidden>Forum</a>
    <a href="/whats-new" data-nav="whatsnew" id="nav-whatsnew" data-link hidden>What's new</a>
    <a href="/review" data-nav="review" id="nav-review" data-link hidden>Review <span class="count" id="nav-review-n"></span></a>
    <div class="menu" id="nav-menu">
      <button type="button" class="navlink" id="nav-panels" data-nav="panel" aria-haspopup="true" aria-expanded="false" aria-controls="nav-vaults">Panels</button>
      <div class="drop" id="nav-vaults" role="menu" aria-label="Panels" hidden></div>
    </div>
  </div>
  <div class="tools">
    <a class="btn" href="/connect" id="nav-connect" data-link hidden>Connect an agent</a>
    <details class="menu" id="nav-me" hidden><summary id="nav-me-name">Admin</summary><div class="drop">
      <a href="/people" id="nav-people" data-link hidden>People</a>
      <button type="button" id="me-combos" hidden>Combinations</button>
      <a href="/ca.crt" id="nav-ca" hidden title="The hub's local CA, to trust it on another device">Download the hub's CA</a>
      <button type="button" id="me-devices" hidden>Passkeys and devices</button>
      <button type="button" id="me-password" hidden>Change password</button>
      <button type="button" id="me-signout" hidden>Sign out</button></div></details>
    <button type="button" class="quiet" id="theme">Theme</button>
  </div>
</nav>"""


PAGE = r"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Cortex hub</title>
<meta name="theme-color" content="#20251F">
<link rel="manifest" href="/manifest.webmanifest">
<link rel="icon" href="/icon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="/icon-192.png">
<meta name="cortex-csrf" content="__CSRF__">
<style>
__TOKENS__
* { box-sizing: border-box; }
html, body { margin: 0; }
body { background: var(--page); color: var(--ink); font: 14px/1.5 var(--font-ui); }
.wrap { max-width: 1600px; margin: 0 auto; padding: 16px; }
header { display: flex; flex-wrap: wrap; gap: 12px; align-items: center; justify-content: space-between; margin-bottom: 14px; }
h1 { font-size: 20px; font-weight: 650; margin: 0; }
.sub { color: var(--ink2); font-size: 12px; }
.controls { display: flex; gap: 8px; flex-wrap: wrap; }
button, a.btn { font: inherit; font-size: 12px; border: 1px solid var(--border); background: var(--surface); color: var(--ink);
  border-radius: 999px; padding: 4px 10px; cursor: pointer; text-decoration: none; display: inline-block; }
button:hover, a.btn:hover { background: var(--wash); }
button[aria-pressed="true"] { background: var(--ink); color: var(--surface); border-color: var(--ink); }
.grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(300px, 1fr)); gap: 12px; }
.card { background: var(--surface); border: 1px solid var(--border); border-radius: 12px; padding: 12px 14px; min-width: 0;
  display: flex; flex-direction: column; gap: 8px; transition: box-shadow .4s, border-color .4s; }
.card.ping { border-color: var(--ink); box-shadow: 0 0 0 3px var(--wash); }
.card h2 { font-size: 15px; margin: 0; display: flex; align-items: center; gap: 8px; }
.card h2 .v { margin-left: auto; font-size: 11px; font-weight: 500; color: var(--muted); }
.pulse { width: 9px; height: 9px; border-radius: 50%; background: var(--muted); flex: none; }
.live .pulse { background: var(--good); animation: pulse 2s ease-in-out infinite; }
@keyframes pulse { 50% { opacity: .3; } }
@media (prefers-reduced-motion: reduce) { .live .pulse { animation: none; } }
.thumb { display: block; aspect-ratio: 1; width: 100%; max-height: 260px; object-fit: contain; border-radius: 8px; background: var(--page); }
.stats { display: flex; flex-wrap: wrap; gap: 4px 12px; font-size: 12px; color: var(--ink2); }
.stats b { color: var(--ink); font-weight: 650; font-variant-numeric: tabular-nums; }
.key { display: inline-block; width: 8px; height: 8px; border-radius: 50%; margin-right: 4px; }
.feed { list-style: none; margin: 0; padding: 0; font-size: 12px; color: var(--ink2); }
.feed li { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; padding: 2px 0; border-top: 1px solid var(--border); }
.feed li:first-child { border-top: 0; color: var(--ink); }
.feed .t { color: var(--muted); font-variant-numeric: tabular-nums; margin-right: 6px; }
.actions { position: relative; display: flex; gap: 6px; margin-top: auto; align-items: center; }
.actions .btn { flex: 0 0 auto; white-space: nowrap; }
.host { position: absolute; right: 0; bottom: calc(100% + 6px); z-index: 2; margin: 0; padding: 2px 7px; max-width: 100%;
  font-size: 11px; color: var(--ink2); background: var(--surface); border: 1px solid var(--border); border-radius: 999px;
  box-shadow: var(--shadow);
  overflow: hidden; text-overflow: ellipsis; white-space: nowrap; pointer-events: none; opacity: 0; transition: opacity .12s ease; }
.actions:hover .host, .card:focus-within .host { opacity: 1; }
.empty { color: var(--muted); font-size: 13px; }
/* the wall: every agent's panel at once, orbit only */
.wall { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 520px), 1fr)); gap: 12px; }
.frame { background: var(--surface); border: 1px solid var(--border); border-radius: 12px; overflow: hidden; display: flex; flex-direction: column; }
.frame .bar { display: flex; align-items: center; gap: 8px; padding: 6px 10px; font-size: 13px; font-weight: 600; }
.frame .bar a { margin-left: auto; }
.frame iframe { border: 0; width: 100%; height: min(70vh, 640px); display: block; background: var(--page); }
.foot { margin-top: 18px; color: var(--muted); font-size: 12px; }
.foot a { color: var(--ink2); }
.credit { margin-top: 4px; }
.by, .brand { font-weight: 650; letter-spacing: .02em; color: var(--ink); }
h1 .brand { font-size: 11px; font-weight: 600; text-transform: uppercase; letter-spacing: .08em; color: var(--muted);
  border: 1px solid var(--border); border-radius: 999px; padding: 2px 8px; margin-left: 6px; vertical-align: 3px; }
button.primary { background: var(--ink); color: var(--surface); border-color: var(--ink); }
dialog { border: 1px solid var(--border); border-radius: 14px; background: var(--surface); color: var(--ink); padding: 18px;
  width: min(640px, calc(100vw - 32px)); box-shadow: var(--shadow); }
dialog::backdrop { background: rgba(0,0,0,0.35); }
#settings { width: min(560px, 92vw); max-height: 88vh; overflow: auto; }
#settings h3 { font-size: 13px; margin: 14px 0 4px; }
#settings section.form, #settings form.form { border-top: 1px solid var(--border); padding-top: 4px; margin-top: 10px; }
#settings textarea { height: 90px; }
dialog h2 { font-size: 16px; margin: 0 0 4px; }
.form { display: grid; gap: 10px; margin-top: 12px; }
.form label { display: grid; gap: 4px; font-size: 12px; color: var(--ink2); }
.form input, .form select, dialog textarea { font: inherit; font-size: 13px; color: var(--ink); background: var(--page);
  border: 1px solid var(--border); border-radius: 8px; padding: 6px 8px; width: 100%; }
#c-mem-row { border: 1px solid var(--border); border-radius: 8px; padding: 6px 10px 8px; margin: 0; }
#c-mem-row legend { font-size: 12px; color: var(--ink2); padding: 0 4px; }
#c-mem { display: grid; gap: 4px; }
#c-mem label { display: flex; flex-direction: row; align-items: center; gap: 8px; font-size: 13px; color: var(--ink); }
#c-mem input { width: auto; margin: 0; }
dialog textarea { font: 12px/1.45 var(--font-code); height: min(46vh, 420px); resize: vertical; margin-top: 10px; }
dialog pre { font-size: 11px; white-space: pre-wrap; max-height: 160px; overflow: auto; color: var(--ink2); }
.row { display: flex; gap: 8px; justify-content: flex-end; margin-top: 12px; flex-wrap: wrap; }
.err { color: var(--critical); font-size: 12px; margin: 0; min-height: 1em; }
[hidden] { display: none !important; }
#people, #devices, #combos { width: min(760px, 94vw); max-height: 88vh; overflow: auto; }
#split { width: min(960px, 96vw); max-height: 88vh; overflow: auto; }
#split table { width: 100%; border-collapse: collapse; font-size: 12px; margin-top: 8px; }
#split th { text-align: left; color: var(--muted); font-weight: 600; }
#split td, #split th { padding: 5px 4px; vertical-align: top; }
#split .muted, #split .sub { color: var(--muted); font-size: 11px; }
#combos table { width: 100%; border-collapse: collapse; font-size: 12px; margin-top: 8px; }
#combos td { padding: 6px 4px; vertical-align: top; }
#combos tbody tr:nth-child(even) { background: var(--surface); }
#combos .muted, #combos .sub { color: var(--muted); font-size: 11px; }
#combos h3 { font-size: 13px; margin: 16px 0 4px; }
#combos .roles { display: grid; grid-template-columns: repeat(auto-fill, minmax(170px, 1fr)); gap: 4px 10px; }
#combos .roles label { display: flex; gap: 6px; align-items: center; font-size: 12px; }
#combos .acts { display: flex; gap: 4px; flex-wrap: wrap; justify-content: flex-end; }
#combos select { border: 0; background: var(--well); border-radius: var(--r-input); padding: 6px 8px; font: inherit; font-size: 12px; }
#devices table { width: 100%; border-collapse: collapse; font-size: 12px; margin-top: 8px; }
#devices td { padding: 6px 4px; border-top: 1px solid var(--border); vertical-align: top; }
#devices .muted { color: var(--muted); font-size: 11px; }
#devices h3 { font-size: 13px; margin: 16px 0 4px; }
#people table { width: 100%; border-collapse: collapse; font-size: 12px; margin-top: 8px; }
#people th, #people td { text-align: left; padding: 6px 4px; border-top: 1px solid var(--border); vertical-align: top; }
#people td select { font: inherit; font-size: 12px; padding: 2px 4px; border-radius: 6px; border: 1px solid var(--border);
  background: var(--page); color: var(--ink); }
#people .roles { display: grid; grid-template-columns: repeat(auto-fill, minmax(170px, 1fr)); gap: 4px 10px; }
#people .roles label { display: flex; justify-content: space-between; gap: 6px; align-items: center; font-size: 12px; }
#people .who { font-weight: 600; }
#people .muted, #people .sub { color: var(--muted); font-size: 11px; }
#people .acts { display: flex; gap: 4px; flex-wrap: wrap; }
#people h3 { font-size: 13px; margin: 16px 0 4px; }
#nav-me .drop button { display: block; width: 100%; margin: 2px 0; }
.topnav { display: flex; align-items: center; gap: 6px 14px; flex-wrap: wrap; padding: 8px 12px; margin-bottom: 12px;
  background: var(--surface); border: 1px solid var(--border); border-radius: 12px; position: sticky; top: 8px; z-index: 5; }
.topnav a { color: var(--ink2); text-decoration: none; }
.topnav .home { font-weight: 650; color: var(--ink); font-size: 15px; }
.topnav .home .brand { font-size: 10px; font-weight: 600; text-transform: uppercase; letter-spacing: .08em; color: var(--muted);
  border: 1px solid var(--border); border-radius: 999px; padding: 1px 7px; margin-left: 4px; vertical-align: 2px; }
.topnav .links { display: flex; gap: 2px; align-items: center; flex-wrap: wrap; }
.topnav .links > a, .topnav summary, .topnav .navlink { padding: 4px 10px; border-radius: 999px; font-size: 13px; cursor: pointer; }
.topnav .navlink { font: inherit; font-size: 13px; line-height: inherit; background: transparent; border: 0; color: var(--ink2);
  min-height: 32px; display: inline-flex; align-items: center; }
.topnav .navlink::after { content: ""; width: 6px; height: 6px; margin: -3px 0 0 7px; border: solid currentColor; border-width: 0 1.5px 1.5px 0;
  transform: rotate(45deg); transition: transform .12s ease; }
.topnav .navlink[aria-expanded="true"]::after { transform: rotate(225deg); margin-top: 3px; }
.topnav .links > a, .topnav .links > a.btn { min-height: 32px; display: inline-flex; align-items: center; }
.topnav .links > a:hover, .topnav summary:hover, .topnav .navlink:hover { background: var(--wash); color: var(--ink); }
.topnav [aria-current] { background: var(--ink); color: var(--surface) !important; }
.topnav .count { font-size: 11px; font-variant-numeric: tabular-nums; background: var(--warning); color: var(--plot); border-radius: 999px; padding: 0 6px; margin-left: 2px; }
.topnav .count:empty { display: none; }
.topnav .tools { margin-left: auto; display: flex; gap: 6px; }
.menu { position: relative; }
.menu summary { list-style: none; color: var(--ink2); }
.menu summary::-webkit-details-marker { display: none; }
.menu summary::after { content: " \25BE"; font-size: 10px; }
.menu .drop { position: absolute; top: calc(100% + 6px); left: 0; min-width: 180px; background: var(--surface); border: 1px solid var(--border);
  border-radius: 10px; box-shadow: var(--shadow); padding: 4px; display: grid; }
.menu .drop a { padding: 6px 10px; border-radius: 6px; font-size: 13px; color: var(--ink); }
.menu .drop a:hover { background: var(--wash); }
.menu .drop[hidden] { display: none; }
.menu .drop a[aria-current] { background: var(--selected); color: var(--ink); }
.menu .drop a.live::before { content: ""; display: inline-block; width: 7px; height: 7px; border-radius: 50%; background: var(--good); margin-right: 6px; }
.menu .drop .pv { display: flex; align-items: center; }
.menu .drop .pv a:first-child { flex: 1; }
.menu .drop .pv .ext { padding: 6px 8px; font-size: 11px; color: var(--muted); }
#panel iframe { height: max(480px, calc(100vh - 120px)); }
#panel .frame { position: relative; }
.loading { position: absolute; inset: 36px 0 0; display: grid; place-content: center; color: var(--ink2); font-size: 13px; background: var(--plot); pointer-events: none; }
@media (prefers-reduced-motion: no-preference) { .loading { animation: fade 1s ease-in-out infinite alternate; } }
@keyframes fade { from { opacity: .55; } }
.tabs { display: flex; gap: 6px; flex-wrap: wrap; margin: 10px 0; }
__FORUM_CSS__
.intro { color: var(--ink2); font-size: 13px; max-width: 80ch; margin: 0 0 6px; }
.prog { font-size: 12px; color: var(--ink2); display: flex; gap: 8px; align-items: center; }
.prog meter { width: 160px; }
.dom { background: var(--surface); border: 1px solid var(--border); border-radius: 12px; margin: 12px 0; overflow: hidden; }
.dom > header { margin: 0; padding: 8px 12px; border-bottom: 1px solid var(--border); gap: 8px; }
.dom h2 { font-size: 14px; margin: 0; }
.item { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 6px 14px; padding: 10px 12px; border-top: 1px solid var(--border); }
.item:first-of-type { border-top: 0; }
.item .t { font-weight: 600; }
.item .meta { color: var(--muted); font-size: 11px; font-variant-numeric: tabular-nums; }
.item .sum { color: var(--ink2); font-size: 12px; }
#ask-list pre.sum { white-space: pre-wrap; max-height: 180px; overflow: auto; margin: 4px 0 0; font-family: var(--font-code); }
#asks { margin-bottom: 18px; }
.item .why { font-size: 12px; }
.chip { display: inline-block; font-size: 11px; border-radius: 999px; padding: 1px 7px; border: 1px solid var(--border); margin-right: 4px; }
.a-consolidate { color: var(--good); border-color: currentColor; }
.fail { color: var(--muted); }
.pick { display: flex; gap: 4px; align-items: start; flex-wrap: wrap; justify-content: flex-end; }
.done { color: var(--muted); font-size: 12px; }
.rbar { position: sticky; bottom: 0; background: var(--surface); border: 1px solid var(--border); border-radius: 12px;
  box-shadow: var(--shadow); padding: 10px 12px; display: flex; gap: 10px; align-items: center; flex-wrap: wrap; margin-top: 12px; }
.rbar .n { margin-right: auto; font-size: 13px; }
.rb-bar { position: sticky; top: 64px; z-index: 4; background: var(--raised); border-radius: var(--r-card); box-shadow: var(--shadow);
  padding: 8px 12px; display: flex; gap: 8px; align-items: center; flex-wrap: wrap; margin: 8px 0; }
.rb-bar .n { margin-right: auto; font-size: 13px; font-weight: 600; font-variant-numeric: tabular-nums; }
.rb-sw { display: inline-flex; border: 1px solid var(--border); border-radius: 999px; overflow: hidden; align-self: start; }
.rb-sw label { position: relative; cursor: pointer; display: block; }
.rb-sw input { position: absolute; opacity: 0; inset: 0; margin: 0; cursor: pointer; }
.rb-sw span { display: block; padding: 4px 11px; font-size: 12px; color: var(--ink2); background: var(--btn2); }
.rb-sw input:checked + span { color: var(--ink); background: var(--selected); font-weight: 600; }
.rb-sw input.rb-approve:checked + span { background: var(--good); color: var(--plot); }
.rb-sw input.rb-deny:checked + span { background: var(--critical); color: var(--plot); }
.rb-sw input:focus-visible + span { outline: 2px solid var(--ink); outline-offset: -2px; }
.rb-results { list-style: none; margin: 8px 0 0; padding: 0; font-size: 12px; }
.rb-results li { padding: 2px 0; }
.rb-results .ok { color: var(--good); } .rb-results .bad { color: var(--critical); } .rb-results .skip { color: var(--warning); }
@media (max-width: 640px) { .rb-bar { top: 0; } .rb-bar .n { flex-basis: 100%; } }
@media (max-width: 640px) { .item { grid-template-columns: 1fr; } .pick { justify-content: flex-start; } }
@media (max-width: 640px) { .topnav .tools { margin-left: 0; } .topnav { position: relative; top: 0; }
  #nav-menu { position: static; } #nav-menu .drop { left: 8px; right: 8px; min-width: 0; max-height: 60vh; overflow: auto; } }
/* ---------- surfaces (decision 19): tone, not lines; one primary action per card ---------- */
body { font: 14px/1.5 var(--font-ui); }
button, a.btn { border: 0; background: var(--btn2); color: var(--ink); border-radius: var(--r-pill); padding: 6px 14px; min-height: 32px;
  display: inline-flex; align-items: center; justify-content: center; line-height: 1.2; }
button:hover, a.btn:hover { background: var(--btn2-hover); }
button.primary, a.btn.primary { background: var(--primary); color: var(--on-primary); }
button.primary:hover, a.btn.primary:hover { background: var(--primary-hover); }
button.quiet, a.btn.quiet { background: transparent; color: var(--ink2); }
button.quiet:hover, a.btn.quiet:hover { background: var(--hover); color: var(--ink); }
button[aria-pressed="true"] { background: var(--selected); color: var(--ink); }
button:disabled { opacity: .5; cursor: default; }
:is(button, a, summary, input, select, textarea, [tabindex]):focus-visible { outline: none; box-shadow: var(--ring); }
.card, .frame, .dom, .topnav { border: 0; background: var(--surface); }
.card { border-radius: var(--r-card); padding: 16px 18px; gap: 10px; }
.card.ping { box-shadow: var(--ring); }
.card h2 { font-size: 16px; }
.thumb { border-radius: var(--r-box); background: var(--plot); }
.thumb-link { color: inherit; text-decoration: none; }
.starting { display: grid; place-content: center; gap: 6px; aspect-ratio: 2 / 1; border-radius: var(--r-box); background: var(--page);
  text-align: center; padding: 16px; color: var(--ink2); font-size: 13px; }
.starting .layers { display: flex; justify-content: center; gap: 10px; flex-wrap: wrap; }
.starting .layers b { color: var(--ink); font-size: 18px; }
.feed li { border-top: 0; padding: 3px 0; }
.actions { gap: 6px; flex-wrap: wrap; }
.host { border: 0; background: var(--raised); }
.frame { border-radius: var(--r-card); }
.frame iframe { background: var(--plot); }
h1 .brand, .topnav .home .brand { border: 0; background: var(--page); }
.topnav { border-radius: var(--r-card); padding: 8px 10px 8px 16px; }
.topnav [aria-current] { background: var(--selected); color: var(--ink) !important; }
.topnav .links > a:hover, .topnav summary:hover, .topnav .navlink:hover { background: var(--hover); color: var(--ink); }
.topnav .count { color: var(--plot); }
.topnav .tools { align-items: center; }
.topnav summary { display: inline-flex; align-items: center; min-height: 32px; }
.menu .drop { border: 0; background: var(--raised); border-radius: var(--r-menu); padding: 6px; gap: 2px; }
.menu .drop a, .menu .drop button { border-radius: 10px; background: transparent; color: var(--ink); justify-content: flex-start; text-decoration: none; }
.menu .drop a:hover, .menu .drop button:hover { background: var(--hover); }
.menu .drop a[aria-current] { background: var(--selected); }
.menu .drop .sep { height: 6px; }
#nav-me .drop { left: auto; right: 0; min-width: 220px; }
#nav-me .drop a, #nav-me .drop button { display: flex; width: 100%; margin: 0; padding: 7px 10px; font-size: 13px; }
dialog { border: 0; border-radius: var(--r-dialog); background: var(--raised); }
dialog::backdrop { background: var(--overlay); }
#settings section.form, #settings form.form { border-top: 0; background: var(--surface); border-radius: var(--r-box); padding: 4px 14px 14px; }
#settings .danger h3, button.danger { color: var(--critical); }
button.danger:not(:disabled) { background: color-mix(in srgb, var(--critical) 12%, var(--raised)); }
.form input, .form select, dialog textarea, #people td select { border: 0; background: var(--well); border-radius: var(--r-input); padding: 8px 10px; }
.form input:focus, .form select:focus, dialog textarea:focus { background: var(--surface); box-shadow: var(--ring); outline: none; }
#c-mem-row { border: 0; background: var(--surface); border-radius: var(--r-box); padding: 8px 12px 10px; }
dialog textarea, dialog pre, code, kbd { font-family: var(--font-code); }
.err { color: var(--critical); }
#devices td, #people th, #people td { border-top: 0; }
#devices tbody tr:nth-child(even), #people tbody tr:nth-child(even) { background: var(--surface); }
#people th { color: var(--ink2); font-weight: 600; }
.dom { border-radius: var(--r-card); }
.dom > header { border-bottom: 0; background: var(--well); }
.item { border-top: 0; }
.item:nth-of-type(even) { background: color-mix(in srgb, var(--well) 45%, transparent); }
.chip { border: 0; background: var(--well); color: var(--ink2); padding: 2px 9px; }
.a-consolidate { color: var(--good); background: color-mix(in srgb, var(--good) 12%, var(--surface)); }
.a-fix, .a-merge { color: var(--warning); background: color-mix(in srgb, var(--warning) 12%, var(--surface)); }
.a-obsolete { color: var(--critical); background: color-mix(in srgb, var(--critical) 12%, var(--surface)); }
.pick button[aria-pressed="true"].d-consolidated { background: var(--good); color: var(--plot); }
.pick button[aria-pressed="true"].d-obsolete { background: var(--critical); color: var(--plot); }
.rbar { border: 0; background: var(--raised); border-radius: var(--r-card); }
.tabs button[aria-pressed="false"] { background: transparent; color: var(--ink2); }
.foot a { color: var(--ink2); }
@media (max-width: 640px) {
  .grid { grid-template-columns: 1fr; }
  .card .actions .btn.primary { flex: 1 1 100%; min-height: 40px; }
  .topnav { border-radius: var(--r-box); }
}
</style>
</head>
<body>
<div class="wrap">
  __NAV__
  <div class="sub" id="sub">Loading…</div>
  <main>
    <section class="grid" id="grid" aria-label="One card per agent"></section>
    <section class="wall" id="wall" aria-label="Every agent's panel" hidden></section>
    __FORUM_HTML__
    <section id="review" aria-label="Review" hidden>
      <div id="asks" hidden>
        <h2>Agents asking to write</h2>
        <p class="intro">An agent may shape its cortex at any layer, but only with your approval: nothing below is written
        until you approve it, and then only once, by the agent repeating the same call within a day.</p>
        <div class="rb-bar" id="rb-bar" role="region" aria-label="Bulk decisions">
          <span class="n" id="rb-count" role="status" aria-live="polite">Nothing marked</span>
          <button type="button" id="rb-all-approve" title="Mark every request below as approve">Mark all approve</button>
          <button type="button" id="rb-all-deny" title="Mark every request below as deny">Mark all deny</button>
          <button type="button" id="rb-clear">Clear marks</button>
          <button type="button" class="primary" id="rb-submit">Submit decisions</button>
        </div>
        <div id="ask-list"></div>
        <ul class="rb-results" id="rb-results" aria-label="Result of the last submit"></ul>
        <p class="err" id="ask-msg" role="status"></p>
      </div>
      <div class="prog" id="prog"></div>
      <p class="intro">Strata, the local model, judged each seed with its parent and siblings in view. Its verdict is only a
      suggestion: nothing in the cortex changes until you press <b>Apply</b>. Consolidated and obsolete change the node's
      status in one commit; fix and skip are only recorded, and the node is judged again once its text changes.</p>
      <nav class="tabs" id="vaults" aria-label="Cortexes"></nav>
      <nav class="tabs" id="filters" aria-label="Strata's verdict"></nav>
      <div id="list"><p class="empty">Loading…</p></div>
      <div class="rbar" id="bar" hidden>
        <span class="n" id="count"></span>
        <button type="button" id="clear">Clear</button>
        <button type="button" class="primary" id="apply">Apply</button>
      </div>
      <p class="err" id="msg" role="status"></p>
    </section>
    <section id="panel" aria-label="One agent's panel" hidden></section>
  </main>
  <p class="foot" id="foot"></p>
  <p class="foot credit">__CREDIT__</p>
</div>
<dialog id="connect" aria-labelledby="c-title">
  <form id="c-form" class="form-wrap">
    <h2 id="c-title">Connect an agent</h2>
    <div class="sub" id="c-sub">The hub prepares the cortex; the agent wires itself from the prompt you paste to it.</div>
    <div class="form">
      <label>Agent name <input name="agent" required maxlength="40" pattern="[A-Za-z0-9][A-Za-z0-9 ._\-]*" placeholder="Codex" autocomplete="off"></label>
      <label>Agent
        <select name="kind">
          <option value="claude-code">Claude Code</option><option value="codex">Codex CLI</option>
          <option value="gemini">Gemini CLI</option><option value="opencode">OpenCode</option>
          <option value="hermes">Hermes Agent</option><option value="custom" id="c-custom">Another agent (it names its own instruction file)</option>
        </select></label>
      <label>Cortex <select name="vault" id="c-vault"><option value="">A new cortex for this agent</option></select></label>
      <label id="c-scope-row">Domain scope
        <select name="scope" id="c-scope">
          <option value="local">Local: only this machine</option>
          <option value="lan">LAN: the local network, behind the access key</option>
        </select><span class="sub" id="c-host"></span></label>
      <fieldset id="c-mem-row" hidden><legend>Import memory (Claude Code), by rule, no model</legend>
        <div id="c-mem" class="sub"></div></fieldset>
      <label id="c-name-row">Name of the new cortex <input name="name" maxlength="48" pattern="[A-Za-z0-9][A-Za-z0-9 ._\-]*" placeholder="Codex Cortex" autocomplete="off"></label>
      <label>Role
        <select name="role">
          <option value="curator">Curator: reads, learns and tends the cortex</option>
          <option value="reader">Reader: reads and learns; another agent tends it</option>
        </select></label>
      <label id="c-python-row">Python on the agent's machine
        <select name="python"><option>python3</option><option>python</option><option value="py">py (Windows launcher)</option></select></label>
    </div>
    <p class="err" id="c-err" role="alert"></p>
    <div class="row"><button type="button" id="c-cancel">Cancel</button><button type="submit" class="primary" id="c-go">Create the prompt</button></div>
  </form>
  <div id="c-out" hidden>
    <h2><span id="c-out-lead">Paste this to</span> <span id="c-who"></span><span id="c-out-tail"></span></h2>
    <textarea id="c-text" readonly aria-label="Prompt for the agent"></textarea>
    <div class="row"><button type="button" id="c-copy" class="primary">Copy</button><button type="button" id="c-done">Done</button></div>
  </div>
</dialog>
<dialog id="settings" aria-labelledby="s-title">
  <div class="form-wrap">
    <h2 id="s-title">Settings · <span id="s-name"></span></h2>
    <div class="sub" id="s-git"></div>
    <p class="err" id="s-msg" role="status"></p>
    <form id="s-form" class="form">
      <h3>General</h3>
      <label>Name <input name="vault" maxlength="48" required></label>
      <label>Agent that learns here <input name="learner" maxlength="32" placeholder="its learnings and commits carry this name"></label>
      <label id="s-scope-row">Domain scope <select name="scope"><option value="local">Local: only this machine</option>
        <option value="lan">LAN: the local network, behind the access key</option></select></label>
      <label>Session idle minutes <input name="auto_idle_minutes" type="number" min="5" max="1440"></label>
      <h3>Memory</h3>
      <label>Weight half-life (days) <input name="half_life_days" type="number" min="1" max="3650"></label>
      <label>Sessions to confirm a learning <input name="confirm_sessions" type="number" min="1" max="20"></label>
      <label>Days those sessions must span <input name="confirm_min_days" type="number" min="0" max="60"></label>
      <label>Provisional learnings allowed <input name="max_provisional" type="number" min="1" max="500"></label>
      <h3>Ideas</h3>
      <div class="sub">A plain pass, no model: it proposes concepts and links from words that recur and nodes used together, as notes in the inbox for the curator. Nothing enters the graph.</div>
      <label>Nodes a word must recur in <input name="ideas_min_count" type="number" min="2" max="50"></label>
      <div class="sub" id="s-ideas"></div>
      <div class="row"><button type="button" id="s-find-ideas">Find ideas</button></div>
      <h3>REM dreaming</h3>
      <div class="sub">Writes the questions each note answers, with the local model server, on a schedule. What it finds is committed as you.</div>
      <label>Dreaming <select name="rem_enabled"><option value="false">Off</option><option value="true">On</option></select></label>
      <label>Minutes between runs <input name="rem_interval_minutes" type="number" min="15" max="10080"></label>
      <label>Most minutes one run may take <input name="rem_budget_minutes" type="number" min="1" max="240"></label>
      <div class="sub" id="s-rem"></div>
      <h3>Sync with the remote</h3>
      <div class="sub">Keeps this cortex in step with its git remote: what changed here is committed as you, the remote is pulled, and what is ahead is pushed. Nothing is forced; a conflict is left for you. Needs a push token (below, or one shared file <code>.cortex-hub/push.token</code> beside the cortexes).</div>
      <label>Sync <select name="sync_enabled"><option value="false">Off</option><option value="true">On</option></select></label>
      <label>Minutes between syncs <input name="sync_interval_minutes" type="number" min="1" max="1440"></label>
      <label>Pull first when a task starts after this many idle minutes <input name="sync_idle_minutes" type="number" min="5" max="10080"></label>
      <div class="sub" id="s-sync"></div>
      <div class="row"><button type="submit" class="primary">Save settings</button><button type="button" id="s-dream">Dream now</button><button type="button" id="s-sync-now">Sync now</button></div>
    </form>
    <section class="form" id="s-token-sec">
      <h3>MCP token</h3>
      <div class="sub">The agent's key to this cortex. A new one stops the old one at once: update the agent's MCP client.</div>
      <div class="row"><button type="button" id="s-rotate">New token</button></div>
      <textarea id="s-token" readonly hidden aria-label="New MCP token and URL"></textarea>
    </section>
    <form id="s-remote" class="form" autocomplete="on">
      <h3>Remote</h3>
      <div class="sub">Where this cortex is saved when you ask: a private repository. Nothing is pushed on its own.</div>
      <label>Remote URL <input name="url" placeholder="https://github.com/you/your-cortex.git" autocomplete="off"></label>
      <div class="row"><button type="submit">Save remote</button></div>
      <input name="username" autocomplete="username" value="x-access-token" hidden>
      <label>Push token <input name="token" type="password" autocomplete="current-password" placeholder="kept in this vault, out of git: paste or let your password manager fill it"></label>
      <div class="row"><button type="button" id="s-token-save">Save token</button><button type="button" id="s-token-clear">Remove token</button>
        <button type="button" class="primary" id="s-push">Save to remote</button></div>
    </form>
    <section class="form danger" id="s-del-sec">
      <h3>Delete this cortex</h3>
      <div class="sub" id="s-del-warn"></div>
      <label><span>Type <b id="s-del-name"></b> to delete it for good</span> <input id="s-del-input" autocomplete="off"></label>
      <div class="row"><button type="button" id="s-delete" class="danger" disabled>Delete for good</button></div>
    </section>
    <div class="row"><button type="button" id="s-close">Close</button></div>
  </div>
</dialog>
<dialog id="people" aria-labelledby="p-title">
  <h2 id="p-title">People</h2>
  <div class="sub">Who signs in to this hub from the local network, and what each person may do on each cortex:
  viewer (the panel), reviewer (and its review), editor (and its settings, sync and push), admin (and its MCP token and
  deleting it). A hub admin may do everything, invite people included. The access key always signs in as a hub admin.</div>
  <form id="p-invite" class="form">
    <h3>Invite someone</h3>
    <label>Name (optional: they pick one when empty) <input name="name" maxlength="40" autocomplete="off"></label>
    <label><span><input type="checkbox" name="admin" style="width:auto"> Hub admin (every cortex, people, agents)</span></label>
    <div class="roles" id="p-inv-roles"></div>
    <div class="row"><button type="submit" class="primary">Make the invitation link</button></div>
    <textarea id="p-link" readonly hidden aria-label="Invitation link" style="height:60px"></textarea>
  </form>
  <h3>Accounts</h3>
  <table><thead><tr><th>Person</th><th>Access</th><th></th></tr></thead><tbody id="p-users"></tbody></table>
  <h3>Pending invitations</h3>
  <table><tbody id="p-invites"></tbody></table>
  <p class="err" id="p-msg" role="status"></p>
  <div class="row"><button type="button" id="p-close">Close</button></div>
</dialog>
<dialog id="combos" aria-labelledby="b-title">
  <h2 id="b-title">Combinations</h2>
  <div class="sub">Cortexes you combine can read each other: an agent of one finds and reads the others' nodes by
  default, and cites them as [[Vault::Title]]. A cortex that is in no enabled group cannot read any other. Mode
  <b>maintain</b> is recorded for later; for now writes to another cortex stay refused in both modes.</div>
  <form id="c-new" class="form">
    <h3>Combine cortexes</h3>
    <div class="roles" id="c-pick"></div>
    <label>Mode <select name="mode"><option value="read">read</option><option value="maintain">maintain</option></select></label>
    <div class="row"><button type="submit" class="primary">Combine the chosen cortexes</button></div>
  </form>
  <h3>Combinations</h3>
  <table><tbody id="c-list"></tbody></table>
  <p class="err" id="c-msg" role="status"></p>
  <div class="row"><button type="button" id="c-close">Close</button></div>
</dialog>
<dialog id="split" aria-labelledby="sp-title">
  <h2 id="sp-title">Smart Split</h2>
  <div class="sub">Nodes that the combined cortexes used together are listed with their pull inside their own cortex
  (local) and toward the other one (external). <b>copy</b> leaves the node where it is and writes a transfer note into
  the other cortex's _inbox; <b>migrate</b> does the same and also proposes archiving the original (nothing is ever
  deleted); <b>keep</b> changes nothing. Applying commits as the owner and switches the combination off. To pause
  without touching any node, use Switch off instead.</div>
  <table><thead><tr><th></th><th>Cortex</th><th>Node</th><th>Toward</th><th>Local</th><th>External</th><th>Action</th><th>Goes under</th></tr></thead>
  <tbody id="sp-list"></tbody></table>
  <p class="err" id="sp-msg" role="status"></p>
  <div class="row"><button type="button" id="sp-close">Cancel</button><button type="button" id="sp-apply" class="primary">Apply split</button></div>
</dialog>
<dialog id="devices" aria-labelledby="d-title">
  <h2 id="d-title">Passkeys and devices</h2>
  <div class="sub">A passkey signs you in with this device's lock (fingerprint, face, PIN or a security key), with no
  password to type or to steal. It works only on this site.</div>
  <h3>Your passkeys</h3>
  <table><tbody id="d-keys"></tbody></table>
  <form id="d-add" class="form">
    <label>Name for a new passkey <input name="kname" maxlength="60" placeholder="This laptop, my phone…" autocomplete="off"></label>
    <div class="row"><button type="submit" class="primary">Add a passkey</button></div>
  </form>
  <h3>Signed-in devices</h3>
  <table><tbody id="d-sessions"></tbody></table>
  <p class="err" id="d-msg" role="status"></p>
  <div class="row"><button type="button" id="d-close">Close</button></div>
</dialog>
<dialog id="password" aria-labelledby="pw-title">
  <h2 id="pw-title">Change your password</h2>
  <form id="pw-form" class="form">
    <input name="username" autocomplete="username" hidden>
    <label>Current password <input type="password" name="current" autocomplete="current-password" required></label>
    <label>New password <input type="password" name="new" autocomplete="new-password" required minlength="10"></label>
    <label>Again <input type="password" name="again" autocomplete="new-password" required minlength="10"></label>
    <p class="err" id="pw-msg" role="status"></p>
    <div class="row"><button type="button" id="pw-close">Close</button><button type="submit" class="primary">Save</button></div>
  </form>
</dialog>
<dialog id="confirm-box" aria-labelledby="cb-title">
  <form method="dialog" class="form">
    <h2 id="cb-title">Are you sure?</h2>
    <p id="cb-text"></p>
    <div class="row"><button value="no" id="cb-no">Cancel</button><button value="yes" id="cb-yes" class="danger">Confirm</button></div>
  </form>
</dialog>
<script>
(() => {
  const $ = s => document.querySelector(s);
  // The platform's own yes-or-no modal: the hub never opens the browser's native popups.
  const confirmBox = (text, ok = 'Confirm', danger = true) => new Promise(done => {
    const d = $('#confirm-box'), yes = $('#cb-yes');
    $('#cb-text').textContent = text; yes.textContent = ok; yes.className = danger ? 'danger' : 'primary';
    d.returnValue = '';
    d.addEventListener('close', () => done(d.returnValue === 'yes'), { once: true });
    d.showModal(); $('#cb-no').focus();
  });
  const el = (tag, attrs = {}, text, parent) => {
    const e = document.createElement(tag);
    for (const k in attrs) k === 'class' ? (e.className = attrs[k]) : e.setAttribute(k, attrs[k]);
    if (text != null) e.textContent = text;
    if (parent) parent.appendChild(e);
    return e;
  };
  const store = {
    get(k, d) { try { const v = localStorage.getItem('cortex-hub:' + k); return v == null ? d : JSON.parse(v); } catch (e) { return d; } },
    set(k, v) { try { localStorage.setItem('cortex-hub:' + k, JSON.stringify(v)); } catch (e) { /* private mode */ } },
  };
  const root = document.documentElement;
  const theme = () => root.dataset.theme || (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light');
  if (store.get('theme', null)) root.dataset.theme = store.get('theme');
  $('#theme').addEventListener('click', () => {
    root.dataset.theme = theme() === 'dark' ? 'light' : 'dark'; store.set('theme', root.dataset.theme);
    if (view === 'wall') renderWall(true); else if (view === 'panel') renderPanel(true);
  });
  const hhmm = t => String(t || '').slice(11, 16);
  const ago = t => {
    if (!t) return 'no activity yet';
    const m = Math.round((Date.now() - Date.parse(t)) / 60000);
    return m < 1 ? 'just now' : m < 60 ? `${m} min ago` : m < 1440 ? `${Math.round(m / 60)} h ago` : `${Math.round(m / 1440)} d ago`;
  };
  const panelUrl = (v, extra = '') => `/v/${v.slug}/Panel.html${extra}`;   // same origin: the wall embeds these
  const byIp = /^\d{1,3}(\.\d{1,3}){3}$/.test(location.hostname);   // a sign-in by address is host-only: stay on it
  const openUrl = (v, extra = '') => byIp && v.ip_url ? v.ip_url + extra : (v.url ? v.url + extra : panelUrl(v, extra));
  let hubInfo = {}, vaults = [], loaded = false, view = 'agents', slug = '';
  const seq = {}, cards = {};
  const YOUNG = 8;   // below this many nodes a card shows its counts instead of the orbit

  function card(v) {
    const c = el('article', { class: 'card' });
    const h = el('h2', {}, null, c);
    el('span', { class: 'pulse', 'aria-hidden': 'true' }, null, h);
    el('span', { class: 'n' }, v.name.replace(/ Cortex$/, ''), h);
    el('span', { class: 'v' }, null, h);
    el('a', { class: 'thumb-link', href: openUrl(v), target: '_blank', rel: 'noopener', 'aria-label': `Open the ${v.name} panel` }, null, c);
    el('div', { class: 'stats' }, null, c);
    el('ul', { class: 'feed', 'aria-label': 'Latest activity' }, null, c);
    const act = el('div', { class: 'actions' }, null, c);
    el('a', { class: 'btn primary', href: openUrl(v), target: '_blank', rel: 'noopener' }, 'Open panel', act);
    el('a', { class: 'btn quiet', href: openUrl(v, '#3d'), target: '_blank', rel: 'noopener' }, '3D', act);
    if ((v.can || []).includes('settings'))
      el('button', { class: 'btn quiet', type: 'button', title: `Settings of ${v.name}` }, 'Settings', act)
        .addEventListener('click', () => openSettings(v.name));

    return c;
  }
  function fill(c, v) {
    c.classList.toggle('live', !!v.live);
    const hs = c.querySelector('.host') || el('span', { class: 'host' }, null, c.querySelector('.actions'));
    hs.textContent = byIp && v.ip_url ? `LAN · ${new URL(v.ip_url).host}`
      : v.lan_url ? `LAN · ${new URL(v.lan_url).host}` : v.url ? new URL(v.url).host : '';
    hs.title = v.lan_url ? 'Reachable from the local network, behind the access key' : 'Only on this machine';
    let ip = c.querySelector('.by-ip');
    if (v.ip_url && !ip) ip = el('a', { class: 'btn by-ip', target: '_blank', rel: 'noopener', title: 'When the network does not resolve the name' }, 'By IP', c.querySelector('.actions'));
    if (ip) ip.href = v.ip_url;
    c.querySelector('.v').textContent = v.version ? `engine ${v.version}` : '';
    const pic = c.querySelector('.thumb-link'), young = (v.nodes || 0) < YOUNG;
    if (young) {   // a few nodes make a nearly blank orbit: say what is there and that it grows
      const box = el('div', { class: 'starting' });
      const ls = el('div', { class: 'layers' }, null, box);
      Object.keys(v.layers).sort().forEach(k => { const d = el('span', {}, null, ls); el('b', {}, String(v.layers[k]), d); d.append(' L' + k); });
      el('div', {}, v.nodes ? 'A young cortex: its orbit fills in as agents learn.' : 'Empty so far: it grows as agents learn.', box);
      pic.replaceChildren(box);
    } else if (!pic.querySelector('img'))
      pic.replaceChildren(el('img', { class: 'thumb', alt: `Orbit of ${v.name}`, loading: 'lazy', src: `/v/${v.slug}/generated/orbit.svg` }));
    const s = c.querySelector('.stats'); s.replaceChildren();
    const stat = (label, val, color) => { const d = el('span', {}, null, s); if (color) el('span', { class: 'key', style: `background:var(${color})` }, null, d); el('b', {}, String(val), d); d.append(' ' + label); };
    stat('nodes', v.nodes);
    Object.keys(v.layers).sort().forEach(k => stat('L' + k, v.layers[k], '--l' + k));
    stat('seeds', v.status.seed + v.status.provisional);
    if (v.inbox) stat('in inbox', v.inbox);
    stat('recalls today', v.today.recalls);
    const f = c.querySelector('.feed'); f.replaceChildren();
    if (!v.recent.length) el('li', { class: 'empty' }, 'No agent activity yet', f);
    for (const e of v.recent) { const li = el('li', {}, null, f); el('span', { class: 't' }, hhmm(e.t), li); li.append(`${e.e} ${e.what}`); }
    c.title = `Last activity ${ago(v.last)} · panel built ${String(v.built || '').replace('T', ' ')}`;
    if (seq[v.name] != null && v.seq > seq[v.name]) { c.classList.add('ping'); setTimeout(() => c.classList.remove('ping'), 1500); }
    seq[v.name] = v.seq;
  }
  function renderGrid() {
    const g = $('#grid');
    for (const v of vaults) {
      if (!cards[v.name]) { cards[v.name] = card(v); g.appendChild(cards[v.name]); }
      fill(cards[v.name], v);
    }
    if (!vaults.length && !g.children.length) el('p', { class: 'empty' }, 'No vaults found under the hub root.', g);
  }
  let wallTheme = null;
  function renderWall(force) {
    const w = $('#wall');
    if (!force && wallTheme === theme() && w.children.length === vaults.length) return;
    wallTheme = theme(); w.replaceChildren();
    for (const v of vaults) {
      const f = el('section', { class: 'frame' }, null, w);
      const bar = el('div', { class: 'bar' }, null, f);
      el('span', {}, v.name.replace(/ Cortex$/, ''), bar);
      el('a', { class: 'btn', href: openUrl(v), target: '_blank', rel: 'noopener' }, 'Open', bar);
      el('iframe', { title: `${v.name} panel`, loading: 'lazy', src: panelUrl(v, `?embed&theme=${wallTheme}`) }, null, f);
    }
  }
  const short = v => v.name.replace(/ Cortex$/, '');
  const dec = s => { try { return decodeURIComponent(s); } catch (e) { return s; } };
  const findVault = s => vaults.find(v => dec(v.slug) === dec(s));
  let panelSlug = null, reviewApi = null, forumApi = null;
  function renderPanel(force) {
    if (!loaded) return;
    const p = $('#panel'), v = findVault(slug);
    if (!v) { panelSlug = null; p.replaceChildren(); el('p', { class: 'empty' }, 'No such cortex', p); return; }
    const src = panelUrl(v, `?embed&theme=${theme()}`), cur = p.querySelector('iframe');
    if (cur && panelSlug === slug) { if (force) cur.src = src; return; }
    panelSlug = slug; p.replaceChildren();
    const f = el('section', { class: 'frame' }, null, p);
    const bar = el('div', { class: 'bar' }, null, f);
    el('span', {}, short(v), bar);
    el('a', { class: 'btn', href: openUrl(v), target: '_blank', rel: 'noopener' }, 'Open in a new tab', bar);
    const wait = el('div', { class: 'loading', role: 'status' }, `Loading ${short(v)}…`, f);
    const fr = el('iframe', { title: `${v.name} panel`, src }, null, f);
    fr.addEventListener('load', () => wait.remove());
  }
  function leavePanel() {
    const f = $('#panel iframe');
    if (f) f.src = 'about:blank';   // a hidden panel would keep animating
    panelSlug = null;
  }
  function go(path, push = true) {
    if (path === '/review' && loaded && !hubInfo.review) path = '/agents';
    if ((path === '/forum' || path === '/whats-new') && loaded && !hubInfo.forum) path = '/agents';
    if (path !== location.pathname) history[push ? 'pushState' : 'replaceState'](null, '', path);
    const m = path.match(/^\/panel\/([^/]*)\/?$/);
    const next = m ? 'panel' : path === '/wall' ? 'wall' : path === '/review' ? 'review' : path === '/forum' || path === '/whats-new' ? 'forum' : 'agents';
    const navCur = path === '/whats-new' ? 'whatsnew' : next;
    if (view === 'panel' && next !== 'panel') leavePanel();
    view = next; slug = m ? m[1] : '';
    $('#grid').hidden = next !== 'agents'; $('#wall').hidden = next !== 'wall';
    $('#review').hidden = next !== 'review'; $('#panel').hidden = next !== 'panel'; $('#forum').hidden = next !== 'forum';
    $('#sub').hidden = next === 'review' || next === 'panel' || next === 'forum';
    document.querySelectorAll('.topnav [data-nav]').forEach(a => a.toggleAttribute('aria-current', a.dataset.nav === navCur));
    markPanels();
    const found = findVault(slug);
    document.title = 'Cortex hub · ' + (next === 'panel' ? (found ? short(found) : dec(slug).replace(/ Cortex$/, '')) :
      { agents: 'Agents', wall: 'Wall', review: 'Review', forum: navCur === 'whatsnew' ? "What's new" : 'Forum' }[next]);
    if (next === 'wall') renderWall(); else { $('#wall').replaceChildren(); wallTheme = null; }   // a hidden wall would keep seven panels animating
    if (next === 'panel') renderPanel();
    if (next === 'forum' && loaded) { const fc = navCur === 'whatsnew' ? 'whats-new' : ''; if (forumApi) forumApi.setCat(fc); else forumApi = initForum(fc); }
    if (next === 'review' && loaded) { if (reviewApi) reviewApi.refresh(); else reviewApi = initReview(); }
    if (path === '/people' && loaded) { if (!hubInfo.people) history.replaceState(null, '', '/agents'); else if (!pdlg.open) openPeople(); }
    else if (pdlg.open) pdlg.close();
    if (path === '/connect' && loaded) { if (!hubInfo.connect) history.replaceState(null, '', '/agents'); else if (!dlg.open) openConnect(); }
    else if (dlg.open) dlg.close();
  }
  // the Panels menu: a disclosure button like the other nav items; Enter, Space and the arrows open it, Esc closes it
  const menu = $('#nav-menu'), trigger = $('#nav-panels'), drop = $('#nav-vaults');
  const markPanels = () => drop.querySelectorAll('a[href^="/panel/"]').forEach(a =>
    a.toggleAttribute('aria-current', view === 'panel' && dec(a.getAttribute('href').slice(7)) === dec(slug)));
  const items = () => [...drop.querySelectorAll('a:not(.ext)')];   // Up and Down walk the panels; Right reaches a panel's ↗, Left comes back
  function setMenu(open, focus) {
    drop.hidden = !open; trigger.setAttribute('aria-expanded', String(open));
    if (open && focus) { const all = items(), cur = drop.querySelector('[aria-current]'); (focus === 'last' ? all[all.length - 1] : cur || all[0])?.focus(); }
  }
  trigger.addEventListener('click', () => setMenu(drop.hidden, 'first'));
  trigger.addEventListener('keydown', e => {
    if (e.key === 'ArrowDown') { e.preventDefault(); setMenu(true, 'first'); }
    else if (e.key === 'ArrowUp') { e.preventDefault(); setMenu(true, 'last'); }
  });
  drop.addEventListener('keydown', e => {
    const all = items(), at = document.activeElement, row = at.closest('.pv'), i = all.indexOf(row ? row.querySelector('a') : at);
    if (e.key === 'ArrowRight' && i >= 0) { const x = at.parentElement.querySelector('.ext'); if (x) { e.preventDefault(); x.focus(); } return; }
    if (e.key === 'ArrowLeft' && at.classList.contains('ext')) { e.preventDefault(); at.parentElement.querySelector('a').focus(); return; }
    const to = { ArrowDown: all[(i + 1) % all.length], ArrowUp: all[(i - 1 + all.length) % all.length], Home: all[0], End: all[all.length - 1] }[e.key];
    if (to) { e.preventDefault(); to.focus(); }
    else if (e.key === 'Escape') { e.stopPropagation(); setMenu(false); trigger.focus(); }
    else if (e.key === 'Tab') setMenu(false);
  });
  document.addEventListener('click', e => {
    if (!menu.contains(e.target) || e.target.closest('a')) setMenu(false);
    const mine = $('#nav-me');
    if (!mine.contains(e.target) || e.target.closest('a')) mine.open = false;
    const a = e.target.closest('a[data-link]');
    if (!a || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault(); go(a.getAttribute('href'));
  });
  document.addEventListener('keydown', e => { if (e.key === 'Escape') { setMenu(false); $('#nav-me').open = false; } });
  document.addEventListener('focusin', e => { if (!drop.hidden && !menu.contains(e.target)) setMenu(false); });
  addEventListener('popstate', () => go(location.pathname, false));
  let navKey = '';
  function fillNav() {
    const key = JSON.stringify(vaults.map(v => [v.slug, v.name, v.url, v.live, v.nodes]));
    if (key !== navKey) {
      navKey = key;
      const box = $('#nav-vaults'); box.replaceChildren();
      for (const v of vaults) {
        const pv = el('div', { class: 'pv', role: 'none' }, null, box);
        el('a', { class: v.live ? 'live' : '', role: 'menuitem', href: `/panel/${v.slug}`, 'data-link': '', title: `${v.name} · ${v.nodes} nodes` }, short(v), pv);
        el('a', { class: 'ext', role: 'menuitem', href: v.url || `/v/${v.slug}/`, target: '_blank', rel: 'noopener', title: `Open ${v.name} on its own host`, 'aria-label': `Open ${v.name} in a new tab` }, '↗', pv);
      }
      markPanels();
    }
    $('#nav-review').hidden = !hubInfo.review;
    $('#nav-forum').hidden = !hubInfo.forum;
    $('#nav-whatsnew').hidden = !hubInfo.forum;
    $('#nav-connect').hidden = !hubInfo.connect;
    $('#nav-people').hidden = !hubInfo.people;
    const me = hubInfo.user;
    $('#me-combos').hidden = !hubInfo.combine;
    $('#nav-me').hidden = !(me || hubInfo.people || hubInfo.tls || hubInfo.combine);   // the account and the hub's rare admin, one menu
    $('#nav-me-name').textContent = me ? me.name + (me.admin ? ' · admin' : '') : 'Admin';
    $('#me-password').hidden = $('#me-devices').hidden = !(me && me.account);
    $('#me-signout').hidden = !me;
    $('#nav-ca').hidden = !hubInfo.tls;
  }
  async function reviewCount() {
    if (!hubInfo.review) return;
    try {
      const r = await (await fetch('/api/review', { cache: 'no-store' })).json();
      const a = await (await fetch('/api/approvals', { cache: 'no-store' })).json();
      const n = (r.vaults || []).reduce((s, v) => s + v.open, 0) + (a.items || []).filter(i => i.status === 'pending').length;
      $('#nav-review-n').textContent = n ? String(n) : '';
    } catch (e) { /* the page itself reports a hub that does not answer */ }
  }
  async function poll() {
    if (document.hidden) return;
    try {
      const r = await fetch('/api/vaults', { cache: 'no-store' });
      if (r.status === 401) { location.href = '/login'; return; }
      const j = await r.json(); vaults = j.vaults; hubInfo = j.hub;
      const first = !loaded; loaded = true;
      $('#foot').replaceChildren(`${j.hub.scope === 'lan' ? 'Local network: the cortexes marked LAN' : 'This machine: every cortex'} · ${j.hub.tls ? 'HTTPS by the hub\'s own CA · ' : 'plain HTTP'}`);
      if (j.hub.tls) el('a', { href: '/ca.crt' }, 'download ca.crt to trust it', $('#foot'));
      const live = vaults.filter(v => v.live).length;
      $('#sub').textContent = `${vaults.length} agents · ${live} active in the last 10 minutes · ${vaults.reduce((s, v) => s + v.nodes, 0)} nodes`;
      renderGrid(); fillNav();
      if (first) { go(location.pathname, false); reviewCount(); openFromLink(); }
      else if (view === 'wall') renderWall();
      else if (view === 'panel') renderPanel();
    } catch (e) { $('#sub').textContent = 'The hub is not answering'; }
  }
  const csrf = document.querySelector('meta[name="cortex-csrf"]').content;
  const dlg = $('#connect'), cform = $('#c-form');
  let memFolders = 0;
  function openConnect() {
    const sel = $('#c-vault'), keep = sel.value;
    sel.replaceChildren(el('option', { value: '' }, 'A new cortex for this agent'));
    for (const v of vaults) el('option', { value: v.name }, `${v.name} (shared)`, sel);
    sel.value = keep; sync();
    $('#c-err').textContent = ''; cform.hidden = false; $('#c-out').hidden = true;
    dlg.showModal(); cform.agent.focus();
    fetch('/api/memories').then(r => r.ok ? r.json() : { folders: [] }).then(j => {
      const box = $('#c-mem'); box.replaceChildren();
      for (const m of j.folders || []) {
        const lab = el('label', {}, '', box);
        el('input', { type: 'checkbox', name: 'memories', value: m.id }, '', lab);
        lab.append(` ${m.label} · ${m.notes} notes`);
      }
      memFolders = (j.folders || []).length; sync();
    }).catch(() => {});
  }
  function mode() {
    // a hub that serves MCP: the person adds a config line to the agent's MCP client, nothing runs on this machine
    const mcp = !!hubInfo.mcp;
    $('#c-python-row').hidden = mcp;
    $('#c-sub').textContent = mcp
      ? 'The hub prepares the cortex and its token. Add the config it gives you to the agent\'s MCP client: nothing is installed or written on this machine.'
      : 'The hub prepares the cortex; the agent wires itself from the prompt you paste to it.';
    $('#c-custom').textContent = mcp ? 'Another MCP client (generic config)' : 'Another agent (it names its own instruction file)';
    $('#c-go').textContent = mcp ? 'Create the config' : 'Create the prompt';
    $('#c-out-lead').textContent = mcp ? 'Add this to' : 'Paste this to';
    $('#c-out-tail').textContent = mcp ? '\u2019s MCP client' : '';
    $('#c-text').setAttribute('aria-label', mcp ? 'MCP configuration for the agent\'s client' : 'Prompt for the agent');
  }
  function sync() {
    mode();
    const isNew = !cform.vault.value;
    $('#c-name-row').hidden = !isNew;
    $('#c-mem-row').hidden = !isNew || !memFolders;
    const short = (cform.vault.value || cform.name.value.trim() || `${cform.agent.value.trim() || 'Codex'} Cortex`)
      .replace(/\s+cortex$/i, '').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '') || 'cortex';
    $('#c-scope-row').hidden = !hubInfo.lan;
    if (!hubInfo.lan) cform.scope.value = 'local';
    if (!isNew && !cform.dataset.touched) cform.scope.value = (vaults.find(v => v.name === cform.vault.value) || {}).scope || 'local';
    $('#c-host').textContent = `${short}.${cform.scope.value === 'lan' ? hubInfo.lan : hubInfo.domain}`;
    cform.name.placeholder = `${cform.agent.value.trim() || 'Codex'} Cortex`;
    if (!isNew && cform.role.value === 'curator') cform.role.value = 'reader';
  }
  cform.addEventListener('input', ev => { if (ev.target.name === 'scope') cform.dataset.touched = '1'; if (ev.target.name === 'vault') delete cform.dataset.touched; sync(); });
  cform.addEventListener('submit', async ev => {
    ev.preventDefault();
    const fd = new FormData(cform), body = Object.fromEntries(fd);
    body.memories = cform.vault.value ? [] : fd.getAll('memories');   // a new cortex starts with the memory chosen
    $('#c-go').disabled = true; $('#c-err').textContent = body.vault ? 'Preparing…' : 'Creating the cortex…';
    try {
      const r = await fetch('/api/connect', { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Cortex-Csrf': csrf }, body: JSON.stringify(body) });
      const out = await r.json().catch(() => ({ error: `The hub answered ${r.status}` }));
      if (!r.ok) throw new Error(out.error || r.status);
      $('#c-who').textContent = body.agent;
      $('#c-text').value = out.prompt;
      cform.hidden = true; $('#c-out').hidden = false; $('#c-copy').textContent = 'Copy';
      poll();
    } catch (e) { $('#c-err').textContent = String(e.message || e); }
    finally { $('#c-go').disabled = false; }
  });
  $('#c-copy').addEventListener('click', async () => {
    try { await navigator.clipboard.writeText($('#c-text').value); $('#c-copy').textContent = 'Copied'; }
    catch (e) { $('#c-text').select(); $('#c-copy').textContent = 'Press Ctrl+C'; }
  });
  dlg.addEventListener('close', () => { if (location.pathname === '/connect') history.replaceState(null, '', '/agents'); });

  // ---- one cortex's settings: every change is a click of its own, deleting needs the exact name typed in
  const sdlg = $('#settings'), sform = $('#s-form'), rform = $('#s-remote');
  let sname = '', sdata = null;
  const api = (action, body) => fetch(`/api/cortex/${encodeURIComponent(sname)}/${action}`, {
    method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Cortex-Csrf': csrf }, body: JSON.stringify(body || {}) })
    .then(async r => { const j = await r.json().catch(() => ({ error: `The hub answered ${r.status}` })); if (!r.ok) throw new Error(j.error || r.status); return j; });
  const say = (text, bad) => { const m = $('#s-msg'); m.textContent = text; m.style.color = bad ? '' : 'var(--ink2)'; };
  async function loadSettings() {
    const r = await fetch(`/api/cortex/${encodeURIComponent(sname)}/settings`);
    if (!r.ok) throw new Error(`The hub answered ${r.status}`);
    sdata = await r.json();
    $('#s-name').textContent = sdata.config.vault;
    for (const [k, val] of Object.entries(sdata.config)) if (sform[k]) sform[k].value = val;
    sform.scope.value = sdata.scope || 'local'; $('#s-scope-row').hidden = !sdata.lan || !hubInfo.owner;
    const g = sdata.git
      ? `folder ${sdata.folder} · ${sdata.branch} · ${sdata.commits} commits · ${sdata.uncommitted} uncommitted · ` +
        (sdata.unpushed == null ? 'never saved to a remote' : `${sdata.unpushed} not saved to the remote`) + ` · schema ${sdata.schema}` +
        (sdata.last_commit ? `\nlast: ${sdata.last_commit}` : '')
      : `folder ${sdata.folder} · not a git repository`;
    $('#s-git').textContent = g + ` · ${sdata.layers} layers (read only; add one with the layers command)`; $('#s-git').style.whiteSpace = 'pre-line';
    $('#s-ideas').textContent = `${sdata.ideas_waiting} ${sdata.ideas_waiting === 1 ? 'idea' : 'ideas'} waiting in the inbox`;
    const rem = sdata.rem || {};
    $('#s-rem').textContent = (rem.running ? 'Dreaming now…' : rem.last ? `Last run ${rem.last.replace('T', ' ').slice(0, 16)}: ${rem.result}` : 'Never run.') +
      (rem.model ? `
Model server: ${rem.model}` : '');
    $('#s-rem').style.whiteSpace = 'pre-line'; $('#s-dream').disabled = !!rem.running;
    const sy = sdata.sync || {};
    $('#s-sync').textContent = (sy.running ? 'Syncing now…' : sy.last ? `Last sync ${sy.last.replace('T', ' ').slice(0, 16)}: ${sy.result}` + (sy.result === 'ok' ? ` (committed ${sy.committed ? 'yes' : 'no'}, pulled ${sy.pulled || 0}, pushed ${sy.pushed || 0})` : '') : 'Never synced.') + (sy.enabled && !sy.token ? '\nNo push token yet: it cannot sync.' : '');
    $('#s-sync').style.whiteSpace = 'pre-line'; $('#s-sync-now').disabled = !!sy.running;
    rform.url.value = sdata.remote || ''; rform.token.value = '';
    rform.token.placeholder = sdata.push_token ? 'a token is saved (hidden): paste a new one to replace it' : 'kept in this vault, out of git: paste or let your password manager fill it';
    $('#s-push').disabled = !(sdata.remote && sdata.remote.startsWith('https://') && sdata.push_token);
    $('#s-token-clear').disabled = !sdata.push_token;
    $('#s-del-name').textContent = sdata.folder; $('#s-del-input').value = ''; $('#s-delete').disabled = true;
    const risks = [];
    if (sdata.uncommitted) risks.push(`${sdata.uncommitted} uncommitted changes`);
    if (sdata.git && sdata.unpushed == null) risks.push('it was never saved to a remote: this is its only copy');
    else if (sdata.unpushed) risks.push(`${sdata.unpushed} commits not saved to the remote`);
    $('#s-del-warn').textContent = 'Deletes the folder, its notes, its history and its tokens. It cannot be undone.' +
      (risks.length ? ` Careful: ${risks.join('; ')}.` : '');
  }
  // a cortex's own panel links here with ?settings=<its host label or folder>: open that cortex's Settings at once
  function openFromLink() {
    const key = new URLSearchParams(location.search).get('settings');
    if (!key) return;
    history.replaceState(null, '', location.pathname);
    const label = v => { try { return v.url ? new URL(v.url).hostname.split('.')[0] : ''; } catch (e) { return ''; } };
    const v = vaults.find(x => x.name === key || decodeURIComponent(x.slug) === key || label(x) === key);
    if (v && (v.can || []).includes('settings')) openSettings(v.name);
  }
  async function openSettings(name) {
    sname = name; say(''); $('#s-token').hidden = true;
    const manage = ((vaults.find(x => x.name === name) || {}).can || []).includes('manage');
    $('#s-token-sec').hidden = $('#s-del-sec').hidden = !manage;
    sdlg.showModal();
    try { await loadSettings(); } catch (e) { say(String(e.message || e), true); }
  }
  async function run(btn, action, body, after) {
    btn.disabled = true; say('Working…');
    try { const out = await api(action, body); say(out.message); if (after) after(out); if (action !== 'delete') await loadSettings(); poll(); }
    catch (e) { say(String(e.message || e), true); }
    finally { if (action !== 'delete') btn.disabled = false; }
  }
  sform.addEventListener('submit', ev => {
    ev.preventDefault();
    const config = {};
    for (const k of Object.keys(sdata.config)) if (sform[k] && String(sform[k].value) !== String(sdata.config[k])) config[k] = sform[k].value;
    run(sform.querySelector('button[type=submit]'), 'settings', hubInfo.owner ? { config, scope: sform.scope.value } : { config });
  });
  $('#s-find-ideas').addEventListener('click', ev => run(ev.target, 'ideas', {}));
  $('#s-dream').addEventListener('click', ev => run(ev.target, 'rem-run', {}));
  $('#s-sync-now').addEventListener('click', ev => run(ev.target, 'sync-run', {}));
  $('#s-rotate').addEventListener('click', async ev => {
    if (!await confirmBox('Make a new MCP token? The agent stops reaching this cortex until its MCP client gets the new one.', 'Make a new token')) return;
    run(ev.target, 'rotate-token', {}, out => { const t = $('#s-token'); t.hidden = false;
      t.value = `URL: ${out.url}\nAuthorization: Bearer ${out.token}`; });
  });
  rform.addEventListener('submit', ev => { ev.preventDefault(); run(rform.querySelector('button[type=submit]'), 'remote', { url: rform.url.value }); });
  $('#s-token-save').addEventListener('click', ev => { if (rform.token.value.trim()) run(ev.target, 'push-token', { token: rform.token.value }); });
  $('#s-token-clear').addEventListener('click', async ev => { const b = ev.target; if (await confirmBox('Remove the push token of this cortex?', 'Remove')) run(b, 'push-token', { token: '' }); });
  $('#s-push').addEventListener('click', async ev => {
    const b = ev.target;
    if (await confirmBox(`Save ${sname} to ${sdata.remote}? Its history is pushed there (the vault refuses a public repository).`, 'Save', false)) run(b, 'push', {});
  });
  $('#s-del-input').addEventListener('input', ev => { $('#s-delete').disabled = ev.target.value !== sname; });
  $('#s-delete').addEventListener('click', async ev => {
    if (!await confirmBox(`Delete ${sname} for good? This cannot be undone.`, 'Delete')) return;
    run(ev.target, 'delete', { confirm: $('#s-del-input').value }, () => {
      if (cards[sname]) { cards[sname].remove(); delete cards[sname]; }
      setTimeout(() => sdlg.close(), 1200);
    });
  });
  $('#s-close').addEventListener('click', () => sdlg.close());
  $('#c-cancel').addEventListener('click', () => dlg.close());
  $('#c-done').addEventListener('click', () => { dlg.close(); cform.reset(); delete cform.dataset.touched; });

  __FORUM_JS__
  function initReview() {
    const SUGGEST = { consolidate: 'consolidated', obsolete: 'obsolete', fix: 'fix', merge: 'fix' };
    const CHOICES = [['consolidated', 'Consolidate'], ['obsolete', 'Obsolete'], ['fix', 'Fix later'], ['skip', 'Skip']];
    const FILTERS = [['open', 'To review'], ['consolidate', 'Strata: consolidate'], ['fix', 'Strata: fix'], ['merge', 'Strata: merge'],
                     ['obsolete', 'Strata: obsolete'], ['decided', 'Decided']];
    let vault = store.get('review-vault', ''), filter = 'open', items = [];
    const picks = new Map();   // node id -> decision, until applied

    function tabs(parent, list, current, onPick) {
      parent.replaceChildren();
      for (const [k, label] of list) {
        const b = el('button', { type: 'button', 'aria-pressed': String(k === current) }, label, parent);
        b.addEventListener('click', () => onPick(k));
      }
    }
    function count() {
      const n = {}; for (const d of picks.values()) n[d] = (n[d] || 0) + 1;
      $('#bar').hidden = !picks.size;
      $('#count').textContent = `${picks.size} decisions: ` + CHOICES.filter(([k]) => n[k]).map(([k, l]) => `${n[k]} ${l.toLowerCase()}`).join(', ');
    }
    function shown() {
      if (filter === 'decided') return items.filter(i => i.decided);
      const open = items.filter(i => !i.decided);
      return filter === 'open' ? open : open.filter(i => i.action === filter);
    }
    function row(i, parent) {
      const r = el('div', { class: 'item' }, null, parent);
      const info = el('div', {}, null, r);
      el('div', { class: 't' }, i.title, info);
      el('div', { class: 'meta' }, `L${i.layer} · ${i.truth || 'no truth'} · ${i.reads} reads · ${i.used} credited`, info);
      if (i.summary) el('div', { class: 'sum' }, i.summary, info);
      const why = el('div', { class: 'why' }, null, info);
      el('span', { class: `chip a-${i.action}` }, `Strata: ${i.action}${i.target ? ' into ' + i.target : ''}`, why);
      why.append(i.reason || '');
      const failed = Object.entries(i.checks || {}).filter(([, ok]) => !ok).map(([k]) => k.replace(/_/g, ' '));
      if (failed.length) el('div', { class: 'meta fail' }, 'fails: ' + failed.join(', '), info);
      const pick = el('div', { class: 'pick' }, null, r);
      if (i.decided) { el('span', { class: 'done' }, `${i.decided} · ${String(i.decided_t || '').replace('T', ' ')}`, pick); return; }
      for (const [k, label] of CHOICES) {
        const b = el('button', { type: 'button', class: `d-${k}`, 'aria-pressed': String(picks.get(i.id) === k) }, label, pick);
        b.addEventListener('click', () => {
          picks.get(i.id) === k ? picks.delete(i.id) : picks.set(i.id, k);
          for (const x of pick.children) x.setAttribute('aria-pressed', String(picks.get(i.id) === x.className.slice(2)));
          count();
        });
      }
    }
    function render() {
      tabs($('#filters'), FILTERS.map(([k, l]) => [k, `${l} (${k === 'decided' ? items.filter(i => i.decided).length :
        items.filter(i => !i.decided && (k === 'open' || i.action === k)).length})`]), filter, k => { filter = k; render(); });
      const list = $('#list'); list.replaceChildren();
      const rows = shown();
      if (!rows.length) { el('p', { class: 'empty' }, vault ? 'Nothing here.' : 'Strata has not judged any cortex yet: run scripts/review_prep.py.', list); return; }
      const groups = {};
      for (const i of rows) (groups[i.domain || '(top)'] ||= []).push(i);
      for (const [dom, its] of Object.entries(groups).sort((a, b) => b[1].length - a[1].length)) {
        const sec = el('section', { class: 'dom' }, null, list);
        const h = el('header', {}, null, sec);
        el('h2', {}, `${dom} · ${its.length}`, h);
        if (filter !== 'decided') {
          const all = el('button', { type: 'button', title: "Consolidate, obsolete or fix each one as Strata says; you can still change any" },
                         "Take Strata's verdicts", h);
          all.addEventListener('click', () => { for (const i of its) picks.set(i.id, SUGGEST[i.action] || 'fix'); render(); count(); });
        }
        const body = el('div', {}, null, sec);
        for (const i of its) row(i, body);
      }
    }
    const RB_KEY = 'review-marks';   // request id -> approve | deny, kept until submitted or cleared
    const rbMarks = () => { const m = store.get(RB_KEY, {}); return m && typeof m === 'object' && !Array.isArray(m) ? m : {}; };
    const rbSave = m => store.set(RB_KEY, m);
    let rbPending = [];
    function rbCount() {
      const m = rbMarks(); const ids = new Set(rbPending.map(i => i.id));
      const a = Object.keys(m).filter(k => ids.has(k) && m[k] === 'approve').length;
      const d = Object.keys(m).filter(k => ids.has(k) && m[k] === 'deny').length;
      $('#rb-count').textContent = a + d ? [a ? a + ' approve' : '', d ? d + ' deny' : ''].filter(Boolean).join(' \u00b7 ') : 'Nothing marked';
      $('#rb-submit').disabled = $('#rb-clear').disabled = !(a + d);
      $('#rb-all-approve').disabled = $('#rb-all-deny').disabled = !rbPending.length;
    }
    function rbSet(id, v) {
      const m = rbMarks(); if (v === 'approve' || v === 'deny') m[id] = v; else delete m[id];
      rbSave(m); rbCount();
    }
    function rbSwitch(i, parent) {
      const g = el('div', { class: 'rb-sw', role: 'radiogroup', 'aria-label': `Decision for request ${i.id}` }, null, parent);
      const cur = rbMarks()[i.id] || 'none';
      for (const [k, label] of [['approve', 'Approve'], ['none', 'Undecided'], ['deny', 'Deny']]) {
        const lab = el('label', {}, null, g);
        const inp = el('input', { type: 'radio', name: 'rb-' + i.id, value: k, class: 'rb-' + k }, null, lab);
        inp.checked = k === cur;
        el('span', {}, label, lab);
        inp.addEventListener('change', () => { if (inp.checked) rbSet(i.id, k); });
      }
    }
    async function asks(auto) {
      const j = await (await fetch('/api/approvals', { cache: 'no-store' })).json();
      const pending = (j.items || []).filter(i => i.status === 'pending');
      rbPending = pending;
      const ids = new Set(pending.map(i => i.id)); const m = rbMarks();
      let dropped = false;
      for (const k of Object.keys(m)) if (!ids.has(k)) { delete m[k]; dropped = true; }   // decided elsewhere or lapsed
      if (dropped) rbSave(m);
      $('#asks').hidden = !pending.length;
      rbCount();
      const list = $('#ask-list');
      if (auto && list.contains(document.activeElement)) return;   // do not pull a switch from under the reader
      list.replaceChildren();
      for (const i of pending) {
        const r = el('div', { class: 'item' }, null, list);
        const info = el('div', {}, null, r);
        el('div', { class: 't' }, `${i.by} → ${i.vault}: ${i.verb} (${i.layer})`, info);
        el('div', { class: 'meta' }, `request ${i.id} · ${new Date(i.t * 1000).toLocaleString()}`, info);
        if (i.node) el('div', { class: 'meta' }, ['layer', 'status', 'learned_by'].filter(k => i.node[k]).map(k => k + ' ' + i.node[k]).join(' · ') + (i.node.summary ? ' — ' + i.node.summary : ''), info);
        el('pre', { class: 'sum' }, JSON.stringify(i.args, null, 1), info);
        const pick = el('div', { class: 'pick' }, null, r);
        rbSwitch(i, pick);
        for (const [k, label] of [['approve', 'Approve'], ['deny', 'Deny']]) {
          el('button', { type: 'button', class: k === 'approve' ? 'primary' : '' }, label, pick).addEventListener('click', async () => {
            try {
              const x = await fetch('/api/approvals/decide', { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Cortex-Csrf': csrf },
                                                                body: JSON.stringify({ id: i.id, decision: k }) });
              if (!x.ok) throw new Error((await x.text()) || x.status);
              rbSet(i.id, 'none');
              $('#ask-msg').textContent = `Request ${i.id} ${k === 'approve' ? 'approved: the agent can now repeat its call' : 'denied'}.`;
            } catch (e) { $('#ask-msg').textContent = String(e.message || e); }
            asks(); reviewCount();
          });
        }
      }
    }
    for (const [btn, v] of [['#rb-all-approve', 'approve'], ['#rb-all-deny', 'deny']]) {
      $(btn).addEventListener('click', () => { const m = rbMarks(); for (const i of rbPending) m[i.id] = v; rbSave(m); asks(); });
    }
    $('#rb-clear').addEventListener('click', () => { rbSave({}); $('#rb-results').replaceChildren(); asks(); });
    $('#rb-submit').addEventListener('click', async () => {
      const ids = new Set(rbPending.map(i => i.id)); const m = rbMarks();
      const decisions = Object.keys(m).filter(k => ids.has(k)).map(k => ({ id: k, decision: m[k] }));
      if (!decisions.length) return;
      $('#rb-submit').disabled = true; $('#ask-msg').textContent = 'Submitting…';
      const out = $('#rb-results'); out.replaceChildren();
      const label = { applied: 'applied', already_decided: 'already decided', lapsed: 'lapsed', forbidden: 'not yours to decide', error: 'error' };
      const cls = { applied: 'ok', already_decided: 'skip', lapsed: 'skip', forbidden: 'bad', error: 'bad' };
      try {
        for (let n = 0; n < decisions.length; n += 200) {
          const chunk = decisions.slice(n, n + 200);
          const x = await fetch('/api/approvals/decide-batch', { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Cortex-Csrf': csrf },
                                                                  body: JSON.stringify({ decisions: chunk }) });
          if (!x.ok) throw new Error((await x.text()).replace(/^\{"error": "(.*)"\}$/, '$1') || x.status);
          const j = await x.json(); const m2 = rbMarks();
          for (const r of j.results || []) {
            delete m2[r.id];   // each answered request leaves the marks
            el('li', { class: cls[r.result] || 'bad' }, `${r.id} (${r.decision || '?'}): ${label[r.result] || r.result}` + (r.detail ? ` \u2014 ${r.detail}` : ''), out);
          }
          rbSave(m2);
        }
        $('#ask-msg').textContent = 'Decisions submitted.';
      } catch (e) { $('#ask-msg').textContent = String(e.message || e); }
      asks(); reviewCount();
    });
    async function load(auto) {
      asks(auto).catch(() => {});
      const j = await (await fetch('/api/review', { cache: 'no-store' })).json();
      const p = j.progress || {};
      const prog = $('#prog'); prog.replaceChildren();
      if (p.task && p.total) {
        prog.append(`Strata (subcontracted): ${p.task} ${p.done}/${p.total}`);
        el('meter', { min: 0, max: p.total, value: p.done }, null, prog);
      } else prog.append('Strata is idle');
      if (!j.vaults.find(v => v.name === vault)) vault = (j.vaults[0] || {}).name || '';
      tabs($('#vaults'), j.vaults.map(v => [v.name, `${v.name} · ${v.open} open`]), vault, k => { vault = k; store.set('review-vault', k); picks.clear(); count(); load(); });
      if (!vault) { items = []; return render(); }
      items = (await (await fetch('/api/review?vault=' + encodeURIComponent(vault), { cache: 'no-store' })).json()).items || [];
      const order = { consolidate: 0, merge: 1, fix: 2, obsolete: 3 };
      items.sort((a, b) => (order[a.action] - order[b.action]) || (b.used * 3 + b.reads) - (a.used * 3 + a.reads));
      render();
    }
    $('#clear').addEventListener('click', () => { picks.clear(); count(); render(); });
    $('#apply').addEventListener('click', async () => {
      const decisions = Object.fromEntries(picks);
      const n = Object.values(decisions).filter(d => d === 'consolidated' || d === 'obsolete').length;
      if (n && !await confirmBox(`Change the status of ${n} nodes in ${vault} and commit it?`, 'Apply', false)) return;
      $('#apply').disabled = true; $('#msg').textContent = 'Applying…';
      try {
        const r = await fetch('/api/review/apply', { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Cortex-Csrf': csrf },
                                                       body: JSON.stringify({ vault, decisions }) });
        const out = await r.json().catch(() => ({ error: `The hub answered ${r.status}` }));
        if (!r.ok) throw new Error(out.error || r.status);
        $('#msg').textContent = `${out.decided} decisions recorded, ${out.changed} nodes changed` + (out.commit ? ` in commit ${out.commit}` : '') + '.';
        picks.clear(); count(); await load();
      } catch (e) { $('#msg').textContent = String(e.message || e); }
      finally { $('#apply').disabled = false; }
    });
    load();
    return { refresh() { if (document.hidden) return; if (!picks.size) load(true); else asks(true).catch(() => {}); } };
  }
  setInterval(() => { if (view === 'review' && reviewApi) reviewApi.refresh(); }, 30000);
  setInterval(() => { if (view === 'forum' && forumApi) forumApi.refresh(); }, 30000);
  setInterval(() => document.hidden || reviewCount(), 30000);
  if (location.hash === '#wall') history.replaceState(null, '', '/wall');
  else if (location.hash === '#agents') history.replaceState(null, '', '/agents');
  else if (location.hash === '#connect') history.replaceState(null, '', '/connect');
  const pdlg = $('#people'), pform = $('#p-invite');
  let people = null;
  const papi = (path, body) => fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Cortex-Csrf': csrf },
    body: JSON.stringify(body || {}) }).then(async r => { const j = await r.json().catch(() => ({ error: `The hub answered ${r.status}` }));
    if (!r.ok) throw new Error(j.error || r.status); return j; });
  const psay = (text, bad) => { const m = $('#p-msg'); m.textContent = text; m.style.color = bad ? '' : 'var(--ink2)'; };
  const when = t => t ? new Date(t * 1000).toISOString().replace('T', ' ').slice(0, 16) : 'never';
  function rolePickers(box, roles, names) {
    box.replaceChildren();
    for (const n of names) {
      const l = el('label', {}, null, box); el('span', {}, n.replace(/ Cortex$/, ''), l);
      const sel = el('select', { 'data-vault': n }, null, l);
      for (const r of ['', ...people.roles]) el('option', { value: r }, r || '—', sel);
      sel.value = roles[n] || '';
    }
  }
  const picked = box => Object.fromEntries([...box.querySelectorAll('select')].filter(s => s.value).map(s => [s.dataset.vault, s.value]));
  async function loadPeople() {
    const r = await fetch('/api/users', { cache: 'no-store' });
    if (!r.ok) throw new Error(`The hub answered ${r.status}`);
    people = await r.json();
    rolePickers($('#p-inv-roles'), {}, people.vaults);
    const tb = $('#p-users'); tb.replaceChildren();
    if (!people.users.length) el('td', { colspan: 3, class: 'muted' }, 'Nobody yet: invite someone above.', el('tr', {}, null, tb));
    for (const u of people.users) {
      const tr = el('tr', {}, null, tb);
      const c1 = el('td', {}, null, tr); el('div', { class: 'who' }, u.name, c1);
      el('div', { class: 'muted' }, `${u.sessions} ${u.sessions === 1 ? 'session' : 'sessions'} · ${u.passkeys || 0} ${u.passkeys === 1 ? 'passkey' : 'passkeys'} · last seen ${when(u.last_seen)}`, c1);
      const c2 = el('td', {}, null, tr);
      const adm = el('label', {}, null, c2); const cb = el('input', { type: 'checkbox', style: 'width:auto' }, null, adm); adm.append(' hub admin');
      cb.checked = u.admin;
      const box = el('div', { class: 'roles' }, null, c2); rolePickers(box, u.roles, people.vaults);
      box.hidden = u.admin; cb.addEventListener('change', () => { box.hidden = cb.checked; });
      const acts = el('td', { class: 'acts' }, null, tr);
      const act = (label, fn, cls) => el('button', { type: 'button', class: cls || '' }, label, acts).addEventListener('click', fn);
      act('Save', () => pdo(`/api/users/${u.id}/access`, { admin: cb.checked, roles: picked(box) }));
      act('Password link', () => pdo(`/api/users/${u.id}/reset`, {}, true));
      act('Sign out', () => pdo(`/api/users/${u.id}/signout`));
      act('Delete', async () => await confirmBox(`Delete the account of ${u.name}? Their sessions end at once.`, 'Delete') && pdo(`/api/users/${u.id}/delete`), 'danger');
    }
    const ib = $('#p-invites'); ib.replaceChildren();
    if (!people.invites.length) el('td', { class: 'muted' }, 'None.', el('tr', {}, null, ib));
    for (const i of people.invites) {
      const tr = el('tr', {}, null, ib);
      const roles = i.admin ? 'hub admin' : Object.entries(i.roles).map(([v, r]) => `${v.replace(/ Cortex$/, '')}: ${r}`).join(', ') || 'no cortex yet';
      el('td', {}, `${i.reset ? 'New password for ' : ''}${i.name || '(they pick a name)'} · ${i.reset ? '' : roles + ' · '}by ${i.by} · until ${when(i.expires)}`, tr);
      const acts = el('td', { class: 'acts' }, null, tr);
      el('button', { type: 'button' }, 'Cancel', acts).addEventListener('click', () => pdo(`/api/users/invites/${i.id}/cancel`));
    }
  }
  async function pdo(path, body, link) {
    psay('Working…');
    try {
      const out = await papi(path, body);
      psay(out.message);
      if (out.link) { const t = $('#p-link'); t.hidden = false; t.value = out.link; t.select(); }
      await loadPeople(); poll();
    } catch (e) { psay(String(e.message || e), true); }
  }
  async function openPeople() {
    psay(''); $('#p-link').hidden = true; pform.reset();
    if (!pdlg.open) pdlg.showModal();
    try { await loadPeople(); } catch (e) { psay(String(e.message || e), true); }
  }
  pform.addEventListener('submit', ev => {
    ev.preventDefault();
    pdo('/api/users/invite', { name: pform.name.value.trim(), admin: pform.admin.checked, roles: pform.admin.checked ? {} : picked($('#p-inv-roles')) }, true);
  });
  $('#p-close').addEventListener('click', () => pdlg.close());
  pdlg.addEventListener('close', () => { if (location.pathname === '/people') history.pushState(null, '', '/agents'); });
  const cdlg = $('#combos'), bform = $('#c-new');
  const csay = (text, bad) => { const m = $('#c-msg'); m.textContent = text; m.style.color = bad ? '' : 'var(--ink2)'; };
  async function loadCombos() {
    const r = await fetch('/api/bridges', { cache: 'no-store' });
    if (!r.ok) throw new Error(`The hub answered ${r.status}`);
    const j = await r.json();
    const pick = $('#c-pick'); pick.replaceChildren();
    for (const n of j.vaults) { const l = el('label', {}, null, pick); el('input', { type: 'checkbox', value: n, style: 'width:auto' }, null, l); l.append(' ' + n.replace(/ Cortex$/, '')); }
    const tb = $('#c-list'); tb.replaceChildren();
    if (!j.groups.length) el('td', { class: 'muted' }, 'None yet: choose two or more cortexes above.', el('tr', {}, null, tb));
    for (const g of j.groups) {
      const tr = el('tr', {}, null, tb), c1 = el('td', {}, null, tr);
      el('div', {}, g.vaults.map(v => v.replace(/ Cortex$/, '')).join(' + '), c1);
      el('div', { class: 'muted' }, `${g.enabled ? 'on' : 'off'} · ${g.mode} · made ${g.created.slice(0, 10)}`, c1);
      const acts = el('td', { class: 'acts' }, null, tr);
      const sel = el('select', { 'aria-label': 'Mode' }, null, acts);
      for (const m of ['read', 'maintain']) el('option', { value: m }, m, sel);
      sel.value = g.mode; sel.addEventListener('change', () => cdo('mode', { id: g.id, mode: sel.value }));
      const act = (label, fn, cls) => el('button', { type: 'button', class: cls || '' }, label, acts).addEventListener('click', fn);
      act(g.enabled ? 'Switch off' : 'Switch on', () => cdo('enabled', { id: g.id, enabled: !g.enabled }));
      act('Split…', () => openSplit(g.id));
      act('Delete', async () => await confirmBox('Delete this combination? The cortexes stop reading each other.', 'Delete') && cdo('delete', { id: g.id }), 'danger');
    }
  }
  async function cdo(action, body) {
    csay('Working…');
    try { await papi('/api/bridges/' + action, body); csay('Done.'); await loadCombos(); }
    catch (e) { csay(String(e.message || e), true); }
  }
  const spdlg = $('#split');
  let splitGroup = null;
  const spsay = (text, bad) => { const m = $('#sp-msg'); m.textContent = text; m.style.color = bad ? '' : 'var(--ink2)'; };
  async function openSplit(gid) {
    splitGroup = gid; spsay('Reading the cortexes…'); $('#sp-apply').disabled = true;
    const tb = $('#sp-list'); tb.replaceChildren(); spdlg.showModal();
    try {
      const out = await papi('/api/bridges/split-preview', { id: gid });
      if (!out.items.length) el('td', { class: 'muted', colspan: '8' }, 'No node of these cortexes was used with the other one yet: nothing to settle. You can still switch the combination off.', el('tr', {}, null, tb));
      for (const i of out.items) {
        const tr = el('tr', {}, null, tb), keep = i.action === 'keep';
        const box = el('input', { type: 'checkbox', value: i.id, style: 'width:auto', 'aria-label': 'Settle ' + i.node }, null, el('td', {}, null, tr));
        box.checked = !keep; box.disabled = keep;
        el('td', {}, i.vault.replace(/ Cortex$/, ''), tr);
        const nc = el('td', {}, i.node, tr);
        if (i.top.length) el('div', { class: 'muted' }, i.top.map(t => `${t.node} ${t.w}`).join(' · '), nc);
        el('td', {}, i.peer.replace(/ Cortex$/, ''), tr);
        el('td', {}, String(i.w_local), tr);
        el('td', {}, `${i.w_ext} (${Math.round(i.share * 100)}%)`, tr);
        el('td', {}, i.action + (i.action === 'migrate' ? ' (leaf)' : ''), tr);
        el('td', {}, i.up || 'the curator decides', tr);
      }
      $('#sp-apply').disabled = false; spsay('');
    } catch (e) { spsay(String(e.message || e), true); }
  }
  $('#sp-close').addEventListener('click', () => spdlg.close());
  $('#sp-apply').addEventListener('click', async () => {
    const items = [...$('#sp-list').querySelectorAll('input:checked')].map(i => i.value);
    if (!await confirmBox(`Write ${items.length} transfer notes into the other cortexes' _inbox, commit them, and switch this combination off?`, 'Apply split', false)) return;
    spsay('Working…');
    try {
      const out = await papi('/api/bridges/split', { id: splitGroup, items });
      spdlg.close(); csay(`Split done: ${out.written.length} notes written, ${out.proposals.length} archive proposals, the combination is off.`);
      await loadCombos();
    } catch (e) { spsay(String(e.message || e), true); }
  });
  $('#me-combos').addEventListener('click', async () => {
    $('#nav-me').open = false; csay(''); cdlg.showModal();
    try { await loadCombos(); } catch (e) { csay(String(e.message || e), true); }
  });
  bform.addEventListener('submit', ev => {
    ev.preventDefault();
    cdo('create', { vaults: [...$('#c-pick').querySelectorAll('input:checked')].map(i => i.value), mode: bform.mode.value });
  });
  $('#c-close').addEventListener('click', () => cdlg.close());
  const pwdlg = $('#password'), pwform = $('#pw-form');
  // a fetch, not a form: the hub's no-referrer policy makes a form's Origin "null", which the same-origin check refuses
  $('#me-signout').addEventListener('click', async () => {
    try { await fetch('/logout', { method: 'POST', headers: { 'X-Cortex-Csrf': csrf }, redirect: 'manual' }); } catch (e) { /* signed out or not, go to the sign-in page */ }
    location.href = '/login';
  });
  $('#me-password').addEventListener('click', () => { $('#nav-me').open = false; pwform.reset(); $('#pw-msg').textContent = '';
    pwform.username.value = (hubInfo.user || {}).name || ''; pwdlg.showModal(); });
  $('#pw-close').addEventListener('click', () => pwdlg.close());
  pwform.addEventListener('submit', async ev => {
    ev.preventDefault();
    const m = $('#pw-msg');
    if (pwform.new.value !== pwform.again.value) { m.textContent = 'The two new passwords differ.'; return; }
    try { const out = await papi('/api/me/password', { current: pwform.current.value, new: pwform.new.value });
      m.style.color = 'var(--ink2)'; m.textContent = out.message; pwform.reset(); }
    catch (e) { m.style.color = ''; m.textContent = String(e.message || e); }
  });
  const ddlg = $('#devices'), dform = $('#d-add');
  const b64 = b => btoa(String.fromCharCode(...new Uint8Array(b))).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  const unb64 = s => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - s.length % 4) % 4)), c => c.charCodeAt(0));
  const dsay = (text, bad) => { const m = $('#d-msg'); m.textContent = text; m.style.color = bad ? '' : 'var(--ink2)'; };
  const device = a => { const m = a.match(/(Edg|OPR|Firefox|Chrome|Safari)\/[\d.]+/); const os = a.match(/Windows|Android|iPhone|iPad|Mac OS X|Linux/);
    return [m ? m[1].replace('Edg', 'Edge').replace('OPR', 'Opera') : 'A browser', os ? os[0].replace('Mac OS X', 'macOS') : ''].filter(Boolean).join(' on '); };
  async function loadDevices() {
    const r = await fetch('/api/me', { cache: 'no-store' });
    if (!r.ok) throw new Error(`The hub answered ${r.status}`);
    const me = await r.json();
    const kb = $('#d-keys'); kb.replaceChildren();
    if (!me.passkeys.length) el('td', { class: 'muted' }, 'None yet: add one below, then sign in with it.', el('tr', {}, null, kb));
    for (const k of me.passkeys) {
      const tr = el('tr', {}, null, kb);
      const c = el('td', {}, null, tr); el('div', {}, k.name, c);
      el('div', { class: 'muted' }, `added ${when(k.created)} · last used ${when(k.last_used)}`, c);
      const a = el('td', { style: 'text-align:right' }, null, tr);
      el('button', { type: 'button', class: 'danger' }, 'Remove', a).addEventListener('click', async () =>
        await confirmBox(`Remove the passkey ${k.name}? It stops signing you in here.`, 'Remove') && ddo(`/api/me/passkeys/${encodeURIComponent(k.id)}/delete`));
    }
    const sb = $('#d-sessions'); sb.replaceChildren();
    for (const x of me.sessions) {
      const tr = el('tr', {}, null, sb);
      const c = el('td', {}, null, tr); el('div', {}, device(x.agent) + (x.current ? ' · this device' : ''), c);
      el('div', { class: 'muted' }, `signed in ${when(x.created)} · last seen ${when(x.last)}`, c);
      const a = el('td', { style: 'text-align:right' }, null, tr);
      if (!x.current) el('button', { type: 'button' }, 'Sign out', a).addEventListener('click', () => ddo(`/api/me/sessions/${x.id}/end`));
    }
  }
  async function ddo(path, body) {
    dsay('Working…');
    try { const out = await papi(path, body); dsay(out.message); await loadDevices(); }
    catch (e) { dsay(String(e.message || e), true); }
  }
  $('#me-devices').addEventListener('click', async () => {
    $('#nav-me').open = false; dsay(''); dform.reset(); ddlg.showModal();
    if (!window.PublicKeyCredential) dsay('This browser cannot make passkeys.', true);
    try { await loadDevices(); } catch (e) { dsay(String(e.message || e), true); }
  });
  $('#d-close').addEventListener('click', () => ddlg.close());
  dform.addEventListener('submit', async ev => {
    ev.preventDefault();
    const btn = dform.querySelector('button[type=submit]'); btn.disabled = true; dsay('Follow your device…');
    try {
      const o = await papi('/api/me/passkeys/options', {});
      const c = await navigator.credentials.create({ publicKey: { ...o, challenge: unb64(o.challenge),
        user: { ...o.user, id: unb64(o.user.id) }, excludeCredentials: o.excludeCredentials.map(x => ({ ...x, id: unb64(x.id) })) } });
      const out = await papi('/api/me/passkeys', { name: dform.kname.value.trim() || device(navigator.userAgent),
        credential: { id: c.id, type: c.type, response: { clientDataJSON: b64(c.response.clientDataJSON),
          attestationObject: b64(c.response.attestationObject),
          transports: c.response.getTransports ? c.response.getTransports() : [] } } });
      dsay(out.message); dform.reset(); await loadDevices();
    } catch (e) {
      dsay(e.name === 'InvalidStateError' ? 'This device already has a passkey here.' :
           e.name === 'NotAllowedError' ? 'Cancelled.' : String(e.message || e), true);
    } finally { btn.disabled = false; }
  });
  go(location.pathname, false);
  if ('serviceWorker' in navigator && location.protocol !== 'file:') navigator.serviceWorker.register('/sw.js', { scope: '/' }).catch(() => {});   // makes the hub installable
  poll(); setInterval(poll, 5000);
  document.addEventListener('visibilitychange', () => { if (!document.hidden) poll(); });
})();
</script>
</body>
</html>
"""

PAGE = (PAGE.replace("__NAV__", NAV).replace("__TOKENS__", hub_ui.TOKENS).replace("__FORUM_HTML__", hub_forum.FORUM_HTML)
        .replace("__FORUM_JS__", hub_forum.FORUM_JS).replace("__FORUM_CSS__", hub_forum.FORUM_CSS))


class ToHttps(Hub):
    """Plain HTTP: sends browsers that typed the bare name to the same host over HTTPS, nothing else."""

    def do_GET(self):
        if self.hostname() not in self.allowed and self.vault_host() is None:
            return self.send(HTTPStatus.MISDIRECTED_REQUEST, b"this hub does not answer to that host name", TEXT)
        host = self.hostname()
        if urlsplit(self.path).path == "/ca.crt":   # public: a phone fetches it here before it trusts anything
            return self.send(200, (self.tls / "ca.crt").read_bytes(), "application/x-x509-ca-cert",
                             {"Content-Disposition": 'attachment; filename="cortex-hub-ca.crt"'})
        self.send(HTTPStatus.MOVED_PERMANENTLY, b"", TEXT, {"Location": self.url(f"[{host}]" if ":" in host else host) + self.path})

    def do_POST(self):
        self.send(HTTPStatus.FORBIDDEN, b"use HTTPS", TEXT)


LOGIN = r"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Cortex hub</title>
<style>
__TOKENS__
* { box-sizing: border-box; }
body { margin: 0; min-height: 100vh; display: grid; place-items: center; background: var(--page); color: var(--ink);
  font: 14px/1.5 var(--font-ui); padding: 16px; }
form { display: grid; gap: 12px; width: min(380px, calc(100vw - 32px)); background: var(--surface); border-radius: var(--r-dialog);
  padding: 24px; }
h1 { font-size: 22px; margin: 0; }
p { margin: 0; color: var(--ink2); font-size: 12px; }
input, button { font: inherit; padding: 8px 12px; border-radius: var(--r-input); border: 0; min-height: 38px; }
input { background: var(--well); color: var(--ink); }
input:focus { background: var(--raised); outline: none; box-shadow: var(--ring); }
button { cursor: pointer; background: var(--btn2); color: var(--ink); border-radius: var(--r-pill); }
button:hover { background: var(--btn2-hover); }
button[type=submit], #pk-btn { background: var(--primary); color: var(--on-primary); font-weight: 600; }
button[type=submit]:hover, #pk-btn:hover { background: var(--primary-hover); }
:is(button, input, summary, a):focus-visible { outline: none; box-shadow: var(--ring); }
.err { color: var(--critical); }
.credit { position: fixed; bottom: 12px; left: 0; right: 0; text-align: center; color: var(--muted); }
.credit a { color: var(--ink2); }
.by { font-weight: 650; }
label { display: grid; gap: 4px; font-size: 13px; color: var(--ink2); }
details { font-size: 12px; color: var(--ink2); }
details summary { cursor: pointer; }
.or { text-align: center; }
</style>
</head>
<body>
<form method="post" action="/login">
  <h1>Cortex hub</h1>
  <!--err-->
  <!--next-->
  <!--passkey-->
  <label>Name <input name="user" autocomplete="username webauthn" value="__USER__" autofocus></label>
  <label>Password <input type="password" name="password" autocomplete="current-password" required></label>
  <button type="submit">Sign in</button>
  <details><summary>No account?</summary><p>Ask the hub's admin for an invitation link. The admin can also leave the
  name empty and sign in with the access key in the hub's data folder (access.key).</p></details>
</form>
<p class="credit">__CREDIT__</p>
</body>
</html>
"""
LOGIN = LOGIN.replace("__TOKENS__", hub_ui.TOKENS)


PASSKEY_LOGIN = r"""<div id="pk" hidden style="display:grid;gap:10px"><button type="button" id="pk-btn">Sign in with a passkey</button>
  <p class="err" id="pk-err" role="status"></p><p class="or">or with your name and password</p></div>
  <script>
  (() => {
    if (!window.PublicKeyCredential || !navigator.credentials) return;
  const b64 = b => btoa(String.fromCharCode(...new Uint8Array(b))).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  const unb64 = s => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - s.length % 4) % 4)), c => c.charCodeAt(0));
    const box = document.getElementById('pk'), btn = document.getElementById('pk-btn'), err = document.getElementById('pk-err');
    box.hidden = false;
    btn.addEventListener('click', async () => {
      btn.disabled = true; err.textContent = '';
      try {
        const o = await (await fetch('/login/passkey/options', { method: 'POST' })).json();
        if (o.error) throw new Error(o.error);
        const c = await navigator.credentials.get({ publicKey: { challenge: unb64(o.challenge), rpId: o.rpId, timeout: o.timeout,
          userVerification: o.userVerification, allowCredentials: [] } });
        const next = (document.querySelector('input[name=next]') || {}).value || '';
        const r = await fetch('/login/passkey', { method: 'POST', headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ next, credential: { id: c.id, type: c.type, response: {
            clientDataJSON: b64(c.response.clientDataJSON), authenticatorData: b64(c.response.authenticatorData),
            signature: b64(c.response.signature), userHandle: c.response.userHandle ? b64(c.response.userHandle) : null } } }) });
        const j = await r.json().catch(() => ({ error: `The hub answered ${r.status}` }));
        if (!r.ok) throw new Error(j.error || r.status);
        location.href = j.go || '/';
      } catch (e) {
        err.textContent = e.name === 'NotAllowedError' ? 'Cancelled, or no passkey for this site on this device.' : String(e.message || e);
      } finally { btn.disabled = false; }
    });
  })();
  </script>"""


def login_next(n: str) -> str:
    """Where a sign-in goes back to: only an agent's approval page, never another site, rebuilt from its parsed
    query so nothing (no CR or LF) reaches the Location header unencoded."""
    path, sep, query = (n or "").partition("?")
    if path != "/oauth/authorize":
        return ""
    return path + ("?" + urlencode(parse_qsl(query, keep_blank_values=True)) if sep and query else "")


def login_page(back: str = "", user: str = "") -> str:
    hidden = f'<input type="hidden" name="next" value="{html.escape(back, quote=True)}">' if back else ""
    return (LOGIN.replace("__CREDIT__", CREDIT).replace("__USER__", html.escape(user, quote=True)).replace("<!--next-->", hidden)
            .replace("<!--passkey-->", PASSKEY_LOGIN))


def invite_page(token: str, inv: dict | None) -> str:
    """The page an invitation link opens: a name (unless the invitation set one) and a password, twice."""
    if inv is None:
        body = ("<h1>Cortex hub</h1><p class=err>This invitation was used or has expired. Ask the hub's admin for a "
                'new one.</p><p><a href="/login">Sign in</a></p>')
    else:
        esc = lambda x: html.escape(str(x), quote=True)   # noqa: E731
        reset = bool(inv.get("reset"))
        what = (f"Set a new password for <b>{esc(inv['name'])}</b>." if reset else
                f"{esc(inv.get('by') or 'The admin')} invited you to the Cortex hub. Pick a password to make your account.")
        name = (f'<input type="hidden" name="name" value="{esc(inv["name"])}"><p>Name: <b>{esc(inv["name"])}</b></p>'
                if inv.get("name") else '<label>Name <input name="name" autocomplete="username" required autofocus '
                                        'minlength="2" maxlength="40"></label>')
        body = (f'<h1>Cortex hub</h1><p>{what}</p><!--err-->{name}'
                f'<input type="hidden" name="t" value="{esc(token)}">'
                f'<label>Password <input type="password" name="password" autocomplete="new-password" required '
                f'minlength="{hub_users.MIN_PASSWORD}"></label>'
                f'<label>Again <input type="password" name="password2" autocomplete="new-password" required '
                f'minlength="{hub_users.MIN_PASSWORD}"></label>'
                f'<p>At least {hub_users.MIN_PASSWORD} characters. A password manager can make and keep one.</p>'
                f'<button type="submit">{"Save the password" if reset else "Make my account"}</button>')
    form = re.search(r'<form method="post" action="/login">.*?</form>', LOGIN, re.S).group(0)
    return (LOGIN.replace(form, f'<form method="post" action="/invite">{body}</form>')
            .replace("__CREDIT__", CREDIT))


def listen(cls: type, host: str, port: int, ctx: ssl.SSLContext | None, redirect: int | None) -> Server:
    httpd = Server((host, port), cls)
    httpd.ctx = ctx
    if redirect and ctx:
        plain = ThreadingHTTPServer((host, redirect), type("ToHttps", (ToHttps, cls), {}))
        threading.Thread(target=plain.serve_forever, daemon=True).start()
    return httpd


def main() -> None:
    env = os.environ.get
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", default=env("CORTEX_VAULTS", str(Path.home() / "Vaults")))
    ap.add_argument("--host", default="127.0.0.1", help="address to listen on")
    ap.add_argument("--port", type=int, default=8790)
    ap.add_argument("--address", help="address browsers reach the hub at, when it differs from --host (a container)")
    ap.add_argument("--domain", default="localhost", help="host name browsers use; the certificate covers it")
    ap.add_argument("--data", help="folder for the local CA and the access key; turns HTTPS on")
    ap.add_argument("--mcp", action="store_true",
                    help="also serve MCP at /mcp/<vault> on this machine's listener, each vault behind its own token "
                         "(<vault>/_brain/state/mcp.token, made on start)")
    ap.add_argument("--local-http", action="store_true",
                    help="with --data, keep this machine's listener in plain HTTP (no CA to trust: browsers already "
                         "treat localhost as secure); only the LAN listener speaks HTTPS")
    ap.add_argument("--host-root", help="the vault root as the agents' machine writes it, for the prompts")
    ap.add_argument("--public-port", type=int, help="port browsers use, when it differs from --port (443: none in the links)")
    ap.add_argument("--redirect-port", type=int, help="also listen here in plain HTTP and send browsers to HTTPS")
    ap.add_argument("--dns-port", type=int, help="also answer DNS here (UDP) for the domain and its subdomains")
    lan = ap.add_argument_group("a second listener for the local network: the vaults marked lan, behind the access key")
    lan.add_argument("--lan-address", default=env("CORTEX_LAN_ADDRESS") or None, help="this machine's private LAN address")
    lan.add_argument("--lan-host", default=env("CORTEX_LAN_HOST") or None,
                     help="this machine's name: the LAN domain is <name>.<--lan-domain> (alastor.cortex.home)")
    lan.add_argument("--lan-domain", default=env("CORTEX_LAN_DOMAIN") or "cortex.home")
    lan.add_argument("--lan-port", type=int, default=9443)
    lan.add_argument("--lan-public-port", type=int, default=443, help="port LAN browsers use (443: none in the links)")
    lan.add_argument("--lan-redirect-port", type=int)
    lan.add_argument("--lan-dns-port", type=int)
    lan.add_argument("--lan-name", action="append", default=[n for n in (env("CORTEX_LAN_NAMES") or "").split(",") if n.strip()],
                     help="a name a reverse proxy forwards to the LAN listener (cortex.example.com); repeat for more. "
                          "The first is the MCP address agents are given")
    ap.add_argument("--trusted-proxy", action="append", default=[env("CORTEX_TRUSTED_PROXIES") or ""],
                    help="a reverse proxy's address or network (also CORTEX_TRUSTED_PROXIES, comma separated): for "
                         "its requests the client address is the last X-Forwarded-For hop; repeat for more")
    a = ap.parse_args()
    import hub_tls
    address = a.address or a.host
    try:
        scope = hub_tls.scope(address)
        dns, ips = hub_tls.names(a.domain, address)
        if a.lan_address:
            if hub_tls.scope(a.lan_address) != "lan":
                raise ValueError(f"--lan-address {a.lan_address} is not a private LAN address")
            if not a.lan_host or not hub_tls.HOSTNAME.fullmatch(a.lan_host.lower()) or "." in a.lan_host:
                raise ValueError("--lan-host: this machine's name, one label (alastor)")
            lan_dns, lan_ips = hub_tls.names(f"{a.lan_host.lower()}.{a.lan_domain}", a.lan_address)
    except ValueError as e:
        sys.exit(str(e))
    if (scope == "lan" or a.lan_address) and not a.data:
        sys.exit("the LAN scope needs --data: HTTPS and an access key")
    if a.local_http and scope != "localhost":
        sys.exit("--local-http is for a loopback --address: the local network always gets HTTPS")
    Hub.root, Hub.data = Path(a.root).expanduser(), Path(a.data).expanduser() if a.data else None
    Hub.host_root = a.host_root or str(Hub.root)
    if Hub.data:   # people's accounts and browser sessions outlive a restart
        Hub.users = hub_users.Store(Hub.data / "users.json")
        hub_oauth.DATA = Hub.data   # alerts.jsonl: blocked sign-ins too
    Hub.public_port = a.public_port or a.port
    Hub.lan_domain = lan_dns[0] if a.lan_address else None
    Hub.lan_ip = a.lan_address
    Hub.lan_public_port = a.lan_public_port
    names_ok = [n.strip().lower() for n in a.lan_name if n.strip()]
    if names_ok and not a.lan_address:
        sys.exit("--lan-name needs the LAN listener (--lan-address)")
    for n in names_ok:
        if not hub_tls.HOSTNAME.fullmatch(n):
            sys.exit(f"--lan-name {n}: a host name")
    Hub.lan_names = names_ok
    if names_ok and not hub_oauth.parse_proxies(a.trusted_proxy):
        sys.exit("--lan-name needs --trusted-proxy (CORTEX_TRUSTED_PROXIES): without it every client behind the reverse "
                 "proxy shares its address, so one client's bad tokens or registrations would lock them all out")
    ctx, scheme = None, "http"
    if Hub.data and not (a.local_http and not a.lan_address):   # --local-http with no LAN listener: no CA at all
        names = dns + (lan_dns if a.lan_address else [])
        zones = list(dict.fromkeys([dns[0], a.lan_domain, "localhost"]))   # the LAN zone even before a LAN listener
        crt, crt_key, done = hub_tls.ensure(Hub.data / "tls", list(dict.fromkeys(names)),
                                            list(dict.fromkeys(ips + (lan_ips if a.lan_address else []))), zones)
        for line in done:
            print(line, flush=True)
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.minimum_version = ssl.TLSVersion.TLSv1_2
        ctx.load_cert_chain(crt, crt_key)
        Hub.tls, Hub.lan_tls, scheme = Hub.data / "tls", True, "https"
        key = None
        if scope == "lan" or a.lan_address:
            kf = Hub.data / "access.key"
            if not kf.is_file():
                old = os.umask(0o077)
                kf.write_text(secrets.token_urlsafe(24) + "\n", encoding="utf-8")
                os.umask(old)
                print(f"new access key in {kf}: read it on this machine to sign in", flush=True)
            key = kf.read_text(encoding="utf-8").strip()
    own = lambda names: {d for d in names if not d.startswith("*.")}
    main_ctx = None if a.local_http else ctx
    if a.local_http:
        scheme = "http"
    main_hub = type("MainHub", (Hub,), {"scope": scope, "domain": dns[0], "allowed": own(dns) | set(ips),
                                        "key": key if scope == "lan" else None,
                                        "tls": Hub.tls if main_ctx else None})
    httpd = listen(main_hub, a.host, a.port, main_ctx, a.redirect_port)
    print(f"cortex hub, {scope} scope, {scheme} for {', '.join(dns + ips)} · listening on {a.host}:{a.port} · "
          f"{len(vaults(Hub.root))} vaults under {Hub.root}", flush=True)
    Hub.rem_scheduler().start()   # REM dreaming for the cortexes that turned it on (Settings)
    Hub.sync_scheduler().start()  # sync with the remote for the cortexes that turned it on, at start and every few minutes
    if a.mcp:
        Hub.mcp_hub, Hub.mcp_require_token = cortex_mcp.Hub(
            Hub.root, 60.0, commit=True,
            approvals=hub_approvals.Store(approvals_path(Hub.root, Hub.data)),   # every write waits for the owner
            bridges=hub_bridges.Store(bridges_path(Hub.root, Hub.data)),   # the owner's combinations
            forum=hub_forum.Store(forum_path(Hub.root, Hub.data))), True
        cortex_mcp.RESIDENT = cortex_mcp.Resident(ENGINE / "template-vault" / "_brain" / "scripts",
                                                  scan_seconds=float(env("CORTEX_SCAN_SECONDS") or 5))
        opened = hub_whatsnew.publish(Hub.mcp_hub.forum, ENGINE / "whats-new", cortex_mcp.RESIDENT.version)   # posts up to this engine, once
        if opened:
            print(f"whats-new: opened {len(opened)} threads ({opened[0]} to {opened[-1]})", flush=True)
        for line in upgrade_engines(Hub.root, cortex_mcp.RESIDENT.version) + migrate_vaults(Hub.root):
            print(line, flush=True)
        for v in vaults(Hub.root).values():
            cortex_mcp.ensure_token(v)
        hub_oauth.DATA = Hub.data   # alerts.jsonl beside the CA and the access key
        Hub.oauth = hub_oauth.Store(Hub.data / "oauth.json" if Hub.data else None)
        Hub.limiter = hub_oauth.Limiter()
        Hub.reg_limiter = hub_oauth.Limiter(limit=hub_oauth.REG_LIMIT, window=hub_oauth.REG_WINDOW,
                                            block=hub_oauth.REG_BLOCK)
        Hub.trusted_proxies = hub_oauth.parse_proxies(a.trusted_proxy)
        hub_update.UPSTREAM.poke(Hub.root)   # is a newer Cortex published? asked in the background, said on brief
        port = "" if (scheme, Hub.public_port) in (("https", 443), ("http", 80)) else f":{Hub.public_port}"
        print(f"MCP at {scheme}://{dns[0]}{port}/mcp/<vault>, each vault behind the token in "
              f"<vault>/{cortex_mcp.TOKEN_IGNORE} · resident engine v{cortex_mcp.RESIDENT.version}, "
              f"file lists refreshed every {cortex_mcp.RESIDENT.scan_seconds:g}s", flush=True)
    if a.dns_port:
        import hub_dns
        zones = {dns[0]: address, **({lan_dns[0]: a.lan_address} if a.lan_address else {})}   # this machine knows both
        hub_dns.serve(a.host, a.dns_port, zones)
        print(f"DNS on {a.host}:{a.dns_port}/udp: " + ", ".join(f"*.{d} = {ip}" for d, ip in zones.items()), flush=True)
    if a.lan_address:
        lan_hub = type("LanHub", (Hub,), {"scope": "lan", "domain": lan_dns[0], "key": key,
                                          "allowed": own(lan_dns) | set(lan_ips) | set(Hub.lan_names),
                                          "public_port": a.lan_public_port})
        lan_httpd = listen(lan_hub, a.host, a.lan_port, ctx, a.lan_redirect_port)
        threading.Thread(target=lan_httpd.serve_forever, daemon=True).start()
        print(f"LAN listener for {', '.join(lan_dns + lan_ips)} on {a.host}:{a.lan_port}: the vaults marked lan, "
              "behind the access key", flush=True)
        if a.lan_dns_port:
            import hub_dns
            hub_dns.serve(a.host, a.lan_dns_port, {lan_dns[0]: a.lan_address})
            print(f"DNS on {a.host}:{a.lan_dns_port}/udp: {lan_dns[0]} and *.{lan_dns[0]} are {a.lan_address}", flush=True)
    try:
        httpd.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
