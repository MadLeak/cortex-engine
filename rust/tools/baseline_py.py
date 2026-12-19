"""Línea base de Python (CRS-11): import, carga, índice BM25 y score() sobre una bóveda sintética de N notas
en una carpeta temporal (nunca ~/Vaults). Uso: python baseline_py.py N"""
import os, random, sys, tempfile, time, tracemalloc, shutil
from pathlib import Path
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "template-vault", "_brain", "scripts"))
n = int(sys.argv[1]) if len(sys.argv) > 1 else 1000
random.seed(7)
words = [f"term{i}" for i in range(3000)] + "garden slug water soil seed network graph recall memory index".split()
tmp = Path(tempfile.mkdtemp(prefix="cortex-baseline-"))
try:
    (tmp / "_brain").mkdir(); (tmp / "Domain").mkdir()
    (tmp / "MAP.md").write_text("---\nid: m\nlayer: 1\ntype: domain\nsummary: map\nup: ''\naliases: []\nstatus: seed\n---\n## Synthesis\nmap\n", encoding="utf-8")
    for i in range(n):
        body = " ".join(random.choices(words, k=120))
        links = " ".join(f"[[Note {random.randrange(n)}]]" for _ in range(4))
        (tmp / "Domain" / f"Note {i}.md").write_text(
            f"---\nid: n{i}\nlayer: 3\ntype: fact\nsummary: \"{' '.join(random.choices(words, k=8))}\"\nup: \"[[MAP]]\"\naliases: []\nstatus: seed\n---\n\n{body}\n\n## Connections\n- related:: [[Note {(i+1)%n}]] — x\n{links}\n", encoding="utf-8")
    t = time.perf_counter(); import brain_core as b; t_imp = time.perf_counter() - t
    tracemalloc.start()
    t = time.perf_counter(); v = b.Vault(tmp); t_load = time.perf_counter() - t
    t = time.perf_counter(); b.bm25_index(v); t_idx = time.perf_counter() - t
    qs = ["term12 term99 garden", "slug water soil", "term2500 memory", "network graph recall index"] * 5
    t = time.perf_counter()
    for q in qs: b.score(v, q, {})
    t_q = (time.perf_counter() - t) / len(qs)
    cur, peak = tracemalloc.get_traced_memory()
    print(f"N={n} nodes={len(v.net)} import={t_imp*1000:.0f}ms load={t_load*1000:.0f}ms bm25_index={t_idx*1000:.0f}ms "
          f"score/query={t_q*1000:.1f}ms heap_peak={peak/1e6:.0f}MB")
finally:
    shutil.rmtree(tmp, ignore_errors=True)
