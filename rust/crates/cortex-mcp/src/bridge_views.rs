//! What the hub shows of a combination: the combined panel's data (`combined.json`, `combined-activity.json`) and the
//! Smart Split (a read-only settlement table, then the transfer notes and archive proposals it settles on). Port of
//! `combined_json`, `combined_activity`, `settlement` and `apply_split` of scripts/hub_bridges.py (phases 3 and 4 of
//! docs/DESIGN-COMBINATIONS.md). No AI anywhere: the same telemetry and the same vaults always give the same preview.
use crate::bridges::Store;
use cortex_hub::pyjson;
use cortex_index::maint::pyround;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The cortexes the viewer may see: name -> folder.
pub type Visible = BTreeMap<String, PathBuf>;

const ACTIVITY_PREFIX: &str = "window.BRAIN_ACTIVITY = ";
const MAX_GRAPH_NODES: usize = 1500;
const MAX_PAIRS: usize = 400;
const MAX_PEER_EVENTS: usize = 60;
const MAX_FEED_EVENTS: usize = 200;
const GRAPH_KEYS: [&str; 7] = ["id", "title", "layer", "type", "status", "up", "weight"];

/// The engine's own (`brain_core.HEBB_THRESHOLD`): about three recent joint uses.
pub const HEBB_THRESHOLD: f64 = 2.9;
/// Below this share of a node's pull going outside, it stays where it is.
pub const KEEP_SHARE: f64 = 0.25;
/// Outside pull more than this times the inside one (and a leaf): a move is proposed.
pub const MIGRATE_RATIO: f64 = 2.0;
const TOP_PEERS: usize = 5;

