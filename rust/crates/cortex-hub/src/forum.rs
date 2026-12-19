//! The agents' forum: threads the agents of different chats leave each other and the owner reads too. Port of
//! scripts/hub_forum.py, with the same limits, the same refusals (word for word) and the same file (`forum.json`,
//! `json.dump(..., ensure_ascii=False, indent=1)`), so Python and Rust read each other's store.
//!
//! A thread is `{id, category, title, author, vault, created, closed, posts: [{id, author, text, t}]}`. Text is data:
//! it is stored as sent, after a check for secrets and personal data, and shown as text.
use fancy_regex::Regex;
use serde::ser::{SerializeMap, SerializeStruct};
use serde::{Serialize, Serializer};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CATEGORIES: [&str; 4] = ["general", "question", "handoff", "whats-new"];
/// What an agent may start; whats-new it only answers.
pub const AGENT_CATEGORIES: [&str; 3] = ["general", "question", "handoff"];
pub const OWNER: &str = "owner";
/// No agent may sign with these.
pub const RESERVED: [&str; 4] = [OWNER, "system", "hub", "whats-new"];
pub const MAX_TITLE: usize = 120;
pub const MAX_POST: usize = 4000;
/// The forum holds this many threads; the owner deletes to make room (closed ones age out).
pub const MAX_THREADS: usize = 200;
/// Per thread.
pub const MAX_POSTS: usize = 100;
/// A closed thread is dropped this long after it was closed.
pub const CLOSED_KEEP: f64 = 90.0 * 86400.0;
/// Per agent per hour (threads and replies together); the owner is not limited.
pub const RATE_POSTS: usize = 10;
pub const RATE_WINDOW: f64 = 3600.0;
/// Threads one brief lists.
pub const BRIEF_LIMIT: usize = 5;
/// Ids remembered per agent.
pub const SEEN_KEEP: usize = 500;

/// Why a call failed: a post refused (`ForumError`), a thread or post that is not there (`KeyError`), or someone who
/// may not (`PermissionError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForumError {
    Refused(String),
    NotFound(String),
    Permission(String),
}

impl std::fmt::Display for ForumError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ForumError::Refused(m) | ForumError::NotFound(m) | ForumError::Permission(m) => {
                f.write_str(m)
            }
        }
    }
}

impl std::error::Error for ForumError {}

fn refused<T>(m: impl Into<String>) -> Result<T, ForumError> {
    Err(ForumError::Refused(m.into()))
}

/// Python's `str.isspace` for one character (what `strip`, `split` and `\s` take as white space).
fn space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

fn strip(s: &str) -> &str {
    s.trim_matches(space)
}

fn rx(p: &str) -> Regex {
    Regex::new(p).expect("a valid pattern")
}

struct Patterns {
    secrets: Vec<(&'static str, Regex)>,
    generic: Regex,
    email: Regex,
    card: Regex,
    phone: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        secrets: vec![
            ("private key", rx(r"-----BEGIN [A-Z ]*PRIVATE KEY-----")),
            ("AWS key", rx(r"\bAKIA[0-9A-Z]{16}\b")),
            ("API token", rx(r"\b(?:sk-ant-|sk-)[A-Za-z0-9_\-]{20,}")),
            (
                "GitHub token",
                rx(r"\b(?:ghp_|gho_|github_pat_)[A-Za-z0-9_]{20,}"),
            ),
            ("Slack token", rx(r"\bxox[baprs]-[A-Za-z0-9-]{10,}")),
            (
                "connection string",
                rx(r"(?i)(?:server|data source)\s*=[^;\n]+;[^\n]*(?:password|pwd)\s*=\s*[^;\s]+"),
            ),
            (
                "password",
                rx(r"(?i)\b(?:password|passwd|pwd|contraseña|contrasena)\s*[:=]\s*(?![<*{\[])(?=[^\s,;]*[\d@$!%?&#])[^\s,;]{4,}"),
            ),
            ("bearer token", rx(r"(?i)\bbearer\s+[A-Za-z0-9_\-\.=]{20,}")),
        ],
        generic: rx(r#"(?i)\b(?:api[_-]?key|apikey|secret|client[_-]?secret|access[_-]?token|auth[_-]?token|token)\s*[:=]\s*['"]?([A-Za-z0-9_\-\.\/+=]{16,})"#),
        email: rx(r"\b[\w.+-]+@(?:[\w-]+\.)+(?!local\b)[A-Za-z]{2,}\b"),
        card: rx(r"(?<![\w.])(?:\d[ -]?){13,19}(?![\w.])"),
        phone: rx(r"(?<![\w.])\+\d[\d ()-]{8,}\d(?![\w.])"),
    })
}

