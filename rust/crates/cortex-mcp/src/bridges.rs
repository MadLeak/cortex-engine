//! The owner's combinations of cortexes, as the MCP server asks them (`hub_bridges.Store` of scripts/hub_bridges.py):
//! which cortexes are combined with which, in what mode (`read` or `maintain`), and the cross-cortex telemetry the
//! server appends while agents read and credit across them (`bridge_telemetry.jsonl`, beside the groups file).
//!
//! The groups file is read once, as Python's `Store` does; making and changing combinations is the hub's. A server
//! with no store (`St::bridges` is `None`) has the siblings its config declares, in read mode, and writes no telemetry.
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Two bodies of two combined cortexes read in one task (the engine's own `CO_READ`).
pub const CO_READ: f64 = 0.25;
/// Two nodes of two combined cortexes credited together.
pub const JOINT_USE: f64 = 1.0;
/// The telemetry file is rewritten smaller past this many bytes ...
pub const TEL_MAX_BYTES: u64 = 1 << 20;
/// ... keeping the newest lines,
pub const TEL_MAX_LINES: usize = 8000;
/// ... and none older than this many days.
pub const TEL_MAX_AGE_DAYS: f64 = 400.0;

/// The modes of a combination.
pub const MODES: [&str; 2] = ["read", "maintain"];
/// Most cortexes in one combination, and most combinations.
pub const MAX_MEMBERS: usize = 12;
pub const MAX_GROUPS: usize = 50;

type Obj = Map<String, Value>;

#[derive(Debug, Default)]
struct Inner {
    /// The groups as the file holds them (their keys and order kept), each valid: an id, a mode, two or more cortexes.
    groups: Vec<Obj>,
    /// vault -> the siblings this store added to its config.json
    managed: Obj,
}

/// The combinations and their telemetry.
#[derive(Debug)]
pub struct Store {
    path: Option<PathBuf>,
    inner: Mutex<Inner>,
    telemetry: PathBuf,
    lock: Mutex<()>,
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// `datetime.now().isoformat(timespec="seconds")`.
fn stamp() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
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

fn vaults_of(g: &Obj) -> Vec<&str> {
    match g.get("vaults") {
        Some(Value::Array(l)) => l.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

/// Atomic: a temp file beside the target, then a replace; LF endings.
fn write_json(path: &Path, data: &Value, indent: usize) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    std::fs::write(
        &tmp,
        format!("{}\n", cortex_hub::pyjson::dumps(data, false, Some(indent))),
    )?;
    std::fs::rename(&tmp, path)
}

impl Store {
    /// The store whose groups file is `path` (missing or broken: no combinations); its telemetry is
    /// `bridge_telemetry.jsonl` beside it.
    pub fn open(path: impl AsRef<Path>) -> Store {
        let path = path.as_ref();
        let mut inner = Inner::default();
        if let Some(Value::Object(d)) = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        {
            if let Some(Value::Array(l)) = d.get("groups") {
                inner.groups = l
                    .iter()
                    .filter_map(|g| match g {
                        Value::Object(o) if valid(o) => Some(o.clone()),
                        _ => None,
                    })
                    .collect();
            }
            if let Some(Value::Object(m)) = d.get("managed") {
                for (k, v) in m {
                    if let Value::Array(l) = v {
                        let keep: Vec<Value> =
                            l.iter().filter(|x| x.is_string()).cloned().collect();
                        inner.managed.insert(k.clone(), Value::Array(keep));
                    }
                }
            }
        }
        Store {
            path: Some(path.to_path_buf()),
            inner: Mutex::new(inner),
            telemetry: path.with_file_name("bridge_telemetry.jsonl"),
            lock: Mutex::new(()),
        }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, inner: &Inner) -> std::io::Result<()> {
        let Some(p) = &self.path else { return Ok(()) };
        write_json(
            p,
            &json!({"groups": inner.groups, "managed": inner.managed}),
            1,
        )
    }

    /// Every combination, as the file holds it.
    pub fn list(&self) -> Vec<Value> {
        self.inner()
            .groups
            .iter()
            .cloned()
            .map(Value::Object)
            .collect()
    }

    pub fn get(&self, gid: &str) -> Option<Value> {
        self.inner()
            .groups
            .iter()
            .find(|g| g.get("id").and_then(Value::as_str) == Some(gid))
            .cloned()
            .map(Value::Object)
    }

    /// A new combination (off): the cortexes (`known`: the ones that exist), the mode and a label. Err: what to tell.
    pub fn create(
        &self,
        vaults: Option<&Value>,
        mode: &Value,
        name: Option<&Value>,
        known: Option<&std::collections::BTreeSet<String>>,
    ) -> Result<Value, String> {
        let ok = match vaults {
            Some(Value::Array(l)) => l
                .iter()
                .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())),
            _ => false,
        };
        if !ok {
            return Err("name the cortexes to combine".into());
        }
        let mut vs: Vec<String> = Vec::new();
        for v in vaults.and_then(Value::as_array).into_iter().flatten() {
            let t = v.as_str().unwrap_or("").trim().to_string();
            if !vs.contains(&t) {
                vs.push(t);
            }
        }
        if vs.len() < 2 {
            return Err("a combination takes at least two different cortexes".into());
        }
        if vs.len() > MAX_MEMBERS {
            return Err(format!(
                "a combination takes at most {MAX_MEMBERS} cortexes"
            ));
        }
        if known.is_some_and(|k| vs.iter().any(|v| !k.contains(v))) {
            return Err("no such cortex in the list".into());
        }
        let Some(mode) = mode.as_str().filter(|m| MODES.contains(m)) else {
            return Err("mode is read or maintain".into());
        };
        let label: String = match name {
            Some(Value::String(s)) => s.trim().chars().take(60).collect(),
            _ => String::new(),
        };
        let mut inner = self.inner();
        if inner.groups.len() >= MAX_GROUPS {
            return Err("too many combinations: delete one first".into());
        }
        let mut sorted = vs.clone();
        sorted.sort();
        if inner.groups.iter().any(|g| {
            let mut have: Vec<&str> = vaults_of(g);
            have.sort();
            have == sorted.iter().map(String::as_str).collect::<Vec<_>>()
        }) {
            return Err("these cortexes are already combined".into());
        }
        let mut id = [0u8; 3];
        getrandom::fill(&mut id).map_err(|e| e.to_string())?;
        let t = stamp();
        let mut g = Obj::new();
        g.insert(
            "id".into(),
            json!(format!("br-{:02x}{:02x}{:02x}", id[0], id[1], id[2])),
        );
        g.insert("name".into(), json!(label));
        g.insert("vaults".into(), json!(vs));
        g.insert("mode".into(), json!(mode));
        g.insert("enabled".into(), json!(false));
        g.insert("created".into(), json!(t));
        g.insert("updated".into(), json!(t));
        inner.groups.push(g.clone());
        self.save(&inner).map_err(|e| e.to_string())?;
        Ok(Value::Object(g))
    }

    /// Changes fields of a combination; Ok(None): there is none by that id.
    fn change(&self, gid: &str, key: &str, value: Value) -> Result<Option<Value>, String> {
        let mut inner = self.inner();
        let Some(g) = inner
            .groups
            .iter_mut()
            .find(|g| g.get("id").and_then(Value::as_str) == Some(gid))
        else {
            return Ok(None);
        };
        g.insert(key.into(), value);
        g.insert("updated".into(), json!(stamp()));
        let out = Value::Object(g.clone());
        self.save(&inner).map_err(|e| e.to_string())?;
        Ok(Some(out))
    }

    /// Switches a combination on or off. Ok(None): no such combination.
    pub fn set_enabled(&self, gid: &str, enabled: &Value) -> Result<Option<Value>, String> {
        if !enabled.is_boolean() {
            return Err("enabled is true or false".into());
        }
        self.change(gid, "enabled", enabled.clone())
    }

    /// Changes a combination's mode. Ok(None): no such combination.
    pub fn set_mode(&self, gid: &str, mode: &Value) -> Result<Option<Value>, String> {
        if !mode.as_str().is_some_and(|m| MODES.contains(&m)) {
            return Err("mode is read or maintain".into());
        }
        self.change(gid, "mode", mode.clone())
    }

    /// Deletes a combination; false: there was none.
    pub fn delete(&self, gid: &str) -> Result<bool, String> {
        let mut inner = self.inner();
        let before = inner.groups.len();
        inner
            .groups
            .retain(|g| g.get("id").and_then(Value::as_str) != Some(gid));
        if inner.groups.len() == before {
            return Ok(false);
        }
        self.save(&inner).map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// The cortexes combined with `vault` through an enabled group -> their mode (maintain wins over read).
    pub fn peers(&self, vault: &str) -> BTreeMap<String, String> {
        let inner = self.inner();
        peers_in(&inner, vault)
    }

    /// Makes each member's `_brain/config.json` `siblings` name the peers of its enabled groups, because the engine's
    /// `recall --all` reads that map. Only entries this store added are ever removed. -> the vaults changed.
    pub fn sync(&self, root: &Path) -> Vec<String> {
        let mut inner = self.inner();
        let mut names: std::collections::BTreeSet<String> = inner
            .groups
            .iter()
            .flat_map(|g| vaults_of(g).into_iter().map(String::from))
            .collect();
        names.extend(inner.managed.keys().cloned());
        let mut changed = Vec::new();
        for v in names {
            let want: std::collections::BTreeSet<String> =
                peers_in(&inner, &v).into_keys().collect();
            let cfg_path = root.join(&v).join("_brain").join("config.json");
            let Some(Value::Object(mut data)) = std::fs::read_to_string(&cfg_path)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            else {
                continue;
            };
            let sibs: Obj = match data.get("siblings") {
                Some(Value::Object(o)) => o.clone(),
                _ => Obj::new(),
            };
            let mut mine: std::collections::BTreeSet<String> = match inner.managed.get(&v) {
                Some(Value::Array(l)) => l
                    .iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect(),
                _ => Default::default(),
            };
            let mut new = sibs.clone();
            for p in &want {
                if !new.contains_key(p) {
                    new.insert(p.clone(), json!(format!("../{p}")));
                    mine.insert(p.clone());
                }
            }
            for p in mine.clone().difference(&want) {
                if new.get(p).and_then(Value::as_str) == Some(&format!("../{p}")) {
                    new.shift_remove(p);
                }
                mine.remove(p);
            }
            if new != sibs {
                data.insert("siblings".into(), Value::Object(new));
                if write_json(&cfg_path, &Value::Object(data), 2).is_ok() {
                    changed.push(v.clone());
                }
            }
            if mine.is_empty() {
                inner.managed.shift_remove(&v);
            } else {
                inner.managed.insert(v.clone(), json!(mine));
            }
        }
        let _ = self.save(&inner);
        changed
    }

    /// Whether `b` is combined with `a`.
    pub fn combined(&self, a: &str, b: &str) -> bool {
        self.peers(a).contains_key(b)
    }

    /// `Telemetry.add`: one line `{t, a, b, w, k, by}` for a pair of nodes of two cortexes (`Vault::Title`, the
    /// smaller first). Past `TEL_MAX_BYTES` the file is rewritten without the old and the excess.
    pub fn add(&self, a: &str, b: &str, w: f64, kind: &str, by: Option<&str>) {
        if a == b {
            return;
        }
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        let t = (now() * 1000.0).round() / 1000.0;
        let rec = serde_json::json!({"t": t, "a": a, "b": b, "w": w, "k": kind,
                                     "by": by.filter(|s| !s.is_empty()).unwrap_or("agent")});
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(dir) = self.telemetry.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.telemetry)
        else {
            return;
        };
        let _ = f.write_all(format!("{rec}\n").as_bytes());
        drop(f);
        if std::fs::metadata(&self.telemetry).is_ok_and(|m| m.len() > TEL_MAX_BYTES) {
            self.rotate();
        }
    }

    /// The telemetry's lines, as written.
    pub fn events(&self) -> Vec<serde_json::Value> {
        std::fs::read_to_string(&self.telemetry)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|e| e["a"].is_string() && e["b"].is_string())
            .collect()
    }

    /// `Telemetry.pairs`: every pair of nodes -> its weight today, the sum of its events each halved every
    /// `half_life_days` since it happened; in the order the pairs first appear. `now_t`: seconds since the epoch.
    pub fn pairs(&self, half_life_days: f64, now_t: Option<f64>) -> Vec<((String, String), f64)> {
        let now_t = now_t.unwrap_or_else(now);
        let hl = half_life_days.max(0.1) * 86400.0;
        let mut at: std::collections::HashMap<(String, String), usize> =
            std::collections::HashMap::new();
        let mut out: Vec<((String, String), f64)> = Vec::new();
        for e in self.events() {
            let (Some(t), Some(w)) = (e["t"].as_f64(), e["w"].as_f64()) else {
                continue;
            };
            let key = (
                e["a"].as_str().unwrap_or_default().to_string(),
                e["b"].as_str().unwrap_or_default().to_string(),
            );
            let x = w * 0.5f64.powf((now_t - t).max(0.0) / hl);
            match at.get(&key) {
                Some(i) => out[*i].1 += x,
                None => {
                    at.insert(key.clone(), out.len());
                    out.push((key, x));
                }
            }
        }
        out
    }

    /// `Store.cross_pairs`: the weighted pairs between a node of `vault` and a node of a cortex it is combined with,
    /// strongest first: `(node, peer, peer_node, w)`. A disabled group's pairs stay in the file, frozen.
    pub fn cross_pairs(
        &self,
        vault: &str,
        half_life_days: f64,
        now_t: Option<f64>,
    ) -> Vec<CrossPair> {
        let peers = self.peers(vault);
        let of = |k: &str| {
            k.split_once("::")
                .map_or(k.to_string(), |x| x.0.to_string())
        };
        let after = |k: &str| {
            k.split_once("::")
                .map_or(String::new(), |x| x.1.to_string())
        };
        let mut out = Vec::new();
        for ((a, b), w) in self.pairs(half_life_days, now_t) {
            for (mine, theirs) in [(&a, &b), (&b, &a)] {
                if of(mine) == vault && peers.contains_key(&of(theirs)) {
                    out.push(CrossPair {
                        node: after(mine),
                        peer: of(theirs),
                        peer_node: after(theirs),
                        w: cortex_index::maint::pyround(w, 4),
                    });
                }
            }
        }
        out.sort_by(|x, y| {
            y.w.total_cmp(&x.w)
                .then_with(|| x.node.cmp(&y.node))
                .then_with(|| x.peer_node.cmp(&y.peer_node))
        });
        out
    }

    fn rotate(&self) {
        let horizon = now() - TEL_MAX_AGE_DAYS * 86400.0;
        let mut keep: Vec<serde_json::Value> = self
            .events()
            .into_iter()
            .filter(|e| e["t"].as_f64().is_some_and(|t| t >= horizon))
            .collect();
        let skip = keep.len().saturating_sub(TEL_MAX_LINES);
        keep.drain(..skip);
        let text: String = keep.iter().map(|e| format!("{e}\n")).collect();
        let tmp = self.telemetry.with_extension("jsonl.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &self.telemetry);
        }
    }
}

