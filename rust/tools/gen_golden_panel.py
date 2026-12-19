"""Golden fixture for the hub's panel routes (rust/crates/cortex-hub-http, owner/panel.rs, tests/panel.rs). Starts the PYTHON
hub (scripts/cortex_hub.py, this machine's listener, plain HTTP, domain cortex.localhost, a data folder with scopes) on
temporary folders made from the `setup` below, sends it the requests below and records what it answers: status, content
type, Location, Content-Disposition and the body (small bodies whole, big or binary ones by length and SHA-256), with the
page's CSRF token, the panel's build instants and `t` normalised. The Rust test builds the same folders from the fixture's
`setup`, sends the same requests and compares.

Usage: python rust/tools/gen_golden_panel.py
"""
import base64
import hashlib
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
from datetime import datetime, timedelta
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import cortex_hub  # noqa: E402

OUT = ROOT / "rust" / "fixtures" / "golden" / "panel.json"
DOMAIN = "cortex.localhost"

GRAPH = {"version": "3.4.0", "cold": {"_inbox": 2}, "nodes": [
    {"id": "a", "layer": 1, "status": "consolidated"}, {"id": "b", "layer": 2, "status": "seed"},
    {"id": "c", "layer": 2, "status": "provisional"}, {"id": "d", "layer": 3, "status": "obsolete"},
    {"id": "e", "layer": 3, "status": "seed"}]}
ACTIVITY = ("window.BRAIN_ACTIVITY = " + json.dumps({"events": [
    {"i": 1, "t": "<NOW-30H>", "e": "recall", "q": "old"},
    {"i": 2, "t": "<NOW-2H>", "e": "read", "title": "A note"},
    {"i": 3, "t": "<NOW-1H>", "e": "activated", "title": "hidden"},
    {"i": 4, "t": "<NOW-40M>", "e": "recall", "q": "what is in the fern?"},
    {"i": 5, "t": "<NOW-30M>", "e": "used", "note": "credited"},
    {"i": 6, "t": "<NOW-5M>", "e": "recall", "q": ""},
]}) + ";\n")
SETUP = {
    "vaults": {
        "Fern Cortex": {"_brain/scripts/brain.py": "", "_brain/config.json": json.dumps({"layers": 4}),
                        "_brain/Panel.html": "<!doctype html><title>Fern panel</title>",
                        "_brain/state/activity.js": ACTIVITY, "_brain/generated/graph.json": json.dumps(GRAPH),
                        "_brain/generated/orbit.svg": "<svg xmlns='http://www.w3.org/2000/svg'/>"},
        "Kale Cortex": {"_brain/scripts/brain.py": "", "_brain/config.json": "{}",
                        "_brain/generated/graph.json": json.dumps({"nodes": [{"layer": 1, "status": "seed"}]})},
        "Mint": {"_brain/scripts/brain.py": "", "_brain/config.json": "{\"layers\": 9}"},
    },
    "data": {"scopes.json": json.dumps({"Fern Cortex": "lan", "Kale Cortex": "local"})},
    "review": {"review/Fern Cortex.jsonl": "\n".join(json.dumps(x) for x in [
        {"id": "r1", "action": "consolidate", "title": "T1"}, {"id": "r2", "action": "fix", "decided": True},
        {"id": "r3", "action": "merge", "title": "ñ"}, {"id": "r1", "action": "obsolete", "title": "T1b"}]) + "\nnot json\n",
               "review/progress.json": json.dumps({"done": 3, "of": 10})},
    "memories": {"-Users-ana-Dev-fern-api/memory/a.md": "x", "-Users-ana-Dev-fern-api/memory/MEMORY.md": "x",
                 "-Users-ana-Dev-fern-api/memory/b.md": "y", "-home-bo-projects-Zed/memory/c.md": "z",
                 "-empty/memory/MEMORY.md": "x", "-Users-ana/memory/q.md": "q", "-x-Dev/memory/q.md": "q"},
}
REQUESTS = [
    ["page root", None, "GET", "/"], ["page agents", None, "GET", "/agents"], ["page panel", None, "GET", "/panel/fern/x"],
    ["page forum", None, "GET", "/forum"], ["page head", None, "HEAD", "/wall"],
    ["manifest", None, "GET", "/manifest.webmanifest"], ["sw", None, "GET", "/sw.js"], ["icon svg", None, "GET", "/icon.svg"],
    ["icon 192", None, "GET", "/icon-192.png"], ["icon 512", None, "GET", "/icon-512.png"],
    ["no ca", None, "GET", "/ca.crt"],
    ["vaults", None, "GET", "/api/vaults"],
    ["review list", None, "GET", "/api/review"], ["review one", None, "GET", "/api/review?vault=Fern%20Cortex"],
    ["review none", None, "GET", "/api/review?vault=Kale%20Cortex"], ["review unknown", None, "GET", "/api/review?vault=Nope"],
    ["memories", None, "GET", "/api/memories"],
    ["v redirect", None, "GET", "/v/fern"], ["v panel by folder", None, "GET", "/v/Fern%20Cortex/"],
    ["v panel by label", None, "GET", "/v/fern/"], ["v panel file", None, "GET", "/v/fern/Panel.html"],
    ["v activity", None, "GET", "/v/fern/state/activity.js"], ["v orbit", None, "GET", "/v/fern/generated/orbit.svg"],
    ["v kale empty activity", None, "GET", "/v/kale/state/activity.js"], ["v kale no panel", None, "GET", "/v/kale/"],
    ["v kale no orbit", None, "GET", "/v/kale/generated/orbit.svg"], ["v mint label", None, "GET", "/v/mint/state/activity.js"],
    ["v unknown", None, "GET", "/v/nope/"], ["v other file", None, "GET", "/v/fern/config.json"],
    ["v combined none", None, "GET", "/v/fern/combined.json"], ["v combined activity none", None, "GET", "/v/fern/combined-activity.json?since=x"],
    ["v empty name", None, "GET", "/v//x"],
    ["own root", "fern", "GET", "/"], ["own panel", "fern", "GET", "/Panel.html"], ["own activity", "fern", "GET", "/state/activity.js"],
    ["own orbit", "fern", "GET", "/generated/orbit.svg"], ["own other", "fern", "GET", "/nope"], ["own login", "fern", "GET", "/login"],
    ["own api", "fern", "GET", "/api/vaults"], ["own combined", "fern", "GET", "/combined.json"],
    ["own kale root", "kale", "GET", "/"], ["own kale activity", "kale", "GET", "/state/activity.js"],
    ["unknown own host", "nobody", "GET", "/"], ["foreign host", "!evil.example", "GET", "/"],
    ["bare domain", "!" + DOMAIN, "GET", "/agents"],
    ["post nowhere", None, "POST", "/nowhere"],
]