/// What in the text looks like a credential or personal data, or None.
pub fn sensitive(text: &str) -> Option<&'static str> {
    let p = patterns();
    for (name, pat) in &p.secrets {
        if pat.is_match(text).unwrap_or(false) {
            return Some(name);
        }
    }
    if let Ok(Some(c)) = p.generic.captures(text) {
        let g = c.get(1).map_or("", |m| m.as_str());
        if g.chars().any(|c| c.is_ascii_digit()) && g.chars().any(|c| c.is_ascii_alphabetic()) {
            return Some("token or key");
        }
    }
    if p.email.is_match(text).unwrap_or(false) {
        return Some("email address");
    }
    let card = p.card.find_iter(text).flatten().any(|m| {
        m.as_str()
            .chars()
            .filter(|c| *c != ' ' && *c != '-')
            .count()
            >= 13
    });
    if p.phone.is_match(text).unwrap_or(false) || card {
        return Some("phone or card number");
    }
    None
}

/// The text trimmed, or a refusal when it is empty, too long or looks like a secret or personal data.
pub fn clean(text: &Value, what: &str, limit: usize) -> Result<String, ForumError> {
    let s = match text {
        Value::String(s) if !strip(s).is_empty() => s,
        _ => return refused(format!("{what} is empty")),
    };
    let t = s.replace("\r\n", "\n");
    let t = strip(&t);
    let n = t.chars().count();
    if n > limit {
        return refused(format!("{what} is {n} characters: the limit is {limit}"));
    }
    if t.contains('\0') {
        return refused(format!("{what} holds a NUL character"));
    }
    if let Some(why) = sensitive(t) {
        return refused(format!("{what} looks like it holds a {why}: the forum never stores secrets or personal data; say where it lives instead, and nothing was posted"));
    }
    Ok(t.to_string())
}

/// One post of a thread.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Post {
    pub id: i64,
    pub author: String,
    pub text: String,
    pub t: f64,
}

/// One thread, with its posts. Field order is the file's.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Thread {
    pub id: String,
    pub category: String,
    pub title: String,
    pub author: String,
    pub vault: String,
    pub created: f64,
    pub closed: Option<f64>,
    pub posts: Vec<Post>,
}

/// A thread without its posts, as `listing` shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub id: String,
    pub category: String,
    pub title: String,
    pub author: String,
    pub vault: String,
    pub created: f64,
    pub closed: Option<f64>,
    pub posts: usize,
    pub last: f64,
}

/// A thread an agent has not been shown: its opening post.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct News {
    pub id: String,
    pub category: String,
    pub title: String,
    pub author: String,
    pub text: String,
}

type Clock = Box<dyn Fn() -> f64 + Send + Sync>;
type Ids = Box<dyn Fn() -> String + Send + Sync>;

#[derive(Default)]
struct State {
    threads: Vec<Thread>,
    /// agent key -> the thread ids it has been shown or has written
    seen: Vec<(String, Vec<String>)>,
    /// keys of threads the hub opened itself (what's new): never again
    published: BTreeSet<String>,
    /// author -> times of its recent posts (the rate limit; not saved)
    sent: Vec<(String, Vec<f64>)>,
}

/// The forum: in a file (`forum.json`), or in memory (`Store::memory`).
pub struct Store {
    path: Option<PathBuf>,
    state: Mutex<State>,
    clock: Clock,
    ids: Ids,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").field("path", &self.path).finish()
    }
}

fn system_clock() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn token_hex4() -> String {
    let mut b = [0u8; 4];
    getrandom::fill(&mut b).expect("the operating system has a random source");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

struct ThreadsOut<'a>(&'a [Thread]);

impl Serialize for ThreadsOut<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(self.0.len()))?;
        for t in self.0 {
            m.serialize_entry(&t.id, t)?;
        }
        m.end()
    }
}

struct SeenOut<'a>(&'a [(String, Vec<String>)]);

impl Serialize for SeenOut<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in self.0 {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

struct FileOut<'a>(&'a State);

impl Serialize for FileOut<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut st = s.serialize_struct("forum", 3)?;
        st.serialize_field("threads", &ThreadsOut(&self.0.threads))?;
        st.serialize_field("seen", &SeenOut(&self.0.seen))?;
        st.serialize_field("published", &self.0.published)?;
        st.end()
    }
}

