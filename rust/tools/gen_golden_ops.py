"""Golden fixture for the panel's writes (rust/crates/cortex-hub-http, owner/ops.rs, tests/ops.rs): one cortex's settings
(`GET/POST /api/cortex/<folder>/...`), "connect an agent" (`POST /api/connect`) and the review's decisions
(`POST /api/review/apply`). Starts the PYTHON hub (scripts/cortex_hub.py --mcp, this machine's listener, plain HTTP, domain
cortex.localhost, a data folder) on real vaults made by scripts/new_vault.py (one from examples/fern-cortex), sends the
requests below with the page's CSRF token and a same-origin header, and records status, content type and body, with ids,
hashes, instants, tokens and temporary paths normalised. The Rust test makes the same folders, starts the Rust binary and
compares.

Usage: python rust/tools/gen_golden_ops.py
"""
import http.client
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
os.environ["CORTEX_STARTER_PACKS"] = "0"   # these recordings are of empty vaults
sys.path.insert(0, str(ROOT / "scripts"))
OUT = ROOT / "rust" / "fixtures" / "golden" / "ops.json"
DOMAIN = "cortex.localhost"
ENV = {"CORTEX_GIT_NAME": "Ada Owner", "CORTEX_GIT_EMAIL": "ada@owner.test", "CORTEX_OWNER": "Ada", "CORTEX_STRATA": "http://127.0.0.1:9",
       "PYTHONUTF8": "1", "PYTHONIOENCODING": "utf-8", "CORTEX_UPDATE_CHECK": "0"}
VAULTS = [{"name": "Fern Cortex", "from": "examples/fern-cortex"}, {"name": "Kale Cortex"}, {"name": "Mint Cortex"}]
DATA = {"scopes.json": json.dumps({"Fern Cortex": "lan", "Kale Cortex": "local"})}
MEMORIES = {"-Users-ana-Dev-fern-api/memory/a.md": "---\nname: Fern api\ndescription: the fern api\ntype: project\n---\nThe fern api runs on port 8080.\n",
            "-Users-ana-Dev-fern-api/memory/MEMORY.md": "- [a](a.md)\n"}
FERN = "/api/cortex/Fern%20Cortex"
KALE = "/api/cortex/Kale%20Cortex"
MINT = "/api/cortex/Mint%20Cortex"