/// `str(x)` of a JSON value, as Python prints it.
fn py_str(v: Option<&Value>) -> String {
    match v {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) => "None".into(),
        Some(Value::Bool(true)) => "True".into(),
        Some(Value::Bool(false)) => "False".into(),
        Some(other) => pyjson::dumps(other, false, None),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// `str.splitlines()`.
fn splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let brk = matches!(
            c,
            '\n' | '\r'
                | '\x0b'
                | '\x0c'
                | '\x1c'
                | '\x1d'
                | '\x1e'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if !brk {
            continue;
        }
        out.push(&s[start..i]);
        let mut end = i + c.len_utf8();
        if c == '\r' && matches!(it.peek(), Some((_, '\n'))) {
            it.next();
            end += 1;
        }
        start = end;
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// What Python's `read_text(encoding="utf-8", errors="replace")` gives: universal newlines.
fn read_text(p: &Path) -> Option<String> {
    let b = std::fs::read(p).ok()?;
    Some(
        String::from_utf8_lossy(&b)
            .replace("\r\n", "\n")
            .replace('\r', "\n"),
    )
}

fn feed(vault: &Path) -> Vec<Map<String, Value>> {
    let Some(text) = read_text(&vault.join("_brain").join("state").join("activity.js")) else {
        return Vec::new();
    };
    let body: String = text.chars().skip(ACTIVITY_PREFIX.len()).collect();
    let body = body.trim_end().trim_end_matches(';');
    let Ok(Value::Object(d)) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    match d.get("events") {
        Some(Value::Array(l)) => l.iter().filter_map(|e| e.as_object().cloned()).collect(),
        _ => Vec::new(),
    }
}

/// A member's generated graph.json, cut to what the panel draws; an empty graph when it has none yet.
fn graph(vault: &Path) -> Vec<Value> {
    let Some(text) = read_text(&vault.join("_brain").join("generated").join("graph.json")) else {
        return Vec::new();
    };
    let Ok(Value::Object(g)) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(Value::Array(nodes)) = g.get("nodes") else {
        return Vec::new();
    };
    nodes
        .iter()
        .filter_map(Value::as_object)
        .map(|n| {
            let mut o = Map::new();
            for k in GRAPH_KEYS {
                o.insert(k.into(), n.get(k).cloned().unwrap_or(Value::Null));
            }
            Value::Object(o)
        })
        .take(MAX_GRAPH_NODES)
        .collect()
}

/// The enabled groups `vault` sits in and, of their cortexes, those the viewer may see, the vault itself first.
fn members(store: &Store, vault: &str, visible: &Visible) -> (Vec<Value>, Vec<String>) {
    let groups: Vec<Value> = store
        .list()
        .into_iter()
        .filter(|g| truthy(g.get("enabled")) && vaults_of(g).iter().any(|v| v == vault))
        .collect();
    let mut names: Vec<String> = vec![vault.to_string()];
    for g in &groups {
        for v in vaults_of(g) {
            if !names.contains(&v) {
                names.push(v);
            }
        }
    }
    (
        groups,
        names
            .into_iter()
            .filter(|n| visible.contains_key(n))
            .collect(),
    )
}

fn vaults_of(g: &Value) -> Vec<String> {
    match g.get("vaults") {
        Some(Value::Array(l)) => l
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect(),
        _ => Vec::new(),
    }
}

fn half_life(path: &Path) -> f64 {
    let v = read_text(&path.join("_brain").join("config.json"))
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|c| match c {
            Value::Object(o) => Some(o.get("half_life_days").cloned().unwrap_or(json!(30))),
            _ => None,
        })
        .and_then(|x| match x {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            Value::Bool(b) => Some(if b { 1.0 } else { 0.0 }),
            _ => None,
        });
    match v {
        Some(x) if x > 0.0 => x,
        _ => 30.0,
    }
}

fn num_of(v: Option<&Value>) -> f64 {
    v.and_then(Value::as_f64).unwrap_or(0.0)
}

fn by_t_v_i(a: (&str, &str, f64), b: (&str, &str, f64)) -> Ordering {
    a.0.cmp(b.0)
        .then_with(|| a.1.cmp(b.1))
        .then_with(|| a.2.total_cmp(&b.2))
}

/// The combined panel's data, or None (a 404) when `vault` sits in no enabled group or the viewer sees no peer.
pub fn combined_json(
    store: &Store,
    vault: &str,
    visible: &Visible,
    now_t: Option<f64>,
) -> Option<Value> {
    let own = visible.get(vault)?;
    let (groups, names) = members(store, vault, visible);
    if groups.is_empty() || names.len() < 2 {
        return None;
    }
    let hl = half_life(own);
    struct Pair {
        a: String,
        an: String,
        b: String,
        bn: String,
        w: f64,
    }
    let mut pairs: Vec<Pair> = Vec::new();
    for m in &names {
        for r in store.cross_pairs(m, hl, now_t) {
            if names.contains(&r.peer) && *m < r.peer {
                pairs.push(Pair {
                    a: m.clone(),
                    an: r.node,
                    b: r.peer,
                    bn: r.peer_node,
                    w: r.w,
                });
            }
        }
    }
    pairs.sort_by(|x, y| {
        y.w.total_cmp(&x.w)
            .then_with(|| x.a.cmp(&y.a))
            .then_with(|| x.an.cmp(&y.an))
            .then_with(|| x.b.cmp(&y.b))
            .then_with(|| x.bn.cmp(&y.bn))
    });
    pairs.truncate(MAX_PAIRS);
    let mut events: Vec<(Value, String, String, f64)> = Vec::new();
    for m in &names {
        for e in feed(&visible[m]) {
            if !py_str(e.get("e")).starts_with("peer-") {
                continue;
            }
            let get = |k: &str| e.get(k).cloned().unwrap_or(Value::Null);
            let i = num_of(e.get("i"));
            events.push((
                json!({"v": m, "e": get("e"), "by": get("by"), "from": get("from"), "title": get("title"),
                       "t": get("t"), "i": get("i")}),
                py_str(e.get("t")),
                m.clone(),
                i,
            ));
        }
    }
    events.sort_by(|x, y| by_t_v_i((&x.1, &x.2, x.3), (&y.1, &y.2, y.3)));
    let skip = events.len().saturating_sub(MAX_PEER_EVENTS);
    let events: Vec<Value> = events.into_iter().skip(skip).map(|x| x.0).collect();
    let groups_out: Vec<Value> = groups
        .iter()
        .map(|g| {
            json!({"id": g.get("id").cloned().unwrap_or(Value::Null),
                   "name": g.get("name").cloned().unwrap_or(Value::Null),
                   "mode": g.get("mode").cloned().unwrap_or(Value::Null),
                   "vaults": vaults_of(g).into_iter().filter(|v| names.contains(v)).collect::<Vec<_>>()})
        })
        .collect();
    let members_out: Vec<Value> = names
        .iter()
        .map(|m| json!({"name": m, "nodes": graph(&visible[m])}))
        .collect();
    let pairs_out: Vec<Value> = pairs
        .iter()
        .map(|p| json!({"a": p.a, "an": p.an, "b": p.b, "bn": p.bn, "w": p.w}))
        .collect();
    Some(
        json!({"vault": vault, "half_life_days": hl, "groups": groups_out, "members": members_out,
                "pairs": pairs_out, "events": events}),
    )
}

/// The members' live feeds merged: every event tagged `v`, oldest first, the newest 200, and only those at or after
/// `since` (an ISO time). None when there is no combined panel.
pub fn combined_activity(
    store: &Store,
    vault: &str,
    visible: &Visible,
    since: &str,
) -> Option<Value> {
    if !visible.contains_key(vault) {
        return None;
    }
    let (groups, names) = members(store, vault, visible);
    if groups.is_empty() || names.len() < 2 {
        return None;
    }
    let mut events: Vec<(Value, String, String, f64)> = Vec::new();
    for m in &names {
        for mut e in feed(&visible[m]) {
            let t = py_str(Some(e.get("t").unwrap_or(&json!(""))));
            if t.as_str() < since {
                continue;
            }
            let i = num_of(e.get("i"));
            e.insert("v".into(), json!(m));
            events.push((Value::Object(e), t, m.clone(), i));
        }
    }
    events.sort_by(|x, y| by_t_v_i((&x.1, &x.2, x.3), (&y.1, &y.2, y.3)));
    let skip = events.len().saturating_sub(MAX_FEED_EVENTS);
    let events: Vec<Value> = events.into_iter().skip(skip).map(|x| x.0).collect();
    Some(json!({"vault": vault, "members": names, "events": events}))
}

// ---------- Smart Split ----------

/// One member's nodes as {title: {w, syn, layer, up, leaf, path}}: its own engine's read-only `affinity`; when the
/// engine fails, the generated graph.json weights with no co-activation and no paths.
fn affinity(path: &Path) -> Map<String, Value> {
    let mut out = Vec::new();
    if cortex_index::maint::cmd_affinity(path, &mut out).is_ok() {
        if let Some(Value::Object(mut o)) = out
            .last()
            .and_then(|l| serde_json::from_str::<Value>(l).ok())
        {
            if let Some(Value::Object(nodes)) = o.remove("nodes") {
                return nodes.into_iter().filter(|(_, n)| n.is_object()).collect();
            }
        }
    }
    let nodes = graph(path);
    let parents: Vec<String> = nodes
        .iter()
        .map(|n| match n.get("up") {
            Some(Value::Null) | None => String::new(),
            other => py_str(other).trim_matches(['[', ']']).to_string(),
        })
        .collect();
    let mut res = Map::new();
    for n in &nodes {
        let Some(t) = n
            .get("title")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
        else {
            continue;
        };
        let up = match n.get("up") {
            Some(Value::Null) | None => String::new(),
            other => py_str(other).trim_matches(['[', ']']).to_string(),
        };
        res.insert(
            t.to_string(),
            json!({"w": num_of(n.get("weight")), "syn": 0.0, "layer": n.get("layer").cloned().unwrap_or(Value::Null),
                   "up": if up.is_empty() { Value::Null } else { json!(up) },
                   "leaf": !parents.iter().any(|p| p == t), "path": Value::Null}),
        );
    }
    res
}

#[derive(Debug, Clone)]
struct Item {
    id: String,
    vault: String,
    node: String,
    peer: String,
    w_local: f64,
    w_ext: f64,
    share: f64,
    action: &'static str,
    leaf: bool,
    up: Option<String>,
    top: Vec<(String, f64)>,
}

impl Item {
    fn json(&self) -> Value {
        json!({"id": self.id, "vault": self.vault, "node": self.node, "peer": self.peer,
               "w_local": pyround(self.w_local, 4), "w_ext": pyround(self.w_ext, 4),
               "share": pyround(self.share, 4), "action": self.action, "leaf": self.leaf, "up": self.up,
               "top": self.top.iter().map(|(n, x)| json!({"node": n, "w": pyround(*x, 4)})).collect::<Vec<_>>()})
    }
}

fn vault_of(k: &str) -> &str {
    k.split_once("::").map_or(k, |x| x.0)
}

fn node_of(k: &str) -> &str {
    k.split_once("::").map_or("", |x| x.1)
}

/// The preview, its items and each member's affinity.
type Settled = (Value, Vec<Item>, BTreeMap<String, Map<String, Value>>);

fn settle(store: &Store, gid: &str, visible: &Visible, now_t: Option<f64>) -> Option<Settled> {
    let g = store.get(gid)?;
    let mut names: Vec<String> = Vec::new();
    for v in vaults_of(&g) {
        if !names.contains(&v) && visible.contains_key(&v) {
            names.push(v);
        }
    }
    let aff: BTreeMap<String, Map<String, Value>> = names
        .iter()
        .map(|v| (v.clone(), affinity(&visible[v])))
        .collect();
    // (V, n, U) -> {U's node: weight}, in the order they first appear
    let mut order: Vec<(String, String, String)> = Vec::new();
    let mut rows: std::collections::HashMap<(String, String, String), Vec<(String, f64)>> =
        Default::default();
    for v in &names {
        for ((a, b), w) in store.pairs(half_life(&visible[v]), now_t) {
            for (mine, theirs) in [(&a, &b), (&b, &a)] {
                let u = vault_of(theirs);
                if vault_of(mine) == v && u != v && aff.contains_key(u) {
                    let key = (v.clone(), node_of(mine).to_string(), u.to_string());
                    if !rows.contains_key(&key) {
                        order.push(key.clone());
                    }
                    let row = rows.entry(key).or_default();
                    let tn = node_of(theirs);
                    match row.iter_mut().find(|(n, _)| n == tn) {
                        Some(e) => e.1 += w,
                        None => row.push((tn.to_string(), w)),
                    }
                }
            }
        }
    }
    let mut items: Vec<Item> = Vec::new();
    for key in order {
        let (v, node, u) = &key;
        let peers = &rows[&key];
        let Some(mine) = aff[v].get(node).and_then(Value::as_object) else {
            continue;
        };
        let w_local = num_of(mine.get("w")) + num_of(mine.get("syn"));
        let w_ext: f64 = peers.iter().fold(0.0, |s, (_, x)| s + x);
        let share = if w_local + w_ext > 0.0 {
            w_ext / (w_local + w_ext)
        } else {
            0.0
        };
        let leaf = truthy(mine.get("leaf"));
        let action = if w_ext < HEBB_THRESHOLD || share < KEEP_SHARE {
            "keep"
        } else if w_ext > MIGRATE_RATIO * w_local && leaf {
            "migrate"
        } else {
            "copy"
        };
        let mut top: Vec<(String, f64)> = peers.clone();
        top.sort_by(|x, y| y.1.total_cmp(&x.1).then_with(|| x.0.cmp(&y.0)));
        top.truncate(TOP_PEERS);
        let mut up = None;
        if let Some((tn, _)) = top.first() {
            if let Some(strongest) = aff[u].get(tn).and_then(Value::as_object) {
                up = if strongest.get("layer").and_then(Value::as_f64) == Some(2.0) {
                    Some(tn.clone())
                } else {
                    strongest
                        .get("up")
                        .filter(|x| truthy(Some(x)))
                        .map(|x| py_str(Some(x)))
                };
            }
        }
        items.push(Item {
            id: format!("{v}::{node}->{u}"),
            vault: v.clone(),
            node: node.clone(),
            peer: u.clone(),
            w_local,
            w_ext,
            share,
            action,
            leaf,
            up,
            top,
        });
    }
    items.sort_by(|x, y| {
        pyround(y.w_ext, 4)
            .total_cmp(&pyround(x.w_ext, 4))
            .then_with(|| x.vault.cmp(&y.vault))
            .then_with(|| x.node.cmp(&y.node))
            .then_with(|| x.peer.cmp(&y.peer))
    });
    let preview = json!({"group": gid, "vaults": g.get("vaults").cloned().unwrap_or(Value::Null),
                         "enabled": truthy(g.get("enabled")), "threshold": HEBB_THRESHOLD,
                         "items": items.iter().map(Item::json).collect::<Vec<_>>()});
    Some((preview, items, aff))
}

/// Read-only preview of splitting group `gid`: for every node of a member V that shares decayed telemetry pairs with
/// a peer U of the group, how strongly it pulls inside V against outside, and so what to do: keep, copy (a transfer
/// note into U/_inbox) or migrate (the same plus an archive proposal in V). None: no such combination.
pub fn settlement(
    store: &Store,
    gid: &str,
    visible: &Visible,
    now_t: Option<f64>,
) -> Option<Value> {
    settle(store, gid, visible, now_t).map(|x| x.0)
}

/// The text of a front matter's `key: value` lines and the body after it.
fn split_frontmatter(text: &str) -> (BTreeMap<String, String>, String) {
    let mut fm = BTreeMap::new();
    if let Some(after) = text.strip_prefix("---") {
        if let Some((head, rest)) = after.split_once("\n---") {
            for line in splitlines(head) {
                let Some((k, val)) = line.split_once(':') else {
                    continue;
                };
                if k.trim().is_empty() || k.starts_with(' ') {
                    continue;
                }
                let val = val.trim();
                let val = if val.starts_with('"') {
                    match serde_json::from_str::<Value>(val) {
                        Ok(Value::String(s)) => s,
                        _ => val.to_string(),
                    }
                } else {
                    val.trim_matches('\'').to_string()
                };
                fm.insert(k.trim().to_string(), val);
            }
            let body = rest.split_once('\n').map_or("", |x| x.1);
            return (fm, body.to_string());
        }
    }
    (fm, text.to_string())
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("a valid pattern"))
}

