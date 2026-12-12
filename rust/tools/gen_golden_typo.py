"""Fixtures doradas de trigramas y corrección de erratas (sin empates exactos: el orden de empate de Python depende del hash)."""
import json, os, sys, random
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b

tg = [{"input": t, "trigrams": sorted(b.trigrams(t))} for t in ["vault", "a", "ab", "abc", "recall", "naïve", "x1y2", "mississippi"]]

vocab = {"vault": 5, "recall": 9, "recalls": 2, "memory": 7, "graph": 4, "index": 6, "cortex": 12, "synapse": 3, "garden": 8,
         "slug": 2, "water": 5, "network": 4, "weight": 3, "hebbian": 2, "consolidate": 1}
tri = {}
for t in vocab:
    if len(t) >= 4:
        for g in b.trigrams(t):
            tri.setdefault(g, []).append(t)
ix = {"df": vocab, "tri": tri}
queries = [["vualt"], ["recal"], ["memroy"], ["grahp"], ["cortx"], ["vault"], ["zzzz"], ["abc"], ["sinapse"], ["gardn", "watr"], ["netwrk", "wieght"], ["recall", "hebian"]]
cases = []
for q in queries:
    outs = set()
    for _ in range(1):
        outs = b.correct_typos(ix, set(q))
    cases.append({"terms": q, "out": sorted(outs)})
out = {"df": vocab, "tri": {k: v for k, v in sorted(tri.items())}, "trigrams": tg, "correct_typos": cases}
with open(os.path.join(ROOT, "rust", "fixtures", "golden", "typo.json"), "w", encoding="utf-8", newline="\n") as f:
    json.dump(out, f, ensure_ascii=False, indent=1, sort_keys=True)
print([(c["terms"], c["out"]) for c in cases])
