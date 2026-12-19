#!/usr/bin/env python3
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
"""The owner's approval of an agent's write to a cortex's layers: standard library only.

On the Cortex hub every agent may shape its cortex at any layer (L1 domains to L5) through cortex_curate, but never
on its own say: the first call of a write is refused and becomes a request in this store, the vault's owner (a hub
admin, or a person with the manage right on that cortex) approves or denies it in the hub's Review view, and the agent
then repeats the very same call with approval=<id>. An approval is bound to that vault, that verb and those exact
arguments, works once, and lapses: nothing an agent sends can approve its own request, because deciding is a signed-in
browser's POST with the page's CSRF token, never an MCP call.

    store = Store(DATA / "approvals.json")      # or Store(None): kept in memory (tests, a hub with no data folder)
    rec = store.ask("Claude Cortex", "claude", "new", {...}, "L2")   # a pending request (the same one if asked again)
    store.decide(rec["id"], "approve", "Adhonys")
    store.use(rec["id"], "Claude Cortex", "new", {...})   # -> (True, "") once, then refused

Test: python3 -m unittest scripts/test_hub_approvals.py
"""
from __future__ import annotations

import hashlib
import json
import os
import secrets
import threading
import time
from pathlib import Path

PENDING_LIFE = 7 * 86400     # a request nobody decided is dropped after a week
APPROVED_LIFE = 24 * 3600    # an approval not used within a day lapses: the agent asks again
DECIDED_KEEP = 30 * 86400    # decided requests stay listed (as history) this long
DENIED_COOLDOWN = 24 * 3600  # asking again for a write the owner denied returns that denial this long, not a new request
MAX_BATCH = 200              # decisions in one bulk call
MAX_PENDING = 50             # per cortex: an agent cannot flood the owner's queue


def fingerprint(vault: str, verb: str, args: dict) -> str:
    """What an approval is bound to: the cortex, the verb and its exact arguments."""
    raw = json.dumps({"vault": vault, "verb": verb, "args": args}, sort_keys=True, ensure_ascii=False)
    return hashlib.sha256(raw.encode("utf-8")).hexdigest()


