//! Skill builder: a skill kept as notes in a vault, written as the folder an agent installs.
//! Pure-Rust port of `scripts/skills.py` (`list`, `check`, `build`, `export`).
use crate::maint::{be, MVault, R};
use crate::packs::{self, fm_list, fm_str, ARTIFACT_KEYS, SKILL_FILES};
use crate::write::sensitive;
use cortex_core::norm;
use cortex_core::note::FmMap;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::OnceLock;

pub const TARGETS: [&str; 5] = ["claude-code", "codex", "hermes", "antigravity", "agents-md"];
const BUILT: &str = "BUILD.json";
const MAX_NAME: usize = 64;
const MAX_DESCRIPTION: usize = 1024;

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("valid regex"))
}

fn note_entries(fm: &FmMap, keys: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for k in keys {
        for e in fm_list(fm, k) {
            if let Some(p) = e.split_whitespace().next() {
                out.push(p.to_string());
            }
        }
    }
    out
}

fn sections(body: &str, layer: i64) -> Vec<String> {
    static CMNT: OnceLock<Regex> = OnceLock::new();
    static HDR: OnceLock<Regex> = OnceLock::new();
    let child_sec = packs::child_section_for(layer)
        .map(norm)
        .unwrap_or_default();
    let mut drop: BTreeSet<String> = ["connections", "evidence"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if !child_sec.is_empty() {
        drop.insert(child_sec);
    }
    let clean = re(&CMNT, r"(?s)%%.*?%%").replace_all(body, "");
    let header_re = re(&HDR, r"^##\s+(.+?)\s*$");
    let (mut out, mut cur, mut keep) = (Vec::new(), Vec::new(), true);
    let normalized = clean.replace("\r\n", "\n");
    for line in normalized.split('\n') {
        if let Some(c) = header_re.captures(line) {
            let chunk = cur.join("\n").trim().to_string();
            if !chunk.is_empty() {
                out.push(chunk);
            }
            cur.clear();
            keep = !drop.contains(&norm(&c[1]));
        } else if keep {
            cur.push(line);
        }
    }
    let chunk = cur.join("\n").trim().to_string();
    if !chunk.is_empty() {
        out.push(chunk);
    }
    out
}

#[derive(Debug, Clone)]
struct SNote {
    title: String,
    key: String,
    layer: i64,
    up: Option<String>,
    summary: String,
    status: String,
    skill_load: Option<String>,
    fm: FmMap,
    body: String,
}

impl SNote {
    fn from_vault(root: &Path, m: &crate::maint::MNote) -> Self {
        let raw = std::fs::read_to_string(root.join(&m.n.rel)).unwrap_or_default();
        let (_, body) = cortex_core::note::split_fm(&raw.replace("\r\n", "\n"));
        Self {
            title: m.n.title.clone(),
            key: m.key(),
            layer: m.layer().unwrap_or(1),
            up: fm_str(&m.n.fm, "up").map(|s| {
                s.trim()
                    .strip_prefix("[[")
                    .and_then(|x| x.strip_suffix("]]"))
                    .unwrap_or(s.trim())
                    .to_string()
            }),
            summary: m.summary(),
            status: m.status(),
            skill_load: fm_str(&m.n.fm, "skill_load").map(String::from),
            fm: m.n.fm.clone(),
            body,
        }
    }
}

struct Skill {
    name: String,
    top: SNote,
    parts: Vec<SNote>,
    notes: Vec<SNote>,
    skipped: Vec<SNote>,
    by_norm: BTreeMap<String, SNote>,
}

impl Skill {
    fn build_from(all: &[SNote], top: SNote) -> Self {
        let name = fm_str(&top.fm, "skill").unwrap_or_default().to_string();
        let by_norm: BTreeMap<String, SNote> =
            all.iter().map(|n| (norm(&n.title), n.clone())).collect();
        let mut skipped = Vec::new();
        let parts = children_of(all, &top, &mut skipped);
        let mut notes = vec![top.clone()];
        for p in &parts {
            collect_branch(all, p, &mut notes, &mut skipped);
        }
        Self {
            name,
            top,
            parts,
            notes,
            skipped,
            by_norm,
        }
    }

    fn core_parts(&self) -> Vec<&SNote> {
        self.parts
            .iter()
            .filter(|p| p.skill_load.as_deref() == Some("core"))
            .collect()
    }

    fn other_parts(&self) -> Vec<&SNote> {
        self.parts
            .iter()
            .filter(|p| p.skill_load.as_deref() != Some("core"))
            .collect()
    }

    fn short(&self, n: &SNote) -> String {
        let prefix = format!("{} ", self.top.title);
        if n.title.starts_with(&prefix) && n.title.len() > prefix.len() {
            n.title[prefix.len()..].to_string()
        } else {
            n.title.clone()
        }
    }

    fn slug(&self, n: &SNote) -> String {
        static R: OnceLock<Regex> = OnceLock::new();
        re(&R, r"[^a-z0-9]+")
            .replace_all(&norm(&self.short(n)), "-")
            .trim_matches('-')
            .to_string()
    }

    fn errors(&self, root: &Path) -> Vec<String> {
        static NAME_RE: OnceLock<Regex> = OnceLock::new();
        let mut out = Vec::new();
        if !re(&NAME_RE, r"^[a-z0-9]+(?:-[a-z0-9]+)*$").is_match(&self.name)
            || self.name.len() > MAX_NAME
        {
            out.push(format!(
                "{}: the name of a skill is at most {MAX_NAME} lowercase letters, digits and single hyphens",
                self.top.title
            ));
        }
        let desc = fm_str(&self.top.fm, "skill_description").unwrap_or("");
        if desc.len() > MAX_DESCRIPTION {
            out.push(format!(
                "{}: skill_description is over {MAX_DESCRIPTION} characters",
                self.top.title
            ));
        }
        let slugs: Vec<String> = self.parts.iter().map(|p| self.slug(p)).collect();
        for (p, s) in self.parts.iter().zip(&slugs) {
            if s.is_empty() || slugs.iter().filter(|x| *x == s).count() > 1 {
                out.push(format!(
                    "{}: its file name is empty or the same as another part's",
                    p.title
                ));
            }
        }
        let base = format!("{SKILL_FILES}/{}/", self.name);
        for n in &self.notes {
            for k in ARTIFACT_KEYS {
                for e in fm_list(&n.fm, k) {
                    let mut parts = e.split_whitespace();
                    let rel = parts.next().unwrap_or("");
                    let want = parts.next().unwrap_or("");
                    if !rel.starts_with(&base) {
                        out.push(format!("{}: {rel} is another skill's file", n.title));
                    } else if !root.join(rel).is_file() {
                        out.push(format!("{}: missing file {rel}", n.title));
                    } else if !want.is_empty()
                        && packs::artifact_digest(&root.join(rel)).ok().as_deref() != Some(want)
                    {
                        out.push(format!("{}: {rel} does not match its sealed hash", n.title));
                    }
                }
            }
        }
        out
    }

    fn files(&self, root: &Path) -> R<BTreeMap<String, Vec<u8>>> {
        let base = format!("{SKILL_FILES}/{}/", self.name);
        let mut out = BTreeMap::new();
        for n in &self.notes {
            for rel in note_entries(&n.fm, &ARTIFACT_KEYS) {
                if let Some(sub) = rel.strip_prefix(&base) {
                    let bytes =
                        std::fs::read(root.join(&rel)).map_err(|e| be(format!("{rel}: {e}")))?;
                    let mut clean = Vec::with_capacity(bytes.len());
                    let mut i = 0;
                    while i < bytes.len() {
                        if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                            clean.push(b'\n');
                            i += 2;
                        } else {
                            clean.push(bytes[i]);
                            i += 1;
                        }
                    }
                    out.insert(sub.to_string(), clean);
                }
            }
        }
        Ok(out)
    }

    fn plain(&self, text: &str, where_map: &BTreeMap<String, String>) -> String {
        static LINK: OnceLock<Regex> = OnceLock::new();
        re(&LINK, r"\[\[([^\]|#]+)(?:[|#][^\]]*)?\]\]")
            .replace_all(text, |caps: &regex::Captures| {
                let raw = caps[1].trim();
                let k = norm(raw);
                let label = self
                    .by_norm
                    .get(&k)
                    .map_or_else(|| raw.to_string(), |n| self.short(n));
                if let Some(file) = where_map.get(&k) {
                    format!("{label} (`{file}`)")
                } else {
                    label
                }
            })
            .into_owned()
    }

    fn part_text(
        &self,
        all: &[SNote],
        p: &SNote,
        level: usize,
        where_map: &BTreeMap<String, String>,
    ) -> String {
        let mut here = where_map.clone();
        here.remove(&norm(&p.title));
        let mut blocks = vec![format!("{} {}", "#".repeat(level), self.short(p))];
        blocks.extend(sections(&p.body, p.layer));
        let mut ignored = Vec::new();
        for c in children_of(all, p, &mut ignored) {
            blocks.push(self.part_text(all, &c, (level + 1).min(6), where_map));
        }
        self.plain(&blocks.join("\n\n"), &here)
    }
}

