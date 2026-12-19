//! Comandos que escriben el grafo (puerto de brain_core.py: `cmd_new`, `cmd_link`, `cmd_unlink`, `cmd_move`,
//! `cmd_promote`, `cmd_demote`, `cmd_rename`, `cmd_status` y `cmd_edit`). Cada función devuelve el texto que
//! Python imprime en stdout, o un `BrainError` con el mensaje y el código de salida; los bytes que escriben son
//! los mismos que los de Python.
use crate::score::weight_key;
use crate::state::{self, Lock};
use crate::write::{
    add_to_section, contract_errors, expected_path, new_id, refresh, save_node, section_bounds,
    sensitive, today, validate_parent, validate_summary, validate_title, BrainError, Ctx,
};
use cortex_core::es::looks_spanish;
use cortex_core::norm;
use cortex_core::note::{link_target, split_fm, Fm};
use cortex_core::vault::{self, VaultNote};
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::OnceLock;

type R<T> = Result<T, BrainError>;

fn fail<T>(msg: impl Into<String>) -> R<T> {
    Err(BrainError::new(msg))
}

fn s(v: &str) -> Fm {
    Fm::Str(v.to_string())
}

/// Sinapsis válidas (`SYNAPSES`), en el orden del diccionario de Python.
pub const SYNAPSES: [&str; 6] = [
    "depends_on",
    "contradicts",
    "supersedes",
    "causes",
    "example_of",
    "related",
];

/// Estados (`STATUS_FACTOR`).
pub const STATUSES: [&str; 4] = ["provisional", "seed", "consolidated", "obsolete"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Domain,
    Concept,
    Leaf,
}

fn role(layer: Option<i64>) -> Option<Role> {
    match layer? {
        1 => Some(Role::Domain),
        2 => Some(Role::Concept),
        3..=5 => Some(Role::Leaf),
        _ => None,
    }
}

/// `child_section`: el encabezado bajo el que una nota de esta capa lista a sus hijos.
pub(crate) fn child_section(layer: Option<i64>) -> &'static str {
    match layer {
        Some(1) => "Branches",
        Some(2) => "Details",
        _ => "Refinements",
    }
}

fn types_by_layer(layer: i64) -> &'static [&'static str] {
    match layer {
        1 => &["domain", "tools"],
        2 => &["concept", "tool"],
        _ => &["decision", "error", "example", "fact", "procedure"],
    }
}

fn default_type(layer: i64) -> &'static str {
    match layer {
        1 => "domain",
        2 => "concept",
        _ => "fact",
    }
}

fn template_name(layer: i64) -> &'static str {
    match layer {
        1 => "L1 Domain.md",
        2 => "L2 Concept.md",
        3 => "L3 Detail.md",
        4 => "L4 Refinement.md",
        _ => "L5 Refinement.md",
    }
}

fn max_words(layer: Option<i64>) -> Option<usize> {
    match layer? {
        1 => Some(250),
        2..=5 => Some(300),
        _ => None,
    }
}

/// `layer_count` y `layers_for`: cuántas capas dice tener la bóveda (de tres a cinco).
fn layer_count(cfg: &Value) -> i64 {
    let n = match cfg.get("layers") {
        Some(Value::Number(n)) => n.as_i64().filter(|i| *i > 0).unwrap_or(3),
        _ => 3,
    };
    n.clamp(3, 5)
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid regex"))
}

fn dirname(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(d, _)| d)
}

fn basename(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

// --------------------------------------------------------------------------- consultas del grafo

/// `Vault.parent`.
fn parent<'a>(ctx: &'a Ctx, n: &VaultNote) -> Option<&'a VaultNote> {
    n.up().and_then(|u| ctx.v.notes.get(&norm(&u)))
}

/// `Vault.children[k]`: las notas cuyo `up` apunta a `k`, ordenadas por clave.
fn children<'a>(ctx: &'a Ctx, k: &str) -> Vec<&'a VaultNote> {
    ctx.v
        .notes
        .values()
        .filter(|m| m.up().is_some_and(|u| norm(&u) == k))
        .collect()
}

/// `Vault.chain`: los ancestros de la nota, del padre hacia arriba.
fn chain<'a>(ctx: &'a Ctx, n: &VaultNote) -> Vec<&'a VaultNote> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::from([n.key()]);
    let mut p = parent(ctx, n);
    while let Some(x) = p {
        if !seen.insert(x.key()) {
            break;
        }
        out.push(x);
        p = parent(ctx, x);
    }
    out
}