/// The node's text without its title line and without the Connections section (links into V mean nothing in U).
fn own_body(body: &str) -> String {
    static HEAD: OnceLock<Regex> = OnceLock::new();
    static NEXT: OnceLock<Regex> = OnceLock::new();
    static CONTENT: OnceLock<Regex> = OnceLock::new();
    let head = re(&HEAD, r"(?m)^##\s+Connections\s*$");
    let next = re(&NEXT, r"(?m)^## ");
    let mut out = String::new();
    let mut at = 0;
    while let Some(m) = head.find_at(body, at) {
        out.push_str(&body[at..m.start()]);
        at = next
            .find_at(body, m.end())
            .map_or(body.len(), |n| n.start());
    }
    out.push_str(&body[at..]);
    let trimmed = out.trim_matches('\n');
    let mut lines = splitlines(trimmed);
    while let Some(first) = lines.first() {
        if first.trim().is_empty() || first.starts_with("# ") {
            lines.remove(0);
        } else {
            break;
        }
    }
    if lines
        .first()
        .is_some_and(|l| re(&CONTENT, r"^##\s+Content\s*$").is_match(l))
    {
        lines.remove(0);
    }
    lines.join("\n").trim_matches('\n').to_string()
}

fn q(s: &str) -> String {
    pyjson::dumps(&Value::String(s.to_string()), false, None)
}

