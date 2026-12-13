"""Forward/back compatibility of the hub's data between the Python and the Rust image, in the shape a reverse proxy gives
(LAN scope behind the access key, https links). One run = one engine; run `write TAG` then `read` against whichever engine
holds the data now, switch images on the same folder, and run again. Everything an earlier engine wrote must be there:
forum threads, an invitation (users.json), an OAuth client (oauth.json), a decided approval (approvals.json), the note
and the learning (git), the vault's bearer token. Throwaway data only.
Usage: python rust/tools/deploy_compat.py --base http://127.0.0.1:19443 --host cortex.example.test --data <hub-data> \
         --token-file <bearer file> --state <state.json> (write TAG | read) [--insecure]"""
import argparse
import json
import re
import ssl
import sys
import urllib.error
import urllib.parse
import urllib.request
import uuid

ap = argparse.ArgumentParser()
ap.add_argument("--base", required=True)
ap.add_argument("--host", required=True)
ap.add_argument("--data", required=True, help="the hub's data folder (access.key is read from it)")
ap.add_argument("--token-file", required=True)
ap.add_argument("--state", required=True)
ap.add_argument("--vault", default="claude")
ap.add_argument("--up", default="Browser and Dev Server Traps")
ap.add_argument("--insecure", action="store_true")
ap.add_argument("op", choices=["write", "read"])
ap.add_argument("tag", nargs="?", default="x")
a = ap.parse_args()
sys.stdout.reconfigure(encoding="utf-8")
ctx = ssl.create_default_context()
if a.insecure:
    ctx.check_hostname, ctx.verify_mode = False, ssl.CERT_NONE
# the session cookie is Secure (the proxy gives https) and this client speaks http to the Rust hub: keep it by hand
COOKIE = ""
BEARER = open(a.token_file, encoding="utf-8").read().strip()
KEY = open(a.data.rstrip("/") + "/access.key", encoding="utf-8").read().strip()
CSRF = ""


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kw):
        return None


opener = urllib.request.build_opener(NoRedirect, urllib.request.HTTPSHandler(context=ctx))


def call(method, path, body=None, headers=None, form=None):
    global COOKIE
    h = {"Cookie": COOKIE, "Host": a.host, "X-Forwarded-For": "192.168.50.7", "X-Forwarded-Proto": "https", "Origin": f"https://{a.host}", **(headers or {})}
    if not h["Origin"]:
        del h["Origin"]   # an agent sends none
    data = None
    if body is not None:
        data, h["Content-Type"] = json.dumps(body).encode(), "application/json"
    if form is not None:
        data, h["Content-Type"] = urllib.parse.urlencode(form).encode(), "application/x-www-form-urlencoded"
    req = urllib.request.Request(a.base + path, data=data, headers=h, method=method)
    try:
        with opener.open(req, timeout=60) as r:
            code, text, hd = r.status, r.read().decode("utf-8", "replace"), r.headers
    except urllib.error.HTTPError as e:
        code, text, hd = e.code, e.read().decode("utf-8", "replace"), e.headers
    sc = hd.get("Set-Cookie", "")
    if sc.startswith("cortex_hub=") and not sc.startswith("cortex_hub=;"):
        COOKIE = sc.split(";")[0]
    try:
        return code, json.loads(text)
    except ValueError:
        return code, text


def mcp(name, args):
    code, r = call("POST", f"/mcp/{a.vault}", {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}},
                   {"Authorization": f"Bearer {BEARER}", "Accept": "application/json", "Origin": "", "Cookie": ""})
    if isinstance(r, dict) and "result" in r:
        return "\n".join(c.get("text", "") for c in r["result"].get("content", [])), r["result"].get("isError", False)
    print("mcp call failed:", code, str(r)[:300], file=sys.stderr)
    return r, True