/// Nota de `_archive/` (anillo frío): la primera por ruta con ese nombre.
fn archived(root: &Path, key: &str) -> Option<VaultNote> {
    for rel in vault::scan(root).ok()? {
        if !rel.starts_with("_archive/") {
            continue;
        }
        let stem = basename(&rel)
            .strip_suffix(".md")
            .unwrap_or(&rel)
            .to_string();
        if norm(&stem) != key {
            continue;
        }
        let (text, _) = vault::read_note_text(&root.join(&rel)).ok()?;
        let (raw, body) = split_fm(&text);
        let fm = raw
            .map(|r| cortex_core::note::parse_fm(&r).0)
            .unwrap_or_default();
        return Some(VaultNote {
            body: cortex_core::note::parse_body(&body),
            rel,
            title: stem,
            fm,
            text: body,
            tokens: 0,
        });
    }
    None
}

/// `Vault.node(title, archive=True)`: la nota y si es del anillo frío.
fn node_archive(ctx: &Ctx, title: &str) -> R<(VaultNote, bool)> {
    let k = norm(title);
    if let Some(n) = ctx.v.notes.get(&k) {
        return Ok((n.clone(), false));
    }
    if let Some(n) = archived(&ctx.root, &k) {
        return Ok((n, true));
    }
    ctx.node(title).map(|n| (n.clone(), false))
}

fn save(root: &Path, n: &mut VaultNote, touch: bool) -> R<()> {
    save_node(root, &n.rel.clone(), &mut n.fm, &n.text.clone(), touch).map_err(BrainError::new)
}

fn lock(root: &Path) -> R<Lock> {
    Lock::vault(root).map_err(BrainError::new)
}

fn io_err(what: &str, e: &std::io::Error) -> BrainError {
    BrainError::new(format!("{what}: {e}"))
}

/// `replace_together` sobre rutas relativas a la bóveda.
fn replace_all(root: &Path, steps: &[(&str, &str)]) -> R<()> {
    let paths: Vec<_> = steps
        .iter()
        .map(|(a, b)| (root.join(a), root.join(b)))
        .collect();
    state::replace_together(&paths)
        .map_err(|e| io_err(&format!("{} → {}", steps[0].0, steps[0].1), &e))
}

/// `os.replace` sobre rutas relativas a la bóveda.
fn replace(root: &Path, from: &str, to: &str) -> R<()> {
    std::fs::rename(root.join(from), root.join(to))
        .map_err(|e| io_err(&format!("{from} → {to}"), &e))
}

fn mkdir_parent(root: &Path, rel: &str) -> R<()> {
    let dir = root.join(dirname(rel));
    std::fs::create_dir_all(&dir).map_err(|e| io_err(&dir.display().to_string(), &e))
}

/// `_remove_empty_folder`.
fn remove_empty_folder(root: &Path, rel: &str) {
    let p = root.join(rel);
    if p.is_dir() && std::fs::read_dir(&p).is_ok_and(|mut d| d.next().is_none()) {
        let _ = std::fs::remove_dir(&p);
    }
}

fn update_layer(n: &mut VaultNote, layer: i64, typ: &str) {
    n.fm.insert("layer".into(), Fm::Int(layer));
    n.fm.insert("type".into(), s(typ));
}

fn summary_of(n: &VaultNote) -> String {
    n.summary()
}

// --------------------------------------------------------------------------- cuerpo

fn link_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(
        &R,
        r"!?\[\[([^\[\]|#^]+)(?:[#^][^\[\]|]*)?(?:\|[^\[\]]*)?\]\]",
    )
}

/// `remove_from_section`: quita de la sección las viñetas que enlazan a `title`.
pub(crate) fn remove_from_section(body: &str, section: &str, title: &str) -> String {
    let lines: Vec<String> = body.split('\n').map(str::to_string).collect();
    let Some((start, end)) = section_bounds(&lines, section) else {
        return body.to_string();
    };
    let want = norm(title);
    let mut keep: Vec<&str> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if start < i && i < end {
            let t = l.trim_start();
            if (t.starts_with('-') || t.starts_with('*'))
                && link_re()
                    .captures_iter(l)
                    .any(|m| norm(&link_target(&m[1]).unwrap_or_default()) == want)
            {
                continue;
            }
        }
        keep.push(l);
    }
    keep.join("\n")
}

/// `replace_links`: reescribe los `[[enlaces]]` a `old` para que apunten a `new`.
fn replace_links(text: &str, old: &str, new: &str) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    let raw_re = re(&R, r"!?\[\[[^\[\]]+\]\]");
    let ko = norm(old);
    raw_re
        .replace_all(text, |m: &regex::Captures| {
            let raw = &m[0];
            let inner = &raw[raw.find("[[").unwrap_or(0) + 2..raw.len() - 2];
            let cut = inner.find(['|', '#', '^']).unwrap_or(inner.len());
            let (target, rest) = inner.split_at(cut);
            let mut base = target.rsplit('/').next().unwrap_or("").trim().to_string();
            if base.to_lowercase().ends_with(".md") {
                let keep = base.chars().count() - 3;
                base = base.chars().take(keep).collect();
            }
            if norm(&base) != ko {
                return raw.to_string();
            }
            format!(
                "{}[[{new}{rest}]]",
                if raw.starts_with('!') { "!" } else { "" }
            )
        })
        .into_owned()
}

