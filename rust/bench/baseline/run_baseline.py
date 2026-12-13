"""CRS-11: Python vs Rust baseline measurements (start-up, recall latency, RSS, snapshot size).

One command (from the repo root, after `cargo build --release -p cortex-cli` inside rust/):
    python rust/bench/baseline/run_baseline.py [--sizes 100 1000 5000] [--queries 200] [--out rust/bench/baseline/results.json]

Vaults are generated or copied into a temporary directory (never committed, never ~/Vaults); the engine writes its
state/ folder into those copies, not into examples/. Standard library only (psutil is used if present).
"""
import argparse, ctypes, json, os, random, re, shutil, statistics, subprocess, sys, tempfile, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
SCRIPTS = ROOT / "template-vault" / "_brain" / "scripts"
GEN = ROOT / "rust" / "tools" / "gen_bench_vault.py"
EXE = ".exe" if os.name == "nt" else ""
DEFAULT_BIN = ROOT / "rust" / "target" / "release" / f"cortex{EXE}"


# ---------------------------------------------------------------- memory (RSS) helpers
class _PMC(ctypes.Structure):
    _fields_ = [("cb", ctypes.c_ulong), ("PageFaultCount", ctypes.c_ulong),
                ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
                ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
                ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t)]


def _win_counters(handle):
    from ctypes import wintypes
    f = ctypes.windll.psapi.GetProcessMemoryInfo
    f.argtypes = [wintypes.HANDLE, ctypes.POINTER(_PMC), wintypes.DWORD]
    pmc = _PMC(); pmc.cb = ctypes.sizeof(pmc)
    return pmc if f(handle, ctypes.byref(pmc), pmc.cb) else None


def rss_self_mb():
    """Current working set of this process, MB."""
    try:
        import psutil
        return psutil.Process().memory_info().rss / 1e6
    except ImportError:
        pass
    if os.name == "nt":
        from ctypes import wintypes
        k = ctypes.windll.kernel32; k.GetCurrentProcess.restype = wintypes.HANDLE
        c = _win_counters(k.GetCurrentProcess())
        return c.WorkingSetSize / 1e6 if c else None
    with open("/proc/self/statm") as f:
        return int(f.read().split()[1]) * os.sysconf("SC_PAGE_SIZE") / 1e6


def run_peak(cmd, **kw):
    """Run a command; return (wall_seconds, peak_working_set_MB, stdout). Windows: PeakWorkingSetSize through a handle
    opened right after spawn (kept open, so the counters survive the exit). Elsewhere: ru_maxrss of children."""
    t = time.perf_counter()
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, **kw)
    peak = None
    if os.name == "nt":
        k = ctypes.windll.kernel32
        from ctypes import wintypes
        k.OpenProcess.restype = wintypes.HANDLE
        h = k.OpenProcess(0x0400 | 0x0010, False, p.pid)   # QUERY_INFORMATION | VM_READ
        out, err = p.communicate()
        wall = time.perf_counter() - t
        c = _win_counters(h) if h else None
        peak = c.PeakWorkingSetSize / 1e6 if c else None
        if h: k.CloseHandle(h)
    else:
        import resource
        out, err = p.communicate(); wall = time.perf_counter() - t
        peak = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss / (1e6 if sys.platform == "darwin" else 1e3)
    return wall, peak, out.decode("utf-8", "replace") + err.decode("utf-8", "replace")


# ---------------------------------------------------------------- stats / queries
def pct(xs, q):
    xs = sorted(xs)
    if not xs: return None
    i = (len(xs) - 1) * q
    lo, hi = int(i), min(int(i) + 1, len(xs) - 1)
    return xs[lo] + (xs[hi] - xs[lo]) * (i - lo)


def summarize(xs_s):
    ms = [x * 1000 for x in xs_s]
    return {"n": len(ms), "p50": pct(ms, .5), "p95": pct(ms, .95), "p99": pct(ms, .99), "mean": statistics.fmean(ms)}


