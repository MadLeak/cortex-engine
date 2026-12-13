//! Instantánea de la bóveda parseada y su índice BM25 (`_brain/state/rust-snapshot.rkyv`), para que un
//! `cortex recall` en caliente se salte el parseo y el indexado.
//!
//! * Formato: cabecera de 16 bytes (magia + versión de formato) y un archivo `rkyv` 0.8 que se lee con
//!   `memmap2` y `rkyv::access` validado; los datos se pasan a las estructuras propias del motor
//!   (`Vault`, `Prebuilt`), así que los resultados son idénticos a los de una carga normal.
//! * Es solo caché de Rust: se puede borrar y Python nunca lo lee. Cualquier problema (archivo ausente,
//!   truncado, corrupto, de otra versión, huella distinta) cae a reconstruir sin error.
//! * Invalidación: huella `(ruta, tamaño, mtime)` de cada nota que `vault::load` lee, más
//!   `_brain/questions.jsonl` (única entrada externa del índice). Si la huella difiere, solo se confirma por
//!   contenido el archivo que cambió (firma blake3 del texto parseado); si todos coinciden (un `touch`, un
//!   `git checkout`) se acepta y se reescribe la huella. Los archivos con mtime dentro de `RACY_NS` de la
//!   construcción se confirman siempre por contenido (edición del mismo tamaño en el mismo tick de reloj).
//! * Escritura: archivo temporal + `rename`, bajo el cerrojo de la bóveda; si no se puede escribir (bóveda de
//!   solo lectura, cerrojo ocupado, archivo mapeado por otro proceso en Windows) se ignora.
use crate::score::Prebuilt;
use cortex_core::note::{Body, Fm, FmMap, Synapse};
use cortex_core::vault::{self, Vault, VaultNote};
use rkyv::rancor::{Error as RkErr, Source};
use rkyv::{Archive, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};

/// Versión del diseño del archivo: súbela si cambian los tipos de abajo.
pub const FORMAT_VERSION: u32 = 1;
const MAGIC: &[u8; 8] = b"CXSNAPv\0";
const HEADER: usize = 16;
/// Ventana (ns) tras la construcción en que un mtime igual no basta para fiarse del archivo.
const RACY_NS: i64 = 2_000_000_000;
/// Entrada de la huella para `_brain/questions.jsonl` (no es una ruta de nota válida).
const QUESTIONS_REL: &str = "\0questions";

#[derive(Archive, Serialize)]
#[rkyv(serialize_bounds(__S: rkyv::ser::Writer + rkyv::ser::Allocator, __S::Error: Source))]
#[rkyv(bytecheck(bounds(__C: rkyv::validation::ArchiveContext, __C::Error: Source)))]
enum FmRec {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    List(#[rkyv(omit_bounds)] Vec<FmRec>),
}

#[derive(Archive, Serialize)]
struct SynRec {
    kind: String,
    target: String,
    reason: String,
    line: u64,
}

#[derive(Archive, Serialize)]
struct NoteRec {
    key: String,
    rel: String,
    title: String,
    fm: Vec<(String, FmRec)>,
    text: String,
    tokens: u64,
    synapses: Vec<SynRec>,
    malformed: Vec<u64>,
    links: Vec<String>,
    words: u64,
}

#[derive(Archive, Serialize)]
struct FileRec {
    rel: String,
    size: u64,
    mtime_ns: i64,
    sig: [u8; 32],
}

#[derive(Archive, Serialize)]
struct DfRec {
    term: String,
    df: u64,
}

#[derive(Archive, Serialize)]
struct PostRec {
    term: String,
    docs: Vec<u32>,
    tfs: Vec<f64>,
}

#[derive(Archive, Serialize)]
struct Snap {
    engine: String,
    built_ns: i64,
    files: Vec<FileRec>,
    notes: Vec<NoteRec>,
    df: Vec<DfRec>,
    avg: f64,
    n: u64,
    norm_len: Vec<f64>,
    postings: Vec<PostRec>,
}

/// Dónde guarda la instantánea la bóveda `root`.
pub fn path(root: &Path) -> PathBuf {
    crate::state::state_dir(root).join("rust-snapshot.rkyv")
}

/// Identidad del motor: versión del crate y tamaño y mtime del ejecutable (cualquier recompilación invalida).
fn engine_id() -> String {
    let exe = std::env::current_exe()
        .and_then(std::fs::metadata)
        .map(|m| {
            let t = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            format!("{}:{t}", m.len())
        })
        .unwrap_or_default();
    format!("{}+{exe}", env!("CARGO_PKG_VERSION"))
}

fn now_ns() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64)
}

