"""Golden fixture for the hub's people (rust/crates/cortex-hub, users.rs). Runs a scripted scenario against
scripts/hub_users.py (the PYTHON store, on a temp dir, with a fixed clock and counting tokens, ids and salts) and stores
every call with its result and the users.json the call left on disk (line ends as '\n': Python writes the platform's
own). The Rust test (rust/crates/cortex-hub/tests/users.rs) replays the calls and compares everything. The passwords are
made up for the run.

Usage: python rust/tools/gen_golden_users.py
"""
import json
import shutil
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import hub_users  # noqa: E402

OUT = ROOT / "rust" / "fixtures" / "golden" / "users.json"
T0 = 1700000000.0
PW = "correct horse battery"
PW2 = "another long passphrase"


class Counting:
    """secrets, counting: one counter for each kind, so the order across kinds cannot matter."""

    def __init__(self):
        self.n = {"urlsafe": 0, "hex": 0, "bytes": 0}

    def token_urlsafe(self, k=32):
        self.n["urlsafe"] += 1
        return f"tok{self.n['urlsafe']:05d}-{k}"

    def token_hex(self, k=32):
        self.n["hex"] += 1
        return f"{self.n['hex']:0{2 * k}x}"

    def token_bytes(self, k=32):
        self.n["bytes"] += 1
        return self.n["bytes"].to_bytes(k, "big")


