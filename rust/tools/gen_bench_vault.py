"""Escribe la bóveda sintética de baseline_py.py en un directorio dado. Uso: python gen_bench_vault.py N DIR"""
import random, sys
from pathlib import Path
n, tmp = int(sys.argv[1]), Path(sys.argv[2])
random.seed(7)
words = [f"term{i}" for i in range(3000)] + "garden slug water soil seed network graph recall memory index".split()
(tmp / "_brain").mkdir(parents=True); (tmp / "Domain").mkdir()
(tmp / "MAP.md").write_text("---\nid: m\nlayer: 1\ntype: domain\nsummary: map\nup: ''\naliases: []\nstatus: seed\n---\n## Synthesis\nmap\n", encoding="utf-8")
for i in range(n):
    body = " ".join(random.choices(words, k=120))
    links = " ".join(f"[[Note {random.randrange(n)}]]" for _ in range(4))
    (tmp / "Domain" / f"Note {i}.md").write_text(
        f"---\nid: n{i}\nlayer: 3\ntype: fact\nsummary: \"{' '.join(random.choices(words, k=8))}\"\nup: \"[[MAP]]\"\naliases: []\nstatus: seed\n---\n\n{body}\n\n## Connections\n- related:: [[Note {(i+1)%n}]] — x\n{links}\n", encoding="utf-8")
