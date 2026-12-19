"""Python vs Rust recall on real queries: for each (query, relevant titles) in a private JSON file, run both engines
on a COPY of the vault and score hit@k and MRR over the ranked signatures each one prints.

Usage: python rust/bench/recall/compare_engines.py <vault copy> <queries.json> [--bin cortex] [--out result.json]
queries.json: [{"q": "...", "rel": ["Note title", ...]}, ...] (kept out of the repo: it is the owner's own history).
The vault is written to (sessions, usage): pass a copy. The result file holds numbers and per-query ranks, no titles.
"""
import argparse, json, re, shutil, subprocess, sys
from pathlib import Path

ap = argparse.ArgumentParser()
ap.add_argument("vault"); ap.add_argument("queries")
ap.add_argument("--bin", default=str(Path(__file__).parents[2] / "target/release/cortex"))
ap.add_argument("--out", default="compare-engines.json")
a = ap.parse_args()
root = Path(__file__).parents[3]
brain = root / "template-vault/_brain/scripts/brain.py"
sig = re.compile(r"^\[L\d\] (.+?) — ", re.M)


def py(q):
    shutil.rmtree(Path(a.vault) / "_brain/state/sessions", ignore_errors=True)
    r = subprocess.run([sys.executable, str(brain), "--vault", a.vault, "recall", q, "--no-body"], capture_output=True, text=True, encoding="utf-8", errors="replace")
    return sig.findall(r.stdout)


def rs(q):
    shutil.rmtree(Path(a.vault) / "_brain/state/sessions", ignore_errors=True)
    r = subprocess.run([a.bin, "recall", a.vault, q, "--no-body", "--no-snapshot"], capture_output=True, text=True, encoding="utf-8", errors="replace")
    return sig.findall(r.stdout)


def score(rank, rel):
    pos = [i + 1 for i, t in enumerate(rank) if t in rel]
    return min(pos) if pos else None


qs = json.loads(Path(a.queries).read_text(encoding="utf-8"))
res = {"queries": len(qs)}
rows = []
for q in qs:
    rows.append({"py": score(py(q["q"]), set(q["rel"])), "rs": score(rs(q["q"]), set(q["rel"])), "n_rel": len(q["rel"])})
for eng in ("py", "rs"):
    r = [x[eng] for x in rows]
    res[eng] = {"hit@1": sum(1 for v in r if v == 1) / len(r), "hit@3": sum(1 for v in r if v and v <= 3) / len(r),
                "hit@5": sum(1 for v in r if v and v <= 5) / len(r), "hit@any": sum(1 for v in r if v) / len(r),
                "mrr": round(sum(1 / v for v in r if v) / len(r), 4)}
res["same_first_rank"] = sum(1 for x in rows if x["py"] == x["rs"])
res["rows"] = rows
Path(a.out).write_text(json.dumps(res, indent=1), encoding="utf-8")
print(json.dumps({k: v for k, v in res.items() if k != "rows"}, indent=1))