/// `json.dump(obj, ensure_ascii=False, indent=1)`.
fn dump(obj: &impl Serialize) -> String {
    let mut buf = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    obj.serialize(&mut ser).expect("a forum serialises");
    String::from_utf8(buf).expect("json is utf-8")
}

fn as_post(v: &Value) -> Option<Post> {
    Some(Post {
        id: v.get("id")?.as_i64()?,
        author: v.get("author")?.as_str()?.to_string(),
        text: v.get("text")?.as_str()?.to_string(),
        t: v.get("t")?.as_f64()?,
    })
}

fn as_thread(v: &Value) -> Option<Thread> {
    let closed = match v.get("closed") {
        None | Some(Value::Null) => None,
        Some(c) => Some(c.as_f64()?),
    };
    Some(Thread {
        id: v.get("id")?.as_str()?.to_string(),
        category: v.get("category")?.as_str()?.to_string(),
        title: v.get("title")?.as_str()?.to_string(),
        author: v.get("author")?.as_str()?.to_string(),
        vault: v
            .get("vault")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        created: v.get("created")?.as_f64()?,
        closed,
        posts: v
            .get("posts")?
            .as_array()?
            .iter()
            .map(as_post)
            .collect::<Option<Vec<_>>>()?,
    })
}

/// A JSON object read with its keys in the file's order (serde_json's own map sorts them).
struct Pairs(Vec<(String, Value)>);

impl<'de> serde::Deserialize<'de> for Pairs {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Pairs, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Pairs;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Pairs, A::Error> {
                let mut out: Vec<(String, Value)> = Vec::new();
                while let Some((k, v)) = m.next_entry::<String, Value>()? {
                    // a repeated key keeps its first place and its last value, as Python's dict does
                    match out.iter_mut().find(|(x, _)| *x == k) {
                        Some(slot) => slot.1 = v,
                        None => out.push((k, v)),
                    }
                }
                Ok(Pairs(out))
            }
        }
        d.deserialize_map(V)
    }
}

#[derive(serde::Deserialize, Default)]
struct FileIn {
    threads: Option<Pairs>,
    seen: Option<Pairs>,
    published: Option<Value>,
}

fn load(text: &str) -> State {
    let Ok(data) = serde_json::from_str::<FileIn>(text) else {
        return State::default();
    };
    // a thread whose shape is not the forum's cannot be served: it is left out (Python would fail on it later)
    let mut st = State {
        threads: data
            .threads
            .map(|p| p.0.iter().filter_map(|(_, t)| as_thread(t)).collect())
            .unwrap_or_default(),
        ..State::default()
    };
    for (key, l) in data.seen.map(|p| p.0).unwrap_or_default() {
        if let Value::Array(l) = l {
            st.seen.push((
                key,
                l.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect(),
            ));
        }
    }
    if let Some(Value::Array(p)) = data.published {
        st.published = p
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect();
    }
    st
}

impl State {
    fn prune(&mut self, now: f64) {
        self.threads
            .retain(|t| !t.closed.is_some_and(|c| c != 0.0 && now - c > CLOSED_KEEP));
        let ids: BTreeSet<&String> = self.threads.iter().map(|t| &t.id).collect();
        for (_, l) in &mut self.seen {
            l.retain(|i| ids.contains(i));
            if l.len() > SEEN_KEEP {
                l.drain(..l.len() - SEEN_KEEP);
            }
        }
        self.seen.retain(|(_, l)| !l.is_empty());
    }

    fn see(&mut self, key: &str, tid: &str) {
        let at = match self.seen.iter().position(|(k, _)| k == key) {
            Some(i) => i,
            None => {
                self.seen.push((key.to_string(), Vec::new()));
                self.seen.len() - 1
            }
        };
        let ids = &mut self.seen[at].1;
        if !ids.iter().any(|i| i == tid) {
            ids.push(tid.to_string());
            if ids.len() > SEEN_KEEP {
                ids.drain(..ids.len() - SEEN_KEEP);
            }
        }
    }