fn children_of(all: &[SNote], parent: &SNote, skipped: &mut Vec<SNote>) -> Vec<SNote> {
    static LINK: OnceLock<Regex> = OnceLock::new();
    let link_re = re(&LINK, r"\[\[([^\]|#]+)");
    let (_, kid_lines, _) = packs::split_sections(&parent.body);
    let listed: Vec<String> = kid_lines
        .iter()
        .filter_map(|l| link_re.captures(l).map(|c| norm(&c[1])))
        .collect();
    let pk = norm(&parent.title);
    let mut kids: Vec<SNote> = all
        .iter()
        .filter(|m| m.up.as_deref().is_some_and(|u| norm(u) == pk))
        .cloned()
        .collect();
    kids.sort_by(|a, b| {
        let ia = listed
            .iter()
            .position(|x| *x == norm(&a.title))
            .unwrap_or(listed.len());
        let ib = listed
            .iter()
            .position(|x| *x == norm(&b.title))
            .unwrap_or(listed.len());
        ia.cmp(&ib).then_with(|| a.title.cmp(&b.title))
    });
    let mut out = Vec::new();
    for m in kids {
        if m.status == "provisional" || m.status == "obsolete" {
            if !skipped.iter().any(|s| s.key == m.key) {
                skipped.push(m);
            }
        } else {
            out.push(m);
        }
    }
    out
}

