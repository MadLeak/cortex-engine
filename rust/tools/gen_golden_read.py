"""Golden fixture for `read` (`cmd_read`): a scripted scenario with brain_core on temp COPIES of examples/fern-cortex and
examples/kitchen-cortex (never inside examples/); for each case it stores the steps that set it up, the call, what it
printed, the exit code and the bytes of every state file it changed (sessions, tokens_read.json, usage.jsonl). The Rust
test (`crates/cortex-index/tests/read_golden.rs`) replays each case on a fresh copy and compares exactly.

Determinism: brain_core's clock is a shim at a fixed instant; Rust gets the same one through CORTEX_FAKE_NOW (test-clock
feature, tests only). Sessions are written by each engine's own `Sessions.save`, so their serialisation is compared too.
Usage: python rust/tools/gen_golden_read.py
"""
import contextlib
import datetime as real_dt
import io
import json
import os
import re
import shutil
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b  # noqa: E402

NOW = "2026-11-20T10:30:00"
FAKE = real_dt.datetime.fromisoformat(NOW)


class _Date(real_dt.date):
    @classmethod
    def today(cls):
        return cls(FAKE.year, FAKE.month, FAKE.day)


class _DateTime(real_dt.datetime):
    @classmethod
    def now(cls, tz=None):
        return cls(FAKE.year, FAKE.month, FAKE.day, FAKE.hour, FAKE.minute, FAKE.second)


class _Shim:
    date, datetime = _Date, _DateTime

    def __getattr__(self, name):
        return getattr(real_dt, name)


b.dt = _Shim()
b.time.time = lambda: FAKE.timestamp()
KEEP = ("_brain/state/usage.jsonl", "_brain/state/tokens_read.json")
LONG = "".join((f"Line {i} says copper tape on the bed edge keeps slugs off, checked weekly." if i % 9 == 0 else f"Line {i} is about compost, mulch and the weather in early spring.") + "\n\n" for i in range(40))
NOTE = ("---\nid: 20261101-090000-aaaaaaaa\nlayer: 3\ntype: fact\nsummary: \"Long note for excerpts.\"\nup: \"[[Slugs are the main pest]]\"\n"
        "aliases: [Tape guide]\nstatus: provisional\nlearned_by: tester\nexternal: []\ncreated: 2026-11-01\nupdated: 2026-11-01\nreviewed:\n---\n\n"
        "## Idea\n" + LONG)


def snapshot(root):
    out = {}
    for p in sorted(Path(root).rglob("*")):
        if not p.is_file():
            continue
        rel = p.relative_to(root).as_posix()
        if rel.startswith("_brain/state/sessions/") or rel in KEEP:
            out[rel] = p.read_bytes().decode("utf-8").replace("\r\n", "\n")
    return out


def sess(sid, **kw):
    d = {"mode": "normal", "created": NOW, "queries": 1, "query_bodies": 0, "total_bodies": 0, "visited": [], "credited": False}
    d.update(kw)
    return {"session": {"sid": sid, "data": d}}


def run_step(root, st):
    if "write" in st:
        p = Path(root) / st["write"]
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(st["text"], encoding="utf-8", newline="\n")
    elif "session" in st:
        b.Sessions(b.Vault(root)).save(st["session"]["sid"], st["session"]["data"])
    elif "read" in st:
        run_read(root, st["read"])
    else:
        raise ValueError(st)


def run_read(root, c):
    v = b.Vault(root)
    a = SimpleNamespace(title=c["title"], session=c.get("session"), by=c.get("by"), cold=c.get("cold"), full=c.get("full", False))
    out, err = io.StringIO(), ""
    try:
        with contextlib.redirect_stdout(out):
            code = b.cmd_read(v, a)
    except b.BrainError as e:
        code, err = e.code, str(e)
    return {"out": out.getvalue(), "err": err, "code": code}


