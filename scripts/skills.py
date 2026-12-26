#!/usr/bin/env python3
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
"""Skill builder: a skill kept as notes in a vault, written as the folder an agent installs.

    python3 scripts/skills.py list   <vault>
    python3 scripts/skills.py check  <vault> [<skill>]      its notes, its files' hashes and its files' tests
    python3 scripts/skills.py build  <vault> <skill> --target claude-code --out DIR [--split] [--dry-run]
    python3 scripts/skills.py export <pack> --target claude-code --out DIR [--split] [--dry-run]

Targets: claude-code, codex, hermes, antigravity, agents-md (any agent that reads an instruction file but has no skills).

build writes DIR/<skill>/: SKILL.md (the skill's synthesis and its `core` parts), references/<part>.md for each
`on-demand` part, the files its notes seal, and BUILD.json (the notes and files it came from). --split writes each
on-demand part as a hidden skill of its own instead of a reference. export does the same from a pack as it ships, with
nothing a vault learned: use it to give a skill to someone else.

The same notes always give the same bytes. A provisional or obsolete note is never built. A folder that was not built
here, or a built file someone changed, is never overwritten. No model is involved. Standard library only; Python 3.10+.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import packs
from packs import ARTIFACT_KEYS, REPO, core

TARGETS = ("claude-code", "codex", "hermes", "antigravity", "agents-md")
BUILT = "BUILD.json"
MAX_NAME, MAX_DESCRIPTION = 64, 1024   # the Agent Skills standard (agentskills.io/specification)
KEPT_OUT = {"connections", "evidence"}   # for who curates the note, not for who follows the skill


# ---------------------------------------------------------------- the skill in the graph
class Skill:
    """One skill's notes: its L1, its parts (L2) in order and, under each, its details."""

    def __init__(self, v, top):
        self.v, self.top, self.name = v, top, str(top.fm["skill"])
        self.skipped: list = []
        self.parts = self.children(top)
        self.notes = [top] + [n for p in self.parts for n in self.branch(p)]

    def children(self, n) -> list:
        """The notes under this one, in the order it lists them."""
        listed = [core.norm(m.group(1)) for line in packs.split_sections(n.body)[1] for m in [core.LINK_RE.search(line)] if m]
        kids = [m for m in self.v.net.values() if m.up and core.norm(m.up) == n.k]
        kids.sort(key=lambda m: (listed.index(m.k) if m.k in listed else len(listed), m.title))
        out = []
        for m in kids:
            if m.status in ("provisional", "obsolete"):
                if m not in self.skipped:
                    self.skipped.append(m)
            else:
                out.append(m)
        return out

    def branch(self, n) -> list:
        return [n] + [m for c in self.children(n) for m in self.branch(c)]

    @property
    def core_parts(self) -> list:
        return [p for p in self.parts if p.fm.get("skill_load") == "core"]

    @property
    def other_parts(self) -> list:
        return [p for p in self.parts if p.fm.get("skill_load") != "core"]

    def short(self, n) -> str:
        """A title without the skill's own name in front, which only keeps titles unique in a vault."""
        prefix = self.top.title + " "
        return n.title[len(prefix):] if n.title.startswith(prefix) and len(n.title) > len(prefix) else n.title

    def slug(self, n) -> str:
        return re.sub(r"[^a-z0-9]+", "-", core.norm(self.short(n))).strip("-")

    def errors(self) -> list[str]:
        out = [f"{n.title}: {e}" for n in self.notes for e in core.skill_errors(self.v, n)]
        fm = self.top.fm
        if not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", self.name) or len(self.name) > MAX_NAME:
            out.append(f"{self.top.title}: the name of a skill is at most {MAX_NAME} lowercase letters, digits and single hyphens")
        if len(str(fm.get("skill_description") or "")) > MAX_DESCRIPTION:
            out.append(f"{self.top.title}: skill_description is over {MAX_DESCRIPTION} characters")
        slugs = [self.slug(p) for p in self.parts]
        out += [f"{p.title}: its file name is empty or the same as another part's" for p, s in zip(self.parts, slugs)
                if not s or slugs.count(s) > 1]
        base = f"{core.SKILL_FILES}/{self.name}/"
        out += [f"{n.title}: {p} is another skill's file" for n in self.notes for p, _ in entries(n) if not p.startswith(base)]
        return out

    def files(self) -> dict[str, bytes]:
        """{path in the built folder: bytes} of every file the notes seal."""
        base = f"{core.SKILL_FILES}/{self.name}/"
        return {p[len(base):]: (self.v.root / p).read_bytes().replace(b"\r\n", b"\n") for n in self.notes for p, _ in entries(n)}