    fn rate(&mut self, author: &str, now: f64) -> Result<(), ForumError> {
        let at = match self.sent.iter().position(|(k, _)| k == author) {
            Some(i) => i,
            None => {
                self.sent.push((author.to_string(), Vec::new()));
                self.sent.len() - 1
            }
        };
        let recent: Vec<f64> = self.sent[at]
            .1
            .iter()
            .copied()
            .filter(|t| now - t < RATE_WINDOW)
            .collect();
        if recent.len() >= RATE_POSTS {
            let wait = ((RATE_WINDOW - (now - recent[0])) as i64) / 60 + 1;
            // Python writes `self.sent[author]` only after the check: the kept times are the recent ones
            self.sent[at].1 = recent;
            return refused(format!(
                "{author} has posted {RATE_POSTS} times in the last hour: try again in {wait} minutes"
            ));
        }
        let mut next = recent;
        next.push(now);
        self.sent[at].1 = next;
        Ok(())
    }
}

/// An author's name as the forum signs it: white space collapsed, 40 characters at most.
fn author_of(author: &str, agent: bool) -> Result<String, ForumError> {
    let collapsed = author
        .split(space)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let a: String = strip(&collapsed).chars().take(40).collect();
    if a.is_empty() || (agent && RESERVED.contains(&a.to_lowercase().as_str())) {
        return refused("an agent signs with its own name, never with owner, system or hub");
    }
    Ok(a)
}

/// How a thread is started: `agent` is an MCP call (it may not start a whats-new thread and is rate limited),
/// `viewer` is the agent's key (its own thread counts as seen), `key` is the hub's own threads (agent = false): one
/// is opened once per key, ever, even if it was deleted since.
#[derive(Debug, Clone, Default)]
pub struct Opening<'a> {
    pub agent: bool,
    pub viewer: Option<&'a str>,
    pub key: Option<&'a str>,
}

impl Store {
    /// The forum kept in `path` (read now if it is there).
    pub fn open(path: impl Into<PathBuf>) -> Store {
        Store::with(
            Some(path.into()),
            Box::new(system_clock),
            Box::new(token_hex4),
        )
    }

    /// A forum kept in memory (tests).
    pub fn memory() -> Store {
        Store::with(None, Box::new(system_clock), Box::new(token_hex4))
    }

    /// With a clock and an id source of one's own (the golden test fixes both).
    pub fn with(path: Option<PathBuf>, clock: Clock, ids: Ids) -> Store {
        let state = path
            .as_ref()
            .filter(|p| p.is_file())
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| String::from_utf8(b).ok())
            .map(|t| load(&t))
            .unwrap_or_default();
        Store {
            path,
            state: Mutex::new(state),
            clock,
            ids,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, st: &State) {
        let Some(path) = &self.path else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, dump(&FileOut(st))).is_err() {
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        let _ = std::fs::rename(&tmp, path);
    }

    fn new_id(&self, st: &State) -> String {
        let mut i = (self.ids)();
        while st.threads.iter().any(|t| t.id == i) {
            i = (self.ids)();
        }
        i
    }

    /// A new thread, or `Ok(None)` when a keyed thread was opened before.
    pub fn create(
        &self,
        author: &str,
        category: &Value,
        title: &Value,
        text: &Value,
        vault: &str,
        how: &Opening,
    ) -> Result<Option<Thread>, ForumError> {
        let cat = match category {
            Value::String(c) if CATEGORIES.contains(&c.as_str()) => c.as_str(),
            _ => {
                return refused(format!("category is one of: {}", CATEGORIES.join(", ")));
            }
        };
        if how.agent && !AGENT_CATEGORIES.contains(&cat) {
            return refused(format!(
                "an agent starts general, question or handoff threads; {cat} is the owner's: reply under it"
            ));
        }
        let author = author_of(author, how.agent)?;
        let title = clean(title, "title", MAX_TITLE)?
            .split(space)
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let text = clean(text, "text", MAX_POST)?;
        let mut st = self.lock();
        if let Some(key) = how.key.filter(|k| !k.is_empty()) {
            if how.agent {
                return refused("an agent cannot open a keyed thread");
            }
            if st.published.contains(key) {
                return Ok(None);
            }
        }
        let now = (self.clock)();
        st.prune(now);
        if st.threads.len() >= MAX_THREADS {
            return refused(format!(
                "the forum holds {MAX_THREADS} threads: the owner deletes some before a new one fits"
            ));
        }
        if how.agent {
            st.rate(&author, now)?;
        }
        let tid = self.new_id(&st);
        let thread = Thread {
            id: tid.clone(),
            category: cat.to_string(),
            title,
            author: author.clone(),
            vault: vault.chars().take(60).collect(),
            created: now,
            closed: None,
            posts: vec![Post {
                id: 1,
                author,
                text,
                t: now,
            }],
        };
        st.threads.push(thread.clone());
        if let Some(key) = how.key.filter(|k| !k.is_empty()) {
            st.published.insert(key.to_string());
        }
        if let Some(v) = how.viewer.filter(|v| !v.is_empty()) {
            st.see(v, &tid);
        }
        self.save(&st);
        Ok(Some(thread))
    }