/// `_rename_section`.
fn rename_section(body: &str, old: &str, new: &str) -> String {
    let r = Regex::new(&format!(r"(?m)^##\s+{}\s*$", regex::escape(old))).expect("valid regex");
    r.replace_all(body, regex::NoExpand(&format!("## {new}")))
        .into_owned()
}

fn template_body(ctx: &Ctx, layer: i64, title: &str) -> String {
    let path = ctx.root.join("_templates").join(template_name(layer));
    let body = match std::fs::read_to_string(&path) {
        Ok(t) => {
            let t = t.replace("\r\n", "\n").replace('\r', "\n");
            split_fm(&t).1
        }
        Err(_) => {
            let section = match layer {
                1 => "Branches",
                2 => "Details",
                _ => "Content",
            };
            format!("\n# {{{{title}}}}\n\n## {section}\n\n## Connections\n")
        }
    };
    let body = body.replace("{{title}}", title);
    if body.starts_with('\n') {
        body
    } else {
        format!("\n{body}")
    }
}

fn allowed_addresses(ctx: &Ctx) -> BTreeSet<String> {
    ctx.cfg
        .get("allowed_addresses")
        .and_then(Value::as_object)
        .map(|m| m.keys().map(|k| k.to_lowercase()).collect())
        .unwrap_or_default()
}

// --------------------------------------------------------------------------- new

/// Argumentos de `new`.
#[derive(Debug, Clone, Default)]
pub struct NewArgs {
    pub layer: i64,
    pub typ: Option<String>,
    pub up: Option<String>,
    pub title: String,
    pub summary: String,
    pub aliases: Option<Vec<String>>,
    pub source: Option<String>,
    pub system: Option<Vec<String>>,
    pub verify_intent: Option<String>,
    pub verify_keywords: Option<Vec<String>>,
    pub verify: Option<Vec<String>>,
}

fn nonempty(v: &Option<String>) -> Option<&str> {
    v.as_deref().filter(|x| !x.is_empty())
}

fn list(v: &[String]) -> Fm {
    Fm::List(v.iter().map(|x| s(x)).collect())
}

/// `cmd_new`.
pub fn new(root: &Path, a: &NewArgs) -> R<String> {
    let ctx = Ctx::load(root)?;
    let layer = a.layer;
    let count = layer_count(&ctx.cfg);
    if !(1..=count).contains(&layer) {
        return fail(format!(
            "this vault has {count} layers, not {layer}: add one with `brain.py layers --to {layer}`"
        ));
    }
    let typ = nonempty(&a.typ).unwrap_or_else(|| default_type(layer));
    if !types_by_layer(layer).contains(&typ) {
        return fail(format!(
            "type \"{typ}\" not valid for L{layer}: {}",
            types_by_layer(layer).join(", ")
        ));
    }
    validate_title(&ctx.titles, &a.title, None).map_err(BrainError::new)?;
    validate_summary(&a.summary).map_err(BrainError::new)?;
    let is_domain = role(Some(layer)) == Some(Role::Domain);
    let up = nonempty(&a.up).or(if is_domain { Some("MAP") } else { None });
    let Some(up) = up else {
        return fail("--up is required for L2 and L3");
    };
    let parent_note = if norm(up) == "map" {
        None
    } else {
        Some(ctx.node(up)?)
    };
    validate_parent(layer, parent_note).map_err(BrainError::new)?;
    let rel = expected_path(layer, &a.title, parent_note).map_err(BrainError::new)?;
    if root.join(&rel).exists() {
        return fail(format!("{rel} already exists"));
    }
    let id = new_id();
    let summary = a.summary.trim();
    let mut fm = cortex_core::note::FmMap::new();
    fm.insert("id".into(), s(&id));
    fm.insert("layer".into(), Fm::Int(layer));
    fm.insert("type".into(), s(typ));
    fm.insert("summary".into(), s(summary));
    fm.insert(
        "up".into(),
        s(&format!(
            "[[{}]]",
            parent_note.map_or("MAP", |p| p.title.as_str())
        )),
    );
    fm.insert("aliases".into(), list(a.aliases.as_deref().unwrap_or(&[])));
    fm.insert("status".into(), s("seed"));
    fm.insert("source".into(), nonempty(&a.source).map_or(Fm::Null, s));
    fm.insert("external".into(), Fm::List(vec![]));
    fm.insert("created".into(), s(&today()));
    fm.insert("updated".into(), s(&today()));
    fm.insert("reviewed".into(), Fm::Null);
    let intent = nonempty(&a.verify_intent);
    let checks = a.verify.clone().unwrap_or_default();
    if intent.is_some() || !checks.is_empty() {
        if is_domain {
            return fail("a verify contract belongs on an L2 or L3 note");
        }
        let keywords = a.verify_keywords.clone().unwrap_or_default();
        let contract = contract_errors(intent, &keywords, &checks);
        if !contract.is_empty() {
            return fail(contract.join("; "));
        }
        fm.insert("verify_intent".into(), intent.map_or(Fm::Null, s));
        fm.insert("verify_keywords".into(), list(&keywords));
        fm.insert("verify".into(), list(&checks));
    }
    if let Some(sys) = a.system.as_ref().filter(|x| !x.is_empty()) {
        fm.insert(
            "system".into(),
            Fm::List(sys.iter().map(|x| s(&x.trim().to_lowercase())).collect()),
        );
    }
    let mut n = VaultNote {
        rel: rel.clone(),
        title: a.title.clone(),
        fm,
        text: template_body(&ctx, layer, &a.title),
        body: Default::default(),
        tokens: 0,
    };
    {
        let _lock = lock(root)?;
        if root.join(&rel).exists() {
            return fail(format!("{rel} already exists"));
        }
        save(root, &mut n, false)?;
        if let Some(p) = parent_note {
            let mut p = refresh(root, p)?;
            p.text = add_to_section(
                &p.text,
                child_section(p.layer()),
                &format!("- [[{}]] — {summary}", a.title),
            );
            save(root, &mut p, true)?;
        }
    }
    let mut extra = Map::new();
    extra.insert("st".into(), Value::String("seed".into()));
    state::record(root, "planted", &[id], None, None, &extra).map_err(BrainError::new)?;
    Ok(format!("created {rel} (L{layer} {typ}, seed)"))
}