def entries(n, keys=ARTIFACT_KEYS) -> list[tuple[str, str]]:
    return [(str(e).split()[0], k) for k in keys for e in (n.fm.get(k) or [])]


def find(v) -> dict[str, Skill]:
    return {s.name: s for s in (Skill(v, n) for n in sorted(v.net.values(), key=lambda n: n.title) if n.fm.get("skill"))}


def one(v, name: str) -> Skill:
    skills = find(v)
    if name not in skills:
        raise core.BrainError(f"no skill {name} in this vault; there are: {', '.join(skills) or 'none'}")
    return skills[name]


# ---------------------------------------------------------------- text
def sections(body: str, layer: int) -> list[str]:
    """A note's own text, section by section, without its child list, its synapses and its evidence."""
    drop = KEPT_OUT | {core.norm(core.child_section(layer))}
    out, cur, keep = [], [], True
    for line in core.COMMENT_RE.sub("", body).replace("\r\n", "\n").split("\n"):
        m = re.match(r"^##\s+(.+?)\s*$", line)
        if m:
            out.append("\n".join(cur).strip())
            cur, keep = [], core.norm(m.group(1)) not in drop
        elif keep:
            cur.append(line)
    out.append("\n".join(cur).strip())
    return [x for x in out if x]


def plain(s: Skill, text: str, where: dict[str, str]) -> str:
    """Wiki links as text: a part is named with the file that holds it, anything else by its title."""
    def link(m):
        k = core.norm(m.group(1))
        n = s.v.net.get(k)
        label = s.short(n) if n else m.group(1).strip()
        return f"{label} (`{where[k]}`)" if k in where else label
    return core.LINK_RE.sub(link, text)


def part_text(s: Skill, p, level: int, where: dict[str, str]) -> str:
    """A part and everything under it, as headings from this level down."""
    here = {k: f for k, f in where.items() if k != p.k}
    out = [f"{'#' * level} {s.short(p)}"] + sections(p.body, p.layer)
    for c in s.children(p):
        out.append(part_text(s, c, min(level + 1, 6), where))
    return plain(s, "\n\n".join(out), here)


def front(target: str, name: str, description: str, invocation: str, version: str) -> str:
    q = lambda x: json.dumps(x, ensure_ascii=False)   # noqa: E731 — a JSON string is a YAML one
    out = [f"name: {name}", f"description: {q(description)}"]
    if target == "claude-code" and invocation == "hidden":
        out.append("user-invocable: false")
    if target == "claude-code" and invocation == "user":
        out.append("disable-model-invocation: true")
    if target == "antigravity" and invocation == "hidden":
        out.append("disable-slash-command: true")
    if target == "hermes":
        out.append(f"version: {version}")
    out += ["metadata:", f"  version: {q(version)}"]
    return "---\n" + "\n".join(out) + "\n---\n"


