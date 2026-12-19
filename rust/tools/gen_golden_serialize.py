"""Fixtures doradas de serialize_fm: front matter de cada nota y casos de citado."""
import json, os, shutil, sys, tempfile
from pathlib import Path
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b

cases = []
tmp = Path(tempfile.mkdtemp(prefix="cortex-golden-"))
try:
    for name, src in [("synth-a", "rust/fixtures/vaults/synth-a"), ("fern-cortex", "examples/fern-cortex"), ("kitchen-cortex", "examples/kitchen-cortex")]:
        shutil.copytree(Path(ROOT) / src, tmp / name)
        v = b.Vault(tmp / name)
        for n in v.net.values():
            raw = (tmp / name / n.path).read_text(encoding="utf-8")
            cases.append({"raw": b.FM_RE.match(raw).group(0), "out": b.serialize_fm(n.fm)} if b.FM_RE.match(raw) else None)
finally:
    shutil.rmtree(tmp, ignore_errors=True)
cases = [c for c in cases if c]
raws = [
    '---\nzeta: x\nid: abc\nlayer: 2\nsummary: "has: colon, and #hash"\nalpha: true\ncount: 007\nempty:\nlist:\n  - a\n  - "b: c"\n  - 12\nflag: false\nnote: -dash\nq: ?x\nnum: -5\nnul: null\ntilde: ~\nspace: " pad"\nquote: "say \\"hi\\""\nback: "a\\\\b"\ntags: []\n---\n',
]
for raw in raws:
    fm, _ = b.parse_fm(b.FM_RE.match(raw).group(1)) if hasattr(b, "parse_fm") else (None, None)
    cases.append({"raw": raw, "out": b.serialize_fm(fm)})
json.dump(cases, open(os.path.join(ROOT, "rust", "fixtures", "golden", "serialize.json"), "w", encoding="utf-8", newline="\n"), ensure_ascii=False, indent=1)
print(len(cases))
