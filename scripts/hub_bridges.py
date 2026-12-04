#!/usr/bin/env python3
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
"""Cortex combinations: groups of two or more cortexes the owner switches on, standard library only.

A vault may read another vault's nodes over MCP (`vault=<name>`, `recall --all`) only when both sit in one enabled
group. The owner makes, switches, re-moded and deletes groups in the hub (admins only); nothing an agent sends can
change them. A group's mode is `read` or `maintain`: in `maintain` an agent may also write to the other cortex
(learnings at once, graph writes after that cortex's owner approves, cortex_mcp); in `read` every write is refused.
Phase 2 adds `Telemetry`: the cross-cortex Hebbian pairs (docs/DESIGN-COMBINATIONS.md, section C).

    store = Store(DATA / "bridges.json")        # or Store(None): kept in memory (tests, a hub with no data folder)
    g = store.create(["Claude Cortex", "Agents Cortex"], "read")
    store.set_enabled(g["id"], True)
    store.peers("Claude Cortex")                 # -> {"Agents Cortex": "read"}
    store.sync(root)                             # each member's _brain/config.json `siblings` follows the groups
    store.telemetry.add("A::x", "B::y", 0.25, "co")   # a pair read in one task; 1.0 for a joint credit
    store.cross_pairs("A", half_life_days=30)    # the weighted pairs of enabled groups only (a disabled group is frozen)
    combined_json(store, "A", visible)           # phase 3: what the combined panel draws (served as /v/A/combined.json)

Test: python3 -m unittest scripts/test_hub_bridges.py
"""
from __future__ import annotations

import json
import os
import re
import secrets
import subprocess
import sys
import threading
import time
from datetime import datetime
from pathlib import Path

MODES = ("read", "maintain")
MAX_MEMBERS = 12
MAX_GROUPS = 50
CO_READ = 0.25            # two bodies of two combined cortexes read in one task (the engine's own CO_READ)
JOINT_USE = 1.0           # two nodes of two combined cortexes credited together
TEL_MAX_BYTES = 1 << 20   # the telemetry file is rewritten smaller past this
TEL_MAX_LINES = 8000      # ... keeping the newest lines,
TEL_MAX_AGE_DAYS = 400    # ... and none older than this: by then every weight has halved a dozen times


def now() -> str:
    return datetime.now().isoformat(timespec="seconds")


def write_json(path: Path, data, indent: int = 1, private: bool = True) -> None:
    """Atomic: a temp file beside the target, then a replace; LF endings."""
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    with open(tmp, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(data, ensure_ascii=False, indent=indent) + "\n")
    if private:
        try:
            os.chmod(tmp, 0o600)
        except OSError:
            pass
    os.replace(tmp, path)


