//! Combined cortexes: the cortexes this one reads beside itself, and what the server records while agents work across
//! them. Port of `combined`, `sibling`, `scrub`, `touch`, `joint_credit`, the feed helpers (`feed_add`, `recent`,
//! `peer_line`, `ago`), `write_target`, `peer_gate` and `credit_groups` of scripts/cortex_mcp.py.
//!
//! Which cortexes are combined: with a store of combinations (`St::bridges`, what the hub gives its servers) the
//! enabled groups, each in its own mode; without one the siblings the vault's `_brain/config.json` declares, always in
//! read mode. Only a cortex beside this one, with its own `_brain`, can be combined. Cross-cortex bookkeeping (a peer's
//! feed saying who touched its nodes, the +0.25 co-read and +1.0 joint-credit telemetry) needs the store, as in Python.
use crate::actions::{folder, BadCall, St};
use crate::bridges::{CO_READ, JOINT_USE};
use cortex_index::maint::pyjson::J;
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Bodies of one task that still pair up (the engine's `CO_READ_SESSION_MAX`).
pub const TASK_READS: usize = 30;
/// `brief` shows what other agents did in this long.
pub const SEEN_DAYS: f64 = 7.0;

/// One gate per vault, shared by every agent of the hub: a call that writes in a peer waits for the peer's own.
#[derive(Debug, Default)]
pub struct Gates(Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>);

impl Gates {
    pub fn get(&self, vault: &Path) -> Arc<tokio::sync::Mutex<()>> {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        g.entry(vault.to_path_buf()).or_default().clone()
    }
}

/// `Path(str(r)).name`: the last part of a path as Python names it ("" for `.`).
fn path_name(rel: &str) -> String {
    let parts: Vec<&str> = rel
        .split(['/', '\\'])
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    parts.last().map(|s| (*s).to_string()).unwrap_or_default()
}

fn is_vault(p: &Path) -> bool {
    let brain = p.join("_brain");
    brain.join("scripts").join("brain.py").is_file() || brain.join("config.json").is_file()
}

fn invalid_name() -> BadCall {
    BadCall("vault takes the name of a cortex combined with this one, such as Agents Cortex".into())
}

impl St {
    /// The cortexes this one is combined with -> their mode, sorted by name, kept to those beside this one.
    pub fn peers(&self) -> BTreeMap<String, String> {
        let me = folder(&self.vault);
        let named: BTreeMap<String, String> = match &self.bridges {
            Some(store) => store.peers(&me),
            None => cortex_index::recall::config_siblings(&self.vault)
                .into_iter()
                .map(|(_, rel)| (path_name(&rel), "read".to_string()))
                .collect(),
        };
        let Some(parent) = self.vault.parent() else {
            return BTreeMap::new();
        };
        named
            .into_iter()
            .filter(|(n, _)| is_vault(&parent.join(n)))
            .filter(|(n, _)| self.allows.as_ref().is_none_or(|a| a.serves(n)))
            .collect()
    }

    /// A combined vault by its folder name: beside this one, in an enabled group (or the config's siblings) with
    /// this one. This one itself is always allowed.
    pub fn sibling(&self, name: &Value) -> Result<PathBuf, BadCall> {
        let Value::String(n) = name else {
            return Err(invalid_name());
        };
        if n.trim().is_empty() || n.contains('/') || n.contains('\\') || n.starts_with('.') {
            return Err(invalid_name());
        }
        if *n == folder(&self.vault) {
            return Ok(self.vault.clone());
        }
        if !self.peers().contains_key(n) {
            // the same answer for a vault that is not there and one that is not combined
            return Err(BadCall(format!(
                "no vault named {n} is combined with this cortex: the owner combines cortexes in the hub"
            )));
        }
        Ok(self.vault.parent().unwrap_or(Path::new("")).join(n))
    }

    /// `recall --all` reads the config's siblings; keep only the combined ones in what the agent is shown.
    pub fn scrub(&self, got: &str) -> String {
        static BRACED: OnceLock<Regex> = OnceLock::new();
        static HEAD: OnceLock<Regex> = OnceLock::new();
        let braced = BRACED.get_or_init(|| Regex::new(r"^\{([^{}\n]+)\} ").expect("valid"));
        let head = HEAD.get_or_init(|| Regex::new(r"^# sibling vault (.+?) \(").expect("valid"));
        let ok = self.peers();
        got.lines()
            .filter(|line| {
                let m = braced.captures(line).or_else(|| head.captures(line));
                m.is_none_or(|m| ok.contains_key(&m[1]))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The cortex a write goes to: this one, or a combined one in maintain mode (never in read mode).
    pub fn write_target(&self, name: Option<&Value>) -> Result<PathBuf, BadCall> {
        let Some(v) = name.filter(|v| crate::actions::truthy(Some(v))) else {
            return Ok(self.vault.clone());
        };
        if let Value::String(s) = v {
            if *s == folder(&self.vault) || *s == self.name {
                return Ok(self.vault.clone());
            }
        }
        let path = self.sibling(v)?; // a cortex that is not combined is refused like any unknown name
        let n = v.as_str().unwrap_or_default();
        if self.peers().get(n).map(String::as_str) != Some("maintain") {
            return Err(BadCall(format!(
                "{n} is combined with this cortex in read mode: writing there needs a maintain combination, which the owner sets in the hub. You may read there and credit its nodes"
            )));
        }
        Ok(path)
    }

    /// Holds `vault`'s own gate while a call writes there (the hub shares one per cortex among its agents). This
    /// vault's is already held; a server with no gates has none to wait for.
    pub fn peer_gate(
        &self,
        vault: &Path,
    ) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, BadCall> {
        let Some(gates) = self.gates.as_ref().filter(|_| vault != self.vault) else {
            return Ok(None);
        };
        let gate = gates.get(vault);
        let wait = self.timeout.max(Duration::from_secs(1));
        let start = Instant::now();
        loop {
            if let Ok(g) = gate.clone().try_lock_owned() {
                return Ok(Some(g));
            }
            if start.elapsed() >= wait {
                return Err(BadCall(format!(
                    "another call to {} is still running: try again in a moment",
                    folder(vault)
                )));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// `used` as (cortex, titles): a plain title is this cortex's, `Vault::Title` a combined cortex's. This one first.
    pub fn credit_groups(&self, used: &[String]) -> Result<Vec<(PathBuf, Vec<String>)>, BadCall> {
        let mut groups: Vec<(PathBuf, Vec<String>)> = vec![(self.vault.clone(), Vec::new())];
        for u in used {
            let (vname, title) = match u.split_once("::") {
                None => {
                    groups[0].1.push(u.clone());
                    continue;
                }
                Some(x) => x,
            };
            if vname.trim().is_empty() || title.trim().is_empty() {
                return Err(BadCall(
                    "a node of another cortex is named Vault::Title".into(),
                ));
            }
            let v = if vname.trim() == folder(&self.vault) || vname.trim() == self.name {
                self.vault.clone()
            } else {
                self.sibling(&Value::String(vname.trim().to_string()))?
            };
            let title = title.trim().to_string();
            match groups.iter_mut().find(|(p, _)| *p == v) {
                Some(g) => g.1.push(title),
                None => groups.push((v, vec![title])),
            }
        }
        Ok(groups.into_iter().filter(|(_, t)| !t.is_empty()).collect())
    }

    /// An agent read, credited or wrote nodes in `vault` (event `read`, `used` or `wrote`). In another cortex that is
    /// said in that cortex's feed, labelled with the agent (mutual awareness); a body read pairs with the bodies this
    /// task read in other combined cortexes (+0.25, the cross-cortex Hebbian synapse). Never an error for the agent;
    /// hub only (it needs the store of combinations).
    pub fn touch(
        &self,
        event: &str,
        vault: &Path,
        titles: &[Option<String>],
        pair: bool,
        verb: Option<&str>,
    ) {
        let Some(store) = self.bridges.as_ref() else {
            return;
        };
        let titles: Vec<String> = titles
            .iter()
            .flatten()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let by = self
            .by
            .clone()
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| "agent".into());
        if vault != self.vault && !titles.is_empty() {
            let from = folder(&self.vault);
            feed_add(
                vault,
                titles
                    .iter()
                    .take(10)
                    .map(|t| {
                        let mut e = vec![
                            ("e".to_string(), J::Str(format!("peer-{event}"))),
                            ("by".into(), J::Str(by.clone())),
                            ("from".into(), J::Str(from.clone())),
                            ("title".into(), J::Str(t.clone())),
                        ];
                        if let Some(v) = verb {
                            e.push(("verb".into(), J::Str(v.into())));
                        }
                        e
                    })
                    .collect(),
            );
        }
        if event == "read" && pair {
            let mut seen = self.task_reads.lock().unwrap_or_else(|e| e.into_inner());
            let me = folder(vault);
            for t in titles {
                let key = format!("{me}::{t}");
                if seen.contains(&key) {
                    continue;
                }
                let from = seen.len().saturating_sub(TASK_READS);
                for o in seen[from..].iter() {
                    let ov = o.split("::").next().unwrap_or("");
                    if ov != me && store.combined(ov, &me) {
                        store.add(o, &key, CO_READ, "co", Some(&by));
                    }
                }
                seen.push(key);
                let over = seen.len().saturating_sub(TASK_READS);
                seen.drain(..over);
            }
        }
    }

    /// Nodes of two or more combined cortexes credited in one call: each cross pair gains a full use (+1.0).
    pub fn joint_credit(&self, keys: &[String]) {
        let Some(store) = self.bridges.as_ref() else {
            return;
        };
        let mut uniq: Vec<&String> = Vec::new();
        for k in keys {
            if !uniq.contains(&k) {
                uniq.push(k);
            }
        }
        let by = self
            .by
            .clone()
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| "agent".into());
        for (i, a) in uniq.iter().enumerate() {
            for b in &uniq[i + 1..] {
                let (va, vb) = (
                    a.split("::").next().unwrap_or(""),
                    b.split("::").next().unwrap_or(""),
                );
                if va != vb && store.combined(va, vb) {
                    store.add(a, b, JOINT_USE, "used", Some(&by));
                }
            }
        }
    }
}

/// The name a vault calls itself (`config.json`'s `vault`), else its folder.
fn vault_label(vault: &Path) -> String {
    std::fs::read_to_string(vault.join("_brain").join("config.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|c| {
            c.get("vault")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from)
        })
        .unwrap_or_else(|| folder(vault))
}

/// Appends events to the vault's live feed (`_brain/state/activity.js`, gitignored) in the engine's own format.
pub fn feed_add(vault: &Path, events: Vec<Vec<(String, J)>>) {
    if events.is_empty() {
        return;
    }
    let mut events = Some(events);
    let _ = cortex_index::activity::append(vault, &vault_label(vault), |t| {
        events
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|mut e| {
                e.push(("t".into(), J::Str(t.into())));
                e
            })
            .collect()
    });
}

/// One event of a feed: its kind, who, from where, which node, when.
#[derive(Debug, Clone)]
pub struct FeedEvent {
    pub e: String,
    pub by: Option<String>,
    pub from: Option<String>,
    pub title: Option<String>,
    pub t: String,
}

fn text_of(v: Option<&J>) -> Option<String> {
    match v {
        Some(J::Str(s)) => Some(s.clone()),
        _ => None,
    }
}

/// The events of the vault's feed (none when it is missing or broken).
pub fn feed_events(vault: &Path) -> Vec<FeedEvent> {
    use cortex_index::maint::pyjson;
    let Ok(text) = std::fs::read_to_string(vault.join("_brain").join("state").join("activity.js"))
    else {
        return Vec::new();
    };
    let body = text
        .strip_prefix(cortex_index::activity::ACTIVITY_PREFIX)
        .unwrap_or("")
        .trim_end()
        .trim_end_matches(';');
    let Some(J::Obj(o)) = pyjson::parse(body) else {
        return Vec::new();
    };
    let Some((_, J::Arr(list))) = o.into_iter().find(|(k, _)| k == "events") else {
        return Vec::new();
    };
    list.iter()
        .filter(|e| matches!(e, J::Obj(_)))
        .map(|e| FeedEvent {
            e: text_of(e.get("e")).unwrap_or_default(),
            by: text_of(e.get("by")),
            from: text_of(e.get("from")),
            title: text_of(e.get("title")),
            t: text_of(e.get("t")).unwrap_or_default(),
        })
        .collect()
}

/// Seconds since the feed's local `%Y-%m-%dT%H:%M:%S` instant, or `None` when it does not parse.
fn since(t: &str) -> Option<f64> {
    use chrono::TimeZone;
    let head: String = t.chars().take(19).collect();
    let naive = chrono::NaiveDateTime::parse_from_str(&head, "%Y-%m-%dT%H:%M:%S").ok()?;
    let then = chrono::Local.from_local_datetime(&naive).earliest()?;
    Some((chrono::Local::now() - then).num_milliseconds() as f64 / 1000.0)
}

/// `ago`: "7 min ago", "3 h ago", "2 d ago".
pub fn ago(t: &str) -> String {
    let Some(secs) = since(t).map(|s| s.max(0.0)) else {
        return String::new();
    };
    if secs < 3600.0 {
        format!("{} min ago", (secs / 60.0) as i64)
    } else if secs < 86400.0 {
        format!("{} h ago", (secs / 3600.0) as i64)
    } else {
        format!("{} d ago", (secs / 86400.0) as i64)
    }
}

/// The newest events of these kinds in the vault's feed within `SEEN_DAYS`, newest first, one per (agent, event,
/// title); the agent's own events (`skip_by`) left out.
pub fn recent(vault: &Path, kinds: &[&str], skip_by: Option<&str>, n: usize) -> Vec<FeedEvent> {
    let (mut out, mut seen) = (
        Vec::new(),
        Vec::<(Option<String>, String, Option<String>)>::new(),
    );
    for e in feed_events(vault).into_iter().rev() {
        if !kinds.contains(&e.e.as_str())
            || skip_by.is_some_and(|s| !s.is_empty() && e.by.as_deref() == Some(s))
        {
            continue;
        }
        if since(&e.t).is_none_or(|s| s > SEEN_DAYS * 86400.0) {
            continue;
        }
        let k = (e.by.clone(), e.e.clone(), e.title.clone());
        if seen.contains(&k) {
            continue;
        }
        seen.push(k);
        out.push(e);
        if out.len() >= n {
            break;
        }
    }
    out
}

/// A line of `brief`'s combined section for one event.
pub fn peer_line(e: &FeedEvent) -> String {
    let title = e.title.clone().unwrap_or_else(|| "None".into());
    match e.e.strip_prefix("peer-") {
        Some(kind) => {
            let verb = match kind {
                "read" => "read",
                "used" => "credited",
                "wrote" => "wrote",
                other => other,
            };
            format!(
                "- {} ({}) {verb} [[{title}]] · {}",
                e.by.clone().unwrap_or_else(|| "None".into()),
                e.from.clone().unwrap_or_else(|| "None".into()),
                ago(&e.t)
            )
        }
        None => format!("- credited here: [[{title}]] · {}", ago(&e.t)),
    }
}
