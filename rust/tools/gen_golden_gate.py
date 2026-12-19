"""Fixtures doradas de coverage() y gate_probability() sobre las consultas del golden de score."""
import json, os, shutil, sys, tempfile
from pathlib import Path
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b

sg = json.load(open(os.path.join(ROOT, "rust", "fixtures", "golden", "score.json"), encoding="utf-8"))
out = {}
tmp = Path(tempfile.mkdtemp(prefix="cortex-golden-"))
try:
    for name in ("synth-a", "synth-c", "fern-cortex", "kitchen-cortex"):
        src = Path(ROOT) / ("rust/fixtures/vaults/" + name if name.startswith("synth") else "examples/" + name)
        shutil.copytree(src, tmp / name)
        v = b.Vault(tmp / name)
        weights = dict(sg[name]["weights"])
        cases = []
        for c in sg[name]["cases"] + sg[name].get("es_cases", []):
            ranked = b.score(v, c["q"], weights)
            if not ranked:
                continue
            p, cov = b.gate_probability(v, c["q"], ranked)
            cases.append({"q": c["q"], "p": p, "cov": cov, "cov2": b.coverage(v, c["q"], ranked[1][1]) if len(ranked) > 1 else 0.0})
        out[name] = {"weights": weights, "cases": cases}
finally:
    shutil.rmtree(tmp, ignore_errors=True)
json.dump(out, open(os.path.join(ROOT, "rust", "fixtures", "golden", "gate.json"), "w", encoding="utf-8", newline="\n"), indent=1, sort_keys=True)
print({k: len(v["cases"]) for k, v in out.items()})