fn collect_branch(all: &[SNote], n: &SNote, out: &mut Vec<SNote>, skipped: &mut Vec<SNote>) {
    out.push(n.clone());
    for c in children_of(all, n, skipped) {
        collect_branch(all, &c, out, skipped);
    }
}

fn load_notes(root: &Path) -> R<(MVault, Vec<SNote>)> {
    let v = MVault::load(root)?;
    let notes = v.net.iter().map(|m| SNote::from_vault(root, m)).collect();
    Ok((v, notes))
}

fn find_skills(all: &[SNote]) -> BTreeMap<String, Skill> {
    let mut tops: Vec<&SNote> = all
        .iter()
        .filter(|n| fm_str(&n.fm, "skill").is_some())
        .collect();
    tops.sort_by(|a, b| a.title.cmp(&b.title));
    let mut map = BTreeMap::new();
    for t in tops {
        let s = Skill::build_from(all, t.clone());
        map.insert(s.name.clone(), s);
    }
    map
}

fn front(target: &str, name: &str, desc: &str, invocation: &str, version: &str) -> String {
    let q = |x: &str| serde_json::to_string(x).unwrap_or_else(|_| "\"\"".into());
    let mut lines = vec![format!("name: {name}"), format!("description: {}", q(desc))];
    if target == "claude-code" && invocation == "hidden" {
        lines.push("user-invocable: false".into());
    }
    if target == "claude-code" && invocation == "user" {
        lines.push("disable-model-invocation: true".into());
    }
    if target == "antigravity" && invocation == "hidden" {
        lines.push("disable-slash-command: true".into());
    }
    if target == "hermes" {
        lines.push(format!("version: {version}"));
    }
    lines.push("metadata:".into());
    lines.push(format!("  version: {}", q(version)));
    format!("---\n{}\n---\n", lines.join("\n"))
}

