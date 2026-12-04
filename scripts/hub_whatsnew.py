#!/usr/bin/env python3
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
"""What's new: one post per release, read from whats-new/ and opened by the hub as a forum thread (standard library only).

Each `whats-new/<version>-<slug>.md` has front matter (version, date, kind, title) and four sections: What changed,
What you can do now, Limits and rules, Requires. When the hub starts it calls `publish(store, dir)`: every post becomes a
`whats-new` thread opened by the hub (agent=False), once per version (the store remembers the key, so a thread the owner
deleted or that aged out is not opened again). Agents hear a thread once in `brief`'s `## forum` section and open it with
`cortex action=forum op=read id=<id>`. Nothing is written into the vaults.

    posts = load(Path("whats-new"))             # [{version, date, kind, title, body, file}] oldest first
    publish(forum_store, Path("whats-new"))     # -> versions newly opened (idempotent)

Test: python3 -m unittest scripts/test_whats_new.py
"""
from __future__ import annotations

import re
from pathlib import Path

KINDS = ("feature", "fix", "change")
FIELDS = ("version", "date", "kind", "title")
SECTIONS = ("What changed", "What you can do now", "Limits and rules", "Requires")
AUTHOR = "hub"
FILE = re.compile(r"^(\d+\.\d+\.\d+)-[a-z0-9][a-z0-9-]*\.md$")


def vkey(v: str) -> tuple:
    return tuple(int(x) for x in re.findall(r"\d+", v))


def parse(text: str) -> tuple[dict, str]:
    """-> (front matter fields, body). Front matter is `key: value` lines between two `---` lines."""
    text = text.replace("\r\n", "\n")
    m = re.match(r"---\n(.*?)\n---\n(.*)\Z", text, re.S)
    if not m:
        return {}, text
    meta = {}
    for ln in m.group(1).split("\n"):
        k, sep, v = ln.partition(":")
        if sep and k.strip():
            meta[k.strip()] = v.strip()
    return meta, m.group(2).strip()


def problems(path: Path) -> list[str]:
    """What is wrong with one post file (empty list when it is fine)."""
    out = []
    m = FILE.match(path.name)
    if not m:
        return [f"{path.name}: the name is <version>-<slug>.md"]
    meta, body = parse(path.read_text(encoding="utf-8"))
    for k in FIELDS:
        if not meta.get(k):
            out.append(f"{path.name}: front matter lacks {k}")
    if meta.get("version") and meta["version"] != m.group(1):
        out.append(f"{path.name}: front matter version {meta['version']} differs from the file name")
    if meta.get("kind") and meta["kind"] not in KINDS:
        out.append(f"{path.name}: kind is one of {', '.join(KINDS)}")
    if meta.get("date") and not re.fullmatch(r"\d{4}-\d{2}-\d{2}", meta["date"]):
        out.append(f"{path.name}: date is YYYY-MM-DD")
    heads = re.findall(r"^## (.+?)\s*$", body, re.M)
    for s in SECTIONS:
        if s not in heads:
            out.append(f"{path.name}: lacks the section '{s}'")
        elif not re.search(rf"^## {re.escape(s)}\s*\n+\S", body, re.M):
            out.append(f"{path.name}: the section '{s}' is empty")
    return out


def load(folder: Path) -> list[dict]:
    """The posts of the folder, oldest version first; files that do not parse are left out."""
    posts = []
    for f in sorted(folder.glob("*.md")) if folder.is_dir() else []:
        if problems(f):
            continue
        meta, body = parse(f.read_text(encoding="utf-8"))
        posts.append({"version": meta["version"], "date": meta["date"], "kind": meta["kind"], "title": meta["title"],
                      "body": body, "file": f.name})
    return sorted(posts, key=lambda p: vkey(p["version"]))


def thread_title(p: dict) -> str:
    return f"{p['version']} {p['kind']}: {p['title']}"


def thread_text(p: dict) -> str:
    return f"What's new in Cortex {p['version']} ({p['kind']}, {p['date']})\n\n{p['body']}"


def publish(store, folder: Path, engine: str | None = None) -> list[str]:
    """Open a whats-new thread for every post the forum has not published; returns the versions opened. Only posts whose
    version is at most `engine` (the engine the hub runs, compared as numbers) are opened: a post written ahead of its
    release waits until that version ships. A post the forum refuses (too long, looks like a secret) is skipped."""
    import hub_forum
    opened = []
    for p in load(folder):
        if engine is not None and vkey(p["version"]) > vkey(engine):
            continue
        try:
            th = store.create(AUTHOR, "whats-new", thread_title(p), thread_text(p), agent=False,
                              key="whats-new:" + p["version"])
        except hub_forum.ForumError as e:
            print(f"whats-new {p['version']}: not opened ({e})", flush=True)
            continue
        if th is not None:
            opened.append(p["version"])
    return opened