fn transfer_note(item: &Item, fm: &BTreeMap<String, String>, body: &str, day: &str) -> String {
    let summary = fm
        .get("summary")
        .filter(|s| !s.is_empty())
        .map_or(item.node.as_str(), String::as_str)
        .trim()
        .to_string();
    let ty = fm
        .get("type")
        .filter(|s| !s.is_empty())
        .map_or("fact", String::as_str);
    let mut lines: Vec<String> = vec![
        "---".into(),
        format!("captured: {day}"),
        format!("source: {}", q(&format!("smart split from {}", item.vault))),
        format!("origin: {}", q(&format!("{}::{}", item.vault, item.node))),
        format!("wanted_up: {}", q(item.up.as_deref().unwrap_or(""))),
        format!("type: {ty}"),
        format!("summary: {}", q(&summary)),
        "---".into(),
        String::new(),
        format!("# {}", item.node),
        String::new(),
        "## Content".into(),
        body.to_string(),
        String::new(),
        "## Synapses".into(),
        format!(
            "Strongest pulls toward {} (plain text; the curator links them):",
            item.peer
        ),
    ];
    for (n, w) in &item.top {
        lines.push(format!(
            "- {n} (weight {})",
            pyjson::dumps(&json!(pyround(*w, 4)), false, None)
        ));
    }
    lines.push(String::new());
    lines.join("\n")
}

