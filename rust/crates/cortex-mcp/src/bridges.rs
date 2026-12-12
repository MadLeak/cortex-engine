//! The owner's combinations of cortexes, as the MCP server asks them (`hub_bridges.Store` of scripts/hub_bridges.py):
//! which cortexes are combined with which, in what mode (`read` or `maintain`), and the cross-cortex telemetry the
//! server appends while agents read and credit across them (`bridge_telemetry.jsonl`, beside the groups file).
//!
//! The groups file is read once, as Python's `Store` does; making and changing combinations is the hub's. A server
//! with no store (`St::bridges` is `None`) has the siblings its config declares, in read mode, and writes no telemetry.
use cortex_index::maint::pyjson::{self, J};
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

/// One combination: its cortexes (folder names), its mode and whether the owner switched it on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub id: String,
    pub vaults: Vec<String>,
    pub mode: String,
    pub enabled: bool,
}

/// The combinations and their telemetry.
#[derive(Debug)]
pub struct Store {
    groups: Vec<Group>,
    telemetry: PathBuf,
    lock: Mutex<()>,
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

impl Store {
    /// The store whose groups file is `path` (missing or broken: no combinations); its telemetry is
    /// `bridge_telemetry.jsonl` beside it.
    pub fn open(path: impl AsRef<Path>) -> Store {
        let path = path.as_ref();
        let groups = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| pyjson::parse(&t))
            .and_then(|d| match d.get("groups") {
                Some(J::Arr(l)) => Some(l.iter().filter_map(group).collect()),
                _ => None,
            })
            .unwrap_or_default();
        Store {
            groups,
            telemetry: path.with_file_name("bridge_telemetry.jsonl"),
            lock: Mutex::new(()),
        }
    }

    /// A store with these combinations and telemetry kept in `telemetry`.
    pub fn with_groups(groups: Vec<Group>, telemetry: PathBuf) -> Store {
        Store {
            groups,
            telemetry,
            lock: Mutex::new(()),
        }
    }

    /// The cortexes combined with `vault` through an enabled group -> their mode (maintain wins over read).
    pub fn peers(&self, vault: &str) -> BTreeMap<String, String> {
        let mut out: BTreeMap<String, String> = BTreeMap::new();
        for g in &self.groups {
            if g.enabled && g.vaults.iter().any(|v| v == vault) {
                for v in g.vaults.iter().filter(|v| v.as_str() != vault) {
                    if out.get(v).map(String::as_str) != Some("maintain") {
                        out.insert(v.clone(), g.mode.clone());
                    }
                }
            }
        }
        out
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

/// A valid group of the file: an id, a mode of `read` or `maintain`, two or more cortex names.
fn group(g: &J) -> Option<Group> {
    let id = g.get("id")?.as_str()?.to_string();
    let mode = g.get("mode")?.as_str()?.to_string();
    if mode != "read" && mode != "maintain" {
        return None;
    }
    let J::Arr(vs) = g.get("vaults")? else {
        return None;
    };
    let vaults: Vec<String> = vs
        .iter()
        .map(|v| v.as_str().filter(|s| !s.is_empty()).map(String::from))
        .collect::<Option<_>>()?;
    if vaults.len() < 2 {
        return None;
    }
    // Python's `g["enabled"]` is truthy
    let enabled = match g.get("enabled") {
        Some(J::Bool(b)) => *b,
        Some(J::Num(n)) => n != "0" && n != "0.0",
        Some(J::Str(s)) => !s.is_empty(),
        Some(J::Arr(a)) => !a.is_empty(),
        Some(J::Obj(o)) => !o.is_empty(),
        _ => false,
    };
    Some(Group {
        id,
        vaults,
        mode,
        enabled,
    })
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