class Telemetry:
    """DATA/bridge_telemetry.jsonl: append-only lines `{t, a, b, w, k, by}` for a pair of nodes in two cortexes
    (`Vault::Title`, a before b). Past TEL_MAX_BYTES the file is rewritten without the old and the excess. Path None
    keeps the lines in memory (tests, a hub with no data folder)."""

    def __init__(self, path: Path | None):
        self.path, self.lock = path, threading.RLock()
        self.mem: list[dict] = []

    def add(self, a: str, b: str, w: float, kind: str, by: str | None = None, t: float | None = None) -> None:
        if a == b:
            return
        a, b = sorted((a, b))
        rec = {"t": round(time.time() if t is None else t, 3), "a": a, "b": b, "w": w, "k": kind, "by": by or "agent"}
        with self.lock:
            if self.path is None:
                self.mem.append(rec)
                del self.mem[:-TEL_MAX_LINES]
                return
            self.path.parent.mkdir(parents=True, exist_ok=True)
            with open(self.path, "a", encoding="utf-8", newline="\n") as f:
                f.write(json.dumps(rec, ensure_ascii=False, separators=(",", ":")) + "\n")
            try:
                if self.path.stat().st_size > TEL_MAX_BYTES:
                    self._rotate()
            except OSError:
                pass

    def events(self) -> list[dict]:
        with self.lock:
            if self.path is None:
                return list(self.mem)
            out = []
            try:
                with open(self.path, encoding="utf-8") as f:
                    for line in f:
                        try:
                            e = json.loads(line)
                        except ValueError:
                            continue
                        if isinstance(e, dict) and isinstance(e.get("a"), str) and isinstance(e.get("b"), str):
                            out.append(e)
            except OSError:
                pass
            return out

    def _rotate(self) -> None:
        horizon = time.time() - TEL_MAX_AGE_DAYS * 86400
        keep = [e for e in self.events() if isinstance(e.get("t"), (int, float)) and e["t"] >= horizon][-TEL_MAX_LINES:]
        tmp = self.path.with_name(self.path.name + ".tmp")
        with open(tmp, "w", encoding="utf-8", newline="\n") as f:
            for e in keep:
                f.write(json.dumps(e, ensure_ascii=False, separators=(",", ":")) + "\n")
        os.replace(tmp, self.path)

    def pairs(self, half_life_days: float = 30, now: float | None = None) -> dict[tuple[str, str], float]:
        """Every pair -> its weight today: the sum of its events, each halved every half_life_days since it happened."""
        now = time.time() if now is None else now
        hl = max(0.1, float(half_life_days)) * 86400
        out: dict[tuple[str, str], float] = {}
        for e in self.events():
            t, w = e.get("t"), e.get("w")
            if not isinstance(t, (int, float)) or not isinstance(w, (int, float)):
                continue
            k = (e["a"], e["b"])
            out[k] = out.get(k, 0.0) + w * 0.5 ** (max(0.0, now - t) / hl)
        return out


def vault_of(key: str) -> str:
    return key.partition("::")[0]