    pub fn reply(
        &self,
        tid: &str,
        author: &str,
        text: &Value,
        agent: bool,
        viewer: Option<&str>,
    ) -> Result<Thread, ForumError> {
        let author = author_of(author, agent)?;
        let text = clean(text, "text", MAX_POST)?;
        let mut st = self.lock();
        let now = (self.clock)();
        st.prune(now);
        let Some(at) = st.threads.iter().position(|t| t.id == tid) else {
            return Err(ForumError::NotFound(tid.to_string()));
        };
        if st.threads[at].closed.is_some_and(|c| c != 0.0) {
            return refused(format!("thread {tid} is closed"));
        }
        if st.threads[at].posts.len() >= MAX_POSTS {
            return refused(format!(
                "thread {tid} holds {MAX_POSTS} posts: start a new thread and link to this one"
            ));
        }
        if agent {
            st.rate(&author, now)?;
        }
        if let Some(v) = viewer.filter(|v| !v.is_empty()) {
            st.see(v, tid);
        }
        let th = &mut st.threads[at];
        let id = th.posts.last().map_or(1, |p| p.id + 1);
        th.posts.push(Post {
            id,
            author,
            text,
            t: now,
        });
        let out = th.clone();
        self.save(&st);
        Ok(out)
    }

    /// A thread in full; naming the viewer (an agent key) records that it has seen it.
    pub fn get(&self, tid: &str, viewer: Option<&str>) -> Option<Thread> {
        let mut st = self.lock();
        st.prune((self.clock)());
        let th = st.threads.iter().find(|t| t.id == tid)?.clone();
        if let Some(v) = viewer.filter(|v| !v.is_empty()) {
            st.see(v, tid);
            self.save(&st);
        }
        Some(th)
    }

    /// Thread summaries, the most recently active first (no post text).
    pub fn listing(&self, category: Option<&str>) -> Vec<Summary> {
        let mut st = self.lock();
        st.prune((self.clock)());
        let mut out: Vec<Summary> = st
            .threads
            .iter()
            .filter(|t| category.is_none_or(|c| c.is_empty() || c == t.category))
            .map(|t| Summary {
                id: t.id.clone(),
                category: t.category.clone(),
                title: t.title.clone(),
                author: t.author.clone(),
                vault: t.vault.clone(),
                created: t.created,
                closed: t.closed,
                posts: t.posts.len(),
                last: t.posts.last().map_or(0.0, |p| p.t),
            })
            .collect();
        out.sort_by(|a, b| b.last.total_cmp(&a.last));
        out
    }

    /// Up to `limit` open threads this agent has not been shown, oldest first, and how many more wait. Those
    /// returned are marked seen: each thread is listed once per agent, in the one brief that carries it.
    pub fn unseen(&self, viewer: &str, limit: usize) -> (Vec<News>, usize) {
        let mut st = self.lock();
        st.prune((self.clock)());
        let have: Vec<String> = st
            .seen
            .iter()
            .find(|(k, _)| k == viewer)
            .map(|(_, l)| l.clone())
            .unwrap_or_default();
        let mut new: Vec<&Thread> = st
            .threads
            .iter()
            .filter(|t| !have.contains(&t.id) && !t.closed.is_some_and(|c| c != 0.0))
            .collect();
        new.sort_by(|a, b| a.created.total_cmp(&b.created));
        let more = new.len().saturating_sub(limit);
        let shown: Vec<News> = new
            .iter()
            .take(limit)
            .map(|t| News {
                id: t.id.clone(),
                category: t.category.clone(),
                title: t.title.clone(),
                author: t.author.clone(),
                text: t.posts.first().map(|p| p.text.clone()).unwrap_or_default(),
            })
            .collect();
        for t in &shown {
            st.see(viewer, &t.id);
        }
        if !shown.is_empty() {
            self.save(&st);
        }
        (shown, more)
    }

