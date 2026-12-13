"""Fixtures doradas de excerpt(): extractos de cuerpos largos según la consulta."""
import json, os, shutil, sys, tempfile
from pathlib import Path
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b

BODIES = [
    "# Title line\n\n## Synthesis\nBackup restore needs a snapshot. The server keeps three copies! Which one restores first? Always the newest.\n\n## Details\n- restore the snapshot\n- verify the checksum\n\n```sh\nrestore --latest\nverify --all\n```\n\n| step | tool |\n|------|------|\n| one | backup |\n| two | restore |\n\n## Connections\n- related:: [[Other]] — why\n",
    "## Synthesis\nThe cache holds recent entries. A miss goes to the index. Use 3 workers for the queue. \"Quoted start\" follows here. (Parenthesis start) ends it. `Code start` too.\n\nSecond paragraph about monitoring alerts and metrics for the dashboard. Another sentence about retry timeouts.\n\n1. first numbered step about deploy\n2. second numbered step about rollback\n+ plus item about network\n",
    "Plain text without headings. Nothing special here. Just words about memory and graph. More words about layer and concept and detail. Still more.\n\n\n\nAfter blank lines the secret token is rotated.\n",
    "## Synthesis\n```\nunterminated fence about login token\nmore code lines\n",
    "## More links\n- [[A]]\n\n## Synthesis\nOnly this sentence mentions docker containers. Unrelated filler text goes here for length. More filler goes here for length. Even more filler goes here for length. Final filler line.\n",
]
sg = json.load(open(os.path.join(ROOT, "rust", "fixtures", "golden", "score.json"), encoding="utf-8"))
out = {}
tmp = Path(tempfile.mkdtemp(prefix="cortex-golden-"))
try:
    for name in ("synth-a", "fern-cortex"):
        src = Path(ROOT) / ("rust/fixtures/vaults/" + name if name.startswith("synth") else "examples/" + name)
        shutil.copytree(src, tmp / name)
        v = b.Vault(tmp / name)
        bodies = list(BODIES) + [b.COMMENT_RE.sub("", n.body).strip() for n in list(v.net.values())[:12]]
        qs = [c["q"] for c in sg[name]["cases"]][::7][:14] + ["backup restore snapshot", "docker containers", "retry timeouts alerts", "login token", "zzzz"]
        cases = []
        for body in bodies:
            for q in qs:
                text, kept, total = b.excerpt(v, q, body)
                cases.append({"q": q, "body": body, "text": text, "kept": kept, "total": total})
        out[name] = cases
finally:
    shutil.rmtree(tmp, ignore_errors=True)
json.dump(out, open(os.path.join(ROOT, "rust", "fixtures", "golden", "excerpt.json"), "w", encoding="utf-8", newline="\n"), ensure_ascii=False, indent=1)
print({k: len(v) for k, v in out.items()})
