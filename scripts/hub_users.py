#!/usr/bin/env python3
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
"""People on the hub: accounts, a role on each cortex, invitations and browser sessions that survive a restart.

Who may do what. A hub admin may do everything (connect agents, approve them, invite people, change scopes). Anyone
else has a role on each cortex they were given, and sees only those cortexes:

    viewer    the panel
    reviewer  the panel and the review of its seeds (the decisions are signed with their name)
    editor    the above and the cortex's settings, sync, dreaming and push
    admin     the above, a new MCP token and deleting the cortex

The access key (DATA/access.key) still signs in as a hub admin: the way in when nobody else can, and the first admin
invites everyone else. On this machine's listener everyone is the owner, as before.

Sign-in is a passkey (scripts/hub_webauthn.py: its public key, counter and name are kept with the account) or a name
and a password (scrypt, N=2^14, r=8, p=1). An invitation is a one-use link valid for INVITE_HOURS:
it creates the account, or with `reset` sets a new password on one and ends its sessions. Session, invitation and
password secrets are kept only as hashes in DATA/users.json; the file is re-read when another process (the CLI's
`invite`) changed it. Standard library only.
"""
from __future__ import annotations

import base64
import hashlib
import hmac
import json
import os
import re
import secrets
import threading
import time
from pathlib import Path

ROLES = ("viewer", "reviewer", "editor", "admin")
RIGHTS = {"view": 0, "review": 1, "settings": 2, "manage": 3}   # the lowest role that has each right
SESSION_LIFE = 30 * 86400      # a browser session ends this long after sign-in
SESSION_IDLE = 14 * 86400      # or after this long unused
INVITE_HOURS = 48
SAVE_EVERY = 60                # last-use stamps reach the disk at most this often
MIN_PASSWORD, MAX_PASSWORD = 10, 256
NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9 ._@-]{1,39}")
SCRYPT = (2 ** 14, 8, 1)
KEY_ID = "key"                 # the access key's sessions: a hub admin with no account


def sha(s: str) -> str:
    return hashlib.sha256(s.encode()).hexdigest()


def b64(b: bytes) -> str:
    return base64.urlsafe_b64encode(b).decode().rstrip("=")


def unb64(s: str) -> bytes:
    return base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))


def hash_password(pw: str) -> str:
    n, r, p = SCRYPT
    salt = secrets.token_bytes(16)
    dk = hashlib.scrypt(pw.encode(), salt=salt, n=n, r=r, p=p, dklen=32)
    return f"scrypt${n}${r}${p}${b64(salt)}${b64(dk)}"


def check_password(pw: str, stored: str) -> bool:
    try:
        kind, n, r, p, salt, dk = stored.split("$")
        if kind != "scrypt":
            return False
        got = hashlib.scrypt(pw.encode(), salt=unb64(salt), n=int(n), r=int(r), p=int(p), dklen=len(unb64(dk)))
    except (ValueError, TypeError):
        return False
    return hmac.compare_digest(got, unb64(dk))


_DUMMY = hash_password(secrets.token_urlsafe(12))   # an unknown name costs as long as a wrong password


def password_ok(pw: str) -> str:
    if not isinstance(pw, str) or not MIN_PASSWORD <= len(pw) <= MAX_PASSWORD:
        raise ValueError(f"a password of {MIN_PASSWORD} to {MAX_PASSWORD} characters")
    return pw


def clean_roles(roles, vaults: set | None = None) -> dict:
    """{cortex: role}, every role one of ROLES; with `vaults`, every cortex one of them."""
    if not isinstance(roles, dict):
        raise ValueError("roles: an object of cortex: role")
    out = {}
    for v, role in roles.items():
        if not role:
            continue
        if role not in ROLES:
            raise ValueError(f"role {role!r}: one of {', '.join(ROLES)}")
        if vaults is not None and v not in vaults:
            raise ValueError(f"no cortex {v!r}")
        out[str(v)] = role
    return out


def allows(who: dict | None, right: str, vault: str | None = None) -> bool:
    """Whether a signed-in person (a principal: name, admin, roles) has `right` on `vault`; with no vault, only a hub
    admin does."""
    if not who:
        return False
    if who.get("admin"):
        return True
    if vault is None:
        return False
    role = (who.get("roles") or {}).get(vault)
    return role in ROLES and ROLES.index(role) >= RIGHTS[right]