# [name, method, path, body (a dict, or a string sent as is), extra: {"csrf": False, "origin": "x", "sleep": seconds}]
REQUESTS = [
    ["settings", "GET", f"{FERN}/settings", None, {}],
    ["settings of an unknown cortex", "GET", "/api/cortex/Nope/settings", None, {}],
    ["settings with a longer path", "GET", f"{FERN}/x/settings", None, {}],
    ["save config", "POST", f"{FERN}/settings", {"config": {"half_life_days": 45, "learner": "fern-bot", "vault": "Fern 2", "rem_enabled": True}}, {}],
    ["save the same again", "POST", f"{FERN}/settings", {"config": {"half_life_days": 45}}, {}],
    ["save nothing", "POST", f"{FERN}/settings", {}, {}],
    ["save a bad value", "POST", f"{FERN}/settings", {"config": {"half_life_days": 0}}, {}],
    ["save an unknown key", "POST", f"{FERN}/settings", {"config": {"nope": 1}}, {}],
    ["scope to local", "POST", f"{FERN}/settings", {"config": {"max_provisional": 60}, "scope": "local"}, {}],
    ["scope lan without a lan address", "POST", f"{KALE}/settings", {"scope": "lan"}, {}],
    ["scope unknown", "POST", f"{KALE}/settings", {"scope": "world"}, {}],
    ["the cards", "GET", "/api/vaults", None, {}],
    ["settings after", "GET", f"{FERN}/settings", None, {}],
    ["no csrf", "POST", f"{FERN}/settings", {}, {"csrf": False}],
    ["a foreign origin", "POST", f"{FERN}/settings", {}, {"origin": "http://evil.example"}],
    ["no origin", "POST", f"{FERN}/settings", {}, {"origin": None}],
    ["unknown cortex", "POST", "/api/cortex/Nope/settings", {}, {}],
    ["unknown action", "POST", f"{FERN}/frobnicate", {}, {}],
    ["not an object", "POST", f"{FERN}/settings", "[1]", {}],
    ["remote", "POST", f"{FERN}/remote", {"url": "https://git.example.test/ana/fern.git"}, {}],
    ["remote with credentials", "POST", f"{FERN}/remote", {"url": "https://tok@git.example.test/a/b"}, {}],
    ["remote read back", "GET", f"{FERN}/settings", None, {}],
    ["remote removed", "POST", f"{FERN}/remote", {"url": ""}, {}],
    ["push token", "POST", f"{FERN}/push-token", {"token": "gen-xxxxxxxxxxxx"}, {}],
    ["push token bad", "POST", f"{FERN}/push-token", {"token": "has space"}, {}],
    ["push without a remote", "POST", f"{FERN}/push", {}, {}],
    ["push token removed", "POST", f"{FERN}/push-token", {"token": ""}, {}],
    ["rotate the token", "POST", f"{FERN}/rotate-token", {}, {}],
    ["ideas", "POST", f"{KALE}/ideas", {}, {}],
    ["dream now", "POST", f"{KALE}/rem-run", {}, {"sleep": 2.5}],
    ["settings after dreaming", "GET", f"{KALE}/settings", None, {}],
    ["sync now", "POST", f"{KALE}/sync-run", {}, {"sleep": 2.5}],
    ["settings after syncing", "GET", f"{KALE}/settings", None, {}],
    ["delete with the wrong name", "POST", f"{MINT}/delete", {"confirm": "mint"}, {}],
    ["delete", "POST", f"{MINT}/delete", {"confirm": "Mint Cortex"}, {}],
    ["the cards after", "GET", "/api/vaults", None, {}],
    ["deleted cortex", "GET", f"{MINT}/settings", None, {}],
    # connect
    ["connect: no agent", "POST", "/api/connect", {}, {}],
    ["connect: bad kind", "POST", "/api/connect", {"agent": "Bo", "kind": "vim"}, {}],
    ["connect: bad role", "POST", "/api/connect", {"agent": "Bo", "kind": "codex", "role": "boss"}, {}],
    ["connect: bad python", "POST", "/api/connect", {"agent": "Bo", "kind": "codex", "python": "perl"}, {}],
    ["connect: lan without a lan address", "POST", "/api/connect", {"agent": "Bo", "kind": "codex", "scope": "lan"}, {}],
    ["connect: a vault that is not there", "POST", "/api/connect", {"agent": "Bo", "kind": "codex", "vault": "Ghost"}, {}],
    ["connect: a bad cortex name", "POST", "/api/connect", {"agent": "Bo", "kind": "codex", "name": "../x"}, {}],
    ["connect: the cortex exists", "POST", "/api/connect", {"agent": "Bo", "kind": "codex", "name": "Kale Cortex"}, {}],
    ["connect: bad memories", "POST", "/api/connect", {"agent": "Bo", "kind": "codex", "vault": "Kale Cortex", "memories": "x"}, {}],
    ["connect: unknown memory", "POST", "/api/connect", {"agent": "Bo", "kind": "codex", "vault": "Kale Cortex", "memories": ["-nope"]}, {}],
    ["connect: a new cortex for claude code", "POST", "/api/connect", {"agent": "Ivy Agent", "kind": "claude-code"}, {}],
    ["connect: a named cortex for codex, reader", "POST", "/api/connect", {"agent": "Cy", "kind": "codex", "role": "reader", "name": "Cy Notes"}, {}],
    ["connect: an existing cortex for gemini", "POST", "/api/connect", {"agent": "Di", "kind": "gemini", "vault": "Kale Cortex"}, {}],
    ["connect: opencode", "POST", "/api/connect", {"agent": "Ed", "kind": "opencode", "vault": "Kale Cortex", "role": "curator"}, {}],
    ["connect: hermes with memories", "POST", "/api/connect", {"agent": "Flo", "kind": "hermes", "vault": "Kale Cortex", "memories": ["-Users-ana-Dev-fern-api"]}, {}],
    ["connect: no csrf", "POST", "/api/connect", {"agent": "Bo", "kind": "codex"}, {"csrf": False}],
    ["the cards with the new cortexes", "GET", "/api/vaults", None, {}],
    # review
    ["review apply: no csrf", "POST", "/api/review/apply", {}, {"csrf": False}],
    ["review apply: nothing", "POST", "/api/review/apply", {}, {}],
    ["review apply: unknown cortex", "POST", "/api/review/apply", {"vault": "Ghost", "decisions": {}}, {}],
    ["review apply: decisions not an object", "POST", "/api/review/apply", {"vault": "Fern Cortex", "decisions": [1]}, {}],
    ["review apply: an unknown decision", "POST", "/api/review/apply", {"vault": "Fern Cortex", "decisions": {"$K1": "maybe"}}, {}],
    ["review apply: decisions", "POST", "/api/review/apply", {"vault": "Fern Cortex", "decisions": {"$K1": "consolidated", "$K2": "obsolete", "$K3": "skip", "no such node": "fix"}}, {}],
    ["review after", "GET", "/api/review?vault=Fern%20Cortex", None, {}],
    ["review apply: again", "POST", "/api/review/apply", {"vault": "Fern Cortex", "decisions": {"$K1": "consolidated"}}, {}],
]


