"""Golden fixture for the hub's OAuth (rust/crates/cortex-hub, oauth.rs). Runs a scripted scenario against
scripts/hub_oauth.py (the PYTHON store and helpers, on a temp dir, with a fixed clock, counting tokens and the alerts
recorded instead of written) and stores every call with its result, the alerts it raised and the oauth.json it left on
disk (line ends as '\n': Python writes the platform's own). The Rust test (rust/crates/cortex-hub/tests/oauth.rs)
replays the calls and compares everything.

Usage: python rust/tools/gen_golden_oauth.py
"""
import base64
import hashlib
import json
import shutil
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import hub_oauth  # noqa: E402

OUT = ROOT / "rust" / "fixtures" / "golden" / "oauth.json"
T0 = 1700000000.0
RESOURCES = {"R-fern": "Fern Cortex", "R-kale": "Kale Cortex"}


def challenge_of(verifier):
    return base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()


VERIFIER = "v" * 43 + "-._~" + "A" * 20
CHALLENGE = challenge_of(VERIFIER)


class Tokens:
    def __init__(self):
        self.n = 0

    def token_urlsafe(self, k=32):
        self.n += 1
        return f"tok{self.n:05d}-{k}"


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    tmp = Path(tempfile.mkdtemp(prefix="oauth-golden-"))
    alerts = []
    clock = SimpleNamespace(now=T0)
    hub_oauth.secrets = Tokens()
    hub_oauth.alert = lambda kind, vault, detail: alerts.append([kind, vault, detail])
    path = tmp / "data" / "oauth.json"
    store = hub_oauth.Store(path, clock=lambda: clock.now)
    limiters = {}
    ops = []

    def do(o):
        o = dict(o)
        if "now" in o:
            clock.now = o["now"]
        nonlocal store
        alerts.clear()
        k = o["op"]
        try:
            if k == "clean_uri":
                r = [hub_oauth.clean_uri(u) for u in o["uris"]]
            elif k == "redirect_ok":
                r = [hub_oauth.redirect_ok(u) for u in o["uris"]]
            elif k == "redirect_matches":
                r = [hub_oauth.redirect_matches(o["registered"], g) for g in o["given"]]
            elif k == "pkce":
                r = [hub_oauth.pkce_ok(v, c) for v, c in o["pairs"]]
            elif k == "with_query":
                r = [hub_oauth.with_query(u, p) for u, p in o["cases"]]
            elif k == "limit_key":
                r = [hub_oauth.limit_key(a) for a in o["addrs"]]
            elif k == "client_address":
                trusted = hub_oauth.parse_proxies(o["trusted"])
                r = [hub_oauth.client_address(p, f, trusted) for p, f in o["cases"]]
            elif k == "metadata":
                r = hub_oauth.metadata(o["base"])
            elif k == "stamp":
                r = [hub_oauth.stamp(t) for t in o["times"]]
            elif k == "limiter":   # events: [["fail"|"wait", addr, now]]
                lim = hub_oauth.Limiter(clock=lambda: clock.now, limit=o["limit"], window=o["window"], block=o["block"])
                r = []
                for ev, addr, now in o["events"]:
                    clock.now = now
                    r.append(lim.fail(addr) if ev == "fail" else lim.wait(addr))
            elif k == "register":
                r = store.register(o["meta"])
            elif k == "client":
                r = store.client(o["id"])
            elif k == "new_code":
                r = store.new_code(o["client"], o["redirect_uri"], o["challenge"], o["vault"], o["resource"])
            elif k == "exchange":
                r = store.exchange(o["form"], RESOURCES.get)
            elif k == "refresh":
                r = store.refresh(o["form"], RESOURCES.get)
            elif k == "check_access":
                r = store.check_access(o["token"], o["vault"])
            elif k == "revoke":
                r = store.revoke(o["id"])
            elif k == "sessions":
                r = store.sessions()
            elif k == "reload":
                store = hub_oauth.Store(path, clock=lambda: clock.now)
                r = None
            else:
                raise SystemExit(k)
            res = {"ok": r}
        except hub_oauth.OAuthError as e:
            res = {"err": [e.error, e.description, e.status]}
        o["expect"] = res
        o["alerts"] = [list(a) for a in alerts]
        if not o.pop("nofile", False):
            o["file"] = path.read_bytes().decode("utf-8").replace("\r\n", "\n") if path.is_file() else None
        ops.append(o)
        return res.get("ok")

    # ---- pure helpers
    do({"op": "clean_uri", "uris": [
        "http://localhost:33418/callback", "https://example.com/cb", "", "a b", "http://a/\x7f", "http://[::1]:80/x",
        "http://[::1/x", "http://h:99999/x", "http://h:abc/x", "http://h:/x", "HTTP://H/x", "http://h/x?", "http://h/x#",
        "http://h", "http://h?q=1", "myapp://cb", "myapp:cb", "/relative", "//host/x", "http://u:p@h:1/x", "x" * 2001,
        "http://h/ä", "file:///etc/passwd", "http://[fe80::1%25eth0]/x", "http://%5B::1%5D/", "javascript:alert(1)",
        "http://h/a b", "https://h.example:443/cb?x=1&y=2", "http://127.0.0.1:1/", "http://localhost./"]})
    do({"op": "redirect_ok", "uris": [
        "http://localhost:33418/callback", "https://example.com/cb", "http://example.com/cb", "http://127.0.0.1/x",
        "http://[::1]:9/x", "https://h/x#f", "myapp://cb", "http:///x", "https://", "http://localhost", "ftp://localhost/x"]})
    do({"op": "redirect_matches", "registered": ["http://localhost:1/cb", "https://app.example/cb"], "given": [
        "http://localhost:9999/cb", "http://localhost:9999/other", "https://app.example/cb", "https://app.example:1/cb",
        "http://127.0.0.1:1/cb", "http://localhost:1/cb?x=1", "http://localhost:2/cb#f", "http://localhost/cb", "x y"]})
    do({"op": "pkce", "pairs": [[VERIFIER, CHALLENGE], [VERIFIER, CHALLENGE[:-1] + "A"], [None, CHALLENGE], ["short", CHALLENGE],
                                ["v" * 129, CHALLENGE], ["v" * 42 + "!", CHALLENGE]]})
    do({"op": "with_query", "cases": [["http://h/cb", {"code": "a b", "iss": "http://x:1", "state": "ü&="}],
                                      ["http://h/cb?x=1", {"a": "b"}], ["http://h/cb?", {"a": "b"}], ["http://h/cb", {}]]})
    do({"op": "limit_key", "addrs": ["1.2.3.4", "2001:db8:1:2:3:4:5:6", "::ffff:1.2.3.4", "[::1]:80", "1.2.3.4:80", "nonsense",
                                     " 10.0.0.1 ", "2001:DB8::1", "fe80::1"]})
    do({"op": "client_address", "trusted": ["10.0.0.0/8,192.168.1.1"], "cases": [
        ["10.1.2.3", ["8.8.8.8, 9.9.9.9"]], ["10.1.2.3", []], ["10.1.2.3", ["junk"]], ["1.1.1.1", ["8.8.8.8"]],
        ["192.168.1.1", ["2001:db8::1"]], ["nonsense", ["8.8.8.8"]], ["::ffff:10.0.0.1", ["7.7.7.7"]]]})
    do({"op": "metadata", "base": "https://hub.example"})
    do({"op": "stamp", "times": [None, 0, T0, T0 + 86399.9, 951782400.0, 4102444800.0]})
    do({"op": "limiter", "limit": 3, "window": 100.0, "block": 50.0, "events": [
        ["wait", "1.1.1.1", T0], ["fail", "1.1.1.1", T0], ["fail", "1.1.1.1", T0 + 1], ["fail", "1.1.1.1", T0 + 2],
        ["wait", "1.1.1.1", T0 + 3], ["wait", "1.1.1.1", T0 + 52], ["wait", "1.1.1.1", T0 + 53], ["fail", "1.1.1.1", T0 + 60],
        ["fail", "1.1.1.1", T0 + 61], ["fail", "1.1.1.1", T0 + 62], ["fail", "2001:db8::1", T0], ["fail", "2001:db8::2", T0 + 1],
        ["fail", "2001:db8::3", T0 + 2], ["wait", "2001:db8::9", T0 + 3], ["fail", "3.3.3.3", T0 + 10],
        ["fail", "3.3.3.3", T0 + 200], ["fail", "3.3.3.3", T0 + 201], ["wait", "3.3.3.3", T0 + 202]]})

    # ---- registration
    t = T0
    for meta in [
        "not an object", {}, {"redirect_uris": []}, {"redirect_uris": ["http://example.com/cb"]},
        {"redirect_uris": ["http://localhost:1/cb"] * 11}, {"redirect_uris": ["http://localhost:1/cb"], "grant_types": ["implicit"]},
        {"redirect_uris": ["http://localhost:1/cb"], "grant_types": ["refresh_token"]},
        {"redirect_uris": ["http://localhost:1/cb"], "response_types": ["token"]},
        {"redirect_uris": ["http://localhost:1/cb"], "client_name": "  Ñandú \x01\x7f Agent  " + "z" * 100},
        {"redirect_uris": ["http://localhost:1/cb"], "client_name": 42},
        {"redirect_uris": ["http://localhost:1/cb"], "client_name": "\x01"},
        {"redirect_uris": ["http://localhost:1/cb", "https://app.example/cb"], "grant_types": ["authorization_code"]},
    ]:
        t += 1
        do({"op": "register", "now": t, "meta": meta})
    cid = do({"op": "register", "now": T0 + 20, "meta": {"redirect_uris": ["http://localhost:33418/callback"],
                                                          "client_name": "Claude Code"}})["client_id"]
    do({"op": "client", "id": cid})
    do({"op": "client", "id": "nope"})
    do({"op": "client", "id": None})
    # a client never approved is forgotten after ten minutes
    do({"op": "client", "now": T0 + 20 + 601, "id": cid})
    do({"op": "reload"})
    cid = do({"op": "register", "now": T0 + 1000, "meta": {"redirect_uris": ["http://localhost:33418/callback"],
                                                            "client_name": "Claude Code"}})["client_id"]
    R = "http://localhost:4444/callback"

    def code(now, vault="Fern Cortex", resource="R-fern", challenge=CHALLENGE, client=None, ruri=R):
        return do({"op": "new_code", "now": now, "client": client or cid, "redirect_uri": ruri,
                   "challenge": challenge, "vault": vault, "resource": resource})

    def form(**kw):
        return {k: v for k, v in kw.items() if v is not None}

    # ---- the code exchange, and each way it fails
    now = T0 + 1010
    c1 = code(now)
    for label, f in [
        ("unknown client", form(client_id="nope", code=c1)),
        ("no code", form(client_id=cid)),
        ("unknown code", form(client_id=cid, code="nope")),
    ]:
        do({"op": "exchange", "now": now + 1, "form": f})
    do({"op": "exchange", "now": now + 2, "form": form(client_id=cid, code=c1, redirect_uri="http://localhost:1/other",
                                                        code_verifier=VERIFIER)})        # wrong redirect: the code is gone
    c2 = code(now + 3)
    do({"op": "exchange", "now": now + 4, "form": form(client_id=cid, code=c2, redirect_uri=R, code_verifier="x" * 50)})  # pkce
    c3 = code(now + 5)
    do({"op": "exchange", "now": now + 6, "form": form(client_id=cid, code=c3, redirect_uri=R, code_verifier=VERIFIER,
                                                        resource="R-kale")})            # wrong target, code stays
    pair = do({"op": "exchange", "now": now + 7, "form": form(client_id=cid, code=c3, redirect_uri=R, code_verifier=VERIFIER,
                                                               resource="R-fern")})
    do({"op": "exchange", "now": now + 8, "form": form(client_id=cid, code=c3, redirect_uri=R, code_verifier=VERIFIER)})  # reuse
    do({"op": "check_access", "now": now + 9, "token": pair["access_token"], "vault": "Fern Cortex"})   # revoked by the reuse
    c4 = code(now + 10)
    pair = do({"op": "exchange", "now": now + 12, "form": form(client_id=cid, code=c4, redirect_uri=R, code_verifier=VERIFIER)})
    c4_expired = code(now + 13)
    do({"op": "exchange", "now": now + 13 + 61, "form": form(client_id=cid, code=c4_expired, redirect_uri=R,
                                                              code_verifier=VERIFIER)})   # expired
    assert pair, ops[-1]["expect"]
    access, refresh = pair["access_token"], pair["refresh_token"]
    # ---- access tokens
    do({"op": "check_access", "now": now + 13, "token": "nope", "vault": "Fern Cortex"})
    do({"op": "check_access", "now": now + 14, "token": access, "vault": "Fern Cortex"})
    do({"op": "check_access", "now": now + 80, "token": access, "vault": "Fern Cortex"})
    do({"op": "sessions", "now": now + 81})
    do({"op": "check_access", "now": now + 81 + 3601, "token": access, "vault": "Fern Cortex"})   # idle
    do({"op": "sessions", "now": now + 81 + 3602})
    # ---- refresh: rotation, the retry grace, reuse
    f = lambda tok, **kw: form(client_id=cid, refresh_token=tok, **kw)
    do({"op": "refresh", "now": now + 5000, "form": form(client_id=cid)})
    do({"op": "refresh", "now": now + 5000, "form": f("nope")})
    do({"op": "refresh", "now": now + 5000, "form": form(client_id="other", refresh_token=refresh)})
    do({"op": "refresh", "now": now + 5000, "form": f(refresh, resource="R-kale")})
    p2 = do({"op": "refresh", "now": now + 5001, "form": f(refresh, resource="R-fern")})
    p2b = do({"op": "refresh", "now": now + 5010, "form": f(refresh)})               # the retry gets the same pair
    do({"op": "refresh", "now": now + 5040, "form": f(refresh)})                     # too late: a leak, session revoked
    do({"op": "refresh", "now": now + 5041, "form": f(p2["refresh_token"])})         # the session is revoked now
    do({"op": "check_access", "now": now + 5042, "token": p2["access_token"], "vault": "Fern Cortex"})
    # a fresh session: rotate twice, then an older refresh token leaks
    c5 = code(now + 6000)
    s2 = do({"op": "exchange", "now": now + 6001, "form": form(client_id=cid, code=c5, redirect_uri=R, code_verifier=VERIFIER)})
    r1 = s2["refresh_token"]
    s3 = do({"op": "refresh", "now": now + 6002, "form": f(r1)})
    s4 = do({"op": "refresh", "now": now + 6100, "form": f(s3["refresh_token"])})
    do({"op": "refresh", "now": now + 6101, "form": f(r1)})                           # an old one: revoked
    # wrong vault: an access token of one cortex at another revokes the session
    c6 = code(now + 7000, vault="Kale Cortex", resource="R-kale")
    s5 = do({"op": "exchange", "now": now + 7001, "form": form(client_id=cid, code=c6, redirect_uri=R, code_verifier=VERIFIER)})
    do({"op": "check_access", "now": now + 7002, "token": s5["access_token"], "vault": "Fern Cortex"})
    do({"op": "check_access", "now": now + 7003, "token": s5["access_token"], "vault": "Kale Cortex"})
    # the owner revokes
    c7 = code(now + 8000)
    s6 = do({"op": "exchange", "now": now + 8001, "form": form(client_id=cid, code=c7, redirect_uri=R, code_verifier=VERIFIER)})
    do({"op": "sessions", "now": now + 8002})
    fid = [s["id"] for s in store.sessions() if s["state"] == "active" and s["vault"] == "Fern Cortex"][-1]
    do({"op": "revoke", "now": now + 8003, "id": "nope"})
    do({"op": "revoke", "now": now + 8004, "id": fid})
    do({"op": "revoke", "now": now + 8005, "id": fid})
    do({"op": "check_access", "now": now + 8006, "token": s6["access_token"], "vault": "Fern Cortex"})
    do({"op": "refresh", "now": now + 8007, "form": f(s6["refresh_token"])})
    do({"op": "sessions", "now": now + 8008})
    do({"op": "reload"})
    do({"op": "sessions", "now": now + 8009})
    # ---- aging: revoked sessions go after a week, idle ones after thirty days
    do({"op": "sessions", "now": now + 8004 + 7 * 86400 + 1})
    do({"op": "register", "now": now + 8004 + 7 * 86400 + 2, "meta": {"redirect_uris": ["https://app.example/cb"]}})
    do({"op": "sessions", "now": now + 40 * 86400})
    do({"op": "register", "now": now + 40 * 86400 + 1, "meta": {"redirect_uris": ["https://app.example/cb"]}})
    # ---- the clients' ceiling
    base = now + 50 * 86400
    for i in range(502):
        do({"op": "register", "now": base + i * 0.001, "meta": {"redirect_uris": ["https://app.example/cb"], "client_name": f"c{i}"},
            "nofile": i not in (0, 499, 500, 501)})

    OUT.write_text(json.dumps({
        "note": "generated by rust/tools/gen_golden_oauth.py from scripts/hub_oauth.py; each op carries Python's result, "
                "the alerts it raised and the oauth.json it left on disk", "t0": T0, "resources": RESOURCES, "ops": ops},
        ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
    print(f"{len(ops)} ops -> {OUT}")
    shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