class Store:
    def __init__(self, path: Path | None):
        self.path, self.lock = path, threading.RLock()
        self.telemetry = Telemetry(path.with_name("bridge_telemetry.jsonl") if path is not None else None)
        self.groups: list[dict] = []
        self.managed: dict[str, list[str]] = {}   # vault -> the siblings this store added to its config.json
        if path is not None and path.is_file():
            try:
                data = json.loads(path.read_text(encoding="utf-8"))
            except (OSError, ValueError):
                data = {}
            if isinstance(data, dict):
                self.groups = [g for g in data.get("groups", []) if self._valid(g)]
                m = data.get("managed")
                self.managed = {k: [x for x in v if isinstance(x, str)] for k, v in m.items()
                                if isinstance(k, str) and isinstance(v, list)} if isinstance(m, dict) else {}

    @staticmethod
    def _valid(g) -> bool:
        return (isinstance(g, dict) and isinstance(g.get("id"), str) and g.get("mode") in MODES
                and isinstance(g.get("vaults"), list) and len(g["vaults"]) >= 2
                and all(isinstance(v, str) and v for v in g["vaults"]))

    def _save(self) -> None:
        if self.path is not None:
            write_json(self.path, {"groups": self.groups, "managed": self.managed})

    def list(self) -> list[dict]:
        with self.lock:
            return [dict(g, vaults=list(g["vaults"])) for g in self.groups]

    def get(self, gid: str) -> dict | None:
        with self.lock:
            return next((g for g in self.groups if g["id"] == gid), None)

    def create(self, vaults, mode: str = "read", name: str | None = None, known=None) -> dict:
        if not isinstance(vaults, list) or not all(isinstance(v, str) and v.strip() for v in vaults):
            raise ValueError("name the cortexes to combine")
        vs = list(dict.fromkeys(v.strip() for v in vaults))
        if len(vs) < 2:
            raise ValueError("a combination takes at least two different cortexes")
        if len(vs) > MAX_MEMBERS:
            raise ValueError(f"a combination takes at most {MAX_MEMBERS} cortexes")
        if known is not None and any(v not in known for v in vs):
            raise ValueError("no such cortex in the list")
        if mode not in MODES:
            raise ValueError("mode is read or maintain")
        label = (name or "").strip()[:60] if isinstance(name, str) else ""
        with self.lock:
            if len(self.groups) >= MAX_GROUPS:
                raise ValueError("too many combinations: delete one first")
            if any(sorted(g["vaults"]) == sorted(vs) for g in self.groups):
                raise ValueError("these cortexes are already combined")
            t = now()
            g = {"id": "br-" + secrets.token_hex(3), "name": label, "vaults": vs, "mode": mode, "enabled": False,
                 "created": t, "updated": t}
            self.groups.append(g)
            self._save()
            return dict(g, vaults=list(vs))

    def _change(self, gid: str, **fields) -> dict:
        with self.lock:
            g = self.get(gid)
            if g is None:
                raise KeyError(gid)
            g.update(fields, updated=now())
            self._save()
            return dict(g, vaults=list(g["vaults"]))

    def set_enabled(self, gid: str, enabled) -> dict:
        if not isinstance(enabled, bool):
            raise ValueError("enabled is true or false")
        return self._change(gid, enabled=enabled)

    def set_mode(self, gid: str, mode) -> dict:
        if mode not in MODES:
            raise ValueError("mode is read or maintain")
        return self._change(gid, mode=mode)

    def delete(self, gid: str) -> None:
        with self.lock:
            if self.get(gid) is None:
                raise KeyError(gid)
            self.groups = [g for g in self.groups if g["id"] != gid]
            self._save()

    def peers(self, vault: str) -> dict[str, str]:
        """The cortexes combined with `vault` through an enabled group -> their mode (maintain wins over read)."""
        out: dict[str, str] = {}
        with self.lock:
            for g in self.groups:
                if g["enabled"] and vault in g["vaults"]:
                    for v in g["vaults"]:
                        if v != vault and out.get(v) != "maintain":
                            out[v] = g["mode"]
        return out

    def combined(self, a: str, b: str) -> bool:
        return b in self.peers(a)

    def cross_pairs(self, vault: str, half_life_days: float = 30, now: float | None = None) -> list[dict]:
        """The weighted cross-cortex pairs that touch `vault`, strongest first: `{vault, node, peer, peer_node, w}`.
        Only pairs whose two cortexes share an enabled group count: a disabled group's pairs stay in the file,
        frozen, and come back when the group is switched on again."""
        out = []
        peers = self.peers(vault)
        for (a, b), w in self.telemetry.pairs(half_life_days, now).items():
            for mine, theirs in ((a, b), (b, a)):
                if vault_of(mine) == vault and vault_of(theirs) in peers:
                    out.append({"vault": vault, "node": mine.partition("::")[2], "peer": vault_of(theirs),
                                "peer_node": theirs.partition("::")[2], "w": round(w, 4)})
        return sorted(out, key=lambda r: (-r["w"], r["node"], r["peer_node"]))

    def sync(self, root: Path) -> list[str]:
        """Make each member's `_brain/config.json` `siblings` name the peers of its enabled groups, because the
        engine's `recall --all` reads that map. Only entries this store added are ever removed. -> vaults changed."""
        changed = []
        with self.lock:
            names = {v for g in self.groups for v in g["vaults"]} | set(self.managed)
            for v in sorted(names):
                want = set(self.peers(v))
                cfg = root / v / "_brain" / "config.json"
                try:
                    data = json.loads(cfg.read_text(encoding="utf-8"))
                except (OSError, ValueError):
                    continue
                if not isinstance(data, dict):
                    continue
                sibs = data.get("siblings") if isinstance(data.get("siblings"), dict) else {}
                mine = set(self.managed.get(v, []))
                new = dict(sibs)
                for p in sorted(want):
                    if p not in new:
                        new[p] = f"../{p}"
                        mine.add(p)
                for p in sorted(mine - want):
                    if new.get(p) == f"../{p}":
                        del new[p]
                    mine.discard(p)
                if new != sibs:
                    data["siblings"] = new
                    write_json(cfg, data, indent=2, private=False)
                    changed.append(v)
                if mine:
                    self.managed[v] = sorted(mine)
                else:
                    self.managed.pop(v, None)
            self._save()
        return changed