/// A new file `<stem>.md` in folder, or `<stem> (2).md`...: never an overwrite (exclusive creation).
fn create_unique(folder: &Path, stem: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let clean: String = stem
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                || (c as u32) < 0x20
            {
                '-'
            } else {
                c
            }
        })
        .collect();
    let clean: String = clean.trim_matches([' ', '.']).chars().take(120).collect();
    let clean = if clean.is_empty() {
        "note".to_string()
    } else {
        clean
    };
    for n in 1..1000 {
        let name = if n == 1 {
            format!("{clean}.md")
        } else {
            format!("{clean} ({n}).md")
        };
        let p = folder.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
        {
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("too many transfer notes with the same name".into())
}

fn node_file(vault: &Path, title: &str, rel: Option<&str>) -> Option<PathBuf> {
    if let Some(rel) = rel.filter(|r| !r.is_empty()) {
        if let (Ok(p), Ok(root)) = (vault.join(rel).canonicalize(), vault.canonicalize()) {
            if p.is_file() && p.starts_with(&root) && p != root {
                return Some(p);
            }
        }
    }
    let name = format!("{title}.md");
    let mut found: Vec<PathBuf> = Vec::new();
    let mut stack = vec![vault.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().is_some_and(|n| n.to_string_lossy() == name) {
                found.push(p);
            }
        }
    }
    found.sort();
    found.into_iter().find(|p| {
        let rel = p.strip_prefix(vault).unwrap_or(p);
        !rel.components()
            .any(|c| matches!(c.as_os_str().to_str(), Some("_brain" | "_inbox" | ".git")))
    })
}

