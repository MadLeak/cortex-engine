"""Rust scorer vs the Python brain_core.score on the same queries: python -I py_parity.py <vault_dir> <rust_dump.json> <template-vault/_brain/scripts>"""
import json, sys
sys.path.insert(0, sys.argv[3])
import brain_core as b
from pathlib import Path
v = b.Vault(Path(sys.argv[1]))
rows = json.loads(open(sys.argv[2], encoding="utf-8").read())
ov = top1 = same = 0
for r in rows:
    py = [n.title.lower() for _, n in b.score(v, r["q"], {})[:10]]
    rs = r["top"]
    ov += len(set(py) & set(rs)) / max(len(rs), 1); top1 += py[:1] == rs[:1]; same += py == rs
n = len(rows)
print(f"rust vs python score(): overlap@10={ov/n:.3f} top1={top1/n:.3f} identical_order={same/n:.3f} over {n} queries")