// --------------------------------------------------------------------------- link y unlink

/// Argumentos de `link`.
#[derive(Debug, Clone, Default)]
pub struct LinkArgs {
    pub source: String,
    pub target: String,
    pub typ: String,
    pub reason: String,
}

/// `cmd_link`.
pub fn link(root: &Path, a: &LinkArgs) -> R<String> {
    let ctx = Ctx::load(root)?;
    if !SYNAPSES.contains(&a.typ.as_str()) {
        return fail(format!("invalid synapse type: {}", SYNAPSES.join(", ")));
    }
    if a.reason.trim().is_empty() {
        return fail("--reason is required");
    }
    let (n, m) = (ctx.node(&a.source)?, ctx.node(&a.target)?);
    if n.key() == m.key() {
        return fail("a node cannot be connected to itself");
    }
    if n.body.synapses.iter().any(|x| norm(&x.target) == m.key()) {
        return fail(format!(
            "\"{}\" already has a synapse to \"{}\"",
            n.title, m.title
        ));
    }
    let _lock = lock(root)?;
    let mut n = refresh(root, n)?;
    n.text = add_to_section(
        &n.text,
        "Connections",
        &format!("- {}:: [[{}]] — {}", a.typ, m.title, a.reason.trim()),
    );
    save(root, &mut n, true)?;
    Ok(format!("synapse {}: {} → {}", a.typ, n.title, m.title))
}

/// `cmd_unlink`.
pub fn unlink(root: &Path, source: &str, target: &str) -> R<String> {
    let ctx = Ctx::load(root)?;
    let (n, _) = node_archive(&ctx, source)?;
    if remove_from_section(&n.text, "Connections", target) == n.text {
        return fail(format!("\"{}\" has no synapse to \"{target}\"", n.title));
    }
    let _lock = lock(root)?;
    let mut n = refresh(root, &n)?;
    n.text = remove_from_section(&n.text, "Connections", target);
    save(root, &mut n, true)?;
    Ok(format!("synapse removed: {} → {target}", n.title))
}

// --------------------------------------------------------------------------- move

/// `_move_paths`: mueve el archivo de la nota (y su carpeta de hijos) a `target`.
fn move_paths(root: &Path, n: &VaultNote, target: &str) -> R<()> {
    let (src, dest) = (n.rel.as_str(), target);
    let src_dir = dirname(src);
    if role(n.layer()) == Some(Role::Domain) && !src_dir.is_empty() && basename(src_dir) == n.title
    {
        let dest_dir = dirname(dest);
        if root.join(dest_dir).exists() && dest_dir != src_dir {
            return fail(format!("folder {dest_dir} already exists"));
        }
        mkdir_parent(root, dest_dir)?;
        let current = format!("{dest_dir}/{}", basename(src));
        let mut steps = vec![(src_dir, dest_dir)];
        if current != dest {
            steps.push((&current, dest));
        }
        return replace_all(root, &steps);
    }
    if root.join(dest).exists() && dest != src {
        return fail(format!("{target} already exists"));
    }
    mkdir_parent(root, dest)?;
    let details = format!("{src_dir}/{}", n.title);
    let stem = basename(dest).strip_suffix(".md").unwrap_or(dest);
    let new_details = format!("{}/{stem}", dirname(dest));
    let mut steps = vec![(src, dest)];
    if matches!(role(n.layer()), Some(Role::Concept | Role::Leaf)) && root.join(&details).is_dir() {
        steps.push((&details, &new_details));
    }
    replace_all(root, &steps)?;
    remove_empty_folder(root, src_dir);
    Ok(())
}