fn fm_sig(h: &mut blake3::Hasher, v: &Fm) {
    match v {
        Fm::Null => {
            h.update(&[0]);
        }
        Fm::Bool(b) => {
            h.update(&[1, u8::from(*b)]);
        }
        Fm::Int(i) => {
            h.update(&[2]).update(&i.to_le_bytes());
        }
        Fm::Str(s) => {
            h.update(&[3]).update(&(s.len() as u64).to_le_bytes());
            h.update(s.as_bytes());
        }
        Fm::List(l) => {
            h.update(&[4]).update(&(l.len() as u64).to_le_bytes());
            for x in l {
                fm_sig(h, x);
            }
        }
    }
}

/// Firma del contenido parseado de una nota (lo único que el motor ve del archivo).
fn note_sig(n: &VaultNote) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    for part in [&n.rel, &n.title, &n.text] {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    h.update(&(n.tokens as u64).to_le_bytes());
    for (k, v) in &n.fm {
        h.update(&(k.len() as u64).to_le_bytes());
        h.update(k.as_bytes());
        fm_sig(&mut h, v);
    }
    *h.finalize().as_bytes()
}

fn questions_path(root: &Path) -> PathBuf {
    root.join("_brain").join("questions.jsonl")
}

/// Firma actual de una entrada de la huella; `None` si ya no se puede leer.
fn current_sig(root: &Path, rel: &str) -> Option<[u8; 32]> {
    if rel == QUESTIONS_REL {
        let bytes = std::fs::read(questions_path(root)).ok()?;
        return Some(*blake3::hash(&bytes).as_bytes());
    }
    vault::read_note(root, rel).ok().map(|n| note_sig(&n))
}

/// Huella actual: `(ruta, tamaño, mtime)` de cada nota y de `questions.jsonl`, ordenada por ruta.
fn fingerprint(root: &Path) -> Vec<(String, u64, i64)> {
    let mut fp = vault::scan_stat(root);
    if let Ok(m) = std::fs::metadata(questions_path(root)) {
        let ns = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as i64);
        fp.push((QUESTIONS_REL.to_string(), m.len(), ns));
        fp.sort();
    }
    fp
}

fn fm_rec(v: &Fm) -> FmRec {
    match v {
        Fm::Null => FmRec::Null,
        Fm::Bool(b) => FmRec::Bool(*b),
        Fm::Int(i) => FmRec::Int(*i),
        Fm::Str(s) => FmRec::Str(s.clone()),
        Fm::List(l) => FmRec::List(l.iter().map(fm_rec).collect()),
    }
}

fn fm_back(v: &ArchivedFmRec) -> Fm {
    match v {
        ArchivedFmRec::Null => Fm::Null,
        ArchivedFmRec::Bool(b) => Fm::Bool(*b),
        ArchivedFmRec::Int(i) => Fm::Int(i.to_native()),
        ArchivedFmRec::Str(s) => Fm::Str(s.as_str().to_string()),
        ArchivedFmRec::List(l) => Fm::List(l.iter().map(fm_back).collect()),
    }
}

fn note_back(r: &ArchivedNoteRec) -> VaultNote {
    let mut fm = FmMap::with_capacity(r.fm.len());
    for e in r.fm.iter() {
        fm.insert(e.0.as_str().to_string(), fm_back(&e.1));
    }
    VaultNote {
        rel: r.rel.as_str().to_string(),
        title: r.title.as_str().to_string(),
        fm,
        text: r.text.as_str().to_string(),
        body: Body {
            synapses: r
                .synapses
                .iter()
                .map(|s| Synapse {
                    kind: s.kind.as_str().to_string(),
                    target: s.target.as_str().to_string(),
                    reason: s.reason.as_str().to_string(),
                    line: s.line.to_native() as usize,
                })
                .collect(),
            malformed: r.malformed.iter().map(|x| x.to_native() as usize).collect(),
            links: r
                .links
                .iter()
                .map(|l| l.as_str().to_string())
                .collect::<BTreeSet<_>>(),
            words: r.words.to_native() as usize,
        },
        tokens: r.tokens.to_native() as usize,
    }
}