def make_queries(vault, n, seed=11):
    """n deterministic queries of 2-4 words taken from a random note's own text (so each has an answer)."""
    rnd = random.Random(seed)
    docs = []
    for p in Path(vault).rglob("*.md"):
        if "_brain" in p.parts: continue
        words = [w for w in re.findall(r"[a-z][a-z0-9]{3,}", p.read_text(encoding="utf-8").split("---", 2)[-1].lower())]
        if len(words) >= 4: docs.append(words)
    return [" ".join(rnd.sample(d, rnd.randint(2, 4))) for d in (rnd.choice(docs) for _ in range(n))]


def dir_size(p):
    return sum(f.stat().st_size for f in Path(p).rglob("*") if f.is_file()) if Path(p).exists() else 0


def clear_sessions(vault):
    shutil.rmtree(Path(vault) / "_brain" / "state" / "sessions", ignore_errors=True)
    (Path(vault) / "_brain" / "state" / "auto.json").unlink(missing_ok=True)


# ---------------------------------------------------------------- Python in-process (child process, JSON result)
INPROC = r'''
import sys, json, time, gc
sys.path.insert(0, sys.argv[1]); sys.path.insert(0, sys.argv[4])
from pathlib import Path
import run_baseline as H
t = time.perf_counter(); import brain_core as b; t_imp = time.perf_counter() - t
vault, queries = Path(sys.argv[2]), json.loads(Path(sys.argv[3]).read_text(encoding="utf-8"))
rss0 = H.rss_self_mb()
t = time.perf_counter(); v = b.Vault(vault); t_load = time.perf_counter() - t
t = time.perf_counter(); b.bm25_index(v); t_idx = time.perf_counter() - t
rss_rest = H.rss_self_mb()
tel = b.Telemetry(v); weights, co = tel.weights(), tel.coactivation()
b.score(v, queries[0], weights)   # first call: lazy per-query structures
sc, full = [], []
for q in queries:
    t = time.perf_counter(); ranked = b.score(v, q, weights); sc.append(time.perf_counter() - t)
    t = time.perf_counter(); b.traverse(v, q, b.MODES["normal"], weights, co, results=b.score(v, q, weights)); full.append(time.perf_counter() - t)
rss_load = H.rss_self_mb()
print(json.dumps({"nodes": len(v.net), "import_s": t_imp, "load_s": t_load, "bm25_s": t_idx, "rss_import_mb": rss0,
                  "rss_rest_mb": rss_rest, "rss_load_mb": rss_load, "score": sc, "recall": full}))
'''