/// `cmd_move`.
pub fn move_node(root: &Path, title: &str, up: &str) -> R<String> {
    let ctx = Ctx::load(root)?;
    let n = ctx.node(title)?;
    let new = if norm(up) == "map" {
        None
    } else {
        Some(ctx.node(up)?)
    };
    let Some(layer) = n.layer() else {
        return fail(format!("\"{}\" has no layer", n.title));
    };
    validate_parent(layer, new).map_err(BrainError::new)?;
    if let Some(nw) = new {
        if nw.key() == n.key() || chain(&ctx, nw).iter().any(|c| c.key() == n.key()) {
            return fail("a node cannot be moved under itself");
        }
    }
    let target = expected_path(layer, &n.title, new).map_err(BrainError::new)?;
    let old = parent(&ctx, n);
    let mut n = n.clone();
    let _lock = lock(root)?;
    if let Some(o) = old {
        if new.is_none_or(|nw| o.key() != nw.key()) {
            let mut o = o.clone();
            o.text = remove_from_section(&o.text, child_section(o.layer()), &n.title);
            save(root, &mut o, true)?;
        }
    }
    if target != n.rel {
        move_paths(root, &n, &target)?;
    }
    n.rel = target.clone();
    n.fm.insert(
        "up".into(),
        s(&format!("[[{}]]", new.map_or("MAP", |p| p.title.as_str()))),
    );
    save(root, &mut n, true)?;
    if let Some(nw) = new {
        if old.is_none_or(|o| o.key() != nw.key()) {
            let fresh = Ctx::load(root)?;
            let mut nv = fresh.node(&nw.title)?.clone();
            nv.text = add_to_section(
                &nv.text,
                child_section(nv.layer()),
                &format!("- [[{}]] — {}", n.title, summary_of(&n)),
            );
            save(root, &mut nv, true)?;
        }
    }
    Ok(format!("moved to {target}"))
}

// --------------------------------------------------------------------------- promote y demote

/// `cmd_promote`.
pub fn promote(root: &Path, title: &str) -> R<String> {
    let ctx = Ctx::load(root)?;
    let n = ctx.node(title)?;
    let par = parent(&ctx, n);
    match role(n.layer()) {
        Some(Role::Leaf) => {
            if n.layer().is_some_and(|l| l > 3) || !children(&ctx, &n.key()).is_empty() {
                return fail(
                    "a refinement, or a detail that has refinements, is promoted by the curator: move its refinements first",
                );
            }
            let grand = par.and_then(|p| parent(&ctx, p));
            let Some(grand) = grand.filter(|g| role(g.layer()) == Some(Role::Domain)) else {
                return fail("the parent concept does not hang from an L1");
            };
            let par = par.expect("grandparent implies parent");
            let target = expected_path(2, &n.title, Some(grand)).map_err(BrainError::new)?;
            let mut n = n.clone();
            let (mut par, mut grand) = (par.clone(), grand.clone());
            let _lock = lock(root)?;
            par.text = remove_from_section(&par.text, "Details", &n.title);
            save(root, &mut par, true)?;
            mkdir_parent(root, &target)?;
            replace(root, &n.rel, &target)?;
            remove_empty_folder(root, dirname(&n.rel));
            n.rel = target.clone();
            update_layer(&mut n, 2, "concept");
            n.fm.insert("up".into(), s(&format!("[[{}]]", grand.title)));
            save(root, &mut n, true)?;
            grand.text = add_to_section(
                &grand.text,
                "Branches",
                &format!("- [[{}]] — {}", n.title, summary_of(&n)),
            );
            save(root, &mut grand, true)?;
            Ok(format!(
                "\"{}\" promoted to L2 under \"{}\" → {target}",
                n.title, grand.title
            ))
        }
        Some(Role::Concept) => {
            let Some(par) = par.filter(|p| role(p.layer()) == Some(Role::Domain)) else {
                return fail("the concept does not hang from an L1");
            };
            let target = expected_path(1, &n.title, Some(par)).map_err(BrainError::new)?;
            let kids: Vec<VaultNote> = children(&ctx, &n.key()).into_iter().cloned().collect();
            let mut n = n.clone();
            let _lock = lock(root)?;
            mkdir_parent(root, &target)?;
            replace(root, &n.rel, &target)?;
            n.rel = target;
            update_layer(&mut n, 1, "domain");
            n.text = rename_section(&n.text, "Details", "Branches");
            save(root, &mut n, true)?;
            for h in &kids {
                let mut h = h.clone();
                update_layer(&mut h, 2, "concept");
                save(root, &mut h, true)?;
            }
            Ok(format!(
                "\"{}\" promoted to L1 (subdomain of \"{}\") · {} details become concepts",
                n.title,
                par.title,
                kids.len()
            ))
        }
        _ => fail("only L2 and L3 nodes can be promoted"),
    }
}

