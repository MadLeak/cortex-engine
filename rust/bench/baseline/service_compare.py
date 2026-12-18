"""The service each agent talks to, Python vs Rust, on one vault copy and the owner's real queries: time from spawn to
the first answer, working set idle and after the queries, and the per-query latency over MCP's HTTP.

Usage: python rust/bench/baseline/service_compare.py <vault copy> <queries.json> [--out result.json]
queries.json as for rust/bench/recall/compare_engines.py (private). The vault copy is written to (sessions, usage).
Windows memory through ctypes (working set of the server process, MB); nothing is installed.
"""
import argparse, ctypes, json, os, shutil, socket, statistics, subprocess, sys, tempfile, time, urllib.request
from ctypes import wintypes
from pathlib import Path

ROOT = Path(__file__).parents[3]
ap = argparse.ArgumentParser()
ap.add_argument("vault"); ap.add_argument("queries"); ap.add_argument("--out", default="service-compare.json")
a = ap.parse_args()


class PMC(ctypes.Structure):
    _fields_ = [("cb", ctypes.c_ulong), ("pf", ctypes.c_ulong), ("peak", ctypes.c_size_t), ("ws", ctypes.c_size_t)] + \
               [(f"x{i}", ctypes.c_size_t) for i in range(6)]


def ws_mb(pid):
    k = ctypes.windll.kernel32; k.OpenProcess.restype = wintypes.HANDLE
    h = k.OpenProcess(0x0400 | 0x0010, False, pid)
    f = ctypes.windll.psapi.GetProcessMemoryInfo; f.argtypes = [wintypes.HANDLE, ctypes.POINTER(PMC), wintypes.DWORD]
    c = PMC(); c.cb = ctypes.sizeof(c); f(h, ctypes.byref(c), c.cb); k.CloseHandle(h)
    return c.ws / 1e6, c.peak / 1e6


def free_port():
    s = socket.socket(); s.bind(("127.0.0.1", 0)); p = s.getsockname()[1]; s.close(); return p


def token(vault):
    f = Path(VAULTS) / vault / "_brain/state/mcp.token"
    return f.read_text().strip() if f.exists() else None


def rpc(port, vault, method, params, sid=None, rid=1):
    tk = token(vault)
    req = urllib.request.Request(f"http://127.0.0.1:{port}/mcp/{urllib.parse.quote(vault)}",
        data=json.dumps({"jsonrpc": "2.0", "id": rid, "method": method, "params": params}).encode(),
        headers={"Content-Type": "application/json", "Accept": "application/json, text/event-stream", **({"Authorization": "Bearer " + tk} if tk else {}), **({"Mcp-Session-Id": sid} if sid else {})})
    with urllib.request.urlopen(req, timeout=60) as r:
        return r.headers.get("Mcp-Session-Id"), r.read().decode()


import urllib.parse


def measure(name, cmd, vault_name, qs, port, env=None):
    t0 = time.perf_counter()
    p = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env)
    sid = None
    try:
        while True:
            try:
                sid, _ = rpc(port, vault_name, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "bench", "version": "1"}})
                break
            except Exception:
                if p.poll() is not None: raise SystemExit(f"{name} exited")
                if time.perf_counter() - t0 > 60: raise SystemExit(f"{name} did not answer")
                time.sleep(0.05)
        _, first = rpc(port, vault_name, "tools/call", {"name": "cortex", "arguments": {"action": "recall", "query": qs[0]["q"]}}, sid, 2)
        ready = time.perf_counter() - t0
        idle = ws_mb(p.pid)
        lat = []
        for i, q in enumerate(qs):
            t = time.perf_counter()
            _, out = rpc(port, vault_name, "tools/call", {"name": "cortex", "arguments": {"action": "recall", "query": q["q"]}}, sid, 10 + i)
            lat.append((time.perf_counter() - t) * 1e3)
        after = ws_mb(p.pid)
        lat.sort()
        return {"ready_s": round(ready, 2), "ws_idle_mb": round(idle[0], 1), "ws_after_mb": round(after[0], 1), "peak_mb": round(after[1], 1),
                "q_p50_ms": round(statistics.median(lat), 1), "q_p95_ms": round(lat[int(len(lat) * 0.95) - 1], 1), "queries": len(lat), "ok": '"result"' in first}
    finally:
        p.kill(); p.wait()


qs = json.loads(Path(a.queries).read_text(encoding="utf-8"))
tmp = Path(tempfile.mkdtemp(prefix="svc-"))
name = Path(a.vault).name
vaults = tmp / "vaults"; vaults.mkdir(); VAULTS = vaults
shutil.copytree(a.vault, vaults / name)
res = {}
port = free_port()
res["python"] = measure("python", [sys.executable, str(ROOT / "scripts/cortex_mcp.py"), "--http", f"127.0.0.1:{port}", "--vaults", str(vaults)], name, qs, port)
shutil.rmtree(vaults / name / "_brain/state", ignore_errors=True)
port = free_port()
res["python_resident"] = measure("python_resident", [sys.executable, str(ROOT / "scripts/cortex_mcp.py"), "--http", f"127.0.0.1:{port}", "--vaults", str(vaults), "--resident"], name, qs, port)
shutil.rmtree(vaults / name / "_brain/state", ignore_errors=True)
port = free_port()
res["rust"] = measure("rust", [str(ROOT / "rust/target/release/cortex-mcp"), "serve", "--vaults", str(vaults), "--port", str(port), "--data", str(tmp / "data"), "--no-commit"], name, qs, port)
shutil.rmtree(tmp, ignore_errors=True)
Path(a.out).write_text(json.dumps(res, indent=1), encoding="utf-8")
print(json.dumps(res, indent=1))