fn vault_back(s: &ArchivedSnap) -> Vault {
    Vault {
        notes: s
            .notes
            .iter()
            .map(|r| (r.key.as_str().to_string(), note_back(r)))
            .collect::<BTreeMap<_, _>>(),
    }
}

fn prebuilt_back(s: &ArchivedSnap) -> Prebuilt {
    let postings: HashMap<String, Vec<(u32, f64)>> = s
        .postings
        .iter()
        .map(|p| {
            (
                p.term.as_str().to_string(),
                p.docs
                    .iter()
                    .zip(p.tfs.iter())
                    .map(|(d, t)| (d.to_native(), t.to_native()))
                    .collect(),
            )
        })
        .collect();
    Prebuilt {
        df: s
            .df
            .iter()
            .map(|d| (d.term.as_str().to_string(), d.df.to_native() as usize))
            .collect(),
        avg: s.avg.to_native(),
        n: s.n.to_native() as usize,
        norm_len: s.norm_len.iter().map(|x| x.to_native()).collect(),
        postings,
    }
}

/// Serializa vault + índice con la huella `fp` (la tomada antes de leer la bóveda).
fn encode(fp: &[(String, u64, i64)], root: &Path, v: &Vault, pre: &Prebuilt) -> Option<Vec<u8>> {
    let by_rel: HashMap<&str, &VaultNote> = v.notes.values().map(|n| (n.rel.as_str(), n)).collect();
    let mut files = Vec::with_capacity(fp.len());
    for (rel, size, mtime) in fp {
        let sig = if rel == QUESTIONS_REL {
            current_sig(root, rel)?
        } else if let Some(n) = by_rel.get(rel.as_str()) {
            note_sig(n)
        } else {
            // nota con título repetido que `load` descartó: su firma es la del archivo actual
            current_sig(root, rel)?
        };
        files.push(FileRec {
            rel: rel.clone(),
            size: *size,
            mtime_ns: *mtime,
            sig,
        });
    }
    let mut postings: Vec<PostRec> = pre
        .postings
        .iter()
        .map(|(t, l)| PostRec {
            term: t.clone(),
            docs: l.iter().map(|x| x.0).collect(),
            tfs: l.iter().map(|x| x.1).collect(),
        })
        .collect();
    postings.sort_by(|a, b| a.term.cmp(&b.term));
    let snap = Snap {
        engine: engine_id(),
        built_ns: now_ns(),
        files,
        notes: v
            .notes
            .iter()
            .map(|(k, n)| NoteRec {
                key: k.clone(),
                rel: n.rel.clone(),
                title: n.title.clone(),
                fm: n.fm.iter().map(|(k, v)| (k.clone(), fm_rec(v))).collect(),
                text: n.text.clone(),
                tokens: n.tokens as u64,
                synapses: n
                    .body
                    .synapses
                    .iter()
                    .map(|s| SynRec {
                        kind: s.kind.clone(),
                        target: s.target.clone(),
                        reason: s.reason.clone(),
                        line: s.line as u64,
                    })
                    .collect(),
                malformed: n.body.malformed.iter().map(|x| *x as u64).collect(),
                links: n.body.links.iter().cloned().collect(),
                words: n.body.words as u64,
            })
            .collect(),
        df: pre
            .df
            .iter()
            .map(|(t, d)| DfRec {
                term: t.clone(),
                df: *d as u64,
            })
            .collect(),
        avg: pre.avg,
        n: pre.n as u64,
        norm_len: pre.norm_len.clone(),
        postings,
    };
    let body = rkyv::to_bytes::<RkErr>(&snap).ok()?;
    let mut out = Vec::with_capacity(HEADER + body.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&body);
    Some(out)
}