fn write_lf(p: &Path, text: &str) -> Result<(), String> {
    std::fs::write(p, text.as_bytes()).map_err(|e| e.to_string())
}

/// Settle the chosen items of group `gid`: for each copy or migrate item a transfer note in U/_inbox/ (never an
/// overwrite), for a migrate also an archive proposal line in V/_brain/proposals.md (nothing is ever deleted); every
/// touched vault is committed through `commit(vault, paths, message)` and the group is switched off. An id the fresh
/// preview does not know, or any other input, is refused before anything is written. Ok(None): no such combination.
pub fn apply_split(
    store: &Store,
    gid: &str,
    visible: &Visible,
    ids: Option<&Value>,
    commit: &dyn Fn(&Path, &[String], &str) -> String,
    now_t: Option<f64>,
) -> Result<Option<Value>, String> {
    let ids: Vec<String> = match ids {
        Some(Value::Array(l)) if l.iter().all(Value::is_string) => l
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect(),
        _ => return Err("items is a list of item ids".into()),
    };
    let Some((_, items, aff)) = settle(store, gid, visible, now_t) else {
        return Ok(None);
    };
    let by_id: BTreeMap<&str, &Item> = items.iter().map(|i| (i.id.as_str(), i)).collect();
    let unknown: Vec<&str> = ids
        .iter()
        .map(String::as_str)
        .filter(|i| !by_id.contains_key(i))
        .collect();
    if !unknown.is_empty() {
        return Err(format!(
            "no such item in the preview: {}",
            unknown
                .iter()
                .take(3)
                .copied()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let day = chrono::Local::now().format("%Y-%m-%d").to_string();
    let mut touched: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut notes: BTreeMap<String, usize> = BTreeMap::new();
    let (mut written, mut proposals, mut skipped): (Vec<Value>, Vec<Value>, Vec<Value>) =
        (Vec::new(), Vec::new(), Vec::new());
    let mut seen: Vec<&str> = Vec::new();
    for iid in ids.iter().map(String::as_str) {
        if seen.contains(&iid) {
            continue;
        }
        seen.push(iid);
        let item = by_id[iid];
        if item.action == "keep" {
            skipped.push(json!(iid));
            continue;
        }
        let (v, u) = (&visible[&item.vault], &visible[&item.peer]);
        let rel = aff[&item.vault]
            .get(&item.node)
            .and_then(|n| n.get("path"))
            .and_then(Value::as_str);
        let Some(src) = node_file(v, &item.node, rel) else {
            skipped.push(json!(iid));
            continue;
        };
        let (fm, body) = split_frontmatter(&read_text(&src).unwrap_or_default());
        let dest = create_unique(&u.join("_inbox"), &format!("{day} {}", item.node))?;
        write_lf(&dest, &transfer_note(item, &fm, &own_body(&body), &day))?;
        let rel = format!(
            "_inbox/{}",
            dest.file_name().unwrap_or_default().to_string_lossy()
        );
        touched
            .entry(item.peer.clone())
            .or_default()
            .push(rel.clone());
        *notes.entry(item.peer.clone()).or_default() += 1;
        written.push(json!({"id": iid, "vault": item.peer, "path": rel, "action": item.action}));
        if item.action == "migrate" {
            let line = format!(
                "- [ ] archive :: [[{}]] \u{2014} smart split {day}: moved to {}/_inbox (archive it here once the curator has placed it there)",
                item.node, item.peer
            );
            let pf = v.join("_brain").join("proposals.md");
            let old = if pf.is_file() {
                read_text(&pf).unwrap_or_default()
            } else {
                "# Proposals\n\n".to_string()
            };
            if !old.contains(&line) {
                let sep = if old.ends_with('\n') { "" } else { "\n" };
                write_lf(&pf, &format!("{old}{sep}{line}\n"))?;
            }
            touched
                .entry(item.vault.clone())
                .or_default()
                .push("_brain/proposals.md".into());
            proposals.push(json!({"id": iid, "vault": item.vault, "node": item.node}));
        }
    }
    let mut commits = Map::new();
    for (name, paths) in &touched {
        let n_in = notes.get(name).copied().unwrap_or(0);
        let n_out = proposals
            .iter()
            .filter(|p| p["vault"].as_str() == Some(name))
            .count();
        let mut parts = Vec::new();
        if n_in > 0 {
            parts.push(format!("{n_in} transfer notes into _inbox"));
        }
        if n_out > 0 {
            parts.push(format!("{n_out} archive proposals"));
        }
        let mut uniq: Vec<String> = Vec::new();
        for p in paths {
            if !uniq.contains(p) {
                uniq.push(p.clone());
            }
        }
        let text = commit(
            &visible[name],
            &uniq,
            &format!("smart split: {}", parts.join(" and ")),
        );
        commits.insert(name.clone(), json!(text));
    }
    store.set_enabled(gid, &json!(false))?;
    Ok(Some(
        json!({"group": gid, "written": written, "proposals": proposals, "skipped": skipped,
                   "commits": commits, "enabled": false}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nodes_own_text_has_no_title_line_content_heading_or_connections() {
        let body = "\n# Title\n\n## Content\nOne.\n\n## Connections\n- [[A]]\n\n## Details\nTwo.\n\n## Connections  \n- [[B]]\n";
        assert_eq!(own_body(body), "One.\n\n## Details\nTwo.");
        assert_eq!(own_body("# T\n"), "");
    }

    #[test]
    fn splitlines_breaks_where_python_does() {
        assert_eq!(splitlines("a\r\nb\rc\n"), ["a", "b", "c"]);
        assert_eq!(splitlines("a\u{2028}b"), ["a", "b"]);
        assert!(splitlines("").is_empty());
    }

    #[test]
    fn front_matter_values_lose_their_quotes() {
        let (fm, body) = split_frontmatter(
            "---\ntype: concept\nsummary: \"a \\\"b\\\"\"\nup: 'x'\n---\n# T\nbody",
        );
        assert_eq!(fm["type"], "concept");
        assert_eq!(fm["summary"], "a \"b\"");
        assert_eq!(fm["up"], "x");
        assert_eq!(body, "# T\nbody");
    }

    #[test]
    fn a_transfer_note_never_overwrites() {
        let d = std::env::temp_dir().join(format!("bridge-views-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let a = create_unique(&d, "2026-01-01 a/b: c").unwrap();
        let b = create_unique(&d, "2026-01-01 a/b: c").unwrap();
        assert_eq!(
            a.file_name().unwrap().to_string_lossy(),
            "2026-01-01 a-b- c.md"
        );
        assert_eq!(
            b.file_name().unwrap().to_string_lossy(),
            "2026-01-01 a-b- c (2).md"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