class Store:
    def __init__(self, path: Path | None):
        self.path, self.lock = path, threading.Lock()
        self.items: dict[str, dict] = {}
        if path is not None and path.is_file():
            try:
                data = json.loads(path.read_text(encoding="utf-8"))
                self.items = {k: v for k, v in data.items() if isinstance(v, dict)} if isinstance(data, dict) else {}
            except (OSError, ValueError):
                self.items = {}

    def _save(self) -> None:
        if self.path is None:
            return
        self.path.parent.mkdir(parents=True, exist_ok=True)
        tmp = self.path.with_suffix(".tmp")
        tmp.write_text(json.dumps(self.items, ensure_ascii=False, indent=1), encoding="utf-8")
        try:
            os.chmod(tmp, 0o600)
        except OSError:
            pass
        os.replace(tmp, self.path)

    def _prune(self, now: float) -> None:
        for k, r in list(self.items.items()):
            st = r.get("status")
            if st == "pending" and now - r.get("t", 0) > PENDING_LIFE:
                del self.items[k]
            elif st == "approved" and now - r.get("decided_t", 0) > APPROVED_LIFE:
                r["status"] = "lapsed"
            elif st in ("denied", "used", "lapsed") and now - r.get("decided_t", r.get("t", 0)) > DECIDED_KEEP:
                del self.items[k]

    def ask(self, vault: str, by: str | None, verb: str, args: dict, layer: str, origin: str | None = None,
            state: str = "", node: dict | None = None) -> dict:
        """A pending request for this write; asking again for the same write returns the same request. origin: the
        asking agent's own cortex when it writes to another one (a combination in maintain mode)."""
        fp = fingerprint(vault, verb, args)
        with self.lock:
            now = time.time()
            self._prune(now)
            for r in self.items.values():
                if r["fp"] == fp and r["status"] in ("pending", "approved") and r.get("state", "") == state:
                    return dict(r)
                if (r["fp"] == fp and r["status"] == "denied" and r.get("state", "") == state
                        and now - r.get("decided_t", 0) < DENIED_COOLDOWN):
                    return dict(r)   # the owner already said no to exactly this: no new request to decide again
            if sum(r["vault"] == vault and r["status"] == "pending" for r in self.items.values()) >= MAX_PENDING:
                raise OverflowError(f"{vault} already has {MAX_PENDING} write requests waiting for its owner")
            rid = secrets.token_hex(4)
            while rid in self.items:
                rid = secrets.token_hex(4)
            self.items[rid] = {"id": rid, "vault": vault, "by": by or "agent", "verb": verb, "args": args,
                               "layer": layer, "fp": fp, "status": "pending", "t": now}
            if origin:
                self.items[rid]["origin"] = origin
            if state:   # the node's content when the write was asked for: an approval holds only while it is unchanged
                self.items[rid]["state"] = state
            if node:    # what the owner needs to see to decide: the node's summary, status and who wrote it
                self.items[rid]["node"] = node
            self._save()
            return dict(self.items[rid])

    def get(self, rid: str) -> dict | None:
        with self.lock:
            self._prune(time.time())
            r = self.items.get(rid)
            return dict(r) if r else None

    def use(self, rid: str, vault: str, verb: str, args: dict, state: str = "") -> tuple[bool, str]:
        """-> (True, "") and the approval is spent, or (False, why) and nothing is."""
        with self.lock:
            self._prune(time.time())
            r = self.items.get(rid) if isinstance(rid, str) else None
            if r is None or r["vault"] != vault:
                return False, f"there is no write request {rid} for this cortex"
            if r["fp"] != fingerprint(vault, verb, args):
                return False, (f"approval {rid} is for another write ({r['verb']}): repeat exactly the verb and args "
                               "that were approved, or leave approval out to ask for this one")
            if "state" in r and r["state"] != state:   # requests made before this field existed skip the check
                return False, (f"the node changed after the owner approved request {rid}: ask again with the same verb "
                               "and args and no approval, so the owner decides on what it says now")
            if r["status"] == "pending":
                return False, f"write request {rid} is still waiting for the owner's decision"
            if r["status"] != "approved":
                if r["status"] == "denied":
                    return False, f"write request {rid} was denied by the owner: it cannot be used; do not ask for it again unchanged"
                again = " ask for it again" if r["status"] == "lapsed" else ""
                return False, f"write request {rid} is {r['status']}: it cannot be used" + (f";{again}" if again else "")
            r["status"], r["used_t"] = "used", time.time()
            self._save()
            return True, ""

    def refund(self, rid: str) -> None:
        """Gives back an approval spent on a write the engine then refused, so the owner does not decide twice."""
        with self.lock:
            r = self.items.get(rid) if isinstance(rid, str) else None
            if r and r.get("status") == "used":
                r["status"] = "approved"
                r.pop("used_t", None)
                self._save()

    def decide(self, rid: str, decision: str, who: str) -> dict:
        if decision not in ("approve", "deny"):
            raise ValueError("decision is approve or deny")
        with self.lock:
            self._prune(time.time())
            r = self.items.get(rid)
            if r is None:
                raise KeyError(rid)
            if r["status"] != "pending":
                raise ValueError(f"request {rid} is already {r['status']}")
            r["status"] = "approved" if decision == "approve" else "denied"
            r["decided_by"], r["decided_t"] = who, time.time()
            self._save()
            return dict(r)

    def decide_many(self, decisions: list, who: str, allow=None) -> list[dict]:
        """Each {id, decision} on its own through decide(): -> one {id, decision, result, ...} per item, in order, where
        result is applied, already_decided, lapsed (gone, or an approval that ran out), forbidden (allow(vault) said no)
        or error. One failing item never stops the others."""
        out = []
        for d in decisions:
            rid = d.get("id") if isinstance(d, dict) else None
            dec = d.get("decision") if isinstance(d, dict) else None
            res = {"id": rid, "decision": dec}
            if not isinstance(rid, str) or dec not in ("approve", "deny"):
                out.append({**res, "result": "error", "detail": "each decision needs an id and approve or deny"})
                continue
            cur = self.get(rid)
            if cur is None:
                out.append({**res, "result": "lapsed", "detail": "no such request: decided long ago or dropped"})
            elif allow is not None and not allow(cur["vault"]):
                out.append({**res, "result": "forbidden", "detail": "only the cortex's owner approves its writes"})
            else:
                try:
                    done = self.decide(rid, dec, who)
                    out.append({**res, "result": "applied", "status": done["status"], "vault": done["vault"]})
                except KeyError:
                    out.append({**res, "result": "lapsed", "detail": "the request is gone"})
                except ValueError as e:
                    st = (self.get(rid) or {}).get("status")
                    out.append({**res, "result": "lapsed" if st == "lapsed" else "already_decided", "detail": str(e),
                                "status": st})
        return out

    def listing(self, vaults: set[str]) -> list[dict]:
        """The requests of these cortexes, newest first, without their fingerprints."""
        with self.lock:
            self._prune(time.time())
            out = [{k: v for k, v in r.items() if k != "fp"} for r in self.items.values() if r["vault"] in vaults]
        return sorted(out, key=lambda r: -r.get("t", 0))
