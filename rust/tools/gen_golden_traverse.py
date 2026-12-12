"""Fixtures doradas de traverse(): líneas de contexto de recall por bóveda, consulta y modo."""
import json, os, random, shutil, sys, tempfile
from pathlib import Path
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b

score_g = json.load(open(os.path.join(ROOT, "rust", "fixtures", "golden", "score.json"), encoding="utf-8"))
out = {}
tmp = Path(tempfile.mkdtemp(prefix="cortex-golden-"))
rnd = random.Random(33)
try:
    for name in ("synth-a", "synth-b", "fern-cortex", "kitchen-cortex"):
        src = Path(ROOT) / ("rust/fixtures/vaults/" + name if name.startswith("synth") else "examples/" + name)
        shutil.copytree(src, tmp / name)
        v = b.Vault(tmp / name)
        weights = dict(score_g[name]["weights"])
        keys = [n.key for n in v.net.values()]
        co = {}
        for _ in range(len(keys)):
            a, c = rnd.sample(keys, 2) if len(keys) > 1 else (keys[0], keys[0])
            co[b.pair(a, c)] = round(rnd.choice([0.25, 0.5, 1.0, 2.5, 3.1]), 3)
        qs = [c["q"] for c in score_g[name]["cases"]][::3][:25]
        cases = []
        for q in qs:
            for mode_name in ("quick", "normal", "deep"):
                mode = b.MODES[mode_name]
                ranked = b.score(v, q, weights)
                lines, primary = b.traverse(v, q, mode, weights, co, results=ranked)
                cases.append({"q": q, "mode": mode_name, "lines": lines, "primary": [n.k for n in primary]})
        out[name] = {"host": b.host_system(v), "weights": weights, "co": [[a, c, x] for (a, c), x in sorted(co.items())], "cases": cases}
        out[name]["tokens"] = {n.k: n.tokens for n in v.net.values()}
finally:
    shutil.rmtree(tmp, ignore_errors=True)
json.dump(out, open(os.path.join(ROOT, "rust", "fixtures", "golden", "traverse.json"), "w", encoding="utf-8", newline="\n"), ensure_ascii=False, indent=1, sort_keys=True)
print({k: len(v["cases"]) for k, v in out.items()})
