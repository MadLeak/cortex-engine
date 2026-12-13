"""Genera fixtures doradas desde el Python de referencia (brain_core). Uso: python gen_golden.py"""
import json, math, os, sys
HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPTS = os.path.join(HERE, "..", "..", "template-vault", "_brain", "scripts")
sys.path.insert(0, SCRIPTS)
import brain_core as b

TEXTS = [
    "Hola Mundo-2", "The Quick Brown Fox jumps over the lazy dogs", "Configuración de la contraseña del servidor",
    "running runs ran easily happiness", "a I x 12 3d", "Café, naïve façade — über", "",
    "Hebbian learning strengthens connections", "caresses ponies ties cats", "generalization relational hopefulness",
]
tok = [{"input": t, "norm": b.norm(t), "terms": b.term_list(t)} for t in TEXTS]
STEMS = ["caresses", "ponies", "ties", "cats", "feed", "agreed", "plastered", "motoring", "sing", "conflated",
         "troubled", "sized", "hopping", "falling", "filing", "happy", "sky", "relational", "conditional",
         "rational", "valenci", "hesitanci", "digitizer", "conformabli", "radicalli", "differentli", "vileli",
         "analogousli", "vietnamization", "predication", "operator", "feudalism", "decisiveness", "hopefulness",
         "callousness", "formaliti", "sensitiviti", "sensibiliti", "triplicate", "formative", "formalize",
         "electriciti", "electrical", "hopeful", "goodness", "revival", "allowance", "inference", "airliner",
         "gyroscopic", "adjustable", "defensible", "irritant", "replacement", "adjustment", "dependent",
         "adoption", "homologou", "communism", "activate", "angulariti", "homologous", "effective", "bowdlerize",
         "probate", "rate", "cease", "controll", "roll"]
stem = [{"input": s, "stem": b.word_stem(s)} for s in STEMS]
# BM25 término: idf * tf*(k1+1)/(tf+norm_len), con k1=2, b=1 (brain_core 1551, 1869-1870)
bm = []
for tf in (1, 2, 5):
    for df in (1, 3, 9):
        for length, avg in ((5, 5), (20, 10), (3, 12)):
            n = 10
            idf = math.log(1 + (n - df + 0.5) / (df + 0.5))
            nl = b.BM25_K1 * (1 - b.BM25_B + b.BM25_B * length / avg)
            bm.append({"tf": tf, "df": df, "n": n, "len": length, "avg": avg,
                       "score": idf * tf * (b.BM25_K1 + 1) / (tf + nl)})
out = {"k1": b.BM25_K1, "b": b.BM25_B, "tokenize": tok, "stem": stem, "bm25_term": bm}
with open(os.path.join(HERE, "..", "fixtures", "golden", "text.json"), "w", encoding="utf-8", newline="\n") as f:
    json.dump(out, f, ensure_ascii=False, indent=1)
print(len(tok), len(stem), len(bm))
