"""Fixtures doradas del español: es_stem, looks_spanish, es_terms; y es_data.rs con las listas de palabras."""
import json, os, re, sys
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b

words = set(b.SPANISH_STOP) | set(b.SPANISH_WORDS)
for line in open(os.path.join(ROOT, "template-vault", "_brain", "scripts", "lexicon_es.tsv"), encoding="utf-8"):
    if line.strip() and not line.startswith("#"):
        words.update(re.findall(r"[a-zñáéíóú]+", line.split("\t")[0].lower()))
words.update("ejecutando ejecutar ejecuto ejecución configuración contraseñas servidores bóveda búsqueda nota notas "
             "respaldo restaurar corregir arreglando errores fallos mensajes conexiones recordando aprendizaje "
             "trabajadores trabajando decisiones decisión políticas cambios cambiando desplegar despliegue".split())
stems = {w: b.es_stem(w) for w in sorted(words)}
texts = ["¿Cómo restauro el respaldo?", "how do I restore the backup", "la configuración de los servidores", "cuando el servidor falla",
         "Los Angeles is a city", "el servidor", "para el sin", "señor", "Hola ¡mundo!", "", "the el la", "deploy a la",
         "Cómo arreglo el error del contenedor", "cuando y donde", "un ñandú", "Spanish words: el que", "Salsa del Sol, la mejor"]
ignores = [[], [], [], [], ["Los Angeles"], [], [], [], [], [], [], [], [], [], [], [], ["Salsa del Sol"]]
spanish = [{"text": t, "ignore": i, "why": b.looks_spanish(t, i)} for t, i in zip(texts, ignores)]
eterms = [{"text": t, "terms": b.es_terms(t)} for t in
          ["Cómo restauro el respaldo del servidor?", "la configuración de las contraseñas", "ejecutando el despliegue", "", "para el sin", "a x 12 ejecutar", "Los errores de conexión"]]
json.dump({"es_stem": stems, "looks_spanish": spanish, "es_terms": eterms},
          open(os.path.join(ROOT, "rust", "fixtures", "golden", "es.json"), "w", encoding="utf-8", newline="\n"), ensure_ascii=False, indent=1, sort_keys=True)
def arr(name, ws): return f"pub const {name}: &[&str] = &[\n" + "".join(f'    "{w}",\n' for w in sorted(ws)) + "];\n"
open(os.path.join(ROOT, "rust", "crates", "cortex-core", "src", "es_data.rs"), "w", encoding="utf-8", newline="\n").write(
    "//! Generado por rust/tools/gen_golden_es.py desde brain_core.py; no se edita a mano.\n" + arr("SPANISH_STOP", b.SPANISH_STOP) + arr("SPANISH_WORDS", b.SPANISH_WORDS))
print(len(stems), len(spanish), len(eterms))
