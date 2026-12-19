"""Golden fixture for the LAN scope's addresses (rust/crates/cortex-hub-http, owner.rs / owner/panel.rs, tests/lan.rs): the
`lan_url`, `ip_url` and `url` of every card in /api/vaults, `CORTEX_LAN_NAMES` (the names a reverse proxy forwards: every panel
by path on the proxied name, no by-IP link), `CORTEX_TRUSTED_PROXIES`, and where the hub tells agents and people to connect
(`/api/connect`, rotate-token, `/api/users`, the OAuth discovery documents).

Starts the PYTHON hub (scripts/cortex_hub.py --mcp) on real vaults made by scripts/new_vault.py, in three set-ups, and sends
the requests below (each with its own Host and, behind a proxy, X-Forwarded-For):
  machine    this machine's listener (plain HTTP, --local-http) of a hub with a LAN address: the cards carry lan_url and ip_url
  machine-p  the same with --lan-public-port 8443 (a port in the LAN links)
  proxy      the LAN listener (HTTPS, behind the access key) with two --lan-name and --trusted-proxy 127.0.0.1, as a reverse
             proxy that terminates TLS in front of it reaches it; requested by the proxied names, by the LAN name and by IP
It records status, content type, Location, the session cookie's attributes and the body, with ports, ids, hashes, instants and
tokens normalised. TLS and the CA are not compared: the Rust hub is plain HTTP and its proxy terminates TLS (--public-https).

Usage: python rust/tools/gen_golden_lan.py
"""
import http.client
import json
import os
import re
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
os.environ["CORTEX_STARTER_PACKS"] = "0"   # these recordings are of empty vaults
OUT = ROOT / "rust" / "fixtures" / "golden" / "lan.json"
ENV = {"CORTEX_GIT_NAME": "Ada Owner", "CORTEX_GIT_EMAIL": "ada@owner.test", "CORTEX_OWNER": "Ada", "CORTEX_STRATA": "http://127.0.0.1:9",
       "PYTHONUTF8": "1", "PYTHONIOENCODING": "utf-8", "CORTEX_UPDATE_CHECK": "0"}
VAULTS = [{"name": "Fern Cortex"}, {"name": "Kale Cortex"}, {"name": "Moss Notes"}]
KEY = "lan-golden-access-key-0123456789"
DATA = {"scopes.json": json.dumps({"Fern Cortex": "lan", "Kale Cortex": "local", "Moss Notes": "lan"}), "access.key": KEY + "\n"}
LAN_IP, LAN_HOST, LAN_DOMAIN = "192.168.1.50", "box", "cortex.home"
PROXIED = ["cortex.example.com", "alt.example.com"]
FERN = "/api/cortex/Fern%20Cortex"

COMMON = [
    ["the cards", "GET", "/api/vaults", None, {}],
    ["the settings say whether the hub has a lan address", "GET", f"{FERN}/settings", None, {}],
    ["the people's base", "GET", "/api/users", None, {}],
    ["rotate the token: the url agents are given", "POST", f"{FERN}/rotate-token", {}, {}],
    ["connect: lan", "POST", "/api/connect", {"agent": "Bo", "kind": "codex", "vault": "Kale Cortex", "scope": "lan"}, {}],
    ["the cards after connecting", "GET", "/api/vaults", None, {}],
    ["connect: a new cortex, local", "POST", "/api/connect", {"agent": "Ivy", "kind": "claude-code"}, {}],
    ["discovery: the protected resource", "GET", "/.well-known/oauth-protected-resource/mcp/Fern%20Cortex", None, {}],
    ["discovery: the authorization server", "GET", "/.well-known/oauth-authorization-server", None, {}],
    ["mcp without a token", "POST", "/mcp/Fern%20Cortex", {"jsonrpc": "2.0", "id": 1, "method": "ping"}, {"mcp": True}],
]

LAN_ARGS_PY = ["--lan-address", LAN_IP, "--lan-host", LAN_HOST, "--lan-domain", LAN_DOMAIN]
LAN_ARGS_RUST = ["--lan-address", LAN_IP, "--lan-domain", f"{LAN_HOST}.{LAN_DOMAIN}"]


def with_host(steps, host, **extra):
    return [[n, m, p, b, {**e, "host": host, **extra}] for n, m, p, b, e in steps]