def iso(t):
    return t.isoformat(timespec="seconds")


def materialise(base: Path):
    now = datetime.now()
    sub = lambda s: (s.replace("<NOW-30H>", iso(now - timedelta(hours=30))).replace("<NOW-2H>", iso(now - timedelta(hours=2)))  # noqa: E731
                     .replace("<NOW-1H>", iso(now - timedelta(hours=1))).replace("<NOW-40M>", iso(now - timedelta(minutes=40)))
                     .replace("<NOW-30M>", iso(now - timedelta(minutes=30))).replace("<NOW-5M>", iso(now - timedelta(minutes=5))))
    root, data, mem = base / "vaults", base / "data", base / "claude-projects"
    for v, files in SETUP["vaults"].items():
        for rel, text in files.items():
            (root / v / rel).parent.mkdir(parents=True, exist_ok=True)
            (root / v / rel).write_text(sub(text), encoding="utf-8", newline="\n")
    for rel, text in SETUP["data"].items():
        (data / rel).parent.mkdir(parents=True, exist_ok=True)
        (data / rel).write_text(text, encoding="utf-8", newline="\n")
    for rel, text in SETUP["review"].items():
        (data / rel).parent.mkdir(parents=True, exist_ok=True)
        (data / rel).write_text(text, encoding="utf-8", newline="\n")
    for rel, text in SETUP["memories"].items():
        (mem / rel).parent.mkdir(parents=True, exist_ok=True)
        (mem / rel).write_text(text, encoding="utf-8", newline="\n")
    return root, data, mem


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def normalise_json(path: str, text: str) -> str:
    """Every instant is the run's own (the panel's build time, the events' ages): `<T>`; the figures made from them stay."""
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d", "<T>", text)
    return re.sub(r"(localhost):\d{2,5}/", r"\1:<P>/", text)


def csrf_of(body: str) -> str:
    pre, post = cortex_hub.PAGE.replace("__CREDIT__", cortex_hub.CREDIT).split("__CSRF__")
    assert body.startswith(pre) and body.endswith(post), "the page is not the template"
    return body[len(pre):len(body) - len(post)]


def main():
    base = Path(tempfile.mkdtemp(prefix="panel-golden-"))
    try:
        root, data, mem = materialise(base)
        port = free_port()
        env = dict(os.environ, CORTEX_MEMORY_ROOT=str(mem), PYTHONIOENCODING="utf-8")
        proc = subprocess.Popen([sys.executable, str(ROOT / "scripts" / "cortex_hub.py"), "--root", str(root), "--data", str(data),
                                 "--local-http", "--domain", DOMAIN, "--port", str(port)],
                                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            for _ in range(100):
                try:
                    socket.create_connection(("127.0.0.1", port), 0.2).close()
                    break
                except OSError:
                    time.sleep(0.1)
            steps = []
            for name, host, method, path in REQUESTS:
                h = f"{host[1:]}:{port}" if host and host.startswith("!") else (f"{host}.{DOMAIN}:{port}" if host else f"127.0.0.1:{port}")
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
                c.request(method, path, headers={"Host": h}, body=b"" if method == "POST" else None)
                r = c.getresponse()
                raw = r.read()
                step = {"name": name, "host": host, "method": method, "path": path, "status": r.status,
                        "type": r.getheader("Content-Type"), "location": r.getheader("Location"),
                        "disposition": r.getheader("Content-Disposition")}
                ctype = step["type"] or ""
                if method == "HEAD":
                    step["len"] = 0
                elif ctype.startswith("text/html") and len(raw) > 20000:
                    text = raw.decode("utf-8")
                    token = csrf_of(text)
                    step["sha"] = hashlib.sha256(text.replace(token, "<CSRF>").encode()).hexdigest()
                    step["len"] = len(text.replace(token, "<CSRF>").encode())
                elif ctype.startswith("image/png"):
                    step["b64"] = base64.b64encode(raw).decode()
                else:
                    step["body"] = normalise_json(path, raw.decode("utf-8"))
                steps.append(step)
                c.close()
        finally:
            proc.terminate()
            proc.wait()
        OUT.write_text(json.dumps({"domain": DOMAIN, "setup": SETUP, "steps": steps}, ensure_ascii=False, indent=1) + "\n",
                       encoding="utf-8", newline="\n")
        print(len(steps), "steps ->", OUT)
    finally:
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