def login():
    global CSRF
    code, r = call("POST", "/login", None, form={"key": KEY, "next": "/"})
    code, html = call("GET", "/")
    m = re.search(r'name="cortex-csrf" content="([^"]+)"', html if isinstance(html, str) else "")
    CSRF = m.group(1) if m else ""
    return code, bool(CSRF)


def post(path, body):
    return call("POST", path, body, {"X-Cortex-Csrf": CSRF})


state = {}
try:
    state = json.load(open(a.state, encoding="utf-8"))
except OSError:
    pass
seen = {}
code, ok = login()
seen["login"] = {"status": code, "csrf": ok}
if a.op == "write":
    t = a.tag
    code, r = post("/api/forum/post", {"category": "general", "title": f"compat thread {t}", "text": f"written by {t}"})
    seen["forum post"] = code
    code, r = post("/api/users/invite", {"name": f"invitee-{t}"})
    seen["invite"] = code
    code, r = call("POST", "/oauth/register", {"redirect_uris": ["https://example.test/cb"], "client_name": f"client-{t}", "token_endpoint_auth_method": "none"},
                   {"Accept": "application/json"})
    seen["oauth register"] = code
    if isinstance(r, dict) and r.get("client_id"):
        state.setdefault("clients", {})[t] = r["client_id"]
    cur = {"verb": "create", "args": {"layer": 3, "title": f"Compat note {t}", "summary": "written for the compatibility run", "up": a.up}}
    txt, err = mcp("cortex_curate", cur)
    m = re.search(r"Request ([0-9a-f]{6,}) is waiting", txt if isinstance(txt, str) else "")
    seen["curate asked"] = bool(m)
    if m:
        code, r = post("/api/approvals/decide", {"id": m.group(1), "decision": "approve"})
        seen["approve"] = code
        txt, err = mcp("cortex_curate", {**cur, "approval": m.group(1)})
        seen["curate approved"] = (not err, str(txt)[:80])
    txt, err = mcp("cortex", {"action": "finish", "used": [a.up], "learnings": [{"title": f"Compat learning {t}", "summary": f"run {t} noted {uuid.uuid4().hex} {uuid.uuid4().hex}", "up": a.up,
                                                                                   "content": f"written by {t} through finish {uuid.uuid4().hex} {uuid.uuid4().hex}", "evidence": "deploy_compat.py", "truth": "historical"}]})
    seen["finish"] = (not err, re.findall(r"committed \w+", str(txt))[:1] or str(txt)[:300])
    state.setdefault("tags", []).append(t)
    json.dump(state, open(a.state, "w", encoding="utf-8"))
# the read side: everything every earlier tag wrote
tags = state.get("tags", [])
code, r = call("GET", "/api/forum")
titles = [x.get("title") for x in r.get("threads", [])] if isinstance(r, dict) else []
seen["forum has"] = {t: f"compat thread {t}" in titles for t in tags}
code, r = call("GET", "/api/users")
invites = json.dumps(r) if isinstance(r, dict) else ""
seen["invites have"] = {t: f"invitee-{t}" in invites for t in tags}
seen["oauth clients known"] = {}
for t, cid in state.get("clients", {}).items():
    q = urllib.parse.urlencode({"client_id": cid, "redirect_uri": "https://example.test/cb", "response_type": "code", "code_challenge": "x" * 43,
                                "code_challenge_method": "S256", "state": "s", "resource": f"https://{a.host}/mcp/{a.vault}"})
    code, r = call("GET", "/oauth/authorize?" + q)
    seen["oauth clients known"][t] = (code, str(r)[:70])
txt, err = mcp("cortex", {"action": "brief", "query": "compat note"})
seen["bearer works (brief)"] = not err
code, r = call("GET", "/api/vaults")
seen["vaults"] = [v.get("name") for v in r.get("vaults", [])] if isinstance(r, dict) else r
import os
seen["data files"] = sorted(os.listdir(a.data))
json.dump(seen, sys.stdout, indent=1, ensure_ascii=False, sort_keys=True)
print()
