"""Fixtures doradas del índice BM25 por campos: tf, longitud, df y promedio por bóveda de examples/."""
import json, os, shutil, sys, tempfile
from pathlib import Path
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b
out = {}
for name in ("fern-cortex", "kitchen-cortex"):
    tmp = Path(tempfile.mkdtemp(prefix="cortex-golden-"))
    try:
        dst = tmp / name
        shutil.copytree(os.path.join(ROOT, "examples", name), dst)
        v = b.Vault(dst)
        ix = b.bm25_index(v)
        out[name] = {"n": ix["n"], "avg": ix["avg"], "df": ix["df"],
                     "docs": {k: {"tf": tf, "len": ln} for k, (tf, ln) in ix["docs"].items()},
                     "own_text": {k: b.own_text(n.body) for k, n in v.net.items()}}
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
with open(os.path.join(ROOT, "rust", "fixtures", "golden", "bm25_index.json"), "w", encoding="utf-8", newline="\n") as f:
    json.dump(out, f, ensure_ascii=False, indent=1, sort_keys=True)
print({k: (v["n"], round(v["avg"], 3), len(v["df"])) for k, v in out.items()})
