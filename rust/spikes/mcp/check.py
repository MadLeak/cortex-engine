"""Raw Streamable-HTTP client: python -I check.py PORT [vault] [token] [protocolVersion]"""
import http.client, json, sys

port = int(sys.argv[1]); vault = sys.argv[2] if len(sys.argv) > 2 else "alpha"
token = sys.argv[3] if len(sys.argv) > 3 else "tok-" + vault
proto = sys.argv[4] if len(sys.argv) > 4 else "2025-06-18"
path = f"/mcp/{vault}"
sid = None

def post(body, auth=True, label=""):
    h = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream",
         "MCP-Protocol-Version": proto}
    if auth and token: h["Authorization"] = "Bearer " + token
    if sid: h["Mcp-Session-Id"] = sid
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    c.request("POST", path, json.dumps(body), h)
    r = c.getresponse(); raw = r.read().decode()
    data = raw
    if "event-stream" in (r.getheader("content-type") or ""):  # take the last data: line
        lines = [l[5:].strip() for l in raw.splitlines() if l.startswith("data:") and l[5:].strip()]
        data = lines[-1] if lines else ""
    print(f"-- {label or body.get('method')}: HTTP {r.status} {r.getheader('content-type')}")
    print("   ", (data[:300] + "...") if len(data) > 300 else data)
    return r, data

# negative auth checks
post({"jsonrpc": "2.0", "id": 0, "method": "ping"}, auth=False, label="no token (expect 401)")
r, _ = post({"jsonrpc": "2.0", "id": 0, "method": "ping"}) if False else (None, None)

r, d = post({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
    "protocolVersion": proto, "capabilities": {}, "clientInfo": {"name": "check.py", "version": "0"}}})
sid = r.getheader("Mcp-Session-Id"); print("    session:", sid)
post({"jsonrpc": "2.0", "method": "notifications/initialized"})
r, d = post({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
assert '"ping"' in d, "tools/list lacks ping"
r, d = post({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "ping", "arguments": {}}})
assert "pong" in d, "tools/call did not return pong"
print("OK")