# ---------- phase 3: what the combined panel draws (docs/DESIGN-COMBINATIONS.md, section D) ----------
ACTIVITY_PREFIX = "window.BRAIN_ACTIVITY = "
MAX_GRAPH_NODES = 1500    # per member: the panel draws dots, not bodies
MAX_PAIRS = 400
MAX_PEER_EVENTS = 60
MAX_FEED_EVENTS = 200
GRAPH_KEYS = ("id", "title", "layer", "type", "status", "up", "weight")


def _feed(vault: Path) -> list[dict]:
    try:
        text = (vault / "_brain" / "state" / "activity.js").read_text(encoding="utf-8")
        data = json.loads(text[len(ACTIVITY_PREFIX):].rstrip().rstrip(";"))
        return [e for e in data["events"] if isinstance(e, dict)]
    except (OSError, ValueError, KeyError, TypeError):
        return []


def _graph(vault: Path) -> dict:
    """A member's generated graph.json, cut to what the panel draws; an empty graph when it has none yet."""
    try:
        g = json.loads((vault / "_brain" / "generated" / "graph.json").read_text(encoding="utf-8"))
        nodes = [{k: n.get(k) for k in GRAPH_KEYS} for n in g["nodes"] if isinstance(n, dict)][:MAX_GRAPH_NODES]
    except (OSError, ValueError, KeyError, TypeError):
        nodes = []
    return {"nodes": nodes}


def members(store: Store, vault: str, visible: dict) -> tuple[list[dict], list[str]]:
    """The enabled groups `vault` sits in and, of their cortexes, those the viewer may see (`visible`: name -> path),
    the vault itself first. A cortex the viewer has no right to never appears, nor any weight that touches it."""
    groups = [g for g in store.list() if g["enabled"] and vault in g["vaults"]]
    names = list(dict.fromkeys([vault] + [v for g in groups for v in g["vaults"]]))
    return groups, [n for n in names if n in visible]


def half_life(path: Path) -> float:
    try:
        v = float(json.loads((path / "_brain" / "config.json").read_text(encoding="utf-8")).get("half_life_days", 30))
        return v if v > 0 else 30.0
    except (OSError, ValueError, TypeError, AttributeError):
        return 30.0


def combined_json(store: Store, vault: str, visible: dict, now_t: float | None = None) -> dict | None:
    """The combined panel's data, or None (a 404) when `vault` sits in no enabled group or the viewer sees no peer."""
    if vault not in visible:
        return None
    groups, names = members(store, vault, visible)
    if not groups or len(names) < 2:
        return None
    hl = half_life(visible[vault])
    pairs = []
    for m in names:
        for r in store.cross_pairs(m, hl, now_t):
            if r["peer"] in names and m < r["peer"]:   # once per pair, and only between cortexes the viewer sees
                pairs.append({"a": m, "an": r["node"], "b": r["peer"], "bn": r["peer_node"], "w": r["w"]})
    pairs = sorted(pairs, key=lambda r: (-r["w"], r["a"], r["an"], r["b"], r["bn"]))[:MAX_PAIRS]
    events = []
    for m in names:
        events += [{"v": m, "e": e.get("e"), "by": e.get("by"), "from": e.get("from"), "title": e.get("title"),
                    "t": e.get("t"), "i": e.get("i")}
                   for e in _feed(visible[m]) if str(e.get("e", "")).startswith("peer-")]
    events = sorted(events, key=lambda e: (str(e["t"]), e["v"], e["i"] or 0))[-MAX_PEER_EVENTS:]
    return {"vault": vault, "half_life_days": hl,
            "groups": [{"id": g["id"], "name": g["name"], "mode": g["mode"],
                        "vaults": [v for v in g["vaults"] if v in names]} for g in groups],
            "members": [{"name": m, **_graph(visible[m])} for m in names], "pairs": pairs, "events": events}


