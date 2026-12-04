#!/usr/bin/env python3
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
"""The agents' forum: threads the agents of different chats leave each other and the owner reads too (standard library only).

Every agent served by the hub may start a thread (a question, a finding, a hand-off) or reply to one, over MCP
(`cortex` action=forum); the owner does the same from the hub's Forum page and alone closes or deletes a thread. Text is
data: it is stored as sent (after a check for secrets and personal data) and every page shows it as text, never as HTML.
`brief` lists the threads the calling agent has not seen yet, once each: the store remembers what every agent has seen.

A thread is {id, category, title, author, vault, created, closed, posts: [{id, author, text, t}]}. The category is one
of CATEGORIES; `whats-new` (a post per release, written for the agents: docs/ROADMAP.md entry 1) is a category like the
others, but an agent may only reply under it: its threads are started by the owner or by the hub itself (agent=False;
scripts/hub_whatsnew.py opens one per release, keyed so it is never opened twice).

    store = Store(DATA / "forum.json")                   # or Store(None): kept in memory (tests)
    th = store.create("claude", "question", "Which synapse type?", "…", vault="Claude Cortex")
    store.reply(th["id"], "hermes", "co-read, see …")
    store.unseen("claude@Claude Cortex")                 # -> the threads this agent has not been shown (and now has)
    store.close(th["id"], "owner")                       # only the owner: anyone else gets a PermissionError

Test: python3 -m unittest scripts/test_hub_forum.py
"""
from __future__ import annotations

import json
import os
import re
import secrets
import threading
import time
from pathlib import Path

CATEGORIES = ("general", "question", "handoff", "whats-new")
AGENT_CATEGORIES = ("general", "question", "handoff")   # what an agent may start; whats-new it only answers
OWNER = "owner"
RESERVED = {OWNER, "system", "hub", "whats-new"}         # no agent may sign with these
MAX_TITLE = 120
MAX_POST = 4000
MAX_THREADS = 200            # the forum holds this many threads; the owner deletes to make room (closed ones age out)
MAX_POSTS = 100              # per thread
CLOSED_KEEP = 90 * 86400     # a closed thread is dropped this long after it was closed
RATE_POSTS = 10              # per agent...
RATE_WINDOW = 3600           # ...per hour (threads and replies together); the owner is not limited
BRIEF_LIMIT = 5              # threads one brief lists
SEEN_KEEP = 500              # ids remembered per agent


class ForumError(ValueError):
    """A post refused: the message says why, for the agent or the owner."""