/// The vault's `.gitignore` (the Python engine's) does not know this cache: left alone, the hub's `git add` would commit
/// a megabyte of binary on every change. `.git/info/exclude` is local to the clone, so both engines read the vault as before.
fn keep_out_of_git(root: &Path) {
    const LINE: &str = "_brain/state/rust-snapshot.rkyv";
    let ex = root.join(".git").join("info").join("exclude");
    let have = std::fs::read_to_string(&ex).unwrap_or_default();
    if !root.join(".git").is_dir() || have.lines().any(|l| l.trim() == LINE) {
        return;
    }
    let _ = std::fs::create_dir_all(root.join(".git").join("info"));
    let sep = if have.is_empty() || have.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    let _ = std::fs::write(&ex, format!("{have}{sep}{LINE}\n"));
}

/// Escribe la instantánea (temporal + rename bajo el cerrojo de la bóveda). Los fallos se ignoran: es caché.
fn write(root: &Path, fp: &[(String, u64, i64)], v: &Vault, pre: &Prebuilt) {
    let Some(bytes) = encode(fp, root, v, pre) else {
        return;
    };
    let Ok(_lock) = crate::state::Lock::vault(root) else {
        return;
    };
    let target = path(root);
    keep_out_of_git(root);
    let tmp = target.with_extension(format!("tmp{}", std::process::id()));
    let ok = std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, &target).is_ok();
    if !ok {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Resultado de comparar la huella de la instantánea con la bóveda.
enum Verdict {
    Fresh,
    /// Contenido igual pero stat distinto: usable, y conviene reescribir la huella.
    Touched,
    Stale,
}

fn judge(root: &Path, snap: &ArchivedSnap, cur: &[(String, u64, i64)]) -> Verdict {
    if snap.files.len() != cur.len() {
        return Verdict::Stale;
    }
    let built = snap.built_ns.to_native();
    let mut touched = false;
    for (f, (rel, size, mtime)) in snap.files.iter().zip(cur) {
        if f.rel.as_str() != rel {
            return Verdict::Stale;
        }
        let same_stat = f.size.to_native() == *size && f.mtime_ns.to_native() == *mtime;
        let racy = *mtime + RACY_NS >= built;
        if same_stat && !racy {
            continue;
        }
        if current_sig(root, rel).is_none_or(|s| s != f.sig) {
            return Verdict::Stale;
        }
        touched |= !same_stat;
    }
    if touched {
        Verdict::Touched
    } else {
        Verdict::Fresh
    }
}

/// Abre y valida la instantánea; `None` si falta, está rota o es de otra versión de formato o de motor.
/// Llama a `f` con los datos validados y la veredicto contra la huella actual.
fn with_snapshot<T>(
    root: &Path,
    cur: &[(String, u64, i64)],
    f: impl FnOnce(&ArchivedSnap, Verdict) -> T,
) -> Option<T> {
    let file = std::fs::File::open(path(root)).ok()?;
    // SAFETY: solo lectura de un archivo que puede cambiar fuera de nuestro control; lo único que se hace con
    // los bytes es validarlos con `rkyv::access`, que no confía en su contenido.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    if map.len() < HEADER || &map[..8] != MAGIC || map[8..12] != FORMAT_VERSION.to_le_bytes() {
        return None;
    }
    let snap = rkyv::access::<ArchivedSnap, RkErr>(&map[HEADER..]).ok()?;
    if snap.engine.as_str() != engine_id() {
        return None;
    }
    let n = snap.notes.len();
    if snap.norm_len.len() != n || snap.n.to_native() as usize != n {
        return None;
    }
    let verdict = judge(root, snap, cur);
    if matches!(verdict, Verdict::Stale) {
        return None;
    }
    Some(f(snap, verdict))
}

/// Bóveda e índice: de la instantánea si la huella coincide, si no reconstruidos (y la instantánea se reescribe).
pub fn load_or_build(root: &Path) -> io::Result<(Vault, Prebuilt)> {
    if !root.is_dir() {
        vault::load(root)?; // el error de siempre
    }
    let cur = fingerprint(root);
    if let Some((v, pre, touched)) = with_snapshot(root, &cur, |s, verdict| {
        (
            vault_back(s),
            prebuilt_back(s),
            matches!(verdict, Verdict::Touched),
        )
    }) {
        if touched {
            write(root, &cur, &v, &pre);
        }
        return Ok((v, pre));
    }
    let v = vault::load(root)?;
    let pre = Prebuilt::build(&v, root);
    write(root, &cur, &v, &pre);
    Ok((v, pre))
}

