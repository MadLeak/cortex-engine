"""Deploy smoke: the same requests against a running Cortex hub (Python or Rust image) and a normalised transcript out, so
two runs can be diffed. Panel, /api/vaults, MCP (initialize, tools/list, brief, ask, curate with the approval round trip,
finish), forum (API and MCP), review. Throwaway vault only: it writes a note and a forum thread.
Usage: python rust/tools/deploy_smoke.py --port 18791 --token-file <vault>/_brain/state/mcp.token [--vault claude] [--no-write]"""
import argparse
import json
import re
import sys
import urllib.error
import urllib.request

ap = argparse.ArgumentParser()
ap.add_argument("--port", type=int, required=True)
ap.add_argument("--token-file", required=True)
ap.add_argument("--vault", default="claude")
ap.add_argument("--domain", default="cortex.localhost")
ap.add_argument("--up", default="Browser and Dev Server Traps")
ap.add_argument("--tag", default="smoke")
ap.add_argument("--no-write", action="store_true")
a = ap.parse_args()
sys.stdout.reconfigure(encoding="utf-8")
BASE = f"http://127.0.0.1:{a.port}"
HOST = f"{a.domain}:{a.port}"
TOKEN = open(a.token_file, encoding="utf-8").read().strip()
CSRF = ""
out = {}
VOLATILE = re.compile(r"\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:?\d{2})?|\d{8}-\d{6}-[0-9a-f]{8}|[0-9a-f]{32,}|\b[0-9a-f]{8}\b|\d{4}-\d{2}-\d{2} \d{2}:\d{2}")
DROP = ("built", "seq", "ts", "t", "time", "date", "created", "updated", "at", "decided_t", "id")


def norm(x):
    if isinstance(x, str):
        return VOLATILE.sub("<v>", x.replace(str(a.port), "<port>"))
    if isinstance(x, list):
        return [norm(i) for i in x]
    if isinstance(x, dict):
        return {k: norm(v) for k, v in x.items() if k not in DROP}
    return x


def call(method, path, body=None, headers=None, raw=False):
    h = {"Host": HOST, "Origin": f"http://{HOST}", **(headers or {})}
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        h.setdefault("Content-Type", "application/json")
    req = urllib.request.Request(BASE + path, data=data, headers=h, method=method)
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            code, text, ct = r.status, r.read().decode("utf-8", "replace"), r.headers.get("content-type", "")
    except urllib.error.HTTPError as e:
        code, text, ct = e.code, e.read().decode("utf-8", "replace"), e.headers.get("content-type", "")
    if raw:
        return code, text, ct
    try:
        return code, json.loads(text)
    except ValueError:
        return code, text


AUTH = {"Authorization": f"Bearer {TOKEN}", "Accept": "application/json, text/event-stream"}


def rpc(method, params=None, headers=None, i=1):
    body = {"jsonrpc": "2.0", "id": i, "method": method}
    if params is not None:
        body["params"] = params
    return call("POST", f"/mcp/{a.vault}", body, headers or AUTH)


def mcp(name, args):
    code, r = rpc("tools/call", {"name": name, "arguments": args})
    if isinstance(r, dict) and "result" in r:
        txt = "\n".join(c.get("text", "") for c in r["result"].get("content", []))
        return code, txt, r["result"].get("isError", False)
    return code, r, None


def step(k, v):
    out[k] = norm(v)


def head(t, n):
    return t[:n] if isinstance(t, str) else t


code, html, ct = call("GET", "/", raw=True)
m = re.search(r'name="cortex-csrf" content="([^"]+)"', html)
CSRF = m.group(1) if m else ""
step("panel", {"status": code, "type": ct.split(";")[0], "title": re.findall(r"<title>(.*?)</title>", html)[:1], "csrf": bool(CSRF),
               "has_views": all(s in html for s in ("Review", "Forum"))})