def cases():
    out = []

    def add(name, call, steps=None, vault="fern-cortex"):
        out.append({"name": name, "vault": vault, "steps": steps or [], "call": call})

    S = "s20261120-103000-aaaa"
    long_note = [{"write": "Pests/Slugs are the main pest/Tape guide long.md", "text": NOTE.replace("aliases: [Tape guide]", "aliases: [Tape guide]")}]
    add("read_plain", {"title": "Water before 9 am", "session": S}, [sess(S)])
    add("read_by_alias_and_case", {"title": "TAPE GUIDE", "session": S}, long_note + [sess(S)])
    add("read_with_query_excerpt", {"title": "Tape guide long", "session": S}, long_note + [sess(S, query="copper tape")])
    add("read_full_flag_ignores_query", {"title": "Tape guide long", "session": S, "full": True}, long_note + [sess(S, query="copper tape")])
    add("read_again_is_refused", {"title": "Tape guide long", "session": S}, long_note + [sess(S, query="copper tape"), {"read": {"title": "Tape guide long", "session": S}}])
    add("read_full_after_excerpt", {"title": "Tape guide long", "session": S, "full": True},
        long_note + [sess(S, query="copper tape"), {"read": {"title": "Tape guide long", "session": S}}])
    add("read_full_after_full_is_refused", {"title": "Tape guide long", "session": S, "full": True},
        long_note + [sess(S), {"read": {"title": "Tape guide long", "session": S, "full": True}}])
    add("read_query_budget_spent", {"title": "Soil pH is 6.4", "session": S}, [sess(S, query_bodies=5, total_bodies=5)])
    add("read_session_budget_spent", {"title": "Soil pH is 6.4", "session": S}, [sess(S, query_bodies=0, total_bodies=20)])
    add("read_quick_mode_budget", {"title": "Soil pH is 6.4", "session": S}, [sess(S, mode="quick"), {"read": {"title": "Water before 9 am", "session": S}}])
    add("read_unknown_session", {"title": "Soil pH is 6.4", "session": "s00000000-000000-0000"})
    add("read_bad_session_name", {"title": "Soil pH is 6.4", "session": "../x"})
    add("read_no_such_node", {"title": "Nothing here", "session": S}, [sess(S)])
    add("read_typo_hint", {"title": "Soil pH is 6.5", "session": S}, [sess(S)])
    add("read_domain_note", {"title": "Pests", "session": S}, [sess(S)])
    add("read_kitchen", {"title": "Green tomatoes become chutney", "session": S}, [sess(S)], "kitchen-cortex")
    add("read_auto_session", {"title": "Water before 9 am", "by": "tester"})
    add("read_auto_session_twice", {"title": "Soil pH is 6.4", "by": "tester"}, [{"read": {"title": "Water before 9 am", "by": "tester"}}])
    add("read_auto_session_no_by", {"title": "Water before 9 am"})
    cold = [{"write": "_inbox/Stray idea.md", "text": "A loose thought about hose washers.\n"},
            {"write": "_archive/Old frost note.md", "text": "---\nsummary: an archived frost note\nup: \"[[Garden Plot]]\"\nstatus: obsolete\n---\n\nFrost came early in 2019.\n"},
            {"write": "_log/2026-11.md", "text": "log line\n"}, {"write": "_sources/Paper.md", "text": "---\nlayer: 2\nsummary: a source\n---\n\ntext\n"}]
    add("read_cold_without_reason", {"title": "Stray idea", "session": S}, cold + [sess(S)])
    add("read_cold_empty_reason", {"title": "Stray idea", "session": S, "cold": ""}, cold + [sess(S)])
    add("read_cold_inbox", {"title": "Stray idea", "session": S, "cold": "old capture"}, cold + [sess(S)])
    add("read_cold_archive_with_up", {"title": "Old frost note", "session": S, "cold": "history"}, cold + [sess(S)])
    add("read_cold_log", {"title": "2026-11", "session": S, "cold": "x"}, cold + [sess(S)])
    add("read_cold_source_keeps_its_layer", {"title": "Paper", "session": S, "cold": "x"}, cold + [sess(S)])
    add("read_cold_twice", {"title": "Stray idea", "session": S, "cold": "x"}, cold + [sess(S), {"read": {"title": "Stray idea", "session": S, "cold": "x"}}])
    add("read_root_file_by_title", {"title": "MAP", "session": S, "cold": "x"}, [sess(S)])
    add("read_root_file_without_reason", {"title": "MAP", "session": S}, [sess(S)])
    add("read_cold_and_net_same_title_prefers_net", {"title": "Soil pH is 6.4", "session": S}, [{"write": "_inbox/Soil pH is 6.4.md", "text": "x\n"}, sess(S)])
    return out


def main():
    global FAKE
    cases_out = []
    tmp = Path(tempfile.mkdtemp(prefix="gen-read-"))
    try:
        for case in cases():
            FAKE = real_dt.datetime.fromisoformat(NOW)
            root = tmp / case["vault"]
            if root.exists():
                shutil.rmtree(root)
            shutil.copytree(Path(ROOT) / "examples" / case["vault"], root)
            for st in case["steps"]:
                run_step(root, st)
            before = snapshot(root)
            res = run_read(root, case["call"])
            after = snapshot(root)
            changed = {k: v for k, v in after.items() if before.get(k) != v}
            sid = lambda t: re.sub(r"s20261120-103000-[0-9a-f]{4}", "s20261120-103000-xxxx", t)  # noqa: E731
            res["out"] = sid(res["out"])
            cases_out.append({**case, "result": res, "changed": {sid(k): sid(v) for k, v in changed.items()}})
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    out = Path(HERE).parent / "fixtures" / "golden" / "read.json"
    out.write_text(json.dumps({"now": NOW, "cases": cases_out}, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    print(f"{len(cases_out)} cases -> {out}")


if __name__ == "__main__":
    main()