def combined_activity(store: Store, vault: str, visible: dict, since: str = "") -> dict | None:
    """The members' live feeds merged: every event (not only a peer's) tagged `v`, oldest first, newest 200, and only
    those at or after `since` (an ISO time: the panel dedupes by v and i). None when there is no combined panel."""
    if vault not in visible:
        return None
    groups, names = members(store, vault, visible)
    if not groups or len(names) < 2:
        return None
    events = []
    for m in names:
        events += [dict(e, v=m) for e in _feed(visible[m]) if str(e.get("t", "")) >= since]
    events = sorted(events, key=lambda e: (str(e.get("t", "")), e["v"], e.get("i") or 0))[-MAX_FEED_EVENTS:]
    return {"vault": vault, "members": names, "events": events}


# ---------- phase 4: Deterministic Disconnect & Smart Split (docs/DESIGN-COMBINATIONS.md, section E) ----------
# No AI anywhere: the same telemetry and the same vaults always give the same preview.
HEBB_THRESHOLD = 2.9      # the engine's own (brain_core.HEBB_THRESHOLD): about three recent joint uses
KEEP_SHARE = 0.25         # below this share of a node's pull going outside, it stays where it is
MIGRATE_RATIO = 2.0       # outside pull more than this times the inside one (and a leaf): a move is proposed
TOP_PEERS = 5
AFFINITY_TIMEOUT = 60


def _affinity(name: str, path: Path) -> dict:
    """One member's nodes as {title: {w, syn, layer, up, leaf, path}}: its own engine's read-only `affinity`; when the
    engine fails, the generated graph.json weights with no co-activation and no paths (leaf: nothing hangs from it)."""
    try:
        r = subprocess.run([sys.executable, str(path / "_brain" / "scripts" / "brain.py"), "--vault", str(path), "affinity"],
                           cwd=str(path.parent), capture_output=True, text=True, encoding="utf-8", errors="replace",
                           timeout=AFFINITY_TIMEOUT)
        nodes = json.loads(r.stdout)["nodes"] if r.returncode == 0 else None
        if isinstance(nodes, dict):
            return {t: n for t, n in nodes.items() if isinstance(n, dict)}
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
        pass
    out = {}
    nodes = _graph(path)["nodes"]
    parents = {str(n.get("up") or "").strip("[]") for n in nodes}
    for n in nodes:
        t = n.get("title")
        if isinstance(t, str) and t:
            w = n.get("weight")
            out[t] = {"w": float(w) if isinstance(w, (int, float)) else 0.0, "syn": 0.0, "layer": n.get("layer"),
                      "up": str(n.get("up") or "").strip("[]") or None, "leaf": t not in parents, "path": None}
    return out


def _num(x) -> float:
    return float(x) if isinstance(x, (int, float)) and not isinstance(x, bool) else 0.0


def settlement(store: Store, gid: str, visible: dict, now_t: float | None = None, affinity=None) -> dict:
    return _settle(store, gid, visible, now_t, affinity)[0]