/// `cmd_demote`.
pub fn demote(root: &Path, title: &str, up: &str, typ: Option<&str>) -> R<String> {
    let ctx = Ctx::load(root)?;
    let n = ctx.node(title)?;
    if role(n.layer()) != Some(Role::Concept) {
        return fail("only an L2 can be demoted to L3");
    }
    if !children(&ctx, &n.key()).is_empty() {
        return fail("it has details: move them to another concept before demoting");
    }
    let new = ctx.node(up)?;
    if role(new.layer()) != Some(Role::Concept) || new.key() == n.key() {
        return fail("the new parent must be another L2");
    }
    let typ = typ
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| default_type(3));
    if !types_by_layer(3).contains(&typ) {
        return fail(format!("invalid L3 type: {}", types_by_layer(3).join(", ")));
    }
    let target = expected_path(3, &n.title, Some(new)).map_err(BrainError::new)?;
    let old = parent(&ctx, n);
    let mut n = n.clone();
    let mut new = new.clone();
    let _lock = lock(root)?;
    if let Some(o) = old {
        let mut o = o.clone();
        o.text = remove_from_section(&o.text, child_section(o.layer()), &n.title);
        save(root, &mut o, true)?;
    }
    mkdir_parent(root, &target)?;
    replace(root, &n.rel, &target)?;
    remove_empty_folder(root, &format!("{}/{}", dirname(&n.rel), n.title));
    n.rel = target.clone();
    update_layer(&mut n, 3, typ);
    n.fm.insert("up".into(), s(&format!("[[{}]]", new.title)));
    save(root, &mut n, true)?;
    new.text = add_to_section(
        &new.text,
        "Details",
        &format!("- [[{}]] — {}", n.title, summary_of(&n)),
    );
    save(root, &mut new, true)?;
    Ok(format!(
        "\"{}\" demoted to L3 ({typ}) under \"{}\" → {target}",
        n.title, new.title
    ))
}

// --------------------------------------------------------------------------- rename

/// `obsidian_uri`: `urllib.parse.quote(x, safe="")`.
fn quote(x: &str) -> String {
    let mut out = String::new();
    for b in x.bytes() {
        if b.is_ascii_alphanumeric() || b"_.-~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn obsidian_uri(vault: &str, note: &str) -> String {
    format!(
        "obsidian://open?vault={}&file={}",
        quote(vault),
        quote(note)
    )
}

/// `urllib.parse.unquote`.
fn unquote(x: &str) -> String {
    let b = x.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn read_text(path: &Path) -> Option<String> {
    let t = std::fs::read(path).ok()?;
    Some(
        String::from_utf8(t)
            .ok()?
            .replace("\r\n", "\n")
            .replace('\r', "\n"),
    )
}

/// `cmd_rename`.
pub fn rename(root: &Path, old: &str, new: &str) -> R<String> {
    let ctx = Ctx::load(root)?;
    let (n, cold) = node_archive(&ctx, old)?;
    validate_title(&ctx.titles, new, Some(&n.key())).map_err(BrainError::new)?;
    let old_t = n.title.clone();
    let changed;
    {
        let _lock = lock(root)?;
        let src = n.rel.as_str();
        let src_dir = dirname(src);
        let renamed = format!("{src_dir}/{new}.md");
        if role(n.layer()) == Some(Role::Domain) && basename(src_dir) == old_t && !cold {
            let folder = format!("{}/{new}", dirname(src_dir));
            let folder = folder.trim_start_matches('/').to_string();
            let inside = format!("{folder}/{}", basename(src));
            let wanted = format!("{folder}/{new}.md");
            replace_all(root, &[(src_dir, &folder), (&inside, &wanted)])?;
        } else {
            let (details, new_details) = (format!("{src_dir}/{old_t}"), format!("{src_dir}/{new}"));
            let mut steps = vec![(src, renamed.as_str())];
            if matches!(role(n.layer()), Some(Role::Concept | Role::Leaf))
                && root.join(&details).is_dir()
            {
                steps.push((&details, &new_details));
            }
            replace_all(root, &steps)?;
        }
        let mut count = 0;
        for rel in vault::scan(root).map_err(|e| io_err("scan", &e))? {
            let path = root.join(&rel);
            if !path.exists() || rel.split('/').any(|p| p == "generated") {
                continue;
            }
            let Some(text) = read_text(&path) else {
                continue;
            };
            let upd = replace_links(&text, &old_t, new);
            if upd != text {
                state::write_atomic(&path, &upd).map_err(|e| io_err(&rel, &e))?;
                count += 1;
            }
        }
        changed = count;
    }
    let vault_name = ctx
        .cfg
        .get("vault")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            root.canonicalize()
                .ok()
                .and_then(|p| p.file_name().map(|f| f.to_string_lossy().into_owned()))
                .unwrap_or_default()
        });
    static URI: OnceLock<Regex> = OnceLock::new();
    let uri_re = re(
        &URI,
        r#"obsidian://open\?vault=([^&\s"']+)&file=([^\s"'&\]]+)"#,
    );
    let mut external = 0;
    if let Some(sibs) = ctx.cfg.get("siblings").and_then(Value::as_object) {
        for rel in sibs.values().filter_map(Value::as_str) {
            let sroot = root.join(rel);
            if !sroot.is_dir() {
                continue;
            }
            let Ok(files) = vault::scan(&sroot) else {
                continue;
            };
            for f in files.iter().filter(|f| !f.starts_with("_brain/")) {
                let path = sroot.join(f);
                let Some(text) = read_text(&path) else {
                    continue;
                };
                let upd = uri_re.replace_all(&text, |m: &regex::Captures| {
                    if unquote(&m[1]) == vault_name && norm(&unquote(&m[2])) == norm(&old_t) {
                        obsidian_uri(&vault_name, new)
                    } else {
                        m[0].to_string()
                    }
                });
                if upd != text {
                    state::write_atomic(&path, &upd).map_err(|e| io_err(f, &e))?;
                    external += 1;
                }
            }
        }
    }
    Ok(format!(
        "renamed \"{old_t}\" → \"{new}\" · {changed} files with updated links · {external} in sibling vaults"
    ))
}

