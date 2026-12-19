#!/usr/bin/env python3
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
"""Skill packs: a skill shipped with the engine as notes and files, installed into a vault's Skills region.

    python3 scripts/packs.py list
    python3 scripts/packs.py install <vault> <pack>...      with the packs each one requires
    python3 scripts/packs.py status  <vault>                installed, edited here, missing, behind
    python3 scripts/packs.py update  <vault> [<pack>...] [--dry-run]
    python3 scripts/packs.py seal    <vault> <_attachments/skills/...>   run a file's tests, then record its new hash

A pack is packs/<name>/: pack.json, nodes/ (notes laid out as the vault lays them) and attachments/ (the code, copied to
_attachments/skills/<name>/). What was installed is recorded in the vault's _brain/packs.json: for each note its id and
the hash of the pack's own text, for each file its hash. An update replaces what nobody changed here; what was edited
here is kept, and the newer text waits in _inbox for the curator. Nothing is deleted and nothing is committed.
No model is involved. Standard library only; Python 3.10+.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path, PurePosixPath

REPO = Path(__file__).resolve().parents[1]
PACKS = REPO / "packs"
sys.path.insert(0, str(REPO / "template-vault" / "_brain" / "scripts"))
import brain_core as core  # noqa: E402

LOCK_FILE = Path("_brain") / "packs.json"
OWN_KEYS = ("type", "summary", "skill", "skill_version", "skill_invocation", "skill_description", "skill_load")
ARTIFACT_KEYS = ("artifacts", "artifact_tests")


def vkey(v: str) -> tuple:
    return tuple(int(x) for x in re.findall(r"\d+", str(v)))


class Pack:
    def __init__(self, folder: Path):
        self.folder = folder
        meta = json.loads((folder / "pack.json").read_text(encoding="utf-8"))
        self.name, self.version, self.engine = meta["name"], meta["version"], meta["engine"]
        self.summary, self.requires, self.starter = meta["summary"], meta["requires"], meta["starter"]
        base = folder / "nodes"
        nodes = [core.read_node(base, p.relative_to(base)) for p in sorted(base.rglob("*.md"))]
        order = {t: i for i, t in enumerate(meta.get("order", []))}   # how a parent lists its children; the rest by title
        self.nodes = {n.title: n for n in sorted(nodes, key=lambda n: (
            n.layer, len(n.path.parts), order.get(n.title, len(order)), n.title))}   # parents first
        src = folder / "attachments"
        self.files = {f"{core.SKILL_FILES}/{self.name}/{p.relative_to(src).as_posix()}": p
                      for p in sorted(src.rglob("*")) if p.is_file() and "__pycache__" not in p.parts} if src.is_dir() else {}

    @property
    def tag(self) -> str:
        return f"{self.name}@{self.version}"


def load_packs() -> dict[str, Pack]:
    return {p.parent.name: Pack(p.parent) for p in sorted(PACKS.glob("*/pack.json"))}


def with_required(names, packs: dict[str, Pack]) -> list[Pack]:
    """The packs asked for and those they require, each after what it needs."""
    out: list[Pack] = []

    def add(name: str) -> None:
        if name not in packs:
            raise core.BrainError(f"no pack {name}; there are: {', '.join(packs) or 'none'}")
        if packs[name] not in out:
            for r in packs[name].requires:
                add(r)
            out.append(packs[name])
    for n in names:
        add(n)
    return out


def starters() -> list[str]:
    return [p.name for p in load_packs().values() if p.starter]


# ---------------------------------------------------------------- what a note holds that is the pack's own
def split_sections(body: str) -> tuple[str, list[str], list[str]]:
    """(the note's own text, the lines of its child list, the lines of its Connections). Children and synapses grow
    with use, so they never count as an edit of the pack's text."""
    own, kids, conns, where = [], [], [], None
    child = {core.norm(s) for s in core.CHILD_SECTION.values()}
    for line in body.replace("\r\n", "\n").split("\n"):
        m = re.match(r"^##\s+(.+?)\s*$", line)
        if m:
            t = core.norm(m.group(1))
            where = kids if t in child else conns if t == "connections" else None
            if where is not None:
                continue
        (own if where is None else where).append(line)
    keep = lambda lines: [x for x in lines if x.strip() and not x.lstrip().startswith("%%")]   # noqa: E731
    return re.sub(r"\n{3,}", "\n\n", "\n".join(own)).strip(), keep(kids), keep(conns)


def own_hash(n) -> str:
    own = {k: n.fm.get(k) for k in OWN_KEYS if n.fm.get(k) is not None}
    text = json.dumps(own, sort_keys=True, ensure_ascii=False) + "\n" + split_sections(n.body)[0]
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def join_body(layer: int, own: str, kids: list[str], conns: list[str]) -> str:
    out = "\n" + own + "\n"
    if core.CHILD_SECTION.get(layer):
        out += f"\n## {core.CHILD_SECTION[layer]}\n" + "".join(x + "\n" for x in kids)
    return out + "\n## Connections\n" + "".join(x + "\n" for x in conns)


def sealed(entries, digests: dict[str, str]) -> list[str]:
    return [f"{p} {digests[p]}" for p in (str(e).split()[0] for e in entries)]


def target_of(line: str) -> str:
    m = core.LINK_RE.search(line)
    return core.norm(m.group(1)) if m else line


# ---------------------------------------------------------------- the vault's record
def read_lock(v) -> dict:
    p = v.root / LOCK_FILE
    return json.loads(p.read_text(encoding="utf-8")) if p.is_file() else {}


def write_lock(v, lock: dict) -> None:
    core.write_atomic(v.root / LOCK_FILE, json.dumps(lock, indent=1, sort_keys=True, ensure_ascii=False) + "\n", durable=True)


def vault_engine(root: Path) -> str:
    try:
        m = re.search(r'^VERSION = "([^"]+)"', (root / "_brain/scripts/brain_core.py").read_text(encoding="utf-8"), re.M)
    except OSError:
        m = None
    if not m:
        raise core.BrainError(f"{root} is not a vault (no _brain/scripts/brain_core.py)")
    return m.group(1)


def check_engine(root: Path, packs: list[Pack]) -> None:
    have = vault_engine(root)
    for p in packs:
        if vkey(have) < vkey(p.engine):
            raise core.BrainError(f"{p.tag} needs engine {p.engine}; this vault runs {have}: run scripts/upgrade_engine.py first")


class Undo:
    """The files a command touched, as they were: a command that fails halfway leaves the vault as it found it."""

    def __init__(self, root: Path):
        self.root, self.was = root, {}

    def keep(self, rel) -> Path:
        p = self.root / rel
        if p not in self.was:
            self.was[p] = p.read_bytes() if p.is_file() else None
        return p

    def restore(self) -> None:
        for p, data in self.was.items():
            if data is not None:
                p.write_bytes(data)
                continue
            p.unlink(missing_ok=True)
            for d in p.parents:
                if d == self.root or not d.is_dir() or any(d.iterdir()):
                    break
                d.rmdir()


def guarded(root: Path, work):
    """Runs work(vault, undo) under the vault's lock; undone when it fails or leaves a lint error that was not there."""
    v = core.Vault(root)
    undo = Undo(v.root)
    with v.lock():
        v = core.Vault(root)
        before = {x for x in core.audit(v, warnings=False)}
        try:
            result = work(v, undo)
            new = [x for x in core.audit(core.Vault(root), warnings=False) if x not in before]
            if new:
                raise core.BrainError("undone, it would leave lint errors: " + "; ".join(f"{p}: {m}" for _, p, m in new[:5]))
            return result
        except BaseException:
            undo.restore()
            raise


def copy_file(src: Path, undo: Undo, rel: str) -> str:
    dest = undo.keep(rel)
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_bytes(src.read_bytes().replace(b"\r\n", b"\n"))
    return core.artifact_digest(dest)


def write_note(v, undo: Undo, n) -> None:
    undo.keep(n.path)
    core.save_node(v.root, n, touch=False)


def add_note(v, undo: Undo, pack: Pack, src, parent, digests: dict[str, str]) -> dict:
    """One pack note into the graph, under its parent; returns its record."""
    own, _, conns = split_sections(src.body)
    core.validate_title(v, src.title)
    core.validate_parent(src.layer, parent)
    fm = {"id": core.new_id(), "layer": src.layer, "type": src.type, "summary": src.summary,
          "up": f"[[{parent.title if parent else 'MAP'}]]", "aliases": src.aliases, "status": "seed", "source": f"pack {pack.tag}",
          "external": [], "created": core.today(), "updated": core.today(), "reviewed": None}
    fm.update({k: src.fm[k] for k in OWN_KEYS if k in src.fm and k not in fm})
    fm.update({k: sealed(src.fm[k], digests) for k in ARTIFACT_KEYS if k in src.fm})
    fm["pack"] = pack.tag
    n = core.Node(core.expected_path(src.layer, src.title, parent), src.title, fm, join_body(src.layer, own, [], conns), [])
    write_note(v, undo, n)
    v.net[n.k] = n
    v.titles.setdefault(n.k, []).append(n.path)
    if parent:
        parent.body = core.add_to_section(parent.body, core.child_section(parent.layer), f"- [[{n.title}]] — {n.summary}")
        write_note(v, undo, parent)
    return {"id": fm["id"], "sha": own_hash(n)}


# ---------------------------------------------------------------- commands
def install(root: Path, names) -> list[str]:
    wanted = with_required(names, load_packs())
    check_engine(root, wanted)

    def work(v, undo):
        lock, out = read_lock(v), []
        todo = [p for p in wanted if p.name not in lock]
        out += [f"{p.name} {lock[p.name]['version']} is already installed (update brings it forward)" for p in wanted if p.name in lock]
        # every clash is said before anything is written
        clashes = [f'a note named "{t}"' for p in todo for t in p.nodes if core.norm(t) in v.titles]
        clashes += [f"the file {f}" for p in todo for f in p.files if (v.root / f).exists()]
        if clashes:
            raise core.BrainError("nothing installed, the vault already has " + ", ".join(clashes[:8]))
        for p in todo:
            digests = {f: copy_file(src, undo, f) for f, src in p.files.items()}
            rec = {"version": p.version, "files": digests, "notes": {}}
            for t, src in p.nodes.items():
                parent = None if core.norm(src.up) == "map" else v.node(src.up)
                rec["notes"][t] = add_note(v, undo, p, src, parent, digests)
            lock[p.name] = rec
            out.append(f"installed {p.tag}: {len(p.nodes)} notes, {len(p.files)} files")
        if todo:
            undo.keep(LOCK_FILE)
            write_lock(v, lock)
        return out
    return guarded(root, work)


def by_id(v) -> dict:
    return {n.key: n for n in v.net.values()}


def status(root: Path) -> list[str]:
    v, packs = core.Vault(root), load_packs()
    ids, out = by_id(v), []
    for name, rec in read_lock(v).items():
        p = packs.get(name)
        line = f"{name} {rec['version']}"
        if p is None:
            line += " · this engine no longer ships it"
        elif vkey(p.version) > vkey(rec["version"]):
            line += f" · {p.version} available"
        out.append(line)
        for t, r in rec["notes"].items():
            n = ids.get(r["id"])
            if n is None:
                out.append(f"  note removed here: {t}")
            elif own_hash(n) != r["sha"]:
                out.append(f"  note edited here: {n.title}")
        for f, sha in rec["files"].items():
            if not (v.root / f).is_file():
                out.append(f"  file missing: {f}")
            elif core.artifact_digest(v.root / f) != sha:
                out.append(f"  file changed here: {f}")
    return out or ["no packs installed"]


def to_inbox(v, undo: Undo, pack: Pack, label: str, why: str, text: str, lang: str = "") -> str:
    """The pack's newer text, beside the vault's own version, for the curator to settle."""
    safe = "".join("-" if c in core.FORBIDDEN else c for c in label)
    rel = Path("_inbox") / f"{core.now().strftime('%Y-%m-%d %H%M')} Pack {pack.name} {pack.version} - {safe}.md"
    fence = "`" * max(3, *(len(x) + 1 for x in re.findall(r"`{3,}", text)), 3)
    body = (f"---\ncaptured: {core.today()}\nsource: pack {pack.tag}\n---\n\n{why}\n\n{fence}{lang}\n{text.rstrip()}\n{fence}\n")
    p = undo.keep(rel)
    p.parent.mkdir(parents=True, exist_ok=True)
    core.write_atomic(p, body, durable=True)
    return rel.as_posix()


def update(root: Path, names=(), dry_run: bool = False) -> list[str]:
    packs = load_packs()
    lock = read_lock(core.Vault(root))
    for n in names:
        if n not in lock:
            raise core.BrainError(f"{n} is not installed here (install it first)")
    todo = [p for p in with_required([n for n in (names or lock) if n in packs], packs)
            if p.name in lock and vkey(p.version) > vkey(lock[p.name]["version"])]
    if not todo:
        return ["every installed pack is current"]
    check_engine(root, todo)
    missing = sorted({r for p in todo for r in p.requires if r not in lock})
    if missing:
        raise core.BrainError(f"install first: {', '.join(missing)}")

    class DryRun(Exception):
        pass

    out: list[str] = []

    def work(v, undo):
        if read_lock(v) != lock:
            raise core.BrainError("another command changed the installed packs just now; run it again")
        for p in todo:
            out.append(f"{p.name} {lock[p.name]['version']} -> {p.version}")
            update_one(v, undo, p, lock, out)
        undo.keep(LOCK_FILE)
        write_lock(v, lock)
        if dry_run:   # the whole update is made and checked, then undone
            raise DryRun
    try:
        guarded(root, work)
    except DryRun:
        out.append("dry run: nothing was changed")
    return out


def update_one(v, undo: Undo, p: Pack, lock: dict, out: list[str]) -> None:
    rec = lock[p.name]
    ids = by_id(v)
    # a note renamed here keeps its name: the pack's links follow it
    renamed = {t: ids[r["id"]].title for other in lock.values() for t, r in other["notes"].items()
               if r["id"] in ids and ids[r["id"]].title != t}
    digests: dict[str, str] = {}   # what each note must say its files hash to now
    mine: set[str] = set()         # files kept as they are here: their note keeps the hash it has, sealed or not
    for f, src in p.files.items():
        dest, want, old = v.root / f, core.artifact_digest(src), rec["files"].get(f)
        have = core.artifact_digest(dest) if dest.is_file() else None
        digests[f] = have if have is not None else want
        if have == want:
            pass
        elif want == old and have is not None:
            mine.add(f)   # changed here and the pack has nothing newer to say
        elif have is None or have == old:
            digests[f] = copy_file(src, undo, f)
            out.append(f"  file {'written' if have is None else 'updated'}: {f}")
        else:
            mine.add(f)
            where = to_inbox(v, undo, p, PurePosixPath(f).name, f"`{f}` was changed in this cortex, so it was kept. "
                             f"This is the version of {p.tag}.", src.read_text(encoding="utf-8"), src.suffix[1:])
            out.append(f"  file kept, changed here: {f} (the new one: {where})")
        rec["files"][f] = want
    for t, src in p.nodes.items():
        for a, b in renamed.items():
            src.body = core.replace_links(src.body, a, b)
        r = rec["notes"].get(t)
        if r is None:
            up = renamed.get(src.up, src.up)
            parent = None if core.norm(up) == "map" else v.node(up)
            rec["notes"][t] = add_note(v, undo, p, src, parent, digests)
            out.append(f"  note added: {t}")
            continue
        n = ids.get(r["id"])
        if n is None:
            out.append(f"  note left out, removed here: {t}")
            continue
        want, have, was_files = own_hash(src), own_hash(n), [n.fm.get(k) for k in ARTIFACT_KEYS]
        changed = False
        if want != r["sha"] and have not in (r["sha"], want):
            where = to_inbox(v, undo, p, n.title, f'The note "{n.title}" was edited in this cortex, so it was kept. '
                             f"This is the text of {p.tag}.", src.text(), "markdown")
            out.append(f"  note kept, edited here: {n.title} (the new text: {where})")
        elif want != have and have == r["sha"]:
            own, _, conns = split_sections(src.body)
            _, kids, here = split_sections(n.body)
            known = {target_of(x) for x in conns}
            n.body = join_body(n.layer, own, kids, conns + [x for x in here if target_of(x) not in known])
            old_summary = n.summary
            for k in OWN_KEYS:
                n.fm.pop(k, None)
                if src.fm.get(k) is not None:
                    n.fm[k] = src.fm[k]
            n.fm["source"] = f"pack {p.tag}"
            n.fm["reviewed"] = None
            changed = True
            out.append(f"  note updated: {n.title}")
            parent = v.parent(n)
            if parent and old_summary != n.summary:
                old_line, line = f"- [[{n.title}]] — {old_summary}", f"- [[{n.title}]] — {n.summary}"
                if old_line in parent.body:
                    parent.body = parent.body.replace(old_line, line)
                    write_note(v, undo, parent)
        held = dict(str(e).split() for k in ARTIFACT_KEYS for e in (n.fm.get(k) or []) if len(str(e).split()) == 2)
        for k in ARTIFACT_KEYS:
            n.fm.pop(k, None)
            if k in src.fm:
                n.fm[k] = sealed(src.fm[k], {**digests, **{f: held[f] for f in mine if f in held}})
        if changed or [n.fm.get(k) for k in ARTIFACT_KEYS] != was_files:
            n.fm["pack"], n.fm["updated"] = p.tag, core.today()
            write_note(v, undo, n)
        r["sha"] = want
    for t in [t for t in rec["notes"] if t not in p.nodes]:
        out.append(f"  note no longer in the pack, kept as yours: {t}")
        del rec["notes"][t]
    for f in [f for f in rec["files"] if f not in p.files]:
        out.append(f"  file no longer in the pack, kept as yours: {f}")
        del rec["files"][f]
    rec["version"] = p.version


def run_test(root: Path, rel: str) -> str | None:
    """Runs one of a skill's test files; None when it passes, otherwise the end of what it printed. This is code kept in
    the vault: it runs only because the owner or the curator asked for a seal or a check."""
    r = subprocess.run([sys.executable, "-I", "-B", str(root / rel)], cwd=root, capture_output=True, text=True,
                       encoding="utf-8", errors="replace", timeout=300)
    return (r.stderr or r.stdout).strip()[-1500:] if r.returncode else None


def seal(root: Path, path: str) -> list[str]:
    """Records a file's new hash in every note that names it, once the tests those notes name have passed."""
    rel = path.replace("\\", "/")

    def work(v, undo):
        named = [n for n in v.net.values() for k in ARTIFACT_KEYS for e in (n.fm.get(k) or []) if str(e).split()[0] == rel]
        if not named:
            raise core.BrainError(f"no note names {rel} in its artifacts")
        if not (v.root / rel).is_file():
            raise core.BrainError(f"{rel} does not exist")
        tests = sorted({str(e).split()[0] for n in named for e in (n.fm.get("artifact_tests") or [])})
        if not tests:
            raise core.BrainError(f"the note of {rel} names no tests (artifact_tests): nothing can prove the file")
        outside = [t for t in tests if not t.startswith(core.SKILL_FILES + "/") or ".." in t.split("/")]
        if outside:
            raise core.BrainError(f"not sealed, a test lies outside {core.SKILL_FILES}: {outside[0]}")
        for t in tests:
            err = run_test(v.root, t)
            if err is not None:
                raise core.BrainError(f"not sealed, {t} fails:\n{err}")
        digest = core.artifact_digest(v.root / rel)
        for n in {n.k: n for n in named}.values():
            for k in ARTIFACT_KEYS:
                if n.fm.get(k):
                    n.fm[k] = [f"{rel} {digest}" if str(e).split()[0] == rel else e for e in n.fm[k]]
            n.fm["updated"] = core.today()
            write_note(v, undo, n)
        return [f"sealed {rel} ({digest[:12]}) after {len(tests)} test file{'s' if len(tests) > 1 else ''}"]
    return guarded(root, work)


def rebuild(root: Path) -> int:
    return subprocess.run([sys.executable, str(root / "_brain/scripts/brain.py"), "build"], stdout=subprocess.DEVNULL).returncode


def main(argv=None) -> int:
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8")
        except (AttributeError, ValueError):
            pass
    ap = argparse.ArgumentParser(prog="packs.py", description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("list", help="the packs this engine ships")
    for name, text in (("install", "write packs into a vault"), ("status", "what is installed and what changed here"),
                       ("update", "bring installed packs up to date"), ("seal", "record a changed file's hash, if its tests pass")):
        p = sub.add_parser(name, help=text)
        p.add_argument("vault")
        if name == "install":
            p.add_argument("packs", nargs="+")
        if name == "update":
            p.add_argument("packs", nargs="*")
            p.add_argument("--dry-run", action="store_true")
        if name == "seal":
            p.add_argument("path")
    a = ap.parse_args(argv)
    if a.cmd == "list":
        for p in load_packs().values():
            print(f"{p.name:14} {p.version:8} {p.summary}" + (" (starter)" if p.starter else ""))
        return 0
    root = Path(a.vault).expanduser().resolve()
    try:
        vault_engine(root)
        if a.cmd == "status":
            lines = status(root)
        elif a.cmd == "install":
            lines = install(root, a.packs)
        elif a.cmd == "update":
            lines = update(root, a.packs, a.dry_run)
        else:
            lines = seal(root, a.path)
    except (core.BrainError, subprocess.TimeoutExpired) as e:
        print(f"✖ {e}", file=sys.stderr)
        return 1
    print("\n".join(lines))
    if a.cmd != "status" and not getattr(a, "dry_run", False):
        return rebuild(root)
    return 0


if __name__ == "__main__":
    sys.exit(main())
