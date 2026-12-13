"""Golden fixture for the hub's forum (rust/crates/cortex-hub, forum.rs). Runs a scripted scenario against
scripts/hub_forum.py (the PYTHON store, on a temp dir, with a fixed clock and counting ids) and stores every call with its
result and the forum.json the call left on disk. The Rust test (rust/crates/cortex-hub/tests/forum.rs) replays the same
calls on its own store and compares results and file bytes.

Usage: python rust/tools/gen_golden_forum.py
"""
import json
import shutil
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import hub_forum  # noqa: E402

OUT = ROOT / "rust" / "fixtures" / "golden" / "forum.json"
T0 = 1700000000.0

OPS = []


def op(name, now=None, **kw):
    d = {"op": name, **kw}
    if now is not None:
        d["now"] = now
    OPS.append(d)


def create(now, author, category, title, text, vault="", agent=True, viewer=None, key=None):
    op("create", now, author=author, category=category, title=title, text=text, vault=vault, agent=agent,
       viewer=viewer, key=key)


def reply(now, tid, author, text, agent=True, viewer=None):
    op("reply", now, id=tid, author=author, text=text, agent=agent, viewer=viewer)


def tid(n):
    return f"{n:08x}"


# ---- starting threads
create(T0, "claude", "question", "Which synapse type?", "Is `supports` right for a fix that confirms a fact?",
       vault="Claude Cortex", viewer="claude@Claude Cortex")                                     # 00000001
create(T0 + 1, "hermes", "general", "  Spaces   in\ttitle  ", "line one\r\nline two  ", vault="Hermes Cortex")  # 2
create(T0 + 2, "claude", "handoff", "Unicode", "ñandú 日本語 ✓   \"quoted\" back\\slash \x01 ctrl",
       vault="V" * 70)                                                                          # 3
create(T0 + 3, "owner", "whats-new", "Release 1", "What is new in this release.", agent=False, key="release-1")  # 4
create(T0 + 4, "owner", "whats-new", "Release 1 again", "Never twice.", agent=False, key="release-1")           # None
create(T0 + 5, "hub", "whats-new", "Release 2", "Second one.", agent=False, key="release-2")                   # 5
create(T0 + 6, "claude", "whats-new", "x", "agents cannot start these")
create(T0 + 7, "claude", "nonsense", "x", "bad category")
create(T0 + 8, "claude", 5, "x", "category that is not a string")
create(T0 + 9, "owner", "general", "x", "reserved name for an agent")
create(T0 + 9, "  System  ", "general", "x", "reserved name for an agent")
create(T0 + 9, "", "general", "x", "no name")
create(T0 + 9, "a" * 60, "general", "long author name", "the name is cut to forty characters")                 # 6
create(T0 + 10, "claude", "general", "", "empty title")
create(T0 + 10, "claude", "general", None, "no title")
create(T0 + 10, "claude", "general", "title", 123)
create(T0 + 10, "claude", "general", "t" * 121, "title too long")
create(T0 + 10, "claude", "general", "title", "x" * 4001)
create(T0 + 10, "claude", "general", "title", "x" * 4000, vault="at the limit")                                # 7
create(T0 + 10, "claude", "general", "title", "nul \x00 inside")
create(T0 + 10, "claude", "general", "key from an agent", "agents cannot open keyed threads", key="k")
for i, bad in enumerate([
        "-----BEGIN RSA PRIVATE KEY-----", "AKIAABCDEFGHIJKLMNOP", "sk-ant-abcdefghijklmnopqrstuvwxyz",
        "ghp_abcdefghijklmnopqrstuvwx", "xoxb-1234567890-abcdef", "Server=db;Uid=a;Password=hunter22;",
        "password: hunter22!", "contraseña = abcd1234", "password: <your password>", "password: abc",
        "password: abcdef", "Authorization: Bearer abcdefghijklmnopqrstuvwxyz", "api_key = abcd1234efgh5678ijkl",
        "token: abcdefghijklmnopqrstuvwx", "token: 1234567890123456789", "mail me at jane.doe@example.com",
        "mail me at jane@host.local", "call +34 600 123 456", "card 4111 1111 1111 1111", "order 1234567890123x",
        "version 1.2.3 and 12345", "the password is stored in the vault, say where it lives"]):
    create(T0 + 11 + i, "claude", "general", f"secret {i}", bad)