// --------------------------------------------------------------------------- status

/// `cmd_status`.
pub fn status(root: &Path, title: &str, status: &str) -> R<String> {
    let ctx = Ctx::load(root)?;
    let n = ctx.node(title)?;
    let n = {
        let _lock = lock(root)?;
        let mut n = refresh(root, n)?;
        n.fm.insert("status".into(), s(status));
        n.fm.insert("status_changed".into(), s(&today()));
        if status == "consolidated" {
            n.fm.insert("reviewed".into(), s(&today()));
        }
        save(root, &mut n, true)?;
        n
    };
    if status == "consolidated" {
        state::record(
            root,
            "validated",
            &[weight_key(&n)],
            None,
            None,
            &Map::new(),
        )
        .map_err(BrainError::new)?;
    }
    Ok(format!("\"{}\" → {status}", n.title))
}

// --------------------------------------------------------------------------- edit

/// Argumentos de `edit`.
#[derive(Debug, Clone, Default)]
pub struct EditArgs {
    pub title: String,
    pub section: Option<String>,
    pub text: Option<String>,
    pub append: Option<String>,
    pub summary: Option<String>,
}

fn words(text: &str) -> usize {
    static W: OnceLock<Regex> = OnceLock::new();
    re(&W, r"\w+").find_iter(text).count()
}

/// `re.sub(r"(?ms)^##\s+Connections\s*$.*?(?=^## |\Z)", "", body)`, con la mirada adelante escrita a mano.
fn without_connections(body: &str) -> String {
    static H: OnceLock<Regex> = OnceLock::new();
    let head = re(&H, r"(?m)^##\s+Connections\s*$");
    let (mut out, mut pos) = (String::new(), 0);
    while let Some(m) = head.find_at(body, pos) {
        out.push_str(&body[pos..m.start()]);
        let mut p = m.end();
        while p < body.len()
            && !((p == 0 || body.as_bytes()[p - 1] == b'\n') && body[p..].starts_with("## "))
        {
            p += body[p..].chars().next().map_or(1, char::len_utf8);
        }
        pos = p;
    }
    out.push_str(&body[pos..]);
    out
}