def make_vaults(root: Path):
    for v in VAULTS:
        cmd = [sys.executable, str(ROOT / "scripts" / "new_vault.py"), str(root / v["name"]), "--name", v["name"], "--agent", "tester",
               "--owner", "Ada", "--learner", "tester", "--git-name", "Base", "--git-email", "base@x.test"]
        if v.get("from"):
            cmd += ["--from", str(ROOT / v["from"])]
        r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8")
        assert r.returncode == 0, r.stdout + r.stderr


def node_keys(vault: Path) -> list:
    import review_prep
    bc, v = review_prep.load(vault)
    return sorted(v.by_key())[:3]


def seed(base: Path, keys: list):
    data, mem = base / "data", base / "claude-projects"
    for rel, text in DATA.items():
        (data / rel).parent.mkdir(parents=True, exist_ok=True)
        (data / rel).write_text(text, encoding="utf-8", newline="\n")
    items = [{"id": k, "action": "consolidate", "title": k} for k in keys]
    (data / "review").mkdir(parents=True, exist_ok=True)
    (data / "review" / "Fern Cortex.jsonl").write_text("".join(json.dumps(i) + "\n" for i in items), encoding="utf-8", newline="\n")
    for rel, text in MEMORIES.items():
        (mem / rel).parent.mkdir(parents=True, exist_ok=True)
        (mem / rel).write_text(text, encoding="utf-8", newline="\n")


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


PATHS = re.compile(r"(?:[A-Za-z]:)?[^\s\"']*?vaults[\\/]+")


def normalise(text: str) -> str:
    text = PATHS.sub("<root>/", text)
    text = re.sub(r"(?:[A-Za-z]:)?[^\s\"']*?claude-projects[\\/]+", "<mem>/", text)
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:[+-]\d\d:\d\d)?", "<T>", text)
    text = re.sub(r"\b[0-9a-f]{7,40}\b", "<H>", text)
    text = re.sub(r"\d+ (?:second|minute|hour|day)s? ago", "<ago>", text)
    text = re.sub(r"[A-Za-z0-9_-]+", lambda m: "<TOKEN>" if len(m.group(0)) == 43 else m.group(0), text)   # a urlsafe token: one run of 43
    text = re.sub(r"since \d{4}-\d\d-\d\d", "since <D>", text)
    text = re.sub(r"localhost:\d{2,5}", "localhost:<P>", text)
    return text


def main():
    base = Path(tempfile.mkdtemp(prefix="ops-golden-"))
    try:
        root = base / "vaults"
        root.mkdir()
        make_vaults(root)
        keys = node_keys(root / "Fern Cortex")
        seed(base, keys)
        port = free_port()
        env = dict(os.environ, **ENV, CORTEX_MEMORY_ROOT=str(base / "claude-projects"))
        proc = subprocess.Popen([sys.executable, str(ROOT / "scripts" / "cortex_hub.py"), "--root", str(root), "--data", str(base / "data"),
                                 "--local-http", "--domain", DOMAIN, "--port", str(port), "--mcp"],
                                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        steps = []
        try:
            for _ in range(200):
                try:
                    socket.create_connection(("127.0.0.1", port), 0.2).close()
                    break
                except OSError:
                    time.sleep(0.1)
            host = f"127.0.0.1:{port}"
            c = http.client.HTTPConnection("127.0.0.1", port, timeout=120)
            c.request("GET", "/", headers={"Host": host})
            csrf = re.search(r'name="cortex-csrf" content="([^"]+)"', c.getresponse().read().decode("utf-8")).group(1)
            c.close()
            for name, method, path, body, extra in REQUESTS:
                headers = {"Host": host}
                if method == "POST":
                    if extra.get("csrf", True):
                        headers["X-Cortex-Csrf"] = csrf
                    origin = extra.get("origin", f"http://{host}")
                    if origin:
                        headers["Origin"] = origin
                raw = None
                if body is not None:
                    text = body if isinstance(body, str) else json.dumps(body)
                    for i, k in enumerate(keys, 1):
                        text = text.replace(f"$K{i}", k)
                    raw = text.encode("utf-8")
                    headers["Content-Type"] = "application/json"
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=300)
                c.request(method, path, headers=headers, body=raw)
                r = c.getresponse()
                answer = r.read().decode("utf-8", errors="replace")
                steps.append({"name": name, "method": method, "path": path, "body": body, "extra": extra, "status": r.status,
                              "type": r.getheader("Content-Type"), "text": normalise(answer)})
                c.close()
                if extra.get("sleep"):
                    time.sleep(extra["sleep"])
        finally:
            proc.terminate()
            proc.wait()
        OUT.write_text(json.dumps({"domain": DOMAIN, "env": ENV, "vaults": VAULTS, "data": DATA, "memories": MEMORIES, "keys": keys, "steps": steps},
                                  ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
        print(len(steps), "steps ->", OUT)
    finally:
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