# ---- the sensitive check on its own
op("sensitive", texts=["-----BEGIN PRIVATE KEY-----", "sk-abcdefghijklmnopqrstuvwxyz", "pwd=Ab1!", "secret: abcdefghijklmnop",
                       "clientsecret=abcdefgh12345678", "a@b.co", "a@b.local", "+1 (555) 123-4567", "1234 5678 9012 3",
                       "12345678901234567890", "plain words", "pass word: x", "contrasena: ab12", "Password:{x}1"])

# ---- replies, reading, listing
reply(T0 + 100, tid(1), "hermes", "co-read, see Fern Procedures", viewer="hermes@Hermes Cortex")
reply(T0 + 101, tid(1), "claude", "thanks", viewer="claude@Claude Cortex")
reply(T0 + 102, tid(4), "claude", "an agent may reply under whats-new")
reply(T0 + 103, "nope", "claude", "no such thread")
reply(T0 + 103, tid(1), "owner", "an agent signing owner", agent=True)
reply(T0 + 103, tid(1), "owner", "the owner replies", agent=False)
reply(T0 + 103, tid(1), "claude", "")
op("get", T0 + 104, id=tid(1), viewer=None)
op("get", T0 + 104, id=tid(1), viewer="codex@Claude Cortex")
op("get", T0 + 104, id="nope", viewer="codex@Claude Cortex")
op("listing", T0 + 105, category=None)
op("listing", T0 + 105, category="general")
op("listing", T0 + 105, category="question")
op("listing", T0 + 105, category="")
op("listing", T0 + 105, category="whats-new")
op("unseen", T0 + 106, viewer="codex@Claude Cortex", limit=2)
op("unseen", T0 + 106, viewer="codex@Claude Cortex", limit=2)
op("unseen", T0 + 106, viewer="codex@Claude Cortex", limit=5)
op("unseen", T0 + 106, viewer="codex@Claude Cortex", limit=5)
op("unseen", T0 + 106, viewer="claude@Claude Cortex", limit=5)

# ---- the owner alone closes and deletes
op("close", T0 + 110, id=tid(2), who="claude", closed=True)
op("close", T0 + 111, id=tid(2), who="owner", closed=True)
op("close", T0 + 111, id="nope", who="owner", closed=True)
reply(T0 + 112, tid(2), "claude", "a closed thread takes no reply")
op("unseen", T0 + 113, viewer="late@Claude Cortex", limit=9)
op("close", T0 + 114, id=tid(2), who="owner", closed=False)
reply(T0 + 115, tid(2), "claude", "reopened, so it does")
op("delete", T0 + 116, id=tid(1), who="claude", post=None)
op("delete", T0 + 116, id=tid(1), who="owner", post=1)
op("delete", T0 + 116, id=tid(1), who="owner", post=99)
op("delete", T0 + 116, id=tid(1), who="owner", post=2)
op("delete", T0 + 116, id="nope", who="owner", post=None)
op("delete", T0 + 117, id=tid(3), who="owner", post=None)
op("get", T0 + 118, id=tid(3), viewer="claude@Claude Cortex")
op("reload")
op("listing", T0 + 119, category=None)
op("unseen", T0 + 120, viewer="claude@Claude Cortex", limit=5)

# ---- a closed thread ages out after 90 days
op("close", T0 + 130, id=tid(5), who="owner", closed=True)
op("listing", T0 + 130 + 90 * 86400 - 1, category=None)
op("listing", T0 + 130 + 90 * 86400 + 1, category=None)
op("reload")
op("unseen", T0 + 130 + 90 * 86400 + 2, viewer="claude@Claude Cortex", limit=9)

# ---- the rate limit: ten an hour per agent, the owner is free
base = T0 + 200000
for i in range(11):
    create(base + i, "spammer", "general", f"spam {i}", f"post {i}")
