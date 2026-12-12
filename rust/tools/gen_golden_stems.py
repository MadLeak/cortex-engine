"""Genera fixtures/golden/stems_big.json: palabra -> stem con el Python de referencia (brain_core.word_stem, o sea
snowball.stem_en). Fuentes: cuerpos .md de examples/ y fixtures/vaults/, /usr/share/dict si existe, inflexiones
generadas sobre 3000 raíces comunes y palabras límite. Uso: python gen_golden_stems.py"""
import collections, glob, json, os, re, sys
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b

WORD = re.compile(r"[a-z0-9]+")
words = set()
freq = collections.Counter()

# 1. cuerpos .md de examples/ y de las bóvedas de fixtures
for base in (os.path.join(ROOT, "examples"), os.path.join(ROOT, "rust", "fixtures", "vaults")):
    for p in glob.glob(os.path.join(base, "**", "*.md"), recursive=True):
        with open(p, encoding="utf-8", errors="replace") as f:
            ws = WORD.findall(b.norm(f.read()))
        words.update(ws)
        freq.update(ws)

# 2. diccionario del sistema, si existe
for d in ("/usr/share/dict/words", "/usr/share/dict/american-english", "/usr/share/dict/british-english"):
    if os.path.isfile(d):
        with open(d, encoding="utf-8", errors="replace") as f:
            for line in f:
                words.update(WORD.findall(b.norm(line)))

# 3. inflexiones sobre 3000 raíces comunes (las más frecuentes del corpus, alfabéticas; se completan con
# raíces sintéticas si el corpus no alcanza)
roots = [w for w, _ in freq.most_common() if w.isalpha() and 3 <= len(w) <= 9][:3000]
VOW, CON = "aeiou", "bcdfghjklmnprstvz"
i = 0
while len(roots) < 3000:
    n = i
    r = ""
    for k in range(5):
        r += (CON if k % 2 == 0 else VOW)[n % (len(CON) if k % 2 == 0 else len(VOW))]
        n //= 5
    i += 7919
    r = r[: 4 + i % 3]
    if r not in roots:
        roots.append(r)
SUFFIXES = ["s", "es", "ed", "ing", "ly", "ness", "ment", "tion", "ful", "ize", "ational", "izer", "ousness",
            "ies", "ied", "er", "ation", "ization", "iveness", "fulness", "ance", "edly", "ingly", "'s"]
for r in roots:
    words.add(r)
    for s in SUFFIXES:
        words.add(r + s)
        if r.endswith("e") and s[0] in "aeiouy":
            words.add(r[:-1] + s)
        if s[0] in "aeiou" and len(r) >= 2 and r[-1] not in "aeiou":
            words.add(r + r[-1] + s)  # consonante doble (stopping, running)
        if r.endswith("y"):
            words.add(r[:-1] + "i" + s)

# 4. palabras límite
EDGE = """skis skies sky skying news atlas andes dying lying tying dies lies ties died lied tied early gently gentle ugly
singly only idly proceed proceeds proceeded exceed succeed succeeding inning innings outing outings canning herring
earring cosy cosies cosmos bias howe evening evenings added adding even evens cannings herrings earrings
y yes yet you young youth yy yyy day days key keys boy toy happy happily happiness happier party parties cry cries
cried crying dye dyed dyeing die lie tie vie ski skiing skied skier ab a i ax bye eye eyes agree agreed agreeing
free freed feed feeds feeding fee need needing see seeing sing singing sings string strings bring bringing thing
things king kings ring rings ping pinged bed bedded sled sledding hop hopped hopping hope hoped hoping fil file filed
filing fill filled filling fall fell falling fallen luxuriating luxuriate generate general generous generation
communism community communication university universe universal organ organic organization emerge emergency emergent
later latest lateral past pastor pastry arsenal arsenic arsenate commune news's dog's dogs' dog' '' ' 'a a' 'tis
o'clock rock'n'roll don't can't won't isn't it's its they're we've i'm ma'am y'all abc123 123 12ab ab12 x-ray
twelve eleven fifteen sixteen 2nd 3rd 21st 100th rely relies relied relying ply plied plying employ employed employs
enjoy enjoyed enjoying yield yielded yielding player players played playing yyyy yay yays bayou bayous yoyo yoyos
fly flies flying flew ally allies allied allying lily lilies sly slyly shy shyly dry dryly drier driest cry cryer
rye rhythm rhythms gym gyms gypsy gypsies myth myths hymn hymns lynx lynxes sync synced syncing nylon nylons
""".split()
words.update(EDGE)
words = {w for w in words if w}
out = {w: b.word_stem(w) for w in sorted(words)}
if len(out) < 30000:
    sys.exit(f"only {len(out)} distinct words, need at least 30000")
dest = os.path.join(ROOT, "rust", "fixtures", "golden", "stems_big.json")
with open(dest, "w", encoding="utf-8", newline="\n") as f:
    f.write("{\n" + ",\n".join(f"{json.dumps(w, ensure_ascii=False)}: {json.dumps(s, ensure_ascii=False)}" for w, s in out.items()) + "\n}\n")
print(len(out), "words ->", dest)
