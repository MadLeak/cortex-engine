"""Wall-clock (process start to exit) and working set per load strategy.
python -I bench.py <spike-snapshot.exe> <vault_dir> <snap_dir> [runs]   (Windows: working set via PowerShell Get-Process)"""
import os, statistics, subprocess, sys, time
exe, vault, snap = sys.argv[1:4]; runs = int(sys.argv[4]) if len(sys.argv) > 4 else 15
modes = {"rkyv-checked": ["load", "rkyv-checked", snap], "rkyv-unchecked": ["load", "rkyv-unchecked", snap],
         "bincode": ["load", "bincode", snap], "rebuild-from-markdown": ["rebuild", vault]}
for name, args in modes.items():
    ts = []
    for _ in range(runs):
        t = time.perf_counter(); subprocess.run([exe, *args], capture_output=True, check=True); ts.append((time.perf_counter() - t) * 1e3)
    p = subprocess.Popen([exe, *args], env={**os.environ, "HOLD": "1"}, stdout=subprocess.PIPE)
    time.sleep(1.0)
    ps = subprocess.run(["powershell", "-NoProfile", "-c",
        "$p=Get-Process spike-snapshot|Select -First 1; '{0:N1} {1:N1} {2:N1}' -f ($p.WorkingSet64/1MB),($p.PeakWorkingSet64/1MB),($p.PrivateMemorySize64/1MB)"],
        capture_output=True, text=True).stdout.split()
    p.kill()
    if name == "rebuild-from-markdown": ts = ts[:5]  # slow; 5 runs are plenty
    print(f"{name:24s} wall median={statistics.median(ts):7.1f}ms min={min(ts):7.1f}ms | working_set={ps[0]}MB peak={ps[1]}MB private={ps[2]}MB")