def _settle(store: Store, gid: str, visible: dict, now_t, affinity) -> tuple[dict, dict]:
    """Read-only preview of splitting group `gid`: for every node n of a member V that shares decayed telemetry pairs
    with a peer U of the group, how strongly n pulls inside V (W_local = its own weight + co-activation there) against
    outside (W_ext = the pairs to U's nodes), and so what to do: keep, copy (a transfer note into U/_inbox) or migrate
    (the same plus an archive proposal in V). Every item is listed, keeps too; the owner sees all of it.
    `affinity(name, path)` is a test seam; the pairs count whether the group is enabled or not."""
    g = store.get(gid)
    if g is None:
        raise KeyError(gid)
    affinity = affinity or _affinity
    names = [v for v in dict.fromkeys(g["vaults"]) if v in visible]
    aff = {v: affinity(v, visible[v]) for v in names}
    ext: dict[tuple[str, str, str], dict[str, float]] = {}   # (V, n, U) -> {U's node: weight}
    for v in names:
        for (a, b), w in store.telemetry.pairs(half_life(visible[v]), now_t).items():
            for mine, theirs in ((a, b), (b, a)):
                u = vault_of(theirs)
                if vault_of(mine) == v and u != v and u in aff:
                    key = (v, mine.partition("::")[2], u)
                    row = ext.setdefault(key, {})
                    row[theirs.partition("::")[2]] = row.get(theirs.partition("::")[2], 0.0) + w
    items = []
    for (v, node, u), peers in ext.items():
        mine = aff[v].get(node)
        if mine is None:        # the node is gone from its cortex: nothing to settle
            continue
        w_local = _num(mine.get("w")) + _num(mine.get("syn"))
        w_ext = sum(peers.values())
        share = w_ext / (w_local + w_ext) if w_local + w_ext > 0 else 0.0
        leaf = bool(mine.get("leaf"))
        if w_ext < HEBB_THRESHOLD or share < KEEP_SHARE:
            action = "keep"
        elif w_ext > MIGRATE_RATIO * w_local and leaf:
            action = "migrate"
        else:
            action = "copy"
        top = sorted(peers.items(), key=lambda kv: (-kv[1], kv[0]))[:TOP_PEERS]
        up = None
        if top and isinstance(aff[u].get(top[0][0]), dict):
            strongest = aff[u][top[0][0]]
            up = top[0][0] if strongest.get("layer") == 2 else (strongest.get("up") or None)
        items.append({"id": f"{v}::{node}->{u}", "vault": v, "node": node, "peer": u, "w_local": round(w_local, 4),
                      "w_ext": round(w_ext, 4), "share": round(share, 4), "action": action, "leaf": leaf, "up": up,
                      "top": [{"node": n, "w": round(x, 4)} for n, x in top]})
    items.sort(key=lambda i: (-i["w_ext"], i["vault"], i["node"], i["peer"]))
    return {"group": gid, "vaults": list(g["vaults"]), "enabled": bool(g["enabled"]), "threshold": HEBB_THRESHOLD,
            "items": items}, aff


def _split_frontmatter(text: str) -> tuple[dict, str]:
    fm: dict = {}
    if text.startswith("---"):
        head, sep, rest = text[3:].partition("\n---")
        if sep:
            for line in head.splitlines():
                k, colon, val = line.partition(":")
                if colon and k.strip() and not k.startswith(" "):
                    val = val.strip()
                    try:
                        val = json.loads(val) if val[:1] == '"' else val.strip("'")
                    except ValueError:
                        pass
                    fm[k.strip()] = val
            return fm, rest.split("\n", 1)[1] if "\n" in rest else ""
    return fm, text


def _node_file(vault: Path, title: str, rel: str | None) -> Path | None:
    if rel:
        p = (vault / rel).resolve()
        if p.is_file() and vault.resolve() in p.parents:
            return p
    for p in sorted(vault.rglob(f"{title}.md")):
        if not {"_brain", "_inbox", ".git"} & set(p.relative_to(vault).parts):
            return p
    return None


def _own_body(body: str) -> str:
    """The node's text without its title line and without the Connections section (links into V mean nothing in U)."""
    body = re.sub(r"(?ms)^##\s+Connections\s*$.*?(?=^## |\Z)", "", body)
    lines = body.strip("\n").splitlines()
    while lines and (not lines[0].strip() or lines[0].startswith("# ")):
        lines.pop(0)
    if lines and re.match(r"^##\s+Content\s*$", lines[0]):
        lines.pop(0)
    return "\n".join(lines).strip("\n")


def _transfer_note(item: dict, fm: dict, body: str, day: str) -> str:
    syn = [f"- {t['node']} (weight {t['w']})" for t in item["top"]]
    lines = ["---", f"captured: {day}", f"source: {json.dumps('smart split from ' + item['vault'], ensure_ascii=False)}",
             f"origin: {json.dumps(item['vault'] + '::' + item['node'], ensure_ascii=False)}",
             f"wanted_up: {json.dumps(item['up'] or '', ensure_ascii=False)}",
             f"type: {fm.get('type') or 'fact'}",
             f"summary: {json.dumps(str(fm.get('summary') or item['node']).strip(), ensure_ascii=False)}", "---", "",
             f"# {item['node']}", "", "## Content", body, "", "## Synapses",
             f"Strongest pulls toward {item['peer']} (plain text; the curator links them):", *syn, ""]
    return "\n".join(lines)