def passkey(n, count=0):
    return {"id": f"cred{n}", "key": {"alg": -7, "x": "x" * 43, "y": "y" * 43}, "count": count,
            "transports": ["internal"] if n % 2 else []}


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    tmp = Path(tempfile.mkdtemp(prefix="users-golden-"))
    clock = {"now": T0}
    hub_users.secrets = Counting()
    path = tmp / "data" / "users.json"
    store = hub_users.Store(path, clock=lambda: clock["now"])
    ops = []

    def disk():
        return path.read_bytes().decode("utf-8").replace("\r\n", "\n") if path.exists() else None

    def do(name, *args, now=None):
        if now is not None:
            clock["now"] = now
        try:
            r = getattr(store, name)(*args)
            r = {"ok": r}
        except ValueError as e:
            r = {"err": str(e)}
        except KeyError:   # Python's own crash on an account that is not there: Rust refuses too, in its words
            r = {"err": "<KeyError>"}
        ops.append({"op": name, "args": list(args), "now": clock["now"], "want": r, "file": disk()})
        return r.get("ok")

    def invite_token(name, *args, now=None):
        return do("invite", name, *args, now=now)

    # ---- invitations and accounts
    t_ana = invite_token("Ana", False, {"Kale Cortex": "viewer"}, "Owner")
    do("invite", "Ana", False, {}, "Owner")                      # a name already invited is not taken until accepted
    do("invite", "x", False, {}, "Owner")                        # name too short
    do("invite", "bad/name", False, {}, "Owner")
    do("invite", "", True, {"A": "admin"}, "Owner")
    t_open = invite_token("", False, {"Fern Cortex": "editor"}, "Owner")
    do("pending", t_ana)
    do("pending", "nope")
    do("pending", "")
    do("accept", t_ana, "", "short")
    do("accept", "nope", "Zed", PW)
    do("accept", t_ana, "ignored", PW, now=T0 + 10)
    do("accept", t_ana, "Ana", PW)                                # used
    do("invite", "ana", False, {}, "Owner")                       # taken, any case
    do("accept", t_open, "  Bo  ", PW2, now=T0 + 20)
    do("accept", t_open, "Bo", PW2)
    t_late = invite_token("Cy", False, {}, "Ana", now=T0 + 30)
    do("accept", t_late, "Cy", PW, now=T0 + 30 + 48 * 3600 + 1)   # expired
    do("list_invites", now=T0 + 40)
    t_cx = invite_token("Dee", False, {"R": "reviewer"}, "Ana", now=T0 + 41)
    do("list_invites")
    do("cancel_invite", "nope")
    do("cancel_invite", hub_users.sha(t_cx)[:12])
    do("cancel_invite", hub_users.sha(t_cx)[:12])
    do("list_users", now=T0 + 50)
    # ---- passwords
    do("authenticate", "Ana", PW)
    do("authenticate", "ana", PW)
    do("authenticate", "Ana", "wrong password")
    do("authenticate", "Ana", "")
    do("authenticate", "Nobody", PW)
    do("authenticate", "", PW)
    # ---- sessions
    uids = {u["name"]: u["id"] for u in store.list_users()}
    ana, bo = uids["Ana"], uids["Bo"]
    clock["now"] = T0 + 100
    tok1 = do("new_session", ana, "Firefox on Windows", None)
    tok2 = do("new_session", ana, "x" * 200, None, now=T0 + 110)
    tok3 = do("new_session", bo, "", None, now=T0 + 120)
    tokk = do("new_session", hub_users.KEY_ID, "curl", "the-access-key", now=T0 + 130)
    key_admin = {"id": hub_users.KEY_ID, "name": "the owner", "admin": True, "roles": {}}
    do("session", tok1, None, None, now=T0 + 140)
    do("session", tok1, None, None, now=T0 + 140 + 61)           # past SAVE_EVERY: pruned and saved
    do("session", "nope", None, None)
    do("session", "", None, None)
    do("session", tokk, key_admin, "the-access-key")
    do("session", tokk, key_admin, "another-key")
    do("session", tokk, key_admin, None)
    do("session", tokk, None, "the-access-key")
    do("sessions_of", ana, tok1)
    do("sessions_of", ana, "")
    do("sessions_of", bo, tok3)
    first = hub_users.sha(tok2)[:12]
    do("end_session_id", bo, first)                                # not Bo's
    do("end_session_id", ana, "nope")
    do("end_session_id", ana, first)
    do("sessions_of", ana, tok1)
    do("end_session", tok3)
    do("end_session", "nope")
    do("end_sessions_of", ana)
    do("end_sessions_of", ana)
    t4 = do("new_session", ana, "again", None, now=T0 + 400)
    t5 = do("new_session", ana, "again", None, now=T0 + 401)
    do("session", t4, None, None, now=T0 + 400 + 15 * 86400)       # idle too long
    do("session", t5, None, None, now=T0 + 401 + 31 * 86400)       # lived too long
    # ---- change password, access, passkeys
    now = T0 + 500
    t6 = do("new_session", ana, "a", None, now=now)
    t7 = do("new_session", ana, "b", None, now=now + 1)
    do("change_password", ana, "wrong", PW2, t6)
    do("change_password", ana, PW, "short", t6)
    do("change_password", "nobody", PW, PW2)
    do("change_password", ana, PW, PW2, t6)
    do("session", t7, None, None)
    do("session", t6, None, None)
    do("authenticate", "Ana", PW)
    do("authenticate", "Ana", PW2)
    do("set_access", ana, True, {"K": "editor"})
    do("set_access", "nobody", True, {})
    do("set_access", ana, False, {})
    do("add_passkey", ana, passkey(1), "  Phone  ")
    do("add_passkey", ana, passkey(1), "dupe")
    do("add_passkey", bo, passkey(1), "dupe")
    do("add_passkey", ana, passkey(2), "")
    do("add_passkey", ana, passkey(3), "ñ" * 80, now=now + 5)
    do("add_passkey", "nobody", passkey(4), "x")
    for n in range(4, 11):
        do("add_passkey", ana, passkey(n), f"key {n}")
    do("passkeys_of", ana)
    do("passkeys_of", "nobody")
    do("credential_ids", ana)
    do("find_passkey", "cred2")
    do("find_passkey", "nope")
    do("find_passkey", "")
    do("used_passkey", ana, "cred2", 7, now=now + 60)
    do("used_passkey", "nobody", "cred2", 7)
    do("remove_passkey", ana, "cred3")
    do("remove_passkey", ana, "cred3")
    do("remove_passkey", "nobody", "cred3")
    do("add_passkey", ana, passkey(11), "after removal")
    # ---- reset invitation, deleting
    t_reset = invite_token("", False, {}, "Owner", ana, now=now + 100)
    do("invite", "", False, {}, "Owner", "nobody")
    t8 = do("new_session", ana, "before reset", None, now=now + 101)
    do("accept", t_reset, "", "short")
    do("accept", t_reset, "", PW, now=now + 102)
    do("session", t8, None, None)
    do("authenticate", "Ana", PW)
    do("list_users", now=now + 110)
    t9 = do("new_session", bo, "", None, now=now + 120)
    t_reset2 = invite_token("", False, {}, "Owner", bo, now=now + 121)
    do("delete_user", bo)
    do("delete_user", bo)
    do("session", t9, None, None)
    do("pending", t_reset2)
    do("list_users")
    do("list_invites")
    # a session of a user that is gone is pruned on the next save
    do("new_session", ana, "last", None, now=now + 500)
    # ---- helpers
    helpers = []
    for pw, n in ((PW, 1), ("", 2), ("ñandú 日本語", 3)):
        hub_users.secrets = Counting()
        hub_users.secrets.n["bytes"] = n - 1
        helpers.append({"hash": [pw, (n).to_bytes(16, "big").hex(), hub_users.hash_password(pw)]})
    stored = hub_users.hash_password(PW)
    checks = [[PW, stored], ["nope", stored], ["", stored], [PW, ""], [PW, "scrypt$1$2"], [PW, stored.replace("scrypt", "bcrypt", 1)],
              [PW, stored.replace("$16384$", "$16385$")], [PW, stored.replace("$16384$", "$0$")],
              [PW, stored.replace("$8$", "$0$")], [PW, stored.replace("$1$", "$0$", 1)],
              [PW, stored.replace("$16384$8$1$", "$1099511627776$8$1$")], [PW, stored + "$extra"],
              [PW, stored[:-4]], [PW, stored[:-2] + "!!"], [PW, "scrypt$16384$8$1$$"], [PW, "scrypt$16384$8$1$AAAA$"],
              [PW, "scrypt$x$8$1$AAAA$AAAA"], [PW, stored.replace("$16384$8$1$", "$32768$8$1$")],
              [PW, stored.replace("$16384$8$1$", "$16384$8$2$")], [PW, stored.replace("$16384$8$1$", "$4194304$8$1$")]]
    checks = [[pw, st, hub_users.check_password(pw, st)] for pw, st in checks]
    pw_ok = []
    for pw in ("", "a" * 9, "a" * 10, "a" * 256, "a" * 257, "ñ" * 10, None, 5):
        try:
            pw_ok.append([pw, {"ok": hub_users.password_ok(pw)}])
        except ValueError as e:
            pw_ok.append([pw, {"err": str(e)}])
    roles = []
    cases = [({"A": "viewer", "B": "admin", "C": ""}, None), ({"A": "boss"}, None), ({"A": 5}, None), ({"A": None, "B": "editor"}, None),
             ([], None), ("x", None), (None, None), ({"A": "viewer"}, ["A"]), ({"A": "viewer", "Z": "viewer"}, ["A"]),
             ({"it's": "nope"}, None), ({"A": ["x"]}, None), ({"A": []}, None), ({"A": 0}, None), ({"A": True}, None),
             ({"A": "reviewer", "B": "editor"}, ["A", "B"])]
    for r, vs in cases:
        try:
            roles.append([r, vs, {"ok": hub_users.clean_roles(r, set(vs) if vs is not None else None)}])
        except ValueError as e:
            roles.append([r, vs, {"err": str(e)}])
    who_cases = []
    people = [None, {"admin": True, "roles": {}}, {"admin": False, "roles": {"V": "viewer", "R": "reviewer", "E": "editor", "A": "admin"}},
              {"admin": False, "roles": {}}, {"admin": False}, {"admin": False, "roles": {"V": "bogus"}}]
    for who in people:
        for right in ("view", "review", "settings", "manage"):
            for vault in (None, "V", "R", "E", "A", "other"):
                who_cases.append([who, right, vault, hub_users.allows(who, right, vault)])
    names = ["Ana", "A", "ab", "a" * 40, "a" * 41, "_ab", "ab cd", "a.b@c-d_e", "ab/c", "ñandú", "ab\n", " ab", "a b "]
    name_cases = [[n, bool(hub_users.NAME.fullmatch(n))] for n in names]
    OUT.write_text(json.dumps({"note": "generated by rust/tools/gen_golden_users.py from scripts/hub_users.py; each op carries "
                                       "Python's result and the users.json it left on disk", "t0": T0, "ops": ops,
                               "hashes": helpers, "checks": checks, "password_ok": pw_ok, "clean_roles": roles,
                               "allows": who_cases, "names": name_cases, "key_admin": key_admin},
                              ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
    shutil.rmtree(tmp, ignore_errors=True)
    print(f"{len(ops)} ops -> {OUT}")


if __name__ == "__main__":
    main()
