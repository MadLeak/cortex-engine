"""Fixtures doradas de body_lines(): cuerpo entregado por nota y consulta, con y sin extracto."""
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
    for name in ("synth-a", "fern-cortex"):
        src = Path(ROOT) / ("rust/fixtures/vaults/" + name if name.startswith("synth") else "examples/" + name)
        shutil.copytree(src, tmp / name)
        v = b.Vault(tmp / name)
        # unas notas se vuelven largas, provisionales o con enlace externo para ejercitar cada rama
        extra = {}
        for i, n in enumerate(list(v.net.values())[:9]):
            if i % 3 == 0:
                n.body = n.body + "\n\n## Extra\n" + " ".join(f"Sentence number {j} talks about backup restore snapshot and memory layers." for j in range(70))
            if i % 3 == 1:
                n.fm["status"] = "provisional"; n.fm["learned_by"] = "agent-x"; n.fm["created"] = "2026-01-02"
            if i % 3 == 2:
                n.body = "%% hidden %%\n\n\n\n" + n.body
            if i == 4:
                n.fm["external"] = ["obsidian://open?vault=My%20Vault&file=Some%20Note", "junk"]
            extra[n.k] = {"body": n.body, "fm": {k: x for k, x in n.fm.items() if k in ("status", "learned_by", "created", "external")}}
        qs = [c["q"] for c in sg[name]["cases"]][::9][:5] + ["", "backup restore snapshot"]
        cases = []
        for n in v.net.values():
            for q in qs:
                data = {}
                lines = b.body_lines(n, v, q, data)
                cases.append({"k": n.k, "q": q, "lines": lines, "excerpted": bool(data.get("excerpted"))})
        out[name] = {"notes": extra, "cases": cases}
finally:
    shutil.rmtree(tmp, ignore_errors=True)
json.dump(out, open(os.path.join(ROOT, "rust", "fixtures", "golden", "body.json"), "w", encoding="utf-8", newline="\n"), ensure_ascii=False, indent=1)
print({k: len(v["cases"]) for k, v in out.items()}, sum(1 for c in out["synth-a"]["cases"] if c["excerpted"]))