CASES = [
    {"name": "machine", "listener": "main",
     "python": ["--local-http", "--domain", "cortex.localhost", *LAN_ARGS_PY],
     "rust": ["--domain", "cortex.localhost", *LAN_ARGS_RUST],
     "steps": with_host(COMMON, "127.0.0.1:{port}")
              + [["settings: scope lan", "POST", f"{FERN}/settings", {"scope": "lan"}, {"host": "127.0.0.1:{port}"}],
                 ["settings: scope local", "POST", f"{FERN}/settings", {"scope": "local"}, {"host": "127.0.0.1:{port}"}],
                 ["the cards, by the machine's name", "GET", "/api/vaults", None, {"host": "cortex.localhost:{port}"}],
                 ["the cards, after the scopes", "GET", "/api/vaults", None, {"host": "127.0.0.1:{port}"}]]},
    {"name": "machine-p", "listener": "main",
     "python": ["--local-http", "--domain", "cortex.localhost", *LAN_ARGS_PY, "--lan-public-port", "8443"],
     "rust": ["--domain", "cortex.localhost", *LAN_ARGS_RUST, "--lan-public-port", "8443"],
     "steps": with_host([COMMON[0], COMMON[2], COMMON[3]], "127.0.0.1:{port}")},
    {"name": "no-lan", "listener": "main",
     "python": ["--local-http", "--domain", "cortex.localhost"],
     "rust": ["--domain", "cortex.localhost"],
     "steps": with_host(COMMON[:6], "127.0.0.1:{port}")
              + [["settings: scope lan without a lan address", "POST", f"{FERN}/settings", {"scope": "lan"}, {"host": "127.0.0.1:{port}"}]]},
    {"name": "proxy", "listener": "lan",
     "python": ["--local-http", "--domain", "cortex.localhost", *LAN_ARGS_PY, "--lan-name", PROXIED[0], "--lan-name", PROXIED[1].upper(),
                "--trusted-proxy", "127.0.0.1"],
     "rust": ["--lan", "--domain", f"{LAN_HOST}.{LAN_DOMAIN}", *LAN_ARGS_RUST, "--public-https", "--lan-name", PROXIED[0], "--lan-name",
              PROXIED[1].upper(), "--trusted-proxy", "127.0.0.1"],
     "steps": [["unsigned: the cards", "GET", "/api/vaults", None, {"host": PROXIED[0], "xff": "198.51.100.7"}],
               ["unsigned: the page", "GET", "/", None, {"host": PROXIED[0], "xff": "198.51.100.7"}],
               ["a foreign host", "GET", "/login", None, {"host": "evil.example", "xff": "198.51.100.7"}],
               ["passkey options by the proxied name", "POST", "/login/passkey/options", {}, {"host": PROXIED[0], "xff": "198.51.100.7", "login": False}],
               ["sign in by the proxied name", "POST", "/login", "key=" + KEY, {"host": PROXIED[0], "xff": "198.51.100.7", "login": True, "form": True}],
               *with_host(COMMON, PROXIED[0], xff="198.51.100.7"),
               ["the cards by the second proxied name", "GET", "/api/vaults", None, {"host": PROXIED[1], "xff": "198.51.100.8"}],
               ["the people's base by the second name", "GET", "/api/users", None, {"host": PROXIED[1], "xff": "198.51.100.8"}],
               ["sign in by the lan name", "POST", "/login", "key=" + KEY, {"host": f"{LAN_HOST}.{LAN_DOMAIN}", "login": True, "form": True}],
               ["the cards by the lan name", "GET", "/api/vaults", None, {"host": f"{LAN_HOST}.{LAN_DOMAIN}"}],
               ["the people's base by the lan name", "GET", "/api/users", None, {"host": f"{LAN_HOST}.{LAN_DOMAIN}"}],
               ["rotate the token by the lan name", "POST", f"{FERN}/rotate-token", {}, {"host": f"{LAN_HOST}.{LAN_DOMAIN}"}],
               ["sign in by ip", "POST", "/login", "key=" + KEY, {"host": LAN_IP, "login": True, "form": True}],
               ["the cards by ip", "GET", "/api/vaults", None, {"host": LAN_IP}],
               ["the cards by a vault's name", "GET", "/api/vaults", None, {"host": f"fern-cortex.{LAN_HOST}.{LAN_DOMAIN}"}]]},
]


def make_vaults(root: Path):
    for v in VAULTS:
        cmd = [sys.executable, str(ROOT / "scripts" / "new_vault.py"), str(root / v["name"]), "--name", v["name"], "--agent", "tester",
               "--owner", "Ada", "--learner", "tester", "--git-name", "Base", "--git-email", "base@x.test"]
        r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8")
        assert r.returncode == 0, r.stdout + r.stderr


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def normalise(text: str, ports: list) -> str:
    text = re.sub(r"(?:[A-Za-z]:)?[^\s\"']*?vaults[\\/]+", "<root>/", text)
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:[+-]\d\d:\d\d)?", "<T>", text)
    text = re.sub(r"\d{4}-\d\d-\d\d", "<D>", text)
    text = re.sub(r"\b[0-9a-f]{7,40}\b", "<H>", text)
    text = re.sub(r"\d+ (?:second|minute|hour|day)s? ago", "<ago>", text)
    text = re.sub(r"[A-Za-z0-9_-]+", lambda m: "<TOKEN>" if len(m.group(0)) == 43 else m.group(0), text)
    for p in ports:
        text = re.sub(rf":{p}\b", ":<P>", text)
    return text