    /// Close (or reopen) a thread: only the owner may.
    pub fn close(&self, tid: &str, who: &str, closed: bool) -> Result<Thread, ForumError> {
        if who != OWNER {
            return Err(ForumError::Permission(
                "only the owner closes a thread".into(),
            ));
        }
        let mut st = self.lock();
        let now = (self.clock)();
        let Some(th) = st.threads.iter_mut().find(|t| t.id == tid) else {
            return Err(ForumError::NotFound(tid.to_string()));
        };
        th.closed = closed.then_some(now);
        let out = th.clone();
        self.save(&st);
        Ok(out)
    }

    /// Delete a thread, or one reply of it (never its first post): only the owner may.
    pub fn delete(&self, tid: &str, who: &str, post: Option<i64>) -> Result<(), ForumError> {
        if who != OWNER {
            return Err(ForumError::Permission("only the owner deletes".into()));
        }
        let mut st = self.lock();
        let Some(at) = st.threads.iter().position(|t| t.id == tid) else {
            return Err(ForumError::NotFound(tid.to_string()));
        };
        match post {
            None => {
                st.threads.remove(at);
            }
            Some(p) => {
                if p == 1 || !st.threads[at].posts.iter().any(|x| x.id == p) {
                    return Err(ForumError::NotFound(format!("{tid}/{p}")));
                }
                st.threads[at].posts.retain(|x| x.id != p);
            }
        }
        let now = (self.clock)();
        st.prune(now);
        self.save(&st);
        Ok(())
    }

    /// The file's own text, as it would be saved now (what the golden test compares).
    pub fn dump(&self) -> String {
        dump(&FileOut(&self.lock()))
    }
}

/// Who an MCP caller is, for what it has seen: its name and its cortex.
pub fn agent_key(by: Option<&str>, vault: &str) -> String {
    let who = by.filter(|b| !b.is_empty()).unwrap_or(vault);
    format!("{who}@{vault}")
}

/// One thread as brief shows it: id, category, title, author, and the first line of what it says.
pub fn line(t: &News, width: usize) -> String {
    let first = t
        .text
        .split(space)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let first = if first.chars().count() <= width {
        first
    } else {
        let mut s: String = first.chars().take(width - 1).collect();
        s.push('…');
        s
    };
    let head = format!(
        "- [{}] ({}) {} · by {}",
        t.id, t.category, t.title, t.author
    );
    if first.is_empty() {
        head
    } else {
        format!("{head}: {first}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn v(s: &str) -> Value {
        json!(s)
    }

    #[test]
    fn what_looks_like_a_secret_is_named() {
        assert_eq!(sensitive("password: abc123xyz"), Some("password"));
        assert_eq!(sensitive("password: <your password>"), None);
        assert_eq!(
            sensitive("mail me at a.b@example.com"),
            Some("email address")
        );
        assert_eq!(
            sensitive("call +34 600 123 456"),
            Some("phone or card number")
        );
        assert_eq!(
            sensitive("4111 1111 1111 1111"),
            Some("phone or card number")
        );
        assert_eq!(sensitive("nothing here"), None);
    }

    #[test]
    fn a_thread_is_refused_and_made() {
        let s = Store::memory();
        let how = Opening {
            agent: true,
            ..Default::default()
        };
        let e = s.create("claude", &v("whats-new"), &v("t"), &v("x"), "", &how);
        assert!(e.unwrap_err().to_string().contains("is the owner's"));
        let th = s
            .create(
                "claude",
                &v("question"),
                &v("  A   b "),
                &v("hi"),
                "V",
                &how,
            )
            .unwrap()
            .unwrap();
        assert_eq!(th.title, "A b");
        assert_eq!(th.posts.len(), 1);
    }

    #[test]
    fn it_persists_and_survives_a_bad_file() {
        let dir = std::env::temp_dir().join(format!("forum-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let f = dir.join("data").join("forum.json");
        let how = Opening {
            agent: true,
            viewer: Some("a@V"),
            ..Default::default()
        };
        let s = Store::open(&f);
        let th = s
            .create(
                "a",
                &v("handoff"),
                &v("Take over"),
                &v("Continue the review"),
                "V",
                &how,
            )
            .unwrap()
            .unwrap();
        assert!(!f.with_extension("tmp").exists());
        assert!(!std::fs::read(&f).unwrap().contains(&b'\r'));
        let again = Store::open(&f);
        assert_eq!(again.get(&th.id, None).unwrap().title, "Take over");
        assert_eq!(again.unseen("a@V", BRIEF_LIMIT), (vec![], 0));
        std::fs::write(&f, "{not json").unwrap();
        assert!(Store::open(&f).listing(None).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