/// One weighted pair between a node here and a node of a combined cortex.
#[derive(Debug, Clone)]
pub struct CrossPair {
    pub node: String,
    pub peer: String,
    pub peer_node: String,
    pub w: f64,
}

/// A valid group of the file: an id, a mode of `read` or `maintain`, two or more cortex names.
fn valid(g: &Obj) -> bool {
    g.get("id").is_some_and(Value::is_string)
        && g.get("mode")
            .and_then(Value::as_str)
            .is_some_and(|m| MODES.contains(&m))
        && match g.get("vaults") {
            Some(Value::Array(l)) => {
                l.len() >= 2 && l.iter().all(|v| v.as_str().is_some_and(|s| !s.is_empty()))
            }
            _ => false,
        }
}

fn peers_in(inner: &Inner, vault: &str) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for g in &inner.groups {
        let members = vaults_of(g);
        if truthy(g.get("enabled")) && members.contains(&vault) {
            let mode = g.get("mode").and_then(Value::as_str).unwrap_or("read");
            for v in members.into_iter().filter(|v| *v != vault) {
                if out.get(v).map(String::as_str) != Some("maintain") {
                    out.insert(v.to_string(), mode.to_string());
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bridges-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn peers_follow_enabled_groups_and_maintain_wins() {
        let d = tmp("peers");
        let f = d.join("bridges.json");
        std::fs::write(
            &f,
            r#"{"groups": [
              {"id": "a", "vaults": ["A", "B"], "mode": "read", "enabled": true},
              {"id": "b", "vaults": ["A", "B", "C"], "mode": "maintain", "enabled": true},
              {"id": "c", "vaults": ["A", "D"], "mode": "read", "enabled": false},
              {"id": "d", "vaults": ["A"], "mode": "read", "enabled": true},
              {"id": "e", "vaults": ["A", "E"], "mode": "other", "enabled": true}]}"#,
        )
        .unwrap();
        let s = Store::open(&f);
        let p = s.peers("A");
        assert_eq!(
            p.iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect::<Vec<_>>(),
            [("B", "maintain"), ("C", "maintain")]
        );
        assert!(s.combined("B", "A") && !s.combined("A", "D") && !s.combined("A", "E"));
        assert!(Store::open(d.join("none.json")).peers("A").is_empty());
    }

    #[test]
    fn telemetry_lines_are_sorted_pairs_and_a_pair_with_itself_is_nothing() {
        let d = tmp("tel");
        let s = Store::open(d.join("bridges.json"));
        s.add("kitchen::B", "fern::A", CO_READ, "co", Some("tester"));
        s.add("x::T", "x::T", 1.0, "used", None);
        s.add("fern::A", "kitchen::B", JOINT_USE, "used", None);
        let e = s.events();
        assert_eq!(e.len(), 2);
        assert_eq!(
            (e[0]["a"].as_str(), e[0]["b"].as_str()),
            (Some("fern::A"), Some("kitchen::B"))
        );
        assert_eq!(
            (e[0]["w"].as_f64(), e[0]["k"].as_str(), e[0]["by"].as_str()),
            (Some(0.25), Some("co"), Some("tester"))
        );
        assert_eq!(
            (e[1]["w"].as_f64(), e[1]["by"].as_str()),
            (Some(1.0), Some("agent"))
        );
        let raw = std::fs::read_to_string(d.join("bridge_telemetry.jsonl")).unwrap();
        assert!(raw
            .lines()
            .nth(1)
            .unwrap()
            .contains(r#""w":1.0,"k":"used""#));
    }
}