def py_inproc(vault, qfile, state_clean):
    if state_clean: shutil.rmtree(Path(vault) / "_brain" / "state", ignore_errors=True)
    code = INPROC
    r = subprocess.run([sys.executable, "-c", code, str(SCRIPTS), str(vault), str(qfile), str(HERE)],
                       capture_output=True, text=True, encoding="utf-8")
    if r.returncode: raise RuntimeError(r.stderr[-2000:])
    return json.loads(r.stdout.strip().splitlines()[-1])


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--sizes", type=int, nargs="*", default=[100, 1000, 5000])
    ap.add_argument("--queries", type=int, default=200)
    ap.add_argument("--warm-runs", type=int, default=5)
    ap.add_argument("--bin", default=str(DEFAULT_BIN))
    ap.add_argument("--out", default=str(HERE / "results.json"))
    ap.add_argument("--keep", action="store_true", help="keep the temporary vaults and print their path")
    a = ap.parse_args()
    have_bin = Path(a.bin).exists()
    if not have_bin: print(f"[warn] {a.bin} not found: Rust columns skipped (cd rust && cargo build --release -p cortex-cli)", file=sys.stderr)
    tmp = Path(tempfile.mkdtemp(prefix="cortex-baseline-"))
    vaults = {}
    for ex in sorted((ROOT / "examples").iterdir()):
        if ex.is_dir():
            shutil.copytree(ex, tmp / ex.name, ignore=shutil.ignore_patterns("state", "generated")); vaults[ex.name] = tmp / ex.name
    for n in a.sizes:
        subprocess.run([sys.executable, str(GEN), str(n), str(tmp / f"synth-{n}")], check=True); vaults[f"synth-{n}"] = tmp / f"synth-{n}"
    res = {"python": sys.version.split()[0], "platform": sys.platform, "queries": a.queries, "vaults": {}}
    brain = str(SCRIPTS / "brain.py")
    try:
        for name, vp in vaults.items():
            print(f"== {name}", file=sys.stderr)
            qs = make_queries(vp, a.queries); qfile = tmp / f"{name}.queries.json"; qfile.write_text(json.dumps(qs), encoding="utf-8")
            r = {"queries_sample": qs[:3]}
            # Python in-process: cold (no state/), then warm (snapshot present)
            cold = py_inproc(vp, qfile, True); warm = py_inproc(vp, qfile, False)
            r["nodes"] = cold["nodes"]
            r["py_inproc"] = {"import_ms": warm["import_s"] * 1e3, "load_cold_ms": cold["load_s"] * 1e3, "load_warm_ms": warm["load_s"] * 1e3,
                              "bm25_cold_ms": cold["bm25_s"] * 1e3, "bm25_warm_ms": warm["bm25_s"] * 1e3,
                              "rss_rest_mb": warm["rss_rest_mb"], "rss_load_mb": warm["rss_load_mb"],
                              "score": summarize(warm["score"]), "recall": summarize(warm["recall"])}
            st = vp / "_brain" / "state"
            r["py_state_bytes"] = {f.name: f.stat().st_size for f in sorted(st.glob("*.pickle"))}
            r["py_state_bytes"]["_total_state_dir"] = dir_size(st)
            # Python CLI subprocess: cold = first call with no state/, warm = median of N further calls
            shutil.rmtree(st, ignore_errors=True)
            cmd = lambda q: [sys.executable, brain, "--vault", str(vp), "recall", q]
            clear_sessions(vp); w, pk, _ = run_peak(cmd(qs[0])); r["py_cli_cold_ms"] = w * 1e3; r["py_cli_cold_peak_mb"] = pk
            ws = []
            for q in qs[1:1 + a.warm_runs]: clear_sessions(vp); ws.append(run_peak(cmd(q))[0])
            r["py_cli_warm_ms"] = statistics.median(ws) * 1e3
            lat, peaks, bad = [], [], 0
            for q in qs:
                clear_sessions(vp); w, pk, out = run_peak(cmd(q)); lat.append(w); peaks.append(pk or 0)
                bad += "✖" in out
            r["py_cli"] = summarize(lat); r["py_cli"]["peak_rss_mb_max"] = max(peaks); r["py_cli"]["errors"] = bad
            # Rust
            if have_bin:
                rc = lambda q: [a.bin, "recall", str(vp), *q.split()]
                w, pk, _ = run_peak(rc(qs[0])); r["rs_cli_first_ms"] = w * 1e3     # first process on this vault (OS file cache may be cold or warm)
                ws = [run_peak(rc(q))[0] for q in qs[1:1 + a.warm_runs]]; r["rs_cli_warm_ms"] = statistics.median(ws) * 1e3
                lat, peaks = [], []
                for q in qs:
                    w, pk, out = run_peak(rc(q)); lat.append(w); peaks.append(pk or 0)
                r["rs_cli"] = summarize(lat); r["rs_cli"]["peak_rss_mb_max"] = max(peaks)
                w, pk, out = run_peak([a.bin, "bench", str(vp)])
                m = re.search(r"load=(\d+)ms index=(\d+)ms score/query=([\d.]+)ms", out)
                r["rs_bench"] = {"load_ms": float(m[1]), "index_ms": float(m[2]), "score_mean_ms": float(m[3]), "peak_rss_mb": pk} if m else {"raw": out[-300:]}
            res["vaults"][name] = r
    finally:
        if a.keep: print(f"vaults kept in {tmp}", file=sys.stderr)
        else: shutil.rmtree(tmp, ignore_errors=True)
    Path(a.out).write_text(json.dumps(res, indent=1), encoding="utf-8")
    print(f"wrote {a.out}", file=sys.stderr)


if __name__ == "__main__":
    main()
