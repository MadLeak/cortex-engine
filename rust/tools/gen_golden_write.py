"""Golden fixture for the write path (`learn`, `confirm_provisional`, `save_node` and their helpers). Runs a scripted
scenario with brain_core on temp COPIES of examples/fern-cortex and examples/kitchen-cortex (never inside examples/)
and stores, for each case, the steps that set it up, the operation, the result (message or error and exit code) and the
bytes of every file the case changed. The Rust test replays each case on a fresh copy and compares exactly.

Determinism: brain_core's clock is replaced by a shim (`dt.datetime.now` and `dt.date.today` return a fixed instant,
which a `now` step moves); Rust gets the same instant through CORTEX_FAKE_NOW (tests only). The 8 random hex digits of a
new id are the one volatile thing left, so ids are normalised to `YYYYMMDD-HHMMSS-########` on both sides. CRLF becomes
LF: Python's `Path.write_text` in capture_learning writes the platform newline (CRLF on Windows), Rust writes LF.

Usage: python rust/tools/gen_golden_write.py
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
import time as real_time
from pathlib import Path
from types import SimpleNamespace

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b  # noqa: E402

DEFAULT_NOW = "2026-11-20T10:30:00"
FAKE = [real_dt.datetime.fromisoformat(DEFAULT_NOW)]


class _Date(real_dt.date):
    @classmethod
    def today(cls):
        return cls(FAKE[0].year, FAKE[0].month, FAKE[0].day)


class _DateTime(real_dt.datetime):
    @classmethod
    def now(cls, tz=None):
        f = FAKE[0]
        return cls(f.year, f.month, f.day, f.hour, f.minute, f.second)


class _Time:
    @staticmethod
    def time():
        return FAKE[0].timestamp()

    def __getattr__(self, name):
        return getattr(real_time, name)


class _Shim:
    date, datetime = _Date, _DateTime

    def __getattr__(self, name):
        return getattr(real_dt, name)


b.dt = _Shim()
b.time = _Time()
ID_RE = re.compile(r"(\d{8}-\d{6})-[0-9a-f]{8}")


def norm_text(t):
    return re.sub(r'"g": "[0-9a-f]{8}"', '"g": "########"', ID_RE.sub(r"\1-########", t.replace("\r\n", "\n")))


def set_now(iso):
    FAKE[0] = real_dt.datetime.fromisoformat(iso)


def snapshot(root):
    """rel -> text of every file except the volatile state (usage.jsonl is kept)."""
    out = {}
    for p in sorted(Path(root).rglob("*")):
        if not p.is_file():
            continue
        rel = p.relative_to(root).as_posix()
        if rel.startswith("_brain/state/") and rel != "_brain/state/usage.jsonl":
            continue
        if "__pycache__" in rel or rel.endswith((".lock", ".tmp")):
            continue
        out[rel] = norm_text(p.read_bytes().decode("utf-8"))
    return out


def learn_ns(d):
    return SimpleNamespace(
        title=d["title"], summary=d["summary"], up=d["up"], content=d["content"], evidence=d["evidence"],
        type=d.get("type"), by=d.get("by"), truth=d.get("truth", "current"), contradicts=d.get("contradicts"),
        verify_intent=d.get("verify_intent"), verify_keywords=d.get("verify_keywords"), verify=d.get("verify"),
        system=d.get("system"))


def run_learn(root, d):
    v = b.Vault(root)
    out = io.StringIO()
    try:
        with contextlib.redirect_stdout(out):
            b.cmd_learn(v, learn_ns(d))
        return {"ok": True, "text": norm_text(out.getvalue().rstrip("\n")), "code": 0}
    except b.BrainError as e:
        return {"ok": False, "text": norm_text(str(e)), "code": e.code}


def key_of(v, title):
    return v.node(title).key


def run_step(root, step):
    if "now" in step:
        set_now(step["now"])
    elif "write" in step:
        p = Path(root) / step["write"]
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(step["text"], encoding="utf-8", newline="\n")
    elif "learn" in step:
        run_learn(root, step["learn"])
    elif "usage" in step:
        u = step["usage"]
        v = b.Vault(root)
        key = key_of(v, u["k_title"]) if "k_title" in u else u["k"]
        b.Telemetry(v).record(u["e"], [key], u.get("session"))
    else:
        raise ValueError(step)


def run_op(root, op):
    kind = op["kind"]
    if kind == "learn":
        return run_learn(root, op["args"])
    v = b.Vault(root)
    if kind == "confirm":
        keys = [key_of(v, t) if isinstance(t, str) and not t.startswith("t:") else t for t in op["titles"]]
        return {"ok": True, "confirmed": b.confirm_provisional(v, keys)}
    if kind == "credit":
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            b.cmd_credit(v, SimpleNamespace(used=op["titles"], session=op["session"], by=None))
        # known difference: Python 2.40.0 computes hot.md from the events it read before recording this credit, Rust after
        (Path(root) / "_brain/generated/hot.md").unlink(missing_ok=True)
        return {"ok": True, "text": norm_text(out.getvalue().rstrip("\n"))}
    if kind == "save_node":
        n = v.node(op["title"])
        n.fm.update(op.get("fm", {}))
        n.body += op.get("body_append", "")
        b.save_node(v.root, n, op["touch"])
        return {"ok": True}
    raise ValueError(op)


def play(root, case):
    set_now(DEFAULT_NOW)
    for st in case.get("steps", []):
        run_step(root, st)
    return run_op(root, case["op"])


BASE = dict(
    title="Hose washers harden in frost", summary="Rubber hose washers crack after a frost night.",
    up="Water before 9 am", content="The hose washers cracked after the frost of March 3.",
    evidence="Seen on the plot hose on March 4.", truth="historical")
CURRENT = dict(BASE, truth="current", verify_intent="behavior", verify_keywords=["hose", "washer", "frost"],
               verify=["path Garden Plot/Water before 9 am.md", 'key a.b in config.json = "x: y"'])


def cases():
    L = lambda **kw: {"kind": "learn", "args": dict(BASE, **kw)}   # noqa: E731
    C = lambda **kw: {"kind": "learn", "args": dict(CURRENT, **kw)}   # noqa: E731
    out = []

    def add(name, op, vault="fern-cortex", steps=None):
        out.append({"name": name, "vault": vault, "steps": steps or [], "op": op})

    add("learn_happy_current", C(system=["Linux", " Windows "]))
    add("learn_happy_historical_typed", L(type="procedure", by="tester"))
    add("learn_default_by_config", L())
    add("learn_kitchen_happy", L(up="Green tomatoes become chutney", title="Jars need a hot water bath",
                                 summary="Chutney jars are sealed in a hot water bath."), "kitchen-cortex")
    add("learn_nonascii_fm", L(title="Naive gardeners overwater ferns", summary="Naïve gardeners overwater: ferns rot — a \"classic\"."))
    add("learn_contradicts", L(contradicts="Water before 9 am", title="Evening watering also works"))
    add("learn_contradicts_missing", L(contradicts="No Such Node", title="Evening watering also works"))
    add("learn_inbox_no_concept", L(up="Compost Heap"))
    add("learn_inbox_hint", L(up="Water before 9 a"))
    add("learn_inbox_up_is_domain", L(up="Pests"))
    add("learn_inbox_nonascii_json", L(up="Compost Heap", title="Naive gardeners overwater ferns",
                                      summary="Naïve gardeners overwater \"ferns\"\t☃ \U0001F33F."))
    add("learn_inbox_twice_same_minute", L(up="Compost Heap"), steps=[{"learn": dict(BASE, up="Compost Heap")}])
    add("learn_inbox_other_minute", L(up="Compost Heap"),
        steps=[{"learn": dict(BASE, up="Compost Heap")}, {"now": "2026-11-20T10:31:05"}])
    add("learn_bad_type", L(type="rumor"))
    add("learn_bad_by", L(by="bad name!"))
    add("learn_by_too_long", L(by="x" * 33))
    add("learn_spanish_title", L(title="Regar el jardin con la manguera"))
    add("learn_spanish_n_summary", L(summary="El riego de la mañana"))
    add("learn_no_content", L(content="   "))
    add("learn_no_evidence", L(evidence=""))
    add("learn_links_in_content", L(content="See [[Soil pH is 6.4]] for more."))
    add("learn_links_in_evidence", L(evidence="Per [[Soil pH is 6.4]]."))
    add("learn_too_many_words", L(content=" ".join(["word"] * 200), evidence=" ".join(["fact"] * 101)))
    add("learn_exactly_300_words", L(content=" ".join(["word"] * 200), evidence=" ".join(["fact"] * 100)))
    add("learn_sensitive_generic_token", L(content="Set api_key = a1b2c3d4e5f6g7h8i9j0 in the shell."))
    add("learn_sensitive_aws", L(evidence="Key AKIAABCDEFGHIJKLMNOP leaked."))
    add("learn_sensitive_password", L(content="The login is password: hunter2x on the box."))
    add("learn_sensitive_email", L(content="Ask bob@example.com about it."))
    add("learn_email_allowed_by_config", L(content="Ask bob@example.com about it."), steps=[
        {"write": "_brain/config.json", "text": json.dumps(
            {"vault": "Fern Cortex", "siblings": {}, "half_life_days": 30,
             "allowed_addresses": {"Bob@Example.com": "owner"}, "learner": "fern"}, indent=2) + "\n"}])
    add("learn_sensitive_in_verify_line", C(verify=["grep password: abc123 in notes.txt"]))
    add("learn_local_address_is_fine", L(content="Reach root@server.local from the lab."))
    add("learn_missing_contract", L(truth="current"))
    add("learn_bad_intent", C(verify_intent="vibes"))
    add("learn_keywords_without_intent", L(truth="historical", verify_keywords=["a"]))
    add("learn_too_many_checks", C(verify=["path a"] * 6))
    add("learn_bad_check_form", C(verify=["path a", "check the weather"]))
    add("learn_bad_check_and_intent", C(verify_intent="nope", verify=["xx"]))
    add("learn_near_duplicate", L(title="Last frost date is April 20 on the plot",
                                  summary="The plot's average last frost is April 20; tender plants go out from May 1.",
                                  up="Planting dates count from the last frost"))
    add("learn_near_duplicate_ok_when_contradicting", L(
        title="Last frost date is April 20 on the plot",
                                  summary="The plot's average last frost is April 20; tender plants go out from May 1.",
        up="Planting dates count from the last frost", contradicts="Last frost date is April 20"))
    add("learn_title_exists", L(title="Soil pH is 6.4"))
    add("learn_title_reserved", L(title="Map"))
    add("learn_title_forbidden", L(title="What/why: [x]?"))
    add("learn_title_too_long", L(title="t" * 81))
    add("learn_title_empty", L(title=""))
    add("learn_title_spaces", L(title=" padded "))
    add("learn_summary_empty", L(summary="  "))
    add("learn_summary_too_long", L(summary="s" * 141))
    add("learn_summary_links", L(summary="See [[x]]"))
    add("learn_provisional_cap", L(title="Second washers harden", summary="Another unrelated learning here."), steps=[
        {"write": "_brain/config.json", "text": json.dumps(
            {"vault": "Fern Cortex", "siblings": {}, "half_life_days": 30, "learner": "fern",
             "max_provisional": 1}, indent=2) + "\n"},
        {"learn": BASE}])
    add("learn_provisional_cap_zero", L(), steps=[
        {"write": "_brain/config.json", "text": json.dumps(
            {"vault": "Fern Cortex", "siblings": {}, "max_provisional": 0}, indent=2) + "\n"}])
    add("learn_correction_over_the_cap", L(contradicts="Water before 9 am"), steps=[
        {"write": "_brain/config.json", "text": json.dumps({"vault": "Fern Cortex", "max_provisional": 0}) + "\n"}])
    add("learn_every_problem_in_one_report", L(title="Map", summary="", content="See [[x]]", evidence="", verify_intent="nope",
                                               verify=["xx"] * 6))
    add("learn_up_by_alias_or_case", L(up="water BEFORE 9 am"))
    add("learn_cfg_confirm_sessions_in_message", L(), steps=[
        {"write": "_brain/config.json", "text": json.dumps(
            {"vault": "Fern Cortex", "confirm_sessions": 5}) + "\n"}])
    add("learn_no_config_default_by", L(), steps=[{"write": "_brain/config.json", "text": "{}\n"}])

    # confirm_provisional
    old = [{"now": "2026-11-10T09:00:00"}, {"learn": BASE}, {"now": "2026-11-20T10:30:00"}]
    used = lambda e, s: {"usage": {"k_title": BASE["title"], "e": e, "session": s}}   # noqa: E731
    three = [used("used", "s1"), used("used", "s2"), used("used", "s3")]
    kt = {"kind": "confirm", "titles": [BASE["title"]]}
    add("confirm_enough_sessions", kt, steps=old + three)
    add("confirm_two_sessions_not_enough", kt, steps=old + three[:2])
    add("confirm_same_session_repeated", kt, steps=old + [used("used", "s1")] * 3)
    add("confirm_read_events_do_not_count", kt, steps=old + [used("read", "s1"), used("read", "s2"), used("read", "s3")])
    add("confirm_too_young", kt, steps=[{"learn": BASE}] + three)
    add("confirm_exactly_min_days", kt, steps=[{"now": "2026-11-18T09:00:00"}, {"learn": BASE},
                                               {"now": "2026-11-20T10:30:00"}] + three)
    add("confirm_one_day_old", kt, steps=[{"now": "2026-11-19T09:00:00"}, {"learn": BASE},
                                          {"now": "2026-11-20T10:30:00"}] + three)
    add("confirm_contradicts_outgoing", kt, steps=[
        {"now": "2026-11-10T09:00:00"}, {"learn": dict(BASE, contradicts="Water before 9 am")},
        {"now": "2026-11-20T10:30:00"}] + three)
    add("confirm_contradicts_incoming", kt, steps=old + [
        {"learn": dict(BASE, title="Evening watering also works", summary="Evening is fine for ferns.",
                       contradicts=BASE["title"])}] + three)
    add("confirm_config_one_session", kt, steps=[
        {"write": "_brain/config.json", "text": json.dumps({"vault": "Fern Cortex", "confirm_sessions": 1}) + "\n"}]
        + old + three[:1])
    add("confirm_config_min_days_zero", kt, steps=[
        {"write": "_brain/config.json", "text": json.dumps({"vault": "Fern Cortex", "confirm_min_days": 0}) + "\n"},
        {"learn": BASE}] + three)
    add("confirm_unknown_key", {"kind": "confirm", "titles": ["t:no such note"]}, steps=old + three)
    add("confirm_not_provisional", {"kind": "confirm", "titles": ["Soil pH is 6.4"]}, steps=[
        {"usage": {"k_title": "Soil pH is 6.4", "e": "used", "session": f"s{i}"}} for i in range(5)])
    add("confirm_two_keys_one_ready", {"kind": "confirm", "titles": [BASE["title"], "Second washers harden"]},
        steps=old + [{"learn": dict(BASE, title="Second washers harden", summary="Another unrelated learning here.")}]
        + three)

    # credit: only real sessions opened after the note was planted count toward confirming it
    def ses(sid, created):
        return {"write": f"_brain/state/sessions/{sid}.json", "text": json.dumps(
            {"mode": "normal", "created": created, "queries": 0, "query_bodies": 0, "total_bodies": 0, "visited": [], "credited": False})}

    def credit(sid, *titles):
        return {"kind": "credit", "titles": list(titles) or [BASE["title"]], "session": sid}

    later, before = ses("s3", "2026-11-20T10:00:00"), ses("s3", "2026-11-10T08:00:00")
    add("credit_third_session_confirms", credit("s3"), steps=old + three[:2] + [later])
    add("credit_session_older_than_the_note", credit("s3"), steps=old + three[:2] + [before])
    add("credit_session_of_the_learning_itself", credit("s3"), steps=old + three[:2] + [ses("s3", "2026-11-10T09:00:00")])
    add("credit_first_of_three", credit("s3"), steps=old + [later])
    add("credit_too_young_and_disputed", credit("s3"), steps=[
        {"learn": dict(BASE, contradicts="Water before 9 am")}, ses("s3", "2026-11-21T10:00:00")])
    add("credit_mixed_keys", credit("s3", BASE["title"], "Soil pH is 6.4"), steps=old + three[:2] + [before])
    add("credit_four_sessions_keeps_the_last_three", credit("s4"), steps=old + [
        used("used", "s0"), used("used", "s1"), used("used", "s2"), ses("s4", "2026-11-20T10:00:00")])

    # save_node
    add("save_node_touch", {"kind": "save_node", "title": "Soil pH is 6.4", "fm": {"status": "consolidated", "tags": ["a", "b: c"]},
                            "body_append": "\nAn extra line.\n", "touch": True})
    add("save_node_no_touch", {"kind": "save_node", "title": "Soil pH is 6.4", "fm": {"status": "consolidated"},
                               "body_append": "", "touch": False})
    add("save_node_touch_other_day", {"kind": "save_node", "title": "Pests", "fm": {}, "body_append": "", "touch": True},
        steps=[{"now": "2027-01-02T00:00:00"}])
    return out


def pure(fern, kitchen):
    vs = {"fern-cortex": fern, "kitchen-cortex": kitchen}

    def attempt(fn):
        try:
            return {"ok": fn()}
        except b.BrainError as e:
            return {"err": str(e)}

    P = {}
    P["sensitive"] = []
    texts = [
        ("AKIAABCDEFGHIJKLMNOP", []), ("see sk-ant-api03-abcdefghijklmnopqrstuvwxyz1234", []),
        ("token ghp_abcdefghijklmnopqrstuvwx", []), ("xoxb-1234567890-abcdefgh", []),
        ("-----BEGIN RSA PRIVATE KEY-----", []), ("-----BEGIN PRIVATE KEY-----", []),
        ("Server=db1;Database=x;User Id=u;Password=Secret123;", []),
        ("Data Source=db;Initial Catalog=x;pwd=abc", []),
        ("password: hunter2x", []), ("password: hunter", []), ("password=<redacted>", []), ("password: *****", []),
        ("password: {secret}", []), ("password: [x1234]", []), ("pwd = ab#c", []), ("passwd:abc", []),
        ("PASSWORD = Abcd!", []), ("contraseña: abc123", []), ("contrasena=abc123", []), ("the password is fine", []),
        ("password:   \"abcd1\"", []), ("password: abc1234", []), ("password: a1", []), ("password:", []),
        ("password: ab, cd1234", []), ("my password: aaaa then pwd: bbbb2", []),
        ("token: abcdefgh12345678", []), ("api_key=AAAAAAAAAAAAAAAAAAAA", []), ("api-key = 'a1b2c3d4e5f6g7h8'", []),
        ("client_secret: Zz9Zz9Zz9Zz9Zz9Zz9", []), ("token = short1", []), ("Authorization token: aaaa1111bbbb2222", []),
        ("mail me at bob@example.com", []), ("mail me at bob@example.com", ["bob@example.com"]),
        ("mail BOB@EXAMPLE.COM", ["bob@example.com"]), ("root@server.local", []), ("uv@0.13.0", []),
        ("root@192.0.2.10", []), ("a@b.LOCAL", []), ("user@localhost", []), ("x@y.example.local.com", []),
        ("a@b.localx", []), ("x@y.loca", []), ("x@y.co", []), ("x@y.local", []), ("x@y.lo", []), ("x@y.locals", []),
        ("x@y.local-lab.net", []), ("x@y.com1", []), ("x@y.com-x", []), ("a@@b.com", []), ("a@b.c@d.com", []),
        ("x@y.zlocal", []), ("x@y.localZ", []), ("first.last+tag@sub.domain.org", []), ("é@ü.com", []),
        ("line one\nline two bob@example.com\nthree", []), ("ok\rtoken: abcdefgh12345678", []),
        ("ok password: x1234", []), ("ok\x0bpassword: x1234", []), ("", []), ("nothing here", []),
        ("just a key and a begin", []), ("pass the salt", []), ("@", []),
    ]
    for t, allowed in texts:
        P["sensitive"].append({"text": t, "allowed": allowed, "out": b.sensitive(t, set(allowed))})

    P["contract_errors"] = []
    for intent, kws, checks in [
        (None, [], []), ("", [], []), (None, ["a"], []), ("config", [], []), ("bogus", [], []),
        ("config", ["a"], ["path x"]), ("file", [], ["path x y z", "nopath p", "grep a.* in f", "key a.b in f",
                                                      "nokey a in f = 3", "key a in f = x y",
                                                      "url http://localhost:8080/x field = v",
                                                      "url http://127.0.0.1 f = v", "url http://example.com f = v",
                                                      "version git contains 2.4", "service nginx active",
                                                      "service nginx", "", "  path x  "]),
        ("history", [], ["x"] * 6), ("zzz", [], ["x"] * 7), (None, [], ["path a"]), ("", [], ["bad"]),
        ("code", [], ["grep " + "x" * 80 + " in f", "q" * 70]),
    ]:
        P["contract_errors"].append({"intent": intent, "keywords": kws, "checks": checks,
                                     "out": b.contract_errors(intent, kws, checks)})

    P["add_to_section"] = []
    bodies = [
        "", "\n", "Just text", "## Details\n- [[A]] — a\n", "## Details\n- [[A]] — a\n\n\n", "## details  \n- x\n\n## Other\ny\n",
        "## Details\n- one\n- two\n\n## Connections\n%% c %%\n", "## Connections\n%% c %%\n",
        "text\n\n## Connections\n- related:: [[X]] — y\n", "## Synthesis\ns\n\n## Branches\n- b\n\n## Connections\nc\n",
        "## Details\n\n## Other\nz\n", "## Details\n## Other\nz\n", "## Details\n\n\n## Other\nz", "x\r\ny",
        "## Détails\n- a\n", "  ## Details\n- a\n",
    ]
    for body in bodies:
        for section in ("Details", "Branches", "Connections"):
            P["add_to_section"].append({"body": body, "section": section, "line": "- [[N]] — n",
                                        "out": b.add_to_section(body, section, "- [[N]] — n")})

    P["tokens"] = []
    for t in ["Running quickly through gardens", "Soil pH is 6.4", "The the THE a an", "Regar el jardin", "", "x",
              "Água é vida — Ça va? ñandú", "Hose washers harden in frost", "last frost date: April-20!",
              "caresses ponies dies", "U.S.A. data_set"]:
        P["tokens"].append({"in": t, "out": sorted(b.tokens(t))})

    P["validate_title"], P["validate_summary"], P["node_lookup"] = [], [], []
    for vn, v in vs.items():
        exc = v.node("Soil pH is 6.4") if vn == "fern-cortex" else v.node("Preserving")
        for t in ["Fresh title", "", " x", "x ", "a:b", "a?b/c", "#^[]|*\"<>\\", "Map", "MAP", "claude", "Panel", "Proposals",
                  "t" * 80, "t" * 81, "Soil pH is 6.4", "soil ph is 6.4", "Soil pH is 6,4", "Préserving", "Preserving",
                  "AGENTS", "agents", "Ünïcode ok"]:
            P["validate_title"].append({"vault": vn, "title": t, "except": None,
                                        "out": attempt(lambda: b.validate_title(v, t))})
            P["validate_title"].append({"vault": vn, "title": t, "except": exc.k,
                                        "out": attempt(lambda: b.validate_title(v, t, exc))})
        for name in ["Soil pH is 6.4", "soil ph is 6.4", "SOIL pH IS 6.4", "Watering Time", "watering  TIME", "Soil pH is 6.3", "Soil", "zzzzzzzz", "", "Pests",
                     "Water before 9 a", "Slugs are the main pest", "Slug are the main pest", "Slugs", "Preserve",
                     "Green tomato chutney", "x" * 300]:
            def look():
                return v.node(name).title
            P["node_lookup"].append({"vault": vn, "name": name, "out": attempt(look)})
    for s_ in ["ok", "", "   ", "x" * 140, "x" * 141, "has [[link]]", "ñ" * 140, "ñ" * 141]:
        P["validate_summary"].append({"summary": s_, "out": attempt(lambda: b.validate_summary(s_))})

    P["expected_path"], P["validate_parent"] = [], []
    fern = vs["fern-cortex"]
    parents = [None, {"vault": "fern-cortex", "title": "Pests"}, {"vault": "fern-cortex", "title": "Water before 9 am"},
               {"vault": "fern-cortex", "title": "The drip timer runs 20 minutes at 7 am"},
               {"rel": "A/B/C/D.md", "title": "D", "layer": 2}, {"rel": "A/B/C/D/E.md", "title": "E", "layer": 3},
               {"rel": "A/B/C.md", "title": "C", "layer": 1}, {"rel": "A/B.md", "title": "B", "layer": 4},
               {"rel": "A/B.md", "title": "B", "layer": None}]

    def mk(spec):
        if spec is None:
            return None
        if "vault" in spec:
            return vs[spec["vault"]].node(spec["title"])
        return b.Node(Path(spec["rel"]), spec["title"], {"layer": spec["layer"]} if spec["layer"] else {}, "", [])
    for pi, spec in enumerate(parents):
        for layer in (1, 2, 3, 4, 5):
            P["validate_parent"].append({"layer": layer, "parent": spec,
                                         "out": attempt(lambda: b.validate_parent(layer, mk(spec)))})
            if layer != 1 and spec is None:
                continue   # brain_core would raise AttributeError: callers validate the parent first
            P["expected_path"].append({"layer": layer, "title": "New one", "parent": spec, "out": attempt(
                lambda: b.expected_path(layer, "New one", mk(spec)).as_posix())})
    return P


def main():
    tmp = Path(tempfile.mkdtemp(prefix="write-golden-"))
    try:
        res = {"now": DEFAULT_NOW, "cases": []}
        for case in cases():
            root = tmp / (case["name"] + "-" + case["vault"])
            src = Path(ROOT) / "examples" / case["vault"]
            shutil.copytree(src, root)
            before = snapshot(src)
            result = play(root, case)
            after = snapshot(root)
            changed = {k: v for k, v in after.items() if before.get(k) != v}
            deleted = sorted(k for k in before if k not in after)
            res["cases"].append(dict(case, result=result, files=changed, deleted=deleted))
        fv = tmp / "pure-fern"
        kv = tmp / "pure-kitchen"
        shutil.copytree(Path(ROOT) / "examples" / "fern-cortex", fv)
        shutil.copytree(Path(ROOT) / "examples" / "kitchen-cortex", kv)
        res["pure"] = pure(b.Vault(fv), b.Vault(kv))
        out = Path(ROOT) / "rust" / "fixtures" / "golden" / "write.json"
        out.write_text(json.dumps(res, ensure_ascii=False, indent=1, sort_keys=False) + "\n", encoding="utf-8", newline="\n")
        n_ok = sum(1 for c in res["cases"] if c["result"].get("ok"))
        print(f"{len(res['cases'])} cases ({n_ok} ok, {len(res['cases']) - n_ok} rejected), "
              f"{sum(len(v) for v in res['pure'].values())} pure samples -> {out}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
