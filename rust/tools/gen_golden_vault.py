"""Fixtures doradas del cargador de bóveda: Vault de Python sobre copias temporales de examples/."""
import json, os, shutil, sys, tempfile
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b
from pathlib import Path
out = {}
for name in ("fern-cortex", "kitchen-cortex"):
    tmp = Path(tempfile.mkdtemp(prefix="cortex-golden-"))
    try:
        dst = tmp / name
        shutil.copytree(os.path.join(ROOT, "examples", name), dst)
        v = b.Vault(dst)
        notes = []
        for k, n in sorted(v.net.items(), key=lambda kv: kv[1].rel):
            notes.append({"rel": n.rel, "title": n.title, "k": n.k, "layer": n.layer, "type": n.type, "summary": n.summary,
                          "status": n.status, "up": n.up, "aliases": n.aliases, "words": n.words,
                          "links": sorted(n.links), "malformed": n.malformed,
                          "synapses": [[s.type, s.target, s.reason, s.line] for s in n.synapses]})
        out[name] = {"count": len(v.net), "notes": notes}
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
with open(os.path.join(ROOT, "rust", "fixtures", "golden", "vault.json"), "w", encoding="utf-8", newline="\n") as f:
    json.dump(out, f, ensure_ascii=False, indent=1, sort_keys=True)
print({k: v["count"] for k, v in out.items()})