def render(s: Skill, target: str, split: bool = False) -> dict[str, dict[str, bytes]]:
    """{folder: {path: bytes}}: the skill's folder and, when split, one more for each on-demand part."""
    errs = s.errors()
    if errs:
        raise core.BrainError(f"{s.name} cannot be built:\n  " + "\n  ".join(errs))
    fm, version = s.top.fm, str(s.top.fm["skill_version"])
    sub = {p.k: f"{s.name}-{s.slug(p)}" for p in s.other_parts}
    where = {p.k: (f"../{sub[p.k]}/SKILL.md" if split else f"references/{s.slug(p)}.md") for p in s.other_parts}
    body = [f"# {s.top.title}", *(plain(s, t, where) for t in sections(s.top.body, s.top.layer))]
    body += [part_text(s, p, 2, where) for p in s.core_parts]
    if s.other_parts:
        body.append("## Parts\n\nRead a part only when the work reaches it.\n\n| Part | What it covers | File |\n|---|---|---|\n" + "\n".join(
            f"| {s.short(p)} | {plain(s, p.summary, {}).replace('|', chr(92) + '|')} | `{where[p.k]}` |" for p in s.other_parts))
    files = s.files()
    if files:
        body.append("Paths such as `scripts/` are relative to this skill's folder.")
    text = front(target, s.name, str(fm["skill_description"]), str(fm["skill_invocation"]), version) + "\n" + "\n\n".join(body) + "\n"
    out = {s.name: {"SKILL.md": text.encode("utf-8")}}
    for p in s.other_parts:
        if split:
            desc = f"Part of the {s.name} skill: {plain(s, p.summary, {})}. Load it when that skill says so."
            note = f"This is a part of the `{s.name}` skill. Paths such as `scripts/` are relative to `../{s.name}/`."
            out[sub[p.k]] = {"SKILL.md": (front(target, sub[p.k], desc, "hidden", version) + "\n" + part_text(s, p, 1, where)
                                          + f"\n\n{note}\n").encode("utf-8")}
            if len(sub[p.k]) > MAX_NAME:
                raise core.BrainError(f"{sub[p.k]} is over {MAX_NAME} characters: build without --split")
        else:
            out[s.name][where[p.k]] = (part_text(s, p, 1, where) + "\n").encode("utf-8")
    main = out[s.name]
    if target == "codex" and fm["skill_invocation"] == "user":
        main["agents/openai.yaml"] = b"policy:\n  allow_implicit_invocation: false\n"
    if target == "agents-md":
        main["AGENTS-section.md"] = (f"## Skill: {s.name}\n\n{fm['skill_description']}\n\nWhen it applies, read `{s.name}/SKILL.md` "
                                     "and follow it. Write that path as this machine sees it.\n").encode("utf-8")
    clash = sorted(set(files) & (set(main) | {BUILT}))
    if clash:
        raise core.BrainError(f"a file of the skill has the name of a built one: {', '.join(clash)}")
    main.update(files)
    allowed = {a.lower() for a in s.v.cfg.get("allowed_addresses", {})}
    for folder, held in out.items():
        for rel, data in held.items():
            found = core.sensitive(data.decode("utf-8", "replace"), allowed)
            if found:
                raise core.BrainError(f"not built, possible {found} in {folder}/{rel}")
        held[BUILT] = (json.dumps({"skill": s.name, "version": version, "target": target, "split": sorted(sub.values()) if split else [],
                                   "notes": {n.title: packs.own_hash(n) for n in s.notes},
                                   "files": {rel: sha(data) for rel, data in sorted(held.items())}},
                                  indent=1, sort_keys=True, ensure_ascii=False) + "\n").encode("utf-8")
    return out


def sha(data: bytes) -> str:
    return hashlib.sha256(data.replace(b"\r\n", b"\n")).hexdigest()


# ---------------------------------------------------------------- the folder on disk
def plan(dest: Path, want: dict[str, bytes]) -> tuple[list[str], list[str]]:
    """(files to write, files to remove) to bring a built folder to this build; refuses what is not its own."""
    if dest.is_symlink() or (dest.exists() and not dest.is_dir()):
        raise core.BrainError(f"{dest} is not a folder of this builder")
    old: dict[str, str] = {}
    if dest.is_dir() and any(dest.iterdir()):
        try:
            old = json.loads((dest / BUILT).read_text(encoding="utf-8"))["files"]
        except (OSError, ValueError, KeyError, TypeError):
            raise core.BrainError(f"{dest} exists and was not built here: move it away first") from None
    root = dest.resolve()
    changed, write, remove = [], [], []
    for rel in sorted(set(old) | set(want)):
        p = dest / rel
        if not p.resolve().is_relative_to(root):
            raise core.BrainError(f"{dest / BUILT} names a file outside its folder: {rel}")
        have = sha(p.read_bytes()) if p.is_file() else None
        new = sha(want[rel]) if rel in want else None
        if have is not None and rel != BUILT and have not in (old.get(rel), new):
            changed.append(rel)
        elif new is None:
            remove += [rel] if have else []
        elif have != new:
            write.append(rel)
    if changed:
        raise core.BrainError(f"{dest} was changed by hand: {', '.join(changed[:8])}. Move it away, or bring the change into the notes")
    return write, remove


def write(out: Path, built: dict[str, dict[str, bytes]], dry_run: bool) -> list[str]:
    if any((d / "_brain").is_dir() for d in (out, *out.parents)):
        raise core.BrainError(f"{out} is inside a vault: a built skill is a copy and would be read as notes")
    plans = {name: plan(out / name, files) for name, files in built.items()}   # every refusal comes before any write
    lines = []
    for name, (new, gone) in plans.items():
        dest = out / name
        if not new and not gone:
            lines.append(f"{dest}: current")
            continue
        lines.append(f"{dest}: {'would write' if dry_run else 'wrote'} {len(new)} files" + (f", remove {len(gone)}" if gone else ""))
        if dry_run:
            continue
        for rel in sorted(new, key=lambda r: r == BUILT):   # the record last: a build cut short can be run again
            (dest / rel).parent.mkdir(parents=True, exist_ok=True)
            (dest / rel).write_bytes(built[name][rel])
        for rel in gone:
            (dest / rel).unlink()
    return lines