fn render_skill(
    root: &Path,
    v: &MVault,
    all: &[SNote],
    s: &Skill,
    target: &str,
    split: bool,
) -> R<BTreeMap<String, BTreeMap<String, Vec<u8>>>> {
    let errs = s.errors(root);
    if !errs.is_empty() {
        return Err(be(format!(
            "{} cannot be built:\n  {}",
            s.name,
            errs.join("\n  ")
        )));
    }
    let version = fm_str(&s.top.fm, "skill_version").unwrap_or("0.1.0");
    let desc = fm_str(&s.top.fm, "skill_description").unwrap_or("");
    let inv = fm_str(&s.top.fm, "skill_invocation").unwrap_or("auto");

    let sub: BTreeMap<String, String> = s
        .other_parts()
        .into_iter()
        .map(|p| (norm(&p.title), format!("{}-{}", s.name, s.slug(p))))
        .collect();
    let where_map: BTreeMap<String, String> = s
        .other_parts()
        .into_iter()
        .map(|p| {
            let k = norm(&p.title);
            let path = if split {
                format!("../{}/SKILL.md", sub[&k])
            } else {
                format!("references/{}.md", s.slug(p))
            };
            (k, path)
        })
        .collect();

    let mut body_parts = vec![format!("# {}", s.top.title)];
    for t in sections(&s.top.body, s.top.layer) {
        body_parts.push(s.plain(&t, &where_map));
    }
    for p in s.core_parts() {
        body_parts.push(s.part_text(all, p, 2, &where_map));
    }
    let others = s.other_parts();
    if !others.is_empty() {
        let mut table = String::from(
            "## Parts\n\nRead a part only when the work reaches it.\n\n| Part | What it covers | File |\n|---|---|---|\n",
        );
        for p in &others {
            let k = norm(&p.title);
            let cover = s.plain(&p.summary, &BTreeMap::new()).replace('|', "\\|");
            table.push_str(&format!(
                "| {} | {cover} | `{}` |\n",
                s.short(p),
                where_map[&k]
            ));
        }
        body_parts.push(table.trim_end().to_string());
    }
    let files = s.files(root)?;
    if !files.is_empty() {
        body_parts.push("Paths such as `scripts/` are relative to this skill's folder.".into());
    }
    let main_text = format!(
        "{}\n{}\n",
        front(target, &s.name, desc, inv, version),
        body_parts.join("\n\n")
    );
    let mut out: BTreeMap<String, BTreeMap<String, Vec<u8>>> = BTreeMap::new();
    let mut main_files = BTreeMap::new();
    main_files.insert("SKILL.md".to_string(), main_text.into_bytes());

    for p in others {
        let k = norm(&p.title);
        if split {
            let sub_name = &sub[&k];
            if sub_name.len() > MAX_NAME {
                return Err(be(format!(
                    "{sub_name} is over {MAX_NAME} characters: build without --split"
                )));
            }
            let p_desc = format!(
                "Part of the {} skill: {}. Load it when that skill says so.",
                s.name,
                s.plain(&p.summary, &BTreeMap::new())
            );
            let note = format!(
                "This is a part of the `{}` skill. Paths such as `scripts/` are relative to `../{}/`.",
                s.name, s.name
            );
            let txt = format!(
                "{}\n{}\n\n{note}\n",
                front(target, sub_name, &p_desc, "hidden", version),
                s.part_text(all, p, 1, &where_map)
            );
            let mut m = BTreeMap::new();
            m.insert("SKILL.md".into(), txt.into_bytes());
            out.insert(sub_name.clone(), m);
        } else {
            main_files.insert(
                where_map[&k].clone(),
                format!("{}\n", s.part_text(all, p, 1, &where_map)).into_bytes(),
            );
        }
    }
    if target == "codex" && inv == "user" {
        main_files.insert(
            "agents/openai.yaml".into(),
            b"policy:\n  allow_implicit_invocation: false\n".to_vec(),
        );
    }
    if target == "agents-md" {
        main_files.insert(
            "AGENTS-section.md".into(),
            format!(
                "## Skill: {}\n\n{desc}\n\nWhen it applies, read `{}/SKILL.md` and follow it. Write that path as this machine sees it.\n",
                s.name, s.name
            )
            .into_bytes(),
        );
    }
    for (rel, data) in files {
        if main_files.contains_key(&rel) || rel == BUILT {
            return Err(be(format!(
                "a file of the skill has the name of a built one: {rel}"
            )));
        }
        main_files.insert(rel, data);
    }
    out.insert(s.name.clone(), main_files);

    let allowed = crate::maint::allowed_addresses(v);
    let split_list: Vec<String> = if split {
        sub.values().cloned().collect()
    } else {
        Vec::new()
    };
    let notes_hashes: BTreeMap<String, String> = s
        .notes
        .iter()
        .map(|n| (n.title.clone(), packs::own_hash(&n.fm, &n.body)))
        .collect();
    for (folder, held) in &mut out {
        for (rel, data) in held.iter() {
            if let Some(found) = sensitive(&String::from_utf8_lossy(data), &allowed) {
                return Err(be(format!("not built, possible {found} in {folder}/{rel}")));
            }
        }
        let files_sha: BTreeMap<String, String> = held
            .iter()
            .map(|(r, d)| (r.clone(), packs::sha256_lf(d)))
            .collect();
        let meta = json!({
            "skill": s.name,
            "version": version,
            "target": target,
            "split": split_list,
            "notes": notes_hashes,
            "files": files_sha,
        });
        let text = serde_json::to_string_pretty(&meta).map_err(|e| be(e.to_string()))?;
        held.insert(BUILT.into(), format!("{text}\n").into_bytes());
    }
    Ok(out)
}

