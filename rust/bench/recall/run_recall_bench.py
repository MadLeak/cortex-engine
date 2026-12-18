"""Reproducible recall baseline: runs `cortex bench-recall` twice on one vault and one seed, checks that both runs
are byte-identical (the benchmark is deterministic: no AI, no network), fingerprints the vault, and writes the result.

Usage: python rust/bench/recall/run_recall_bench.py <vault> [--seed 1] [--out DIR] [--bin PATH]
The vault is only read. Output: DIR/recall-bench.json, DIR/recall-bench.md, DIR/baseline.json (fingerprint + headline).
Exit 1 when the two runs differ or when the headline drifts from DIR/baseline.json (already there from a past run).
"""
import argparse, hashlib, json, subprocess, sys
from pathlib import Path

ap = argparse.ArgumentParser()
ap.add_argument("vault")
ap.add_argument("--seed", type=int, default=1)
ap.add_argument("--out", default=str(Path(__file__).parent / "results"))
ap.add_argument("--bin", default=str(Path(__file__).parents[2] / "target/release/cortex"))
a = ap.parse_args()
vault, out = Path(a.vault), Path(a.out)
out.mkdir(parents=True, exist_ok=True)

h = hashlib.sha256()
n = 0
for p in sorted(vault.rglob("*.md")):
    rel = p.relative_to(vault)
    if any(x.startswith(".") or x in ("_brain", "node_modules") for x in rel.parts):
        continue
    h.update(rel.as_posix().encode() + b"\0" + p.read_bytes().replace(b"\r\n", b"\n") + b"\0")
    n += 1
fingerprint = {"notes_files": n, "sha256": h.hexdigest()}


def run(tag):
    j, m = out / f"recall-bench.{tag}.json", out / f"recall-bench.{tag}.md"
    r = subprocess.run([a.bin, "bench-recall", str(vault), "--seed", str(a.seed), "--json", str(j), "--md", str(m)],
                       capture_output=True, text=True)
    if r.returncode:
        sys.exit(f"bench-recall failed: {r.stderr or r.stdout}")
    return j.read_bytes(), m.read_bytes(), j, m


j1, m1, p1, q1 = run("a")
j2, m2, p2, q2 = run("b")
same = j1 == j2 and m1 == m2
for p in (p2, q2):
    p.unlink()
(out / "recall-bench.json").write_bytes(j1)
(out / "recall-bench.md").write_bytes(m1)
p1.unlink(); q1.unlink()

res = json.loads(j1)
head = {"seed": a.seed, "vault": fingerprint, "deterministic": same}
head["counts"] = res["vault"]
head["params"] = res["params"]
head["json_sha256"] = hashlib.sha256(j1).hexdigest()
base = out / "baseline.json"
drift = False
if base.exists():
    old = json.loads(base.read_text(encoding="utf-8"))
    drift = old.get("json_sha256") != head["json_sha256"] and old.get("vault") == fingerprint and old.get("seed") == a.seed
base.write_text(json.dumps(head, indent=1) + "\n", encoding="utf-8")
print(json.dumps(head, indent=1))
print("deterministic:", same, "| drift vs previous baseline:", drift)
sys.exit(0 if same and not drift else 1)