def _create_unique(folder: Path, stem: str) -> Path:
    """A new file `<stem>.md` in folder, or `<stem> (2).md`...: never an overwrite (exclusive creation)."""
    folder.mkdir(parents=True, exist_ok=True)
    stem = re.sub(r'[\\/:*?"<>|\x00-\x1f]', "-", stem).strip(" .")[:120] or "note"
    for n in range(1, 1000):
        p = folder / (f"{stem}.md" if n == 1 else f"{stem} ({n}).md")
        try:
            with open(p, "x", encoding="utf-8", newline="\n"):
                return p
        except FileExistsError:
            continue
    raise OSError("too many transfer notes with the same name")


def apply_split(store: Store, gid: str, visible: dict, ids, commit, now_t: float | None = None, affinity=None) -> dict:
    """Settle the chosen items of group `gid`: for each copy or migrate item a transfer note in U/_inbox/ (never an
    overwrite), for a migrate also an archive proposal line in V/_brain/proposals.md (nothing is ever deleted); every
    touched vault is committed through `commit(vault_path, paths, message)` (hub_settings.commit_paths) and the group
    is switched off. An id the fresh preview does not know, or any other input, is refused before anything is written."""
    if not isinstance(ids, list) or not all(isinstance(i, str) for i in ids):
        raise ValueError("items is a list of item ids")
    preview, aff = _settle(store, gid, visible, now_t, affinity)
    by_id = {i["id"]: i for i in preview["items"]}
    unknown = [i for i in ids if i not in by_id]
    if unknown:
        raise ValueError("no such item in the preview: " + ", ".join(unknown[:3]))
    day = datetime.now().strftime("%Y-%m-%d")
    touched: dict[str, list[str]] = {}
    notes: dict[str, int] = {}
    written, proposals, skipped = [], [], []
    for iid in dict.fromkeys(ids):
        item = by_id[iid]
        if item["action"] == "keep":
            skipped.append(iid)
            continue
        v, u = visible[item["vault"]], visible[item["peer"]]
        src = _node_file(v, item["node"], (aff[item["vault"]].get(item["node"]) or {}).get("path"))
        if src is None:
            skipped.append(iid)
            continue
        fm, body = _split_frontmatter(src.read_text(encoding="utf-8", errors="replace"))
        dest = _create_unique(u / "_inbox", f"{day} {item['node']}")
        with open(dest, "w", encoding="utf-8", newline="\n") as f:
            f.write(_transfer_note(item, fm, _own_body(body), day))
        rel = dest.relative_to(u).as_posix()
        touched.setdefault(item["peer"], []).append(rel)
        notes[item["peer"]] = notes.get(item["peer"], 0) + 1
        written.append({"id": iid, "vault": item["peer"], "path": rel, "action": item["action"]})
        if item["action"] == "migrate":
            line = (f"- [ ] archive :: [[{item['node']}]] — smart split {day}: moved to {item['peer']}/_inbox "
                    "(archive it here once the curator has placed it there)")
            pf = v / "_brain" / "proposals.md"
            old = pf.read_text(encoding="utf-8") if pf.is_file() else "# Proposals\n\n"
            if line not in old:
                with open(pf, "w", encoding="utf-8", newline="\n") as f:
                    f.write(old + ("" if old.endswith("\n") else "\n") + line + "\n")
            touched.setdefault(item["vault"], []).append("_brain/proposals.md")
            proposals.append({"id": iid, "vault": item["vault"], "node": item["node"]})
    commits = {}
    for name, paths in sorted(touched.items()):
        n_in, n_out = notes.get(name, 0), sum(1 for p in proposals if p["vault"] == name)
        parts = ([f"{n_in} transfer notes into _inbox"] if n_in else []) + ([f"{n_out} archive proposals"] if n_out else [])
        commits[name] = commit(visible[name], list(dict.fromkeys(paths)), "smart split: " + " and ".join(parts))
    store.set_enabled(gid, False)
    return {"group": gid, "written": written, "proposals": proposals, "skipped": skipped, "commits": commits,
            "enabled": False}