def stale_parts(out: Path, name: str, built) -> list[str]:
    """Parts an earlier --split build wrote that this one does not."""
    try:
        before = json.loads((out / name / BUILT).read_text(encoding="utf-8")).get("split", [])
    except (OSError, ValueError):
        return []
    return [f"{out / p}: no longer built, remove it yourself" for p in before if p not in built and (out / p).is_dir()]


# ---------------------------------------------------------------- commands
def listing(root: Path) -> list[str]:
    out = []
    for s in find(core.Vault(root)).values():
        bad = s.errors()
        out.append(f"{s.name} {s.top.fm.get('skill_version')} · {len(s.parts)} parts · {len(s.notes)} notes · {len({p for n in s.notes for p, _ in entries(n)})} files"
                   + (f" · {len(bad)} problems (run check)" if bad else ""))
    return out or ["no skills in this vault"]


def check(root: Path, name: str | None = None) -> tuple[bool, list[str]]:
    v, ok, out = core.Vault(root), True, []
    for s in [one(v, name)] if name else find(v).values():
        bad = s.errors()
        if not bad:   # a file that is not the one that was sealed is not run
            tests: dict[str, list[str]] = {}
            for n in s.notes:
                for t, _ in entries(n, ("artifact_tests",)):
                    tests.setdefault(t, []).extend(p for p, _ in entries(n, ("artifacts",)))
            for t, proves in sorted(tests.items()):
                err = packs.run_test(root, t)
                if err is not None:
                    bad.append(f"{t} fails; it proves {', '.join(sorted(set(proves))) or 'no file'}:\n{err}")
        ok = ok and not bad
        out.append(f"{s.name}: " + ("PASS" if not bad else "FAIL\n  " + "\n  ".join(bad)))
    return ok, out or ["no skills in this vault"]


def build(root: Path, name: str, target: str, out: Path, split: bool = False, dry_run: bool = False) -> list[str]:
    v = core.Vault(root)
    s = one(v, name)
    built = render(s, target, split)
    old = stale_parts(out, name, built)
    lines = write(out, built, dry_run) + old
    shipped = {r["id"]: r["sha"] for rec in packs.read_lock(v).values() for r in rec["notes"].values()}
    own = [n.title for n in s.notes if shipped.get(n.key) != packs.own_hash(n)]
    if own and shipped:
        lines.append("includes text written in this cortex (export gives the pack alone): " + "; ".join(own))
    if s.skipped:
        lines.append("left out, not confirmed yet or obsolete: " + "; ".join(n.title for n in s.skipped))
    return lines


def export(name: str, target: str, out: Path, split: bool = False, dry_run: bool = False) -> list[str]:
    """A pack as it ships, built through a vault made for it and thrown away."""
    packs.with_required([name], packs.load_packs())
    with tempfile.TemporaryDirectory(prefix="cortex-skill-") as tmp:
        root = Path(tmp) / "vault"
        shutil.copytree(REPO / "template-vault", root, ignore=shutil.ignore_patterns("state", "__pycache__"))
        packs.install(root, [name])
        if name not in find(core.Vault(root)):
            raise core.BrainError(f"the pack {name} holds no skill to build")
        return build(root, name, target, out, split, dry_run)


def main(argv=None) -> int:
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8")
        except (AttributeError, ValueError):
            pass
    ap = argparse.ArgumentParser(prog="skills.py", description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("list", help="the skills a vault holds").add_argument("vault")
    p = sub.add_parser("check", help="a skill's notes, hashes and tests")
    p.add_argument("vault")
    p.add_argument("skill", nargs="?")
    for name, text in (("build", "write a vault's skill as a folder"), ("export", "write a shipped pack's skill as a folder")):
        p = sub.add_parser(name, help=text)
        if name == "build":
            p.add_argument("vault")
        p.add_argument("skill")
        p.add_argument("--target", choices=TARGETS, required=True)
        p.add_argument("--out", required=True, help="the folder that will hold the skill's folder")
        p.add_argument("--split", action="store_true", help="each on-demand part as a hidden skill of its own")
        p.add_argument("--dry-run", action="store_true")
    a = ap.parse_args(argv)
    ok = True
    try:
        if a.cmd == "export":
            lines = export(a.skill, a.target, Path(a.out).expanduser().resolve(), a.split, a.dry_run)
        else:
            root = Path(a.vault).expanduser().resolve()
            packs.vault_engine(root)
            if a.cmd == "list":
                lines = listing(root)
            elif a.cmd == "check":
                ok, lines = check(root, a.skill)
            else:
                lines = build(root, a.skill, a.target, Path(a.out).expanduser().resolve(), a.split, a.dry_run)
    except (core.BrainError, subprocess.TimeoutExpired) as e:
        print(f"✖ {e}", file=sys.stderr)
        return 1
    print("\n".join(lines))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