reply(base + 20, tid(2), "spammer", "still limited")
reply(base + 30, tid(2), "other", "another agent is not")
create(base + 3599, "spammer", "general", "spam later", "the window is an hour")
create(base + 3601, "spammer", "general", "spam much later", "the first one has left the window")
for i in range(3):
    create(base + 4000 + i, "owner", "general", f"owner {i}", "the owner is not limited", agent=False)

# ---- a thread holds 100 posts; the forum 200 threads
for i in range(101):
    reply(base + 10000 + i, tid(2), f"talker{i % 20}", f"post {i}", agent=False)
op("get", base + 10200, id=tid(2), viewer="claude@Claude Cortex")
for i in range(205):
    create(base + 20000 + i, f"filler{i}", "general", f"filler {i}", "fill", agent=False)
op("listing", base + 21000, category="general")
op("reload")
op("unseen", base + 21001, viewer="new@Claude Cortex", limit=5)

# ---- helpers the brief uses
op("agent_key", by="tester", vault="Claude Cortex")
op("agent_key", by=None, vault="Claude Cortex")
op("agent_key", by="", vault="Claude Cortex")
op("line", news={"id": "0000000a", "category": "question", "title": "T", "author": "a", "text": "short  text\nwith\twhite"})
op("line", news={"id": "0000000a", "category": "question", "title": "T", "author": "a", "text": "x" * 110})
op("line", news={"id": "0000000a", "category": "question", "title": "T", "author": "a", "text": "x" * 111})
op("line", news={"id": "0000000a", "category": "question", "title": "T", "author": "a", "text": ""})


class Ids:
    """What secrets.token_hex(4) is made to say: counting ids, so the Rust replay can say the same."""
    def __init__(self):
        self.n = 0

    def token_hex(self, k):
        self.n += 1
        return f"{self.n:08x}"


def run():
    tmp = Path(tempfile.mkdtemp(prefix="forum-golden-"))
    try:
        path = tmp / "data" / "forum.json"
        clock = {"now": T0}
        hub_forum.secrets = Ids()
        store = hub_forum.Store(path, clock=lambda: clock["now"])
        out = []
        for o in OPS:
            o = dict(o)
            if "now" in o:
                clock["now"] = o["now"]
            kind = o["op"]
            try:
                if kind == "create":
                    r = store.create(o["author"], o["category"], o["title"], o["text"], o["vault"], agent=o["agent"],
                                     viewer=o["viewer"], key=o["key"])
                elif kind == "reply":
                    r = store.reply(o["id"], o["author"], o["text"], agent=o["agent"], viewer=o["viewer"])
                elif kind == "get":
                    r = store.get(o["id"], o["viewer"])
                elif kind == "listing":
                    r = store.listing(o["category"])
                elif kind == "unseen":
                    new, more = store.unseen(o["viewer"], o["limit"])
                    r = {"new": new, "more": more}
                elif kind == "close":
                    r = store.close(o["id"], o["who"], o["closed"])
                elif kind == "delete":
                    r = store.delete(o["id"], o["who"], o["post"])
                elif kind == "sensitive":
                    r = [hub_forum.sensitive(t) for t in o["texts"]]
                elif kind == "agent_key":
                    r = hub_forum.agent_key(o["by"], o["vault"])
                elif kind == "line":
                    r = hub_forum.line(o["news"])
                elif kind == "reload":
                    store = hub_forum.Store(path, clock=lambda: clock["now"])
                    r = None
                else:
                    raise SystemExit(f"unknown op {kind}")
                res = {"ok": r}
            except KeyError as e:
                res = {"err": ["KeyError", e.args[0]]}
            except PermissionError as e:
                res = {"err": ["PermissionError", str(e)]}
            except hub_forum.ForumError as e:
                res = {"err": ["ForumError", str(e)]}
            o["expect"] = res
            o["file"] = path.read_text(encoding="utf-8") if path.is_file() else None
            out.append(o)
        return out
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ops = run()
    OUT.write_text(json.dumps({
        "note": "generated by rust/tools/gen_golden_forum.py from scripts/hub_forum.py; each op carries Python's result "
                "and the forum.json it left on disk", "t0": T0, "ops": ops}, ensure_ascii=False, indent=1) + "\n",
        encoding="utf-8", newline="\n")
    print(f"{len(ops)} ops -> {OUT}")


if __name__ == "__main__":
    main()