/// Solo la bóveda (para `read`): en caliente no deserializa el índice.
pub fn load_vault(root: &Path) -> io::Result<Vault> {
    if !root.is_dir() {
        vault::load(root)?;
    }
    let cur = fingerprint(root);
    if let Some(v) = with_snapshot(root, &cur, |s, verdict| {
        matches!(verdict, Verdict::Fresh).then(|| vault_back(s))
    })
    .flatten()
    {
        return Ok(v);
    }
    load_or_build(root).map(|r| r.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cortex-snap-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("Domain")).unwrap();
        d
    }

    fn note(root: &Path, i: usize, body: &str) {
        fs::write(
            root.join("Domain").join(format!("Note {i}.md")),
            format!("---\nid: n{i}\nlayer: 3\ntype: fact\nsummary: \"garden slug {i}\"\nup: \"[[MAP]]\"\naliases: []\nstatus: seed\n---\n\n{body}\n\n## Connections\n- related:: [[Note {}]] — x\n", i + 1),
        )
        .unwrap();
    }

    fn small(name: &str) -> PathBuf {
        let root = tmp(name);
        for i in 0..6 {
            note(&root, i, &format!("water soil term{i} network"));
        }
        root
    }

    /// Rutas de la bóveda desde las que se pidió reconstruir (el archivo de instantánea cambia de identidad).
    fn snap_bytes(root: &Path) -> Vec<u8> {
        fs::read(path(root)).unwrap_or_default()
    }

    fn assert_same(a: &(Vault, Prebuilt), b: &(Vault, Prebuilt)) {
        assert_eq!(a.0.notes.len(), b.0.notes.len());
        for ((ka, na), (kb, nb)) in a.0.notes.iter().zip(&b.0.notes) {
            assert_eq!(ka, kb);
            assert_eq!(
                (&na.rel, &na.title, &na.fm, &na.text, &na.body, na.tokens),
                (&nb.rel, &nb.title, &nb.fm, &nb.text, &nb.body, nb.tokens)
            );
        }
        assert_eq!(a.1.df, b.1.df);
        assert_eq!(a.1.n, b.1.n);
        assert_eq!(a.1.avg.to_bits(), b.1.avg.to_bits());
        assert_eq!(
            a.1.norm_len.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
            b.1.norm_len.iter().map(|x| x.to_bits()).collect::<Vec<_>>()
        );
        assert_eq!(a.1.postings, b.1.postings);
    }

    fn fresh(root: &Path) -> (Vault, Prebuilt) {
        let v = vault::load(root).unwrap();
        let p = Prebuilt::build(&v, root);
        (v, p)
    }

    #[test]
    fn round_trip_is_identical_and_second_load_does_not_rewrite() {
        let root = small("rt");
        let cold = load_or_build(&root).unwrap();
        let first = snap_bytes(&root);
        assert!(!first.is_empty(), "the snapshot is written");
        let warm = load_or_build(&root).unwrap();
        assert_eq!(
            first,
            snap_bytes(&root),
            "a fresh snapshot is not rewritten"
        );
        assert_same(&cold, &warm);
        assert_same(&warm, &fresh(&root));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn edit_add_remove_touch_invalidate() {
        let root = small("inv");
        load_or_build(&root).unwrap();
        // editar con el mismo tamaño y dentro de la ventana racy
        note(&root, 2, "water soil term9 network");
        let got = load_or_build(&root).unwrap();
        assert!(got.0.notes["note 2"].text.contains("term9"));
        assert_same(&got, &fresh(&root));
        // añadir
        note(&root, 7, "brand new term777");
        let got = load_or_build(&root).unwrap();
        assert!(got.0.notes.contains_key("note 7"));
        assert!(got.1.df.contains_key("term777"));
        assert_same(&got, &fresh(&root));
        // quitar
        fs::remove_file(root.join("Domain").join("Note 7.md")).unwrap();
        let got = load_or_build(&root).unwrap();
        assert!(!got.0.notes.contains_key("note 7"));
        assert_same(&got, &fresh(&root));
        // renombrar
        fs::rename(
            root.join("Domain").join("Note 3.md"),
            root.join("Domain").join("Renamed.md"),
        )
        .unwrap();
        let got = load_or_build(&root).unwrap();
        assert!(got.0.notes.contains_key("renamed") && !got.0.notes.contains_key("note 3"));
        assert_same(&got, &fresh(&root));
        // questions.jsonl entra en el índice
        fs::create_dir_all(root.join("_brain")).unwrap();
        fs::write(
            root.join("_brain").join("questions.jsonl"),
            "{\"key\":\"n1\",\"en\":[\"how to zzquestion\"],\"es\":[]}\n",
        )
        .unwrap();
        let got = load_or_build(&root).unwrap();
        assert!(got.1.df.contains_key("zzquestion"));
        assert_same(&got, &fresh(&root));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn touch_keeps_content_and_refreshes_fingerprint() {
        let root = small("touch");
        load_or_build(&root).unwrap();
        // mtime viejo y distinto, mismo contenido
        let f = root.join("Domain").join("Note 1.md");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let before = snap_bytes(&root);
        let got = load_or_build(&root).unwrap();
        assert_same(&got, &fresh(&root));
        assert_ne!(before, snap_bytes(&root), "the fingerprint was rewritten");
        let after = snap_bytes(&root);
        load_or_build(&root).unwrap();
        assert_eq!(after, snap_bytes(&root), "and is now stable");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_truncated_or_foreign_snapshot_rebuilds() {
        let root = small("bad");
        load_or_build(&root).unwrap();
        let good = snap_bytes(&root);
        let want = fresh(&root);
        let mut flipped = good.clone();
        let mid = flipped.len() / 2;
        for b in &mut flipped[mid..mid + 64] {
            *b ^= 0xA5;
        }
        let cases: Vec<Vec<u8>> = vec![
            good[..good.len() / 2].to_vec(),
            good[..10].to_vec(),
            Vec::new(),
            flipped,
            b"not a snapshot at all, just text".to_vec(),
            {
                let mut v = good.clone();
                v[8] ^= 1; // otra versión de formato
                v
            },
        ];
        for bad in cases {
            fs::write(path(&root), &bad).unwrap();
            let got = load_or_build(&root).unwrap();
            assert_same(&got, &want);
            assert_eq!(snap_bytes(&root).len(), good.len(), "rewritten");
            let again = load_or_build(&root).unwrap();
            assert_same(&again, &want);
        }
        let _ = fs::remove_file(path(&root));
        assert_same(&load_or_build(&root).unwrap(), &want);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn load_vault_matches() {
        let root = small("lv");
        let v1 = load_vault(&root).unwrap(); // construye
        let v2 = load_vault(&root).unwrap(); // desde la instantánea
        let want = vault::load(&root).unwrap();
        for v in [&v1, &v2] {
            assert_eq!(v.notes.len(), want.notes.len());
            for (k, n) in &want.notes {
                let m = &v.notes[k];
                assert_eq!(
                    (&n.rel, &n.fm, &n.text, &n.body),
                    (&m.rel, &m.fm, &m.text, &m.body)
                );
            }
        }
        let _ = fs::remove_dir_all(&root);
    }

    fn copy_dir(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for e in fs::read_dir(from).unwrap().flatten() {
            let (src, dst) = (e.path(), to.join(e.file_name()));
            if e.file_type().unwrap().is_dir() {
                copy_dir(&src, &dst);
            } else {
                fs::copy(&src, &dst).unwrap();
            }
        }
    }

    /// Todo lo que el motor entrega para las consultas del golden de `score` y `traverse`, como texto exacto.
    fn outputs(
        v: &Vault,
        sc: &crate::score::Scorer,
        host: &str,
        weights: &BTreeMap<String, f64>,
        co: &BTreeMap<(String, String), f64>,
        queries: &[(String, String)],
    ) -> Vec<String> {
        let mut out = Vec::new();
        for (q, mode) in queries {
            let ranked = sc.score(q, weights);
            out.push(format!(
                "{q} {:?}",
                ranked
                    .iter()
                    .map(|r| (r.0.to_bits(), &r.1))
                    .collect::<Vec<_>>()
            ));
            if let Some(m) = crate::state::mode(mode) {
                let tm = crate::traverse::Mode {
                    top: m.top as usize,
                    expand: m.expand as usize,
                    neighbors: m.neighbors as usize,
                    hops: m.hops as usize,
                    lines: m.lines as usize,
                    chars: m.chars as usize,
                };
                out.push(format!(
                    "{:?}",
                    crate::traverse::traverse(v, host, &ranked, &tm, weights, co, "")
                ));
            }
            if !ranked.is_empty() {
                out.push(format!("{:?}", sc.gate_probability(q, &ranked)));
                let n = &v.notes[&ranked[0].1];
                out.push(format!("{:?}", crate::recall::body_lines(sc, n, q)));
            }
            out.push(sc.translated_query(q));
        }
        out
    }

    #[test]
    fn golden_score_and_traverse_are_identical_cold_and_warm() {
        use serde_json::Value;
        let golden = |f: &str| -> Value {
            serde_json::from_str(
                &fs::read_to_string(
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../fixtures/golden")
                        .join(f),
                )
                .unwrap(),
            )
            .unwrap()
        };
        let mut checked = 0;
        for file in ["score.json", "traverse.json"] {
            for (name, want) in golden(file).as_object().unwrap() {
                let base = if file == "score.json" && want.get("example").is_none()
                    || file == "traverse.json" && name.starts_with("synth")
                {
                    "../../fixtures/vaults"
                } else {
                    "../../../examples"
                };
                let src = Path::new(env!("CARGO_MANIFEST_DIR")).join(base).join(name);
                let root = tmp(&format!("gold-{file}-{name}"));
                fs::remove_dir_all(&root).unwrap();
                copy_dir(&src, &root); // la instantánea nunca se escribe dentro del repositorio
                let weights: BTreeMap<String, f64> = want["weights"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, w)| (k.clone(), w.as_f64().unwrap()))
                    .collect();
                let co: BTreeMap<(String, String), f64> = want["co"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|c| {
                        (
                            (c[0].as_str().unwrap().into(), c[1].as_str().unwrap().into()),
                            c[2].as_f64().unwrap(),
                        )
                    })
                    .collect();
                let host = want["host"].as_str().unwrap();
                let mut queries = Vec::new();
                for (_, v) in want.as_object().unwrap() {
                    for c in v.as_array().into_iter().flatten() {
                        if let Some(q) = c.get("q").and_then(Value::as_str) {
                            let m = c.get("mode").and_then(Value::as_str).unwrap_or("normal");
                            queries.push((q.to_string(), m.to_string()));
                        }
                    }
                }
                assert!(!queries.is_empty(), "{file} {name}");
                let direct = {
                    let v = vault::load(&root).unwrap();
                    let sc = crate::score::Scorer::new(&v, &root, host, 3);
                    outputs(&v, &sc, host, &weights, &co, &queries)
                };
                assert!(!path(&root).exists());
                let mut runs = Vec::new();
                for _ in 0..2 {
                    // la primera vez construye y escribe; la segunda lee la instantánea
                    let (v, pre) = load_or_build(&root).unwrap();
                    let sc = crate::score::Scorer::with_prebuilt(&v, &root, host, 3, pre);
                    runs.push(outputs(&v, &sc, host, &weights, &co, &queries));
                }
                assert!(path(&root).exists(), "{file} {name}: snapshot written");
                assert_eq!(runs[0], direct, "{file} {name}: cold == direct");
                assert_eq!(runs[1], direct, "{file} {name}: warm == direct");
                checked += queries.len();
                let _ = fs::remove_dir_all(&root);
            }
        }
        assert!(checked > 20, "{checked} golden queries compared");
    }

    #[test]
    fn missing_vault_is_the_usual_error() {
        let e = load_or_build(Path::new("definitely/not/here")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
    }
}
