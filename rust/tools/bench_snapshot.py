"""Wall time per process of `cortex recall`, cold (no snapshot) vs warm (snapshot present).
Usage: python bench_snapshot.py BIN VAULT [RUNS] [--no-snapshot]
Each iteration wipes _brain/state, times one cold run (builds the snapshot) and one warm run. Medians in ms."""
import shutil, statistics, subprocess, sys, time
from pathlib import Path
bin_, vault = sys.argv[1], Path(sys.argv[2])
runs = int(sys.argv[3]) if len(sys.argv) > 3 and sys.argv[3].isdigit() else 20
extra = ["--no-snapshot"] if "--no-snapshot" in sys.argv else []
state = vault / "_brain" / "state"
def once():
    for p in (state / "sessions", state / "auto.json"):
        shutil.rmtree(p, ignore_errors=True) if p.is_dir() else p.unlink(missing_ok=True)
    t = time.perf_counter()
    r = subprocess.run([bin_, "recall", str(vault), "term12", "term99", "garden", *extra], capture_output=True)
    dt = (time.perf_counter() - t) * 1000
    assert r.returncode == 0, r.stderr
    return dt
cold, warm = [], []
for _ in range(runs):
    shutil.rmtree(state, ignore_errors=True)
    cold.append(once()); warm.append(once())
print(f"cold median {statistics.median(cold):.1f} ms   warm median {statistics.median(warm):.1f} ms   (n={runs})")