/// `cmd_edit`.
pub fn edit(root: &Path, a: &EditArgs) -> R<String> {
    let ctx = Ctx::load(root)?;
    let n = ctx.node(&a.title)?;
    if a.text.is_some() && a.append.is_some() {
        return fail("give --text (replace the section) or --append (add to it), not both");
    }
    let text = a.text.as_ref().or(a.append.as_ref());
    if text.is_none() && a.summary.is_none() {
        return fail("nothing to edit: give --section with --text or --append, and/or --summary");
    }
    let section_arg = nonempty(&a.section);
    if text.is_some() && section_arg.is_none() {
        return fail(
            "--text and --append need --section: the heading whose text changes, such as Content",
        );
    }
    if section_arg.is_some() && text.is_none() {
        return fail("--section needs --text or --append");
    }
    let mut changed: Vec<String> = Vec::new();
    if let Some(sm) = &a.summary {
        validate_summary(sm).map_err(BrainError::new)?;
        if let Some(why) = looks_spanish(sm, &[]) {
            return fail(format!(
                "summary looks Spanish ({why}): the vault is written in English"
            ));
        }
    }
    let mut section = String::new();
    let mut text = text.cloned();
    if let Some(t) = &text {
        let raw = section_arg.unwrap_or("");
        section = raw.trim().trim_start_matches('#').trim().to_string();
        static H: OnceLock<Regex> = OnceLock::new();
        if !re(&H, r"\A[A-Za-z][\w ,'()-]{0,40}\z").is_match(&section) {
            return fail(format!("\"{raw}\" is not a section heading"));
        }
        let own_child = match n.layer() {
            Some(l) if l != 0 => child_section(Some(l)).to_lowercase(),
            _ => String::new(),
        };
        let lower = section.to_lowercase();
        if lower == "connections" || (!own_child.is_empty() && lower == own_child) {
            return fail(format!(
                "\"{section}\" is kept by the engine: change synapses with link and unlink, and children with new, move, promote or demote"
            ));
        }
        let t = t.trim().to_string();
        if t.is_empty() && a.append.is_some() {
            return fail("--append needs some text");
        }
        if t.contains("[[") {
            return fail(
                "no links in the text: add synapses with link, so they carry a type and a reason",
            );
        }
        static HEAD: OnceLock<Regex> = OnceLock::new();
        if re(&HEAD, r"(?m)^#{1,6}\s").is_match(&t) {
            return fail("the text must not hold headings: edit one section per call");
        }
        if let Some(why) = looks_spanish(&t, &[]) {
            return fail(format!(
                "the text looks Spanish ({why}): the vault is written in English"
            ));
        }
        text = Some(t);
    }
    let joined: Vec<&str> = [a.summary.as_deref(), text.as_deref()]
        .into_iter()
        .flatten()
        .filter(|x| !x.is_empty())
        .collect();
    if let Some(found) = sensitive(&joined.join("\n"), &allowed_addresses(&ctx)) {
        return fail(format!(
            "possible {found}: never store credentials or personal data"
        ));
    }
    let mut body = n.text.clone();
    if let Some(t) = &text {
        let mut lines: Vec<String> = body
            .trim_end_matches('\n')
            .split('\n')
            .map(str::to_string)
            .collect();
        match section_bounds(&lines, &section) {
            None => {
                if a.text.is_some() && t.is_empty() {
                    return fail(format!("\"{}\" has no {section} section to empty", n.title));
                }
                body = add_to_section(&body, &section, t);
            }
            Some((start, end)) => {
                let old: Vec<String> = lines[start + 1..end]
                    .iter()
                    .filter(|l| !l.trim().is_empty())
                    .cloned()
                    .collect();
                let fresh: Vec<String> = t.split('\n').map(str::to_string).collect();
                let mut new = if a.text.is_some() {
                    fresh
                } else {
                    old.into_iter().chain(fresh).collect()
                };
                if end < lines.len() {
                    new.push(String::new());
                }
                lines.splice(start + 1..end, new);
                body = format!("{}\n", lines.join("\n"));
            }
        }
        let n_words = words(&without_connections(&body));
        if let Some(cap) = max_words(n.layer()).filter(|c| *c > 0) {
            if n_words > cap {
                return fail(format!(
                    "the node would have {n_words} words (max {cap} for L{}): split it instead",
                    n.layer().unwrap_or(0)
                ));
            }
        }
        changed.push(format!(
            "{section} {}",
            if a.text.is_some() {
                "replaced"
            } else {
                "extended"
            }
        ));
    }
    let mut n = n.clone();
    if let Some(sm) = &a.summary {
        if sm.trim() != n.summary() {
            n.fm.insert("summary".into(), s(sm.trim()));
            changed.push("summary".into());
        }
    }
    if body == n.text && !changed.iter().any(|c| c == "summary") {
        return Ok(format!(
            "\"{}\" already says that: nothing changed",
            n.title
        ));
    }
    n.text = body;
    let par = if changed.iter().any(|c| c == "summary") {
        parent(&ctx, &n).cloned()
    } else {
        None
    };
    let _lock = lock(root)?;
    save(root, &mut n, true)?;
    if let Some(mut p) = par {
        let mut plines: Vec<String> = p.text.split('\n').map(str::to_string).collect();
        let mark = format!("- [[{}]]", n.title);
        for l in plines.iter_mut() {
            if l.starts_with(&format!("{mark} ")) || *l == mark {
                *l = format!("{mark} — {}", n.summary());
            }
        }
        let joined = plines.join("\n");
        if joined != p.text {
            p.text = joined;
            save(root, &mut p, false)?;
        }
    }
    Ok(format!(
        "edited \"{}\" (L{}): {}",
        n.title,
        n.layer().unwrap_or(0),
        changed.join(", ")
    ))
}