def cookie_shape(set_cookie):
    return re.sub(r"cortex_hub=[^;]+", "cortex_hub=<S>", set_cookie) if set_cookie else None


def main():
    cases = []
    for case in CASES:
        base = Path(tempfile.mkdtemp(prefix="lan-golden-"))
        try:
            root, data = base / "vaults", base / "data"
            root.mkdir()
            make_vaults(root)
            for rel, text in DATA.items():
                (data / rel).parent.mkdir(parents=True, exist_ok=True)
                (data / rel).write_text(text, encoding="utf-8", newline="\n")
            port, lan_port = free_port(), free_port()
            env = dict(os.environ, **ENV, CORTEX_MEMORY_ROOT=str(base / "claude-projects"))
            proc = subprocess.Popen([sys.executable, str(ROOT / "scripts" / "cortex_hub.py"), "--root", str(root), "--data", str(data),
                                     "--port", str(port), "--lan-port", str(lan_port), "--mcp", *case["python"]],
                                    env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            target = lan_port if case["listener"] == "lan" else port
            steps, cookie, csrf = [], None, None
            ctx = ssl._create_unverified_context()

            def call(method, path, headers, raw):
                if case["listener"] == "lan":
                    c = http.client.HTTPSConnection("127.0.0.1", target, timeout=300, context=ctx)
                else:
                    c = http.client.HTTPConnection("127.0.0.1", target, timeout=300)
                try:
                    c.request(method, path, headers=headers, body=raw)
                    r = c.getresponse()
                    try:
                        text = r.read().decode("utf-8", errors="replace")
                    except http.client.IncompleteRead as e:   # the hub closed on a refusal: what arrived is the answer
                        text = e.partial.decode("utf-8", errors="replace")
                    return (r.status, r.getheader("Content-Type"), r.getheader("Location"), r.getheader("Set-Cookie"), text)
                except (OSError, http.client.HTTPException) as e:
                    return (0, None, None, None, type(e).__name__)
                finally:
                    c.close()

            try:
                for _ in range(300):
                    try:
                        socket.create_connection(("127.0.0.1", target), 0.2).close()
                        break
                    except OSError:
                        time.sleep(0.1)
                else:
                    raise RuntimeError("the hub did not start")
                for name, method, path, body, extra in case["steps"]:
                    host = extra["host"].replace("{port}", str(target))
                    headers = {"Host": host}
                    if extra.get("xff"):
                        headers["X-Forwarded-For"] = extra["xff"]
                    if cookie:
                        headers["Cookie"] = cookie
                    if method == "POST":
                        origin_host = host
                        scheme = "https" if case["listener"] == "lan" else "http"
                        if not extra.get("login") and not extra.get("mcp"):
                            if csrf:
                                headers["X-Cortex-Csrf"] = csrf
                            headers["Origin"] = f"{scheme}://{origin_host}"
                    raw = None
                    if body is not None:
                        raw = (body if isinstance(body, str) else json.dumps(body)).encode("utf-8")
                        headers["Content-Type"] = "application/x-www-form-urlencoded" if extra.get("form") else "application/json"
                    status, ctype, location, set_cookie, text = call(method, path, headers, raw)
                    if extra.get("login") and set_cookie:
                        cookie = set_cookie.split(";")[0]
                        s2 = call("GET", "/", {"Host": host, "Cookie": cookie, **({"X-Forwarded-For": extra["xff"]} if extra.get("xff") else {})}, None)
                        m = re.search(r'name="cortex-csrf" content="([^"]+)"', s2[4])
                        csrf = m.group(1) if m else csrf
                    elif csrf is None and case["listener"] == "main":
                        s2 = call("GET", "/", {"Host": host}, None)
                        m = re.search(r'name="cortex-csrf" content="([^"]+)"', s2[4])
                        csrf = m.group(1) if m else None
                    steps.append({"name": name, "method": method, "path": path, "body": body, "extra": extra, "status": status, "type": ctype,
                                  "location": location, "cookie": cookie_shape(set_cookie), "text": normalise(text, [port, lan_port])})
            finally:
                proc.terminate()
                proc.wait()
            cases.append({"name": case["name"], "listener": case["listener"], "rust": case["rust"], "steps": steps})
        finally:
            shutil.rmtree(base, ignore_errors=True)
    OUT.write_text(json.dumps({"env": ENV, "vaults": VAULTS, "data": DATA, "cases": cases}, ensure_ascii=False, indent=1) + "\n",
                   encoding="utf-8", newline="\n")
    print(sum(len(c["steps"]) for c in cases), "steps in", len(cases), "cases ->", OUT)


if __name__ == "__main__":
    main()