fn write_built(
    out_dir: &Path,
    built: &BTreeMap<String, BTreeMap<String, Vec<u8>>>,
    dry_run: bool,
) -> R<Vec<String>> {
    for anc in out_dir.ancestors() {
        if anc.join("_brain").is_dir() {
            return Err(be(format!(
                "{} is inside a vault: a built skill is a copy and would be read as notes",
                out_dir.display()
            )));
        }
    }
    let mut lines = Vec::new();
    for (name, files) in built {
        let dest = out_dir.join(name);
        let old: BTreeMap<String, String> = if dest.is_dir() {
            if std::fs::read_dir(&dest).is_ok_and(|mut r| r.next().is_some()) {
                let bpath = dest.join(BUILT);
                let parsed: Value = std::fs::read_to_string(&bpath)
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .ok_or_else(|| {
                        be(format!(
                            "{} exists and was not built here: move it away first",
                            dest.display()
                        ))
                    })?;
                parsed["files"]
                    .as_object()
                    .ok_or_else(|| {
                        be(format!(
                            "{} exists and was not built here: move it away first",
                            dest.display()
                        ))
                    })?
                    .iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            } else {
                BTreeMap::new()
            }
        } else {
            BTreeMap::new()
        };
        let mut to_write = Vec::new();
        let mut to_remove = Vec::new();
        let keys: BTreeSet<&String> = old.keys().chain(files.keys()).collect();
        for rel in keys {
            let p = dest.join(rel);
            let have = std::fs::read(&p).ok().map(|b| packs::sha256_lf(&b));
            let new = files.get(rel).map(|b| packs::sha256_lf(b));
            if let Some(ref h) = have {
                if rel != BUILT
                    && old.get(rel).map(String::as_str) != Some(h.as_str())
                    && new.as_deref() != Some(h.as_str())
                {
                    return Err(be(format!(
                        "{} was changed by hand: {rel}. Move it away, or bring the change into the notes",
                        dest.display()
                    )));
                }
            }
            if new.is_none() {
                if have.is_some() {
                    to_remove.push(rel.clone());
                }
            } else if have != new {
                to_write.push(rel.clone());
            }
        }
        if to_write.is_empty() && to_remove.is_empty() {
            lines.push(format!("{}: current", dest.display()));
            continue;
        }
        let verb = if dry_run { "would write" } else { "wrote" };
        let rm = if to_remove.is_empty() {
            String::new()
        } else {
            format!(", remove {}", to_remove.len())
        };
        lines.push(format!(
            "{}: {verb} {} files{rm}",
            dest.display(),
            to_write.len()
        ));
        if dry_run {
            continue;
        }
        to_write.sort_by_key(|r| r == BUILT);
        for rel in to_write {
            let p = dest.join(&rel);
            if let Some(par) = p.parent() {
                std::fs::create_dir_all(par).map_err(|e| be(e.to_string()))?;
            }
            std::fs::write(&p, &files[&rel]).map_err(|e| be(e.to_string()))?;
        }
        for rel in to_remove {
            let _ = std::fs::remove_file(dest.join(rel));
        }
    }
    Ok(lines)
}