def principal(user: dict, uid: str) -> dict:
    return {"id": uid, "name": user["name"], "admin": bool(user.get("admin")), "roles": dict(user.get("roles") or {})}


class Store:
    """users.json: {"users": {id: user}, "invites": {sha(token): invite}, "sessions": {sha(token): session}}.
    path None keeps everything in memory (a hub without a data folder, the tests)."""

    def __init__(self, path: Path | None, clock=time.time):
        self.path, self.clock = path, clock
        self.lock = threading.RLock()
        self.users: dict = {}
        self.invites: dict = {}
        self.sessions: dict = {}
        self.stamp: tuple | None = None
        self.saved_at = 0.0
        self.reload()

    # -- the file
    def _file_stamp(self) -> tuple | None:
        try:
            st = self.path.stat()
            return st.st_mtime_ns, st.st_size
        except (OSError, AttributeError):
            return None

    def reload(self) -> None:
        if self.path is None:
            return
        stamp = self._file_stamp()
        if stamp is None or stamp == self.stamp:
            return
        try:
            d = json.loads(self.path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return
        self.users, self.invites, self.sessions = d.get("users") or {}, d.get("invites") or {}, d.get("sessions") or {}
        self.stamp = stamp

    def save(self) -> None:
        self.saved_at = self.clock()
        if self.path is None:
            return
        self.path.parent.mkdir(parents=True, exist_ok=True)
        tmp = self.path.with_name(self.path.name + ".tmp")
        old = os.umask(0o077)
        try:
            tmp.write_text(json.dumps({"users": self.users, "invites": self.invites, "sessions": self.sessions},
                                      indent=1) + "\n", encoding="utf-8")
        finally:
            os.umask(old)
        os.replace(tmp, self.path)
        self.stamp = self._file_stamp()

    def prune(self, now: float) -> bool:
        gone = [k for k, s in self.sessions.items()
                if s["expires"] <= now or now - s.get("last", s["created"]) > SESSION_IDLE
                or (s["user"] != KEY_ID and s["user"] not in self.users)]
        gone_inv = [k for k, i in self.invites.items() if i["expires"] <= now]
        for k in gone:
            del self.sessions[k]
        for k in gone_inv:
            del self.invites[k]
        return bool(gone or gone_inv)

    # -- people
    def by_name(self, name: str) -> tuple[str, dict] | tuple[None, None]:
        low = name.strip().lower()
        return next(((uid, u) for uid, u in self.users.items() if u["name"].lower() == low), (None, None))

    def authenticate(self, name: str, pw: str) -> dict | None:
        with self.lock:
            self.reload()
            uid, u = self.by_name(name or "")
        if u is None:
            check_password(pw or "", _DUMMY)
            return None
        return principal(u, uid) if check_password(pw or "", u["password"]) else None

    def list_users(self) -> list[dict]:
        with self.lock:
            self.reload()
            now = self.clock()
            out = []
            for uid, u in sorted(self.users.items(), key=lambda kv: kv[1]["name"].lower()):
                mine = [s for s in self.sessions.values() if s["user"] == uid and s["expires"] > now]
                out.append({"id": uid, "name": u["name"], "admin": bool(u.get("admin")), "roles": u.get("roles") or {},
                            "created": u.get("created"), "sessions": len(mine), "passkeys": len(u.get("passkeys") or []),
                            "last_seen": max((s.get("last", s["created"]) for s in mine), default=None)})
            return out

    def list_invites(self) -> list[dict]:
        with self.lock:
            self.reload()
            now = self.clock()
            return [{"id": k[:12], "name": i.get("name") or "", "admin": i.get("admin", False), "roles": i.get("roles") or {},
                     "reset": bool(i.get("reset")), "by": i.get("by"), "expires": i["expires"]}
                    for k, i in self.invites.items() if i["expires"] > now]

    def set_access(self, uid: str, admin: bool, roles: dict) -> dict:
        with self.lock:
            self.reload()
            u = self.users.get(uid)
            if u is None:
                raise ValueError("no such person")
            u["admin"], u["roles"] = bool(admin), roles
            self.save()
            return principal(u, uid)

    def delete_user(self, uid: str) -> None:
        with self.lock:
            self.reload()
            if self.users.pop(uid, None) is None:
                raise ValueError("no such person")
            self.sessions = {k: s for k, s in self.sessions.items() if s["user"] != uid}
            self.invites = {k: i for k, i in self.invites.items() if i.get("reset") != uid}
            self.save()

    def change_password(self, uid: str, current: str, new: str, keep: str | None = None) -> None:
        """A person's own change: the current password, then every other session of theirs ends (`keep`: this one)."""
        password_ok(new)
        with self.lock:
            self.reload()
            u = self.users.get(uid)
            if u is None or not check_password(current or "", u["password"]):
                raise ValueError("the current password is wrong")
            u["password"] = hash_password(new)
            keep_h = sha(keep) if keep else None
            self.sessions = {k: s for k, s in self.sessions.items() if s["user"] != uid or k == keep_h}
            self.save()

    # -- passkeys
    MAX_PASSKEYS = 10

    def passkeys_of(self, uid: str) -> list[dict]:
        with self.lock:
            self.reload()
            u = self.users.get(uid) or {}
            return [{k: pk.get(k) for k in ("id", "name", "created", "last_used", "transports")}
                    for pk in u.get("passkeys") or []]

    def credential_ids(self, uid: str) -> list[str]:
        with self.lock:
            self.reload()
            return [pk["id"] for pk in (self.users.get(uid) or {}).get("passkeys") or []]

    def add_passkey(self, uid: str, new: dict, name: str) -> None:
        name = (name or "").strip()[:60] or "Passkey"
        with self.lock:
            self.reload()
            u = self.users.get(uid)
            if u is None:
                raise ValueError("no such person")
            if self.find_passkey(new["id"])[0] is not None:
                raise ValueError("this passkey is already registered")
            keys = u.setdefault("passkeys", [])
            if len(keys) >= self.MAX_PASSKEYS:
                raise ValueError(f"at most {self.MAX_PASSKEYS} passkeys: remove one first")
            keys.append({"id": new["id"], "key": new["key"], "count": new["count"], "transports": new.get("transports") or [],
                         "name": name, "created": self.clock(), "last_used": None})
            self.save()

    def find_passkey(self, cred_id: str) -> tuple[str, dict] | tuple[None, None]:
        """(the account, the stored passkey) a credential id belongs to."""
        with self.lock:
            self.reload()
            for uid, u in self.users.items():
                for pk in u.get("passkeys") or []:
                    if hmac.compare_digest(pk["id"], cred_id or ""):
                        return uid, dict(pk)
            return None, None

    def used_passkey(self, uid: str, cred_id: str, count: int) -> dict:
        """Records a sign-in with that passkey (its counter and the time); the account as a principal."""
        with self.lock:
            self.reload()
            u = self.users[uid]
            for pk in u.get("passkeys") or []:
                if pk["id"] == cred_id:
                    pk["count"], pk["last_used"] = count, self.clock()
            self.save()
            return principal(u, uid)

    def remove_passkey(self, uid: str, cred_id: str) -> None:
        with self.lock:
            self.reload()
            u = self.users.get(uid) or {}
            keys = u.get("passkeys") or []
            left = [pk for pk in keys if pk["id"] != cred_id]
            if len(left) == len(keys):
                raise ValueError("no such passkey")
            u["passkeys"] = left
            self.save()

    # -- a person's own devices
    def sessions_of(self, uid: str, current: str = "") -> list[dict]:
        with self.lock:
            self.reload()
            now, cur = self.clock(), sha(current) if current else ""
            return sorted(({"id": k[:12], "agent": s.get("agent") or "", "created": s["created"],
                            "last": s.get("last", s["created"]), "current": k == cur}
                           for k, s in self.sessions.items() if s["user"] == uid and s["expires"] > now),
                          key=lambda x: -x["last"])

    def end_session_id(self, uid: str, prefix: str) -> None:
        with self.lock:
            self.reload()
            k = next((k for k, s in self.sessions.items() if s["user"] == uid and k[:12] == prefix), None)
            if k is None:
                raise ValueError("no such session")
            del self.sessions[k]
            self.save()

    # -- invitations
    def invite(self, name: str, admin: bool, roles: dict, by: str, reset: str | None = None) -> str:
        """A one-use token: the account it creates (or, with `reset`, the account whose password it sets)."""
        name = (name or "").strip()
        if name and not NAME.fullmatch(name):
            raise ValueError("a name of 2 to 40 letters, digits, spaces or . _ @ -")
        token = secrets.token_urlsafe(32)
        with self.lock:
            self.reload()
            if reset is not None:
                if reset not in self.users:
                    raise ValueError("no such person")
                name, admin, roles = self.users[reset]["name"], False, {}
            elif name and self.by_name(name)[1] is not None:
                raise ValueError(f"{name} already has an account")
            self.prune(self.clock())
            self.invites[sha(token)] = {"name": name, "admin": bool(admin), "roles": roles, "by": by,
                                        "reset": reset, "created": self.clock(),
                                        "expires": self.clock() + INVITE_HOURS * 3600}
            self.save()
        return token

    def pending(self, token: str) -> dict | None:
        with self.lock:
            self.reload()
            i = self.invites.get(sha(token or ""))
            return dict(i) if i and i["expires"] > self.clock() else None

    def cancel_invite(self, prefix: str) -> None:
        with self.lock:
            self.reload()
            k = next((k for k in self.invites if k[:12] == prefix), None)
            if k is None:
                raise ValueError("no such invitation")
            del self.invites[k]
            self.save()

    def accept(self, token: str, name: str, pw: str) -> dict:
        """Uses the invitation: the account it makes (or resets), as a principal. ValueError when it cannot."""
        password_ok(pw)
        with self.lock:
            self.reload()
            k = sha(token or "")
            i = self.invites.get(k)
            if i is None or i["expires"] <= self.clock():
                raise ValueError("this invitation was used or has expired: ask for a new one")
            if i.get("reset"):
                uid = i["reset"]
                u = self.users.get(uid)
                if u is None:
                    raise ValueError("the account of this invitation is gone")
                u["password"] = hash_password(pw)
                self.sessions = {s: x for s, x in self.sessions.items() if x["user"] != uid}
            else:
                name = (i.get("name") or name or "").strip()
                if not NAME.fullmatch(name):
                    raise ValueError("a name of 2 to 40 letters, digits, spaces or . _ @ -")
                if self.by_name(name)[1] is not None:
                    raise ValueError(f"{name} is taken: pick another name")
                uid = secrets.token_hex(8)
                u = self.users[uid] = {"name": name, "password": hash_password(pw), "admin": bool(i.get("admin")),
                                       "roles": i.get("roles") or {}, "created": self.clock(), "invited_by": i.get("by")}
            del self.invites[k]
            self.save()
            return principal(u, uid)

    # -- browser sessions
    def new_session(self, uid: str, agent: str = "", key: str | None = None) -> str:
        """A browser session; `key`, for the access key's sessions, is that key: a new key ends them."""
        token = secrets.token_urlsafe(32)
        with self.lock:
            self.reload()
            now = self.clock()
            self.prune(now)
            self.sessions[sha(token)] = {"user": uid, "created": now, "last": now, "expires": now + SESSION_LIFE,
                                         "agent": (agent or "")[:120]}
            if key:
                self.sessions[sha(token)]["key"] = sha(key)[:16]
            self.save()
        return token

    def session(self, token: str, key_admin: dict | None = None, key: str | None = None) -> dict | None:
        """The principal a session cookie belongs to, or None. `key_admin` is the principal of the access key's
        sessions and `key` the access key now: a session made with another key (or with none left) is dead."""
        if not token:
            return None
        with self.lock:
            self.reload()
            k = sha(token)
            s = self.sessions.get(k)
            now = self.clock()
            if s is None or s["expires"] <= now or now - s.get("last", s["created"]) > SESSION_IDLE:
                return None
            if s["user"] == KEY_ID:
                who = key_admin if key and s.get("key") == sha(key)[:16] else None
            else:
                u = self.users.get(s["user"])
                who = principal(u, s["user"]) if u else None
            if who is None:
                return None
            s["last"] = now
            if now - self.saved_at > SAVE_EVERY:
                self.prune(now)
                self.save()
            return who

    def end_session(self, token: str) -> None:
        with self.lock:
            self.reload()
            if self.sessions.pop(sha(token or ""), None) is not None:
                self.save()

    def end_sessions_of(self, uid: str) -> int:
        with self.lock:
            self.reload()
            before = len(self.sessions)
            self.sessions = {k: s for k, s in self.sessions.items() if s["user"] != uid}
            if len(self.sessions) != before:
                self.save()
            return before - len(self.sessions)