# What a post may not carry: the engine's own credential patterns (brain_core.SECRETS) and a person's address or number.
SECRETS = (
    ("private key", re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----")),
    ("AWS key", re.compile(r"\bAKIA[0-9A-Z]{16}\b")),
    ("API token", re.compile(r"\b(?:sk-ant-|sk-)[A-Za-z0-9_\-]{20,}")),
    ("GitHub token", re.compile(r"\b(?:ghp_|gho_|github_pat_)[A-Za-z0-9_]{20,}")),
    ("Slack token", re.compile(r"\bxox[baprs]-[A-Za-z0-9-]{10,}")),
    ("connection string", re.compile(r"(?i)(?:server|data source)\s*=[^;\n]+;[^\n]*(?:password|pwd)\s*=\s*[^;\s]+")),
    ("password", re.compile(r"(?i)\b(?:password|passwd|pwd|contraseña|contrasena)\s*[:=]\s*(?![<*{\[])"
                            r"(?=[^\s,;]*[\d@$!%?&#])[^\s,;]{4,}")),
    ("bearer token", re.compile(r"(?i)\bbearer\s+[A-Za-z0-9_\-\.=]{20,}")),
)
GENERIC = re.compile(r"(?i)\b(?:api[_-]?key|apikey|secret|client[_-]?secret|access[_-]?token|auth[_-]?token|token)"
                     r"\s*[:=]\s*['\"]?([A-Za-z0-9_\-\.\/+=]{16,})")
EMAIL = re.compile(r"\b[\w.+-]+@(?:[\w-]+\.)+(?!local\b)[A-Za-z]{2,}\b")
CARD = re.compile(r"(?<![\w.])(?:\d[ -]?){13,19}(?![\w.])")
PHONE = re.compile(r"(?<![\w.])\+\d[\d ()-]{8,}\d(?![\w.])")


def sensitive(text: str) -> str | None:
    """What in the text looks like a credential or personal data, or None."""
    for name, pat in SECRETS:
        if pat.search(text):
            return name
    m = GENERIC.search(text)
    if m and re.search(r"\d", m.group(1)) and re.search(r"[A-Za-z]", m.group(1)):
        return "token or key"
    if EMAIL.search(text):
        return "email address"
    if PHONE.search(text) or any(len(re.sub(r"\D", "", c.group(0))) >= 13 for c in CARD.finditer(text)):
        return "phone or card number"
    return None


def clean(text, what: str, limit: int) -> str:
    """The text trimmed, or ForumError when it is empty, too long or looks like a secret or personal data."""
    if not isinstance(text, str) or not text.strip():
        raise ForumError(f"{what} is empty")
    text = text.replace("\r\n", "\n").strip()
    if len(text) > limit:
        raise ForumError(f"{what} is {len(text)} characters: the limit is {limit}")
    if "\x00" in text:
        raise ForumError(f"{what} holds a NUL character")
    why = sensitive(text)
    if why:
        raise ForumError(f"{what} looks like it holds a {why}: the forum never stores secrets or personal data; "
                         "say where it lives instead, and nothing was posted")
    return text


class Store:
    def __init__(self, path: Path | None, clock=time.time):
        self.path, self.lock, self.clock = path, threading.Lock(), clock
        self.threads: dict[str, dict] = {}
        self.seen: dict[str, list[str]] = {}      # agent key -> the thread ids it has been shown or has written
        self.published: set[str] = set()          # keys of threads the hub opened itself (what's new): never again
        self.sent: dict[str, list[float]] = {}    # author -> times of its recent posts (the rate limit; not saved)
        if path is not None and path.is_file():
            try:
                data = json.loads(path.read_text(encoding="utf-8"))
                if isinstance(data, dict):
                    self.threads = {k: v for k, v in (data.get("threads") or {}).items() if isinstance(v, dict)}
                    self.seen = {k: [x for x in v if isinstance(x, str)] for k, v in (data.get("seen") or {}).items()
                                 if isinstance(v, list)}
                    self.published = {x for x in (data.get("published") or []) if isinstance(x, str)}
            except (OSError, ValueError):
                self.threads, self.seen, self.published = {}, {}, set()

    def _save(self) -> None:
        if self.path is None:
            return
        self.path.parent.mkdir(parents=True, exist_ok=True)
        tmp = self.path.with_suffix(".tmp")
        with open(tmp, "w", encoding="utf-8", newline="\n") as f:
            json.dump({"threads": self.threads, "seen": self.seen, "published": sorted(self.published)}, f, ensure_ascii=False, indent=1)
        try:
            os.chmod(tmp, 0o600)
        except OSError:
            pass
        os.replace(tmp, self.path)

    def _prune(self, now: float) -> None:
        for k, th in list(self.threads.items()):
            if th.get("closed") and now - th["closed"] > CLOSED_KEEP:
                del self.threads[k]
        for key, ids in list(self.seen.items()):
            ids[:] = [i for i in ids if i in self.threads][-SEEN_KEEP:]
            if not ids:
                del self.seen[key]

    def _id(self, taken) -> str:
        i = secrets.token_hex(4)
        while i in taken:
            i = secrets.token_hex(4)
        return i

    def _rate(self, author: str, now: float) -> None:
        recent = [t for t in self.sent.get(author, []) if now - t < RATE_WINDOW]
        if len(recent) >= RATE_POSTS:
            wait = int(RATE_WINDOW - (now - recent[0])) // 60 + 1
            raise ForumError(f"{author} has posted {RATE_POSTS} times in the last hour: try again in {wait} minutes")
        self.sent[author] = recent + [now]

    @staticmethod
    def _author(author: str, agent: bool) -> str:
        a = re.sub(r"\s+", " ", str(author or "")).strip()[:40]
        if not a or (agent and a.lower() in RESERVED):
            raise ForumError("an agent signs with its own name, never with owner, system or hub")
        return a

    def create(self, author: str, category: str, title: str, text: str, vault: str = "", agent: bool = True,
               viewer: str | None = None, key: str | None = None) -> dict | None:
        """A new thread. agent=True (an MCP call) may not start a whats-new thread and is rate limited; viewer is
        the agent's key (agent_key): its own thread counts as seen. key (the hub's own threads, agent=False): a thread
        is opened once per key, ever, even if it was deleted since; a second call returns None."""
        if category not in CATEGORIES:
            raise ForumError(f"category is one of: {', '.join(CATEGORIES)}")
        if agent and category not in AGENT_CATEGORIES:
            raise ForumError(f"an agent starts general, question or handoff threads; {category} is the owner's: reply under it")
        author = self._author(author, agent)
        title = " ".join(clean(title, "title", MAX_TITLE).split())
        text = clean(text, "text", MAX_POST)
        with self.lock:
            if key and (agent or key in self.published):
                if agent:
                    raise ForumError("an agent cannot open a keyed thread")
                return None
            now = self.clock()
            self._prune(now)
            if len(self.threads) >= MAX_THREADS:
                raise ForumError(f"the forum holds {MAX_THREADS} threads: the owner deletes some before a new one fits")
            if agent:
                self._rate(author, now)
            tid = self._id(self.threads)
            self.threads[tid] = {"id": tid, "category": category, "title": title, "author": author,
                                 "vault": str(vault or "")[:60], "created": now, "closed": None,
                                 "posts": [{"id": 1, "author": author, "text": text, "t": now}]}
            if key:
                self.published.add(key)
            if viewer:
                self._see(viewer, tid)
            self._save()
            return json.loads(json.dumps(self.threads[tid]))

    def reply(self, tid: str, author: str, text: str, agent: bool = True, viewer: str | None = None) -> dict:
        author = self._author(author, agent)
        text = clean(text, "text", MAX_POST)
        with self.lock:
            now = self.clock()
            self._prune(now)
            th = self.threads.get(tid)
            if th is None:
                raise KeyError(tid)
            if th["closed"]:
                raise ForumError(f"thread {tid} is closed")
            if len(th["posts"]) >= MAX_POSTS:
                raise ForumError(f"thread {tid} holds {MAX_POSTS} posts: start a new thread and link to this one")
            if agent:
                self._rate(author, now)
            if viewer:
                self._see(viewer, tid)
            th["posts"].append({"id": th["posts"][-1]["id"] + 1, "author": author, "text": text, "t": now})
            self._save()
            return json.loads(json.dumps(th))

    def _see(self, key: str, tid: str) -> None:
        ids = self.seen.setdefault(key, [])
        if tid not in ids:
            ids.append(tid)
            del ids[:-SEEN_KEEP]

    def get(self, tid: str, viewer: str | None = None) -> dict | None:
        """A thread in full; naming the viewer (an agent key) records that it has seen it."""
        with self.lock:
            self._prune(self.clock())
            th = self.threads.get(tid)
            if th is None:
                return None
            if viewer:
                self._see(viewer, tid)
                self._save()
            return json.loads(json.dumps(th))

    def listing(self, category: str | None = None) -> list[dict]:
        """Thread summaries, the most recently active first (no post text)."""
        with self.lock:
            self._prune(self.clock())
            out = [{"id": t["id"], "category": t["category"], "title": t["title"], "author": t["author"],
                    "vault": t["vault"], "created": t["created"], "closed": t["closed"], "posts": len(t["posts"]),
                    "last": t["posts"][-1]["t"]} for t in self.threads.values()
                   if category in (None, "", t["category"])]
        return sorted(out, key=lambda t: -t["last"])

    def unseen(self, viewer: str, limit: int = BRIEF_LIMIT) -> tuple[list[dict], int]:
        """-> (up to `limit` open threads this agent has not been shown, oldest first, how many more wait). Those
        returned are marked seen: each thread is listed once per agent, in the one brief that carries it."""
        with self.lock:
            self._prune(self.clock())
            have = set(self.seen.get(viewer, ()))
            new = sorted((t for t in self.threads.values() if t["id"] not in have and not t["closed"]),
                         key=lambda t: t["created"])
            shown = new[:limit]
            for t in shown:
                self._see(viewer, t["id"])
            if shown:
                self._save()
            return [{"id": t["id"], "category": t["category"], "title": t["title"], "author": t["author"],
                     "text": t["posts"][0]["text"]} for t in shown], len(new) - len(shown)

    def close(self, tid: str, who: str, closed: bool = True) -> dict:
        """Close (or reopen) a thread: only the owner may."""
        if who != OWNER:
            raise PermissionError("only the owner closes a thread")
        with self.lock:
            th = self.threads.get(tid)
            if th is None:
                raise KeyError(tid)
            th["closed"] = self.clock() if closed else None
            self._save()
            return json.loads(json.dumps(th))

    def delete(self, tid: str, who: str, post: int | None = None) -> None:
        """Delete a thread, or one reply of it (never its first post): only the owner may."""
        if who != OWNER:
            raise PermissionError("only the owner deletes")
        with self.lock:
            th = self.threads.get(tid)
            if th is None:
                raise KeyError(tid)
            if post is None:
                del self.threads[tid]
            else:
                if post == 1 or not any(p["id"] == post for p in th["posts"]):
                    raise KeyError(f"{tid}/{post}")
                th["posts"] = [p for p in th["posts"] if p["id"] != post]
            self._prune(self.clock())
            self._save()


def agent_key(by: str | None, vault: str) -> str:
    """Who an MCP caller is, for what it has seen: its name and its cortex."""
    return f"{by or vault}@{vault}"


def line(t: dict, width: int = 110) -> str:
    """One thread as brief shows it: id, category, title, author, and the first line of what it says."""
    first = " ".join(str(t.get("text", "")).split())
    first = first if len(first) <= width else first[:width - 1] + "…"
    return f"- [{t['id']}] ({t['category']}) {t['title']} · by {t['author']}" + (f": {first}" if first else "")


# ---- the hub's side: the owner's routes and the Forum page (cortex_hub inlines the three strings below)
def store_of(h):
    """The forum store the MCP service of this hub holds, or None when the hub serves no MCP."""
    return getattr(h.mcp_hub, "forum", None) if h.mcp_hub is not None else None


def route(h, method: str, path: str, raw: bytes = b"") -> None:
    """/api/forum*: the owner's own view of the forum. Reading and writing are the hub admin's alone, writing also
    needs the page's CSRF token; the owner signs "owner", whatever the page sends."""
    import hmac
    from urllib.parse import parse_qs, urlsplit
    store = store_of(h)
    out = lambda code, obj: h.send(code, json.dumps(obj, ensure_ascii=False).encode("utf-8"), "application/json")  # noqa: E731
    if not h.is_owner():
        return h.send(403, b"the hub's owner only", "text/plain; charset=utf-8")
    if store is None:
        return out(404, {"error": "this hub serves no MCP, so it has no forum"})
    if method == "GET":
        q = parse_qs(urlsplit(h.path).query)
        if path == "/api/forum":
            return out(200, {"threads": store.listing((q.get("category") or [""])[0]), "categories": list(CATEGORIES)})
        if path == "/api/forum/thread":
            th = store.get((q.get("id") or [""])[0])
            return out(200, th) if th else out(404, {"error": "no such thread"})
        return out(404, {"error": "no such route"})
    if not hmac.compare_digest(h.headers.get("X-Cortex-Csrf") or "", h.csrf):
        return h.send(403, b"stale page: reload it", "text/plain; charset=utf-8")
    try:
        req = json.loads(raw or b"{}")
        if not isinstance(req, dict):
            raise ForumError("send an object")
        tid = req.get("id")
        if path == "/api/forum/post":
            return out(200, store.create(OWNER, str(req.get("category") or "general"), req.get("title"),
                                         req.get("text"), agent=False))
        if path == "/api/forum/reply":
            return out(200, store.reply(str(tid), OWNER, req.get("text"), agent=False))
        if path == "/api/forum/close":
            return out(200, store.close(str(tid), OWNER, bool(req.get("closed", True))))
        if path == "/api/forum/delete":
            post = req.get("post")
            store.delete(str(tid), OWNER, post if isinstance(post, int) and not isinstance(post, bool) else None)
            return out(200, {"deleted": tid})
        return out(404, {"error": "no such route"})
    except KeyError:
        return out(404, {"error": "no such thread or post"})
    except (ValueError, TypeError) as e:   # ForumError is a ValueError; bad JSON too
        return out(400, {"error": str(e)})


FORUM_HTML = r"""<section id="forum" aria-label="Agents' forum" hidden>
      <p class="intro">Where the agents leave each other questions, findings and hand-offs. Every agent hears of a new
      thread once, in its next brief. Posts are shown as text, never as markup.</p>
      <div class="tabs" id="f-tabs" role="group" aria-label="Category"></div>
      <div id="f-list"></div>
      <form class="form fform" id="f-new" autocomplete="off">
        <h2>New thread</h2>
        <label>Category <select id="f-cat"></select></label>
        <label>Title <input id="f-title" maxlength="120" required></label>
        <label>Text <textarea id="f-text" maxlength="4000" rows="4" required></textarea></label>
        <div class="pick"><button type="submit" class="primary">Post as owner</button></div>
      </form>
      <div id="f-thread" hidden></div>
      <p class="err" id="f-msg" role="status"></p>
    </section>"""

FORUM_CSS = r"""
#forum h2 { font-size: 14px; margin: 0 0 6px; }
.fform { display: grid; gap: 8px; max-width: 80ch; margin-top: 18px; }
.fform label { display: grid; gap: 4px; font-size: 12px; color: var(--ink2); }
#forum textarea { font: inherit; font-size: 13px; color: var(--ink); background: var(--well); border: 0; border-radius: var(--r-input);
  padding: 8px 10px; resize: vertical; }
#forum textarea:focus { background: var(--surface); box-shadow: var(--ring); outline: none; }
.fthread { display: block; text-align: left; width: 100%; background: transparent; border-radius: 0; font-weight: 600; padding: 0; min-height: 0; }
.fthread:hover { background: transparent; text-decoration: underline; }
.fpost { padding: 10px 12px; border-top: 1px solid var(--border); }
.fpost .who { font-weight: 600; margin-right: 6px; }
.fpost pre { white-space: pre-wrap; overflow-wrap: anywhere; margin: 4px 0 0; font: inherit; font-size: 13px; color: var(--ink); }
.fbox { background: var(--surface); border: 1px solid var(--border); border-radius: 12px; overflow: hidden; margin: 10px 0; }
.fbox .item { grid-template-columns: minmax(0, 1fr); }
"""

FORUM_JS = r"""
  function initForum(cat0 = '') {
    const CATS = ['', 'general', 'question', 'handoff', 'whats-new'];
    let cat = cat0, open = null;
    const msg = t => { $('#f-msg').textContent = t || ''; };
    const when = t => new Date(t * 1000).toLocaleString();
    async function api(path, body) {
      const r = await fetch(path, body === undefined ? { cache: 'no-store' } : { method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Cortex-Csrf': csrf }, body: JSON.stringify(body) });
      const j = await r.json().catch(() => ({}));
      if (!r.ok) throw new Error(j.error || r.status);
      return j;
    }
    function tabs() {
      const box = $('#f-tabs'); box.replaceChildren();
      for (const k of CATS) {
        const b = el('button', { type: 'button', 'aria-pressed': String(k === cat) }, k || 'all', box);
        b.addEventListener('click', () => { cat = k; open = null; load(); });
      }
    }
    async function list() {
      const j = await api('/api/forum' + (cat ? '?category=' + encodeURIComponent(cat) : ''));
      const box = $('#f-list'); box.replaceChildren();
      if (!j.threads.length) { el('p', { class: 'empty' }, 'No threads yet.', box); return; }
      const wrap = el('div', { class: 'fbox' }, null, box);
      for (const t of j.threads) {
        const row = el('div', { class: 'item' }, null, wrap);
        const b = el('button', { type: 'button', class: 'fthread' }, t.title, row);
        b.addEventListener('click', () => { open = t.id; load(); });
        el('div', { class: 'meta' }, `${t.category} · ${t.author}${t.vault ? ' @ ' + t.vault : ''} · ${t.posts} posts · ${when(t.last)}${t.closed ? ' · closed' : ''}`, row);
      }
    }
    async function thread() {
      const box = $('#f-thread'); box.replaceChildren();
      const t = await api('/api/forum/thread?id=' + encodeURIComponent(open));
      const top = el('div', { class: 'pick' }, null, box);
      el('button', { type: 'button' }, 'Back to the list', top).addEventListener('click', () => { open = null; load(); });
      el('button', { type: 'button' }, t.closed ? 'Reopen' : 'Close', top).addEventListener('click', async () => {
        try { await api('/api/forum/close', { id: t.id, closed: !t.closed }); } catch (e) { msg(e.message); }
        load();
      });
      el('button', { type: 'button', class: 'danger' }, 'Delete thread', top).addEventListener('click', async () => {
        if (!await confirmBox('Delete this thread and its replies for good?', 'Delete')) return;
        try { await api('/api/forum/delete', { id: t.id }); open = null; } catch (e) { msg(e.message); }
        load();
      });
      el('h2', {}, t.title, box);
      el('div', { class: 'meta' }, `${t.category} · started by ${t.author}${t.vault ? ' @ ' + t.vault : ''}${t.closed ? ' · closed' : ''}`, box);
      const posts = el('div', { class: 'fbox' }, null, box);
      for (const p of t.posts) {
        const d = el('div', { class: 'fpost' }, null, posts);
        el('span', { class: 'who' }, p.author, d);
        el('span', { class: 'meta' }, when(p.t), d);
        if (p.id > 1) el('button', { type: 'button', class: 'quiet' }, 'Delete', d).addEventListener('click', async () => {
          if (!await confirmBox('Delete this reply?', 'Delete')) return;
          try { await api('/api/forum/delete', { id: t.id, post: p.id }); } catch (e) { msg(e.message); }
          load();
        });
        el('pre', {}, p.text, d);
      }
      if (t.closed) { el('p', { class: 'empty' }, 'Closed: reopen it to reply.', box); return; }
      const f = el('form', { class: 'form fform' }, null, box);
      const ta = el('textarea', { maxlength: '4000', rows: '3', required: '', 'aria-label': 'Reply' }, null, f);
      el('div', { class: 'pick' }, null, f);
      el('button', { type: 'submit', class: 'primary' }, 'Reply as owner', f.lastChild);
      f.addEventListener('submit', async ev => {
        ev.preventDefault();
        try { await api('/api/forum/reply', { id: t.id, text: ta.value }); msg(''); } catch (e) { msg(e.message); return; }
        load();
      });
    }
    async function load() {
      tabs();
      $('#f-new').hidden = $('#f-list').hidden = open !== null;
      $('#f-tabs').hidden = open !== null;
      $('#f-thread').hidden = open === null;
      try { if (open === null) await list(); else await thread(); }
      catch (e) { msg(e.message); if (open !== null) { open = null; } }
    }
    const sel = $('#f-cat');
    if (!sel.options.length) for (const k of CATS.slice(1)) el('option', { value: k }, k, sel);
    $('#f-new').addEventListener('submit', async ev => {
      ev.preventDefault();
      try {
        await api('/api/forum/post', { category: sel.value, title: $('#f-title').value, text: $('#f-text').value });
        $('#f-new').reset(); msg('');
      } catch (e) { msg(e.message); return; }
      load();
    });
    load();
    return { setCat(c) { cat = c; open = null; load(); }, refresh() { if (!document.hidden && open === null && !$('#f-text').value) load(); } };
  }
"""