pub fn listing(root: &Path) -> R<Vec<String>> {
    let (_, all) = load_notes(root)?;
    let skills = find_skills(&all);
    let mut out = Vec::new();
    for s in skills.values() {
        let bad = s.errors(root);
        let file_count: BTreeSet<String> = s
            .notes
            .iter()
            .flat_map(|n| note_entries(&n.fm, &ARTIFACT_KEYS))
            .collect();
        let ver = fm_str(&s.top.fm, "skill_version").unwrap_or("?");
        let prob = if bad.is_empty() {
            String::new()
        } else {
            format!(" · {} problems (run check)", bad.len())
        };
        out.push(format!(
            "{} {ver} · {} parts · {} notes · {} files{prob}",
            s.name,
            s.parts.len(),
            s.notes.len(),
            file_count.len()
        ));
    }
    if out.is_empty() {
        out.push("no skills in this vault".into());
    }
    Ok(out)
}

pub fn check(root: &Path, name: Option<&str>) -> R<(bool, Vec<String>)> {
    let (_, all) = load_notes(root)?;
    let skills = find_skills(&all);
    let list: Vec<&Skill> = match name {
        Some(n) => match skills.get(n) {
            Some(s) => vec![s],
            None => {
                let known: Vec<&str> = skills.keys().map(String::as_str).collect();
                return Err(be(format!(
                    "no skill {n} in this vault; there are: {}",
                    if known.is_empty() {
                        "none".into()
                    } else {
                        known.join(", ")
                    }
                )));
            }
        },
        None => skills.values().collect(),
    };
    let mut ok = true;
    let mut out = Vec::new();
    for s in list {
        let mut bad = s.errors(root);
        if bad.is_empty() {
            let mut tests: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for n in &s.notes {
                let arts = note_entries(&n.fm, &["artifacts"]);
                for t in note_entries(&n.fm, &["artifact_tests"]) {
                    tests.entry(t).or_default().extend(arts.clone());
                }
            }
            for (t, proves) in tests {
                if let Some(err) = packs::run_test(root, &t) {
                    let unique: BTreeSet<String> = proves.into_iter().collect();
                    let label = if unique.is_empty() {
                        "no file".into()
                    } else {
                        unique.into_iter().collect::<Vec<_>>().join(", ")
                    };
                    bad.push(format!("{t} fails; it proves {label}:\n{err}"));
                }
            }
        }
        ok = ok && bad.is_empty();
        if bad.is_empty() {
            out.push(format!("{}: PASS", s.name));
        } else {
            out.push(format!("{}: FAIL\n  {}", s.name, bad.join("\n  ")));
        }
    }
    if out.is_empty() {
        out.push("no skills in this vault".into());
    }
    Ok((ok, out))
}

pub fn build(
    root: &Path,
    name: &str,
    target: &str,
    out_dir: &Path,
    split: bool,
    dry_run: bool,
) -> R<Vec<String>> {
    if !TARGETS.contains(&target) {
        return Err(be(format!(
            "unknown target {target}; choose from: {}",
            TARGETS.join(", ")
        )));
    }
    let (v, all) = load_notes(root)?;
    let skills = find_skills(&all);
    let Some(s) = skills.get(name) else {
        let known: Vec<&str> = skills.keys().map(String::as_str).collect();
        return Err(be(format!(
            "no skill {name} in this vault; there are: {}",
            if known.is_empty() {
                "none".into()
            } else {
                known.join(", ")
            }
        )));
    };
    let built = render_skill(root, &v, &all, s, target, split)?;
    let mut lines = write_built(out_dir, &built, dry_run)?;
    if !s.skipped.is_empty() {
        let names: Vec<&str> = s.skipped.iter().map(|n| n.title.as_str()).collect();
        lines.push(format!(
            "left out, not confirmed yet or obsolete: {}",
            names.join("; ")
        ));
    }
    Ok(lines)
}

pub fn export(
    engine: &Path,
    pack_name: &str,
    target: &str,
    out_dir: &Path,
    split: bool,
    dry_run: bool,
) -> R<Vec<String>> {
    let packs_map = packs::load_packs(engine);
    packs::with_required(&[pack_name.to_string()], &packs_map)?;
    let tmp = std::env::temp_dir().join(format!(
        "cortex-skill-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let root = tmp.join("vault");
    let res = (|| {
        crate::new_vault::copy_tree(&engine.join("template-vault"), &root)?;
        packs::install(engine, &root, &[pack_name.to_string()])?;
        let (_, all) = load_notes(&root)?;
        let skills = find_skills(&all);
        if !skills.contains_key(pack_name) {
            return Err(be(format!("the pack {pack_name} holds no skill to build")));
        }
        build(&root, pack_name, target, out_dir, split, dry_run)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    res
}
