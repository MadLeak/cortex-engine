"""Fixtures doradas de score(): bóvedas sintéticas con capas, estados, verdad, sistemas y pesos de uso, más consultas
en inglés (títulos, sinónimos, erratas, frases). Python de referencia = brain_core.score."""
import json, os, random, shutil, sys, tempfile
from pathlib import Path
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b

random.seed(11)
WORDS = ("fix repair error bug crash deploy server docker container backup restore network cache index search memory graph "
         "vault note layer concept detail policy review merge branch commit release rollback config secret token login "
         "latency timeout retry queue worker schedule monitor alert metric dashboard report invoice payment customer").split()

def make_vault(root: Path, n_domains=3, n_concepts=4, n_details=3, layers=3):
    (root / "_brain").mkdir(parents=True)
    (root / "_brain" / "config.json").write_text(json.dumps({"vault": root.name, "system": "linux", "layers": layers}), encoding="utf-8")
    notes = []  # (title, layer, up, status, truth, system, summary, body, synapses)
    def phrase(k): return " ".join(random.sample(WORDS, k) if k <= 8 else random.choices(WORDS, k=k))
    used = set()
    def title(k):
        while True:
            t = phrase(k).title()
            if t not in used:
                used.add(t); return t
    for d in range(n_domains):
        dt = title(2); notes.append([dt, 1, "MAP", "consolidated", "current", None, phrase(6), phrase(30), []])
        for c in range(n_concepts):
            ct = title(3); notes.append([ct, 2, dt, random.choice(["seed", "consolidated", "consolidated", "provisional"]), "current", None, phrase(7), phrase(40), []])
            for e in range(n_details):
                lt = title(4)
                st = random.choice(["seed", "consolidated", "provisional", "obsolete", "seed"])
                tr = random.choice(["current", "current", "historical", "superseded"])
                sysf = random.choice([None, None, None, ["windows"], ["linux"]])
                notes.append([lt, 3, ct, st, tr, sysf, phrase(8), phrase(60), []])
    # algunas sinapsis, incluidas supersedes
    titles = [n[0] for n in notes]
    for n in notes:
        for _ in range(random.randint(0, 2)):
            t = random.choice(titles)
            if t != n[0]:
                n[8].append((random.choice(["related", "depends_on", "supersedes", "causes", "example_of"]), t))
    for t, layer, up, status, truth, sysf, summ, body, syn in notes:
        fm = ["---", f"id: 20261001-0000{len(t)%10}{random.randint(10,99)}-{random.randrange(16**8):08x}", f"layer: {layer}",
              "type: " + {1: "domain", 2: "concept", 3: "fact"}[layer], f"summary: \"{summ}\"", f'up: "[[{up}]]"',
              "aliases: [" + ", ".join(random.sample(WORDS, random.randint(0, 2))) + "]", f"status: {status}", f"truth: {truth}"]
        if sysf: fm.append("system: [" + ", ".join(sysf) + "]")
        if random.random() < .3: fm.append("tags: [" + ", ".join(random.sample(WORDS, 2)) + "]")
        fm.append("---")
        conn = "\n".join(f"- {k}:: [[{x}]] — why" for k, x in syn)
        folder = root / {1: "Dom", 2: "Dom", 3: "Dom"}[layer]
        folder.mkdir(exist_ok=True)
        (folder / f"{t}.md").write_text("\n".join(fm) + f"\n\n## Synthesis\n{body}\n\n## Connections\n{conn}\n", encoding="utf-8")
    return titles

def queries_for(v, titles):
    qs = []
    syn = b.synonyms()
    for _ in range(40):
        t = random.choice(titles); words = t.lower().split()
        qs.append(" ".join(words))                                   # título exacto (frase)
        qs.append(" ".join(random.sample(WORDS, 3)))                 # palabras sueltas
        w = random.choice(words); alts = sorted(syn.get(b.word_stem(w), []))
        qs.append(w + " " + random.choice(WORDS))                    # con posible sinónimo
        typo = list(random.choice(words)); 
        if len(typo) > 4: i = random.randrange(1, len(typo) - 1); typo[i], typo[i-1] = typo[i-1], typo[i]
        qs.append("".join(typo) + " " + random.choice(WORDS))        # errata
    qs += ["server", "fix", "zzzzqq", "a", "the and of", "backup restore network cache"]
    return list(dict.fromkeys(q for q in qs if not b.looks_spanish(q)))

out = {}
tmp = Path(tempfile.mkdtemp(prefix="cortex-golden-"))
try:
    for name, kw in (("synth-a", dict(n_domains=3, n_concepts=4, n_details=3)), ("synth-b", dict(n_domains=2, n_concepts=3, n_details=5)),
                     ("synth-c", dict(n_domains=1, n_concepts=2, n_details=2))):
        root = tmp / name
        titles = make_vault(root, **kw)
        # copia para que Rust la cargue desde fixtures
        dst = Path(ROOT) / "rust" / "fixtures" / "vaults" / name
        if dst.exists(): shutil.rmtree(dst)
        shutil.copytree(root, dst)
        v = b.Vault(root)
        weights = {n.key: random.choice([0.0, 0.0, 0.5, 1.7, 4.0]) for n in v.net.values()}
        cases = []
        for q in queries_for(v, titles):
            res = b.score(v, q, weights)
            cases.append({"q": q, "res": [[round(s, 12), n.k] for s, n in res[:12]], "n": len(res)})
        out[name] = {"host": b.host_system(v), "weights": {k: w for k, w in weights.items() if w}, "cases": cases}
    
    # bóvedas de ejemplo reales (solo lectura): consultas desde títulos, resúmenes y erratas
    for name in ("fern-cortex", "kitchen-cortex"):
        root = Path(ROOT) / "examples" / name
        tmpv = tmp2 = Path(tempfile.mkdtemp(prefix="cortex-golden-")) / name
        shutil.copytree(root, tmpv)
        v = b.Vault(tmpv)
        rnd = random.Random(5)
        qs = []
        for n in v.net.values():
            qs.append(n.title.lower())
            sw = [w for w in b.norm(n.summary).split() if len(w) > 3]
            if len(sw) >= 3:
                qs.append(" ".join(rnd.sample(sw, 3)))
            if sw:
                w = list(rnd.choice(sw))
                if len(w) > 4:
                    i = rnd.randrange(1, len(w) - 1); w[i], w[i - 1] = w[i - 1], w[i]
                qs.append("".join(w) + " " + rnd.choice(sw))
        qs = [q for q in dict.fromkeys(qs) if not b.looks_spanish(q)]
        cases = []
        for q in qs:
            res = b.score(v, q, {})
            cases.append({"q": q, "res": [[round(sc, 12), n.k] for sc, n in res[:12]], "n": len(res)})
        out[name] = {"host": b.host_system(v), "weights": {}, "cases": cases, "example": True}
        shutil.rmtree(tmpv.parent, ignore_errors=True)
finally:
    shutil.rmtree(tmp, ignore_errors=True)
# .gitignore de bóvedas sintéticas: no ignorar _brain/config.json
with open(os.path.join(ROOT, "rust", "fixtures", "golden", "score.json"), "w", encoding="utf-8", newline="\n") as f:
    json.dump(out, f, ensure_ascii=False, indent=1, sort_keys=True)
print({k: (len(v["cases"]), sum(1 for c in v["cases"] if c["res"])) for k, v in out.items()})
