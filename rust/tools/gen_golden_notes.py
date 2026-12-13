"""Fixtures doradas del parser de notas: split_fm, parse_fm, parse_body (Python de referencia)."""
import json, os, sys, glob
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b

def jv(x):  # JSON estable
    return x

split_cases = [
    "---\nid: a\n---\nbody\n", "---\r\nid: a\r\n---\r\nbody", "no front matter\n", "---\nid: a\n---", "---\nid: a\n--- \nrest\n",
    "---\n---\nempty\n", "text\n---\nid: a\n---\n",
]
split = []
for t in split_cases:
    raw, body = b.split_fm(t)
    split.append({"input": t, "raw": raw, "body": body})

fm_cases = [
    "id: 20261030-120949-390c3292\nlayer: 1\ntype: domain\nsummary: \"What: attacks #1\"\nup: \"[[MAP]]\"\naliases: []\nstatus: seed\nsource:\nexternal: []\ncreated: 2026-10-30",
    "aliases: [a, \"b, c\", 'd']\ntags:\n  - x\n  - \"y z\"\n  -\nempty:\nflag: true\noff: false\nnone: null\ntilde: ~\nneg: -5\nword: plain # comment\nsq: 'it''s'\ndq: \"say \\\"hi\\\" \\\\ ok\"",
    "# comment\n\nkey: value\nbad line\n  - orphan\n9bad: x\nok_2: 1",
    "list:\n  - 1\n  - two\nafter: 3",
]
fm = []
for t in fm_cases:
    d, e = b.parse_fm(t)
    fm.append({"input": t, "data": d, "errors": e})

body_cases = []
paths = sorted(glob.glob(os.path.join(ROOT, "examples", "**", "*.md"), recursive=True)) + sorted(glob.glob(os.path.join(ROOT, "template-vault", "**", "*.md"), recursive=True))
for p in paths:
    if os.sep + "_brain" + os.sep in p or "_templates" in p or "_inbox" in p:
        continue
    text = open(p, encoding="utf-8").read()
    _, body = b.split_fm(text)
    body_cases.append(body)
body_cases += [
    "## Connections\n- depends_on:: [[A|alias]] — porque sí\n- related:: [[B#sec]]\n- mal formada [[C]]\n- other:: [[D]] - razón\n%% oculto [[X]] %%\n## Branches\n- [[E]] — child\ntexto [[F.md]] ![[img.png]] [[dir/G]]\n",
    "## Details\nwords here and more\n# heading\nnot counted? [[H]]\n",
]
bodies = []
for body in body_cases:
    s, bad, lnk, words = b.parse_body(body)
    bodies.append({"input": body,
                   "synapses": [{"type": x.type, "target": x.target, "reason": x.reason, "line": x.line} for x in s],
                   "malformed": bad, "links": sorted(lnk), "words": words})
out = {"split_fm": split, "parse_fm": fm, "parse_body": bodies}
with open(os.path.join(ROOT, "rust", "fixtures", "golden", "notes.json"), "w", encoding="utf-8", newline="\n") as f:
    json.dump(out, f, ensure_ascii=False, indent=1, sort_keys=True)
print(len(split), len(fm), len(bodies))