for p in ("/health", "/api/vaults", "/api/bridges", "/api/forum", f"/api/review?vault={a.vault}", "/api/approvals", "/api/me", "/login",
          "/manifest.webmanifest", "/sw.js", "/icon.svg"):
    code, r = call("GET", p)
    if isinstance(r, str):
        r = r[:200]
    if p.startswith("/api/review") and isinstance(r, dict):
        r = {k: (len(v) if isinstance(v, (list, dict)) else v) for k, v in r.items()}
    if p == "/api/forum" and isinstance(r, dict):
        r = {"n": len(r.get("threads", [])), "first": [t.get("title") for t in r.get("threads", [])[:3]], "cats": r.get("categories")}
    step("GET " + p, {"status": code, "body": r})
code, r = rpc("initialize", {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "smoke", "version": "1"}})
step("mcp initialize", {"status": code, "result": {k: r["result"].get(k) for k in ("protocolVersion", "serverInfo", "capabilities")}
                        if isinstance(r, dict) and "result" in r else r})
code, r = rpc("tools/list", None, AUTH, 2)
step("mcp tools/list", {"status": code, "tools": [t["name"] for t in r["result"]["tools"]] if isinstance(r, dict) and "result" in r else r})
code, r = rpc("tools/list", None, {"Authorization": "Bearer wrong"}, 2)
step("mcp bad token", {"status": code})
code, t, err = mcp("cortex", {"action": "brief", "query": "browser dev server traps"})
step("mcp brief", {"status": code, "err": err, "head": head(t, 1500)})
code, t, err = mcp("cortex", {"action": "ask", "query": "dev server port already in use"})
step("mcp ask", {"status": code, "err": err, "head": head(t, 1500)})
code, t, err = mcp("cortex", {"action": "forum", "op": "list"})
step("mcp forum list", {"status": code, "err": err, "head": head(t, 600)})
if not a.no_write:
    title = f"Deploy rehearsal {a.tag} note"
    cur = {"verb": "create", "args": {"layer": 3, "title": title, "summary": "A throwaway note the deploy rehearsal wrote.", "up": a.up}}
    code, t, err = mcp("cortex_curate", cur)
    step("mcp curate (no approval)", {"status": code, "err": err, "head": head(t, 500)})
    rid = None
    if isinstance(t, str):
        mm = re.search(r"Request ([0-9a-f]{6,}) is waiting", t)
        rid = mm.group(1) if mm else None
    step("curate request id found", bool(rid))
    out["_raw_curate"] = norm(t) if not rid else "ok"
    if rid:
        code, r = call("POST", "/api/approvals/decide", {"id": rid, "decision": "approve"}, {"X-Cortex-Csrf": CSRF})
        step("approve", {"status": code, "body": r})
        code, t, err = mcp("cortex_curate", {**cur, "approval": rid})
        step("mcp curate (approved)", {"status": code, "err": err, "head": head(t, 500)})
    code, t, err = mcp("cortex", {"action": "finish", "used": [a.up], "learnings": [{"title": f"Rehearsal learning {a.tag}", "summary": "What the deploy rehearsal learned.", "up": a.up, "content": "The rehearsal wrote this through finish.", "evidence": "deploy_smoke.py", "truth": "historical"}]})
    step("mcp finish", {"status": code, "err": err, "head": head(t, 600)})
    code, r = call("POST", "/api/forum/post", {"category": "general", "title": f"smoke thread {a.tag}", "text": "posted by the deploy smoke"},
                   {"X-Cortex-Csrf": CSRF})
    step("forum post", {"status": code, "body": r})
    tid = r.get("id") if isinstance(r, dict) else None
    code, r = call("POST", "/api/forum/reply", {"id": tid, "text": "and a reply"}, {"X-Cortex-Csrf": CSRF})
    step("forum reply", {"status": code, "keys": sorted(r) if isinstance(r, dict) else r})
    code, r = call("GET", f"/api/forum/thread?id={tid}")
    step("forum thread", {"status": code, "posts": [p.get("text") for p in r.get("posts", [])] if isinstance(r, dict) else r})
    code, t, err = mcp("cortex", {"action": "forum", "op": "read", "id": tid})
    step("mcp forum read", {"status": code, "head": head(t, 400)})
    code, r = call("GET", f"/api/review?vault={a.vault}")
    step("review after write", {"status": code, "keys": sorted(r) if isinstance(r, dict) else r})
json.dump(out, sys.stdout, indent=1, ensure_ascii=False, sort_keys=True)
