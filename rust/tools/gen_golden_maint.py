"""Golden fixture for the read/maintenance commands (`session`, `stats`, `lint`, `doctor`, `activity`, `questions`,
`ideas`, `affinity`, `layers`, `externals`). Runs a scripted scenario with brain_core on temp COPIES of
examples/fern-cortex, examples/kitchen-cortex, template-vault and the synthetic vaults rust/fixtures/vaults/synth-*
(never inside examples/ or fixtures), including vaults with deliberate lint problems built in the copy (broken links,
an oversized node, orphans, non-English text, missing fields, secrets, cycles...). For each case it stores the steps
that set it up, the command, its stdout, error message and exit code, and the bytes of every file it changed. The Rust
test (crates/cortex-index/tests/maint_golden.rs) replays each case on a fresh copy and compares exactly.

Determinism: brain_core's clock is replaced by a shim (`dt.datetime.now`, `dt.date.today` and `time.time` return a
fixed instant, which a `now` step moves); Rust gets the same instant through CORTEX_FAKE_NOW (tests only). The random
hex of new ids and session ids is normalised on both sides, CRLF becomes LF (Python's `Path.write_text` writes the
platform newline on Windows), and temp paths become <TMP>. Git runs without the machine's global/system config.
`doctor` differs on purpose in two lines (no Python version; a forge remote is not asked over the network): the
generator stores Rust's wording for the first and avoids forge remotes.

Usage: python rust/tools/gen_golden_maint.py
"""
import contextlib
import datetime as real_dt
import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time as real_time
from pathlib import Path
from types import SimpleNamespace

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = Path(HERE).parent.parent
SCRIPTS = ROOT / "template-vault" / "_brain" / "scripts"
sys.path.insert(0, str(SCRIPTS))
import brain_core as b  # noqa: E402

DEFAULT_NOW = "2026-11-20T10:30:00"
FAKE = [real_dt.datetime.fromisoformat(DEFAULT_NOW)]
os.environ["GIT_CONFIG_GLOBAL"] = os.devnull
os.environ["GIT_CONFIG_NOSYSTEM"] = "1"
os.environ.pop("CORTEX_SYSTEM", None)


class _Date(real_dt.date):
    @classmethod
    def today(cls):
        return cls(FAKE[0].year, FAKE[0].month, FAKE[0].day)


class _DateTime(real_dt.datetime):
    @classmethod
    def now(cls, tz=None):
        f = FAKE[0]
        return cls(f.year, f.month, f.day, f.hour, f.minute, f.second)


class _Shim:
    date, datetime = _Date, _DateTime

    def __getattr__(self, name):
        return getattr(real_dt, name)


class _Time:
    @staticmethod
    def time():
        return FAKE[0].timestamp()

    def __getattr__(self, name):
        return getattr(real_time, name)


b.dt = _Shim()
b.time = _Time()
ID_RE = re.compile(r"(\d{8}-\d{6})-[0-9a-f]{8}")
SID_RE = re.compile(r"\b(s\d{8}-\d{6})-[0-9a-f]{4}\b")
MTIME = 1763640000   # 2025-11-20 12:00 UTC

SOURCES = {
    "fern-cortex": ROOT / "examples" / "fern-cortex",
    "kitchen-cortex": ROOT / "examples" / "kitchen-cortex",
    "template-vault": ROOT / "template-vault",
    "synth-a": ROOT / "rust" / "fixtures" / "vaults" / "synth-a",
    "synth-b": ROOT / "rust" / "fixtures" / "vaults" / "synth-b",
    "synth-c": ROOT / "rust" / "fixtures" / "vaults" / "synth-c",
}
SIBLINGS = {"fern-cortex": "kitchen-cortex", "kitchen-cortex": "fern-cortex"}


def norm_text(t, tmp=None):
    t = t.replace("\r\n", "\n")
    if tmp:
        for form in {str(tmp), str(tmp).replace("\\", "/")}:
            t = t.replace(form, "<TMP>")
        t = t.replace("<TMP>\\", "<TMP>/")
        t = re.sub(r"<TMP>/([^\n]*)", lambda m: "<TMP>/" + m.group(1).replace("\\", "/"), t)
    t = re.sub(r'"g": "[0-9a-f]{8}"', '"g": "########"', t)
    return SID_RE.sub(r"\1-####", ID_RE.sub(r"\1-########", t))


def set_now(iso):
    FAKE[0] = real_dt.datetime.fromisoformat(iso)


def snapshot(root, tmp):
    """rel -> text of every file except the volatile state (usage.jsonl and tokens_read.json are kept)."""
    out = {}
    keep = {"_brain/state/usage.jsonl", "_brain/state/tokens_read.json"}
    for p in sorted(Path(root).rglob("*")):
        if not p.is_file():
            continue
        rel = p.relative_to(root).as_posix()
        if rel.startswith("_brain/state/") and rel not in keep:
            continue
        if rel.startswith(".git/") or "__pycache__" in rel or rel.endswith((".lock", ".tmp", ".pyc")):
            continue
        if rel.startswith("_brain/scripts/"):
            continue
        out[rel] = norm_text(p.read_bytes().decode("utf-8", "replace"), tmp)
    return out


def args_of(name, d):
    defaults = {
        "session": dict(action="status", mode="normal", session=None, by=None),
        "stats": {}, "affinity": {}, "doctor": {},
        "lint": dict(fix=False, quiet=False),
        "activity": dict(event="rested", nodes=None, note=None, alarm=False),
        "questions": dict(action="status", file=None, limit=100),
        "ideas": dict(min_count=4, limit=5, dry_run=False),
        "externals": dict(clean=False),
        "layers": dict(to=None),
    }[name]
    return SimpleNamespace(**{**defaults, **d})


def fill(d, root):
    return {k: (v.replace("{root}", str(root)) if isinstance(v, str) else v) for k, v in d.items()}


def run_cmd(root, tmp, cmd):
    root = Path(root)
    v = b.Vault(root)
    b.PANEL_TEMPLATE = root / "_brain" / "scripts" / "panel.html"
    b.__file__ = str(root / "_brain" / "scripts" / "brain_core.py")
    a = args_of(cmd["name"], fill(cmd.get("args", {}), root))
    out = io.StringIO()
    err, code = None, 0
    try:
        with contextlib.redirect_stdout(out):
            code = getattr(b, "cmd_" + cmd["name"])(v, a) or 0
    except b.BrainError as e:
        err, code = str(e), e.code
    text = out.getvalue()
    if cmd["name"] == "doctor":
        text = re.sub(r"\A✔ Python [^\n]*", "✔ Python (not needed: this is the Rust engine)", text)
    return {"out": norm_text(text, tmp), "err": None if err is None else norm_text(err, tmp), "code": code}


MTIME = 1_797_076_800   # the day the Rust test gives every file it writes (pin_mtime)


def key_of(v, title):
    return v.node(title).key


def run_step(root, case_dir, step, tmp):
    if "now" in step:
        set_now(step["now"])
    elif "write" in step:
        p = Path(root) / step["write"]
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(step["text"], encoding="utf-8", newline="\n")
        os.utime(p, (MTIME, MTIME))   # lint --fix dates a note by it: never the day of the run
    elif "write_hex" in step:   # bytes that are not text
        (Path(root) / step["write_hex"]).write_bytes(bytes.fromhex(step["hex"]))
    elif "delete" in step:
        (Path(root) / step["delete"]).unlink(missing_ok=True)
    elif "mtime" in step:
        os.utime(Path(root) / step["mtime"]["path"], (step["mtime"]["epoch"], step["mtime"]["epoch"]))
    elif "mtime_all" in step:
        for p in Path(root).rglob("*.md"):
            os.utime(p, (step["mtime_all"], step["mtime_all"]))
    elif "usage" in step:
        u = step["usage"]
        v = b.Vault(root)
        key = key_of(v, u["k_title"]) if "k_title" in u else u["k"]
        b.Telemetry(v).record(u["e"], [key], u.get("session"), group=u.get("group"))
    elif "git" in step:
        subprocess.run(["git", "-C", str(root), *step["git"]], capture_output=True, check=True)
    elif "scripts" in step:
        target = Path(case_dir) / step["scripts"] / "_brain" / "scripts"
        target.mkdir(parents=True, exist_ok=True)
        for f in ("brain.py", "brain_core.py", "panel.html"):
            shutil.copy(SCRIPTS / f, target / f)
    elif "write_in" in step:   # a file in a sibling vault dir next to the vault
        p = Path(case_dir) / step["write_in"] / step["path"]
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(step["text"], encoding="utf-8", newline="\n")
    elif "cmd" in step:
        run_cmd(root, tmp, step["cmd"])
    elif "visit" in step:   # a session read a body: append the node to the agent's open task session
        v = b.Vault(root)
        s = b.Sessions(v)
        sid = s.open_task(step["visit"]["by"])
        d = s.load(sid)
        d["visited"].append(key_of(v, step["visit"]["title"]))
        s.save(sid, d)
    else:
        raise ValueError(step)


def play(case_dir, tmp, case):
    set_now(DEFAULT_NOW)
    root = Path(case_dir) / case["dirname"]
    for st in case.get("steps", []):
        run_step(root, case_dir, st, tmp)
    return root


# --------------------------------------------------------------------------- notes for the broken vaults
def fm(**kw):
    order = ["id", "layer", "type", "summary", "up", "aliases", "status", "source", "external", "created", "updated"]
    lines = []
    for k in order + [k for k in kw if k not in order]:
        if k in kw:
            v = kw[k]
            lines.append(f"{k}:" if v is None else f"{k}: {v}")
    return "---\n" + "\n".join(lines) + "\n---\n"


def W(rel, text):
    return {"write": rel, "text": text}


def n2(rel, title, up="Garden Plot", summary=None, extra=None, body="", layer=2, typ="concept", i=None, **kw):
    f = dict(id=i or f"20261101-0900{len(title) % 60:02d}-{abs(hash_(title)) % 0xffffffff:08x}", layer=layer, type=typ,
             summary=f'"{summary or title + " summary."}"', up=f'"[[{up}]]"', aliases="[]", status="seed",
             created="2026-11-01", updated="2026-11-01")
    f.update(kw)
    f.update(extra or {})
    return W(rel, fm(**f) + "\n" + body)


def hash_(s):
    h = 0
    for c in s:
        h = (h * 131 + ord(c)) % (1 << 32)
    return h


CONN = "\n## Connections\n%% c %%\n"


SKILLS = "_attachments/skills/"


def seal(text):
    return hashlib.sha256(text.encode("utf-8").replace(b"\r\n", b"\n")).hexdigest()


def skill_steps_good():
    """A skill with one part and one sealed script whose copy on disk has CRLF line endings."""
    code, test = "print('drip')\r\nprint('ñandú')\r\n", "import drip\n"
    return [W(SKILLS + "drip/scripts/drip.py", code), W(SKILLS + "drip/tests/test_drip.py", test),
            n2("Garden Plot/Drip Skill/Drip Skill.md", "Drip Skill", layer=1, typ="domain", skill="drip", skill_version="1.0.0",
               skill_invocation="auto", skill_description='"Runs the drip line."'),
            n2("Garden Plot/Drip Skill/Drip Part.md", "Drip Part", up="Drip Skill", skill_load="on-demand"),
            n2("Garden Plot/Drip Skill/Drip Part/Drip Script.md", "Drip Script", up="Drip Part", layer=3, typ="procedure",
               artifacts=f'["{SKILLS}drip/scripts/./drip.py {seal(code)}"]', artifact_tests=f'"{SKILLS}drip/tests/test_drip.py {seal(test)}"')]


def skill_steps_broken():
    secret = "contact = 'bob@example.com'\n"
    sha = "0" * 64
    items = [f"{SKILLS}drip/gone.py {sha}", f"{SKILLS}drip/leak.py {sha}", f"{SKILLS}drip/leak.py {seal(secret)}",
             f"{SKILLS}drip/../leak.py {sha}", f"{SKILLS}leak.py {sha}", f"{SKILLS}drip {sha}", f"{SKILLS}drip/sub {sha}",
             f"{SKILLS}drip/leak.py {sha.replace('0', 'A')}", "ñ" * 90]
    return [W(SKILLS + "drip/leak.py", secret), W(SKILLS + "drip/sub/x.txt", "x\n"),
            n2("Top Skill/Top Skill.md", "Top Skill", up="MAP", layer=1, typ="domain", skill="Top_Skill", skill_invocation="sometimes"),
            n2("Garden Plot/Bare Skill/Bare Skill.md", "Bare Skill", layer=1, typ="domain", skill=None, skill_version='""', skill_load="core"),
            n2("Garden Plot/Skill On L2.md", "Skill On L2", skill="on-l2", skill_version=1, skill_invocation="[auto]",
               skill_description="true", skill_load="always", artifacts=None),
            n2("Garden Plot/Water before 9 am/Bad Script.md", "Bad Script", up="Water before 9 am", layer=3, typ="procedure",
               artifacts=json.dumps(items, ensure_ascii=False), artifact_tests="[]")]


def unsettled_steps():
    latin = n2("Garden Plot/Latin.md", "Latin", body="caf\u00e9 and more\n")["text"]
    bom = n2("Garden Plot/With Bom.md", "With Bom", body="fine\n")["text"]
    old = dict(up="Water before 9 am", layer=3, typ="fact", status="provisional", created="2026-09-01")
    used = lambda s, **kw: json.dumps({"t": "2026-11-02T10:00:00", "s": s, "e": "used", "k": "20260901-090000-0000aaaa", **kw})   # noqa: E731
    return [{"write_hex": "Garden Plot/Latin.md", "hex": latin.encode("latin-1").hex()},
            {"write_hex": "Garden Plot/With Bom.md", "hex": (b"\xef\xbb\xbf" + bom.encode("utf-8")).hex()},
            n2("Garden Plot/Conflicted.md", "Conflicted", body="<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> other\n"),
            n2("Garden Plot/Heading.md", "Heading", body="A title\n=======\n<<<<<<<< eight is not a mark\n"),
            n2("Garden Plot/Water before 9 am/Old A.md", "Old A", i="20260901-090000-0000aaaa", learned_by="claude", **old),
            n2("Garden Plot/Water before 9 am/Old B.md", "Old B", **old),
            n2("Garden Plot/Water before 9 am/Settled.md", "Settled", **{**old, "status": "seed"}, learned_by="claude", confirmed="2026-10-01"),
            W("_brain/state/usage.jsonl", "\n".join([used("s1"), used("s1"), used("s2", ok=False), "<<<<<<< HEAD", used("s3")]) + "\n"),
            W("_brain/state/hot.jsonl", '{"t": "2026-11-01T10:00:00", "keys": ["a"]}\n<<<<<<< HEAD\n{"t": "2026-11-02T10:00:00"}\n')]


def broken_steps():
    S = []
    S.append(W("Stray Note.md", "# nothing here\n"))
    S.append(W("Garden Plot/No Frontmatter.md", "Just text with a [[Soil pH is 6.4]] link.\n"))
    S.append(W("Garden Plot/Bad Fm Line.md", "---\nid: 20261101-090000-aaaaaaaa\nthis is not valid\nlayer: 2\n---\n\nbody\n"))
    S.append(n2("Garden Plot/El riego de la mañana.md", "El riego de la mañana", summary="Se riega por la mañana en la parcela, nunca de noche."))
    S.append(n2("Garden Plot/Oversized.md", "Oversized", body="## Idea\n" + " ".join(f"word{i}" for i in range(340)) + "\n"))
    S.append(n2("Garden Plot/Orphan Fact.md", "Orphan Fact", body=(
        "## Idea\nWrite to bob@example.com or root@server.local. See [[Ghost Note]] and [[Soil pH is 6.4]].\n"
        "Key AKIAABCDEFGHIJKLMNOP and token: abcdefgh12345678 and password: hunter2x here.\n"
        "Open obsidian://open?vault=A&file=B and mail ok@example.org allowed? plain.\n\n## Connections\n"
        "- related:: [[Soil pH is 6.4]] — fine reason\n- bogus:: [[Soil pH is 6.4]] — unknown type\n"
        "- related:: [[Water before 9 am]]\n- related:: [[Orphan Fact]] — itself\n"
        "- related:: [[Soil pH is 6.4]] — duplicate\n- related:: [[Old Note]] — archived\n"
        "- related:: [[Missing Target]] — broken\n- this one is [[malformed]] bullet\n")))
    S.append(W("_archive/Old Note.md", fm(id="20261001-090000-bbbbbbbb", layer=3, type="fact", summary='"old"', up='"[[Soil pH is 6.4]]"',
                                         aliases="[]", status="obsolete", created="2026-10-01") + "\nold\n"))
    S.append(W("Garden Plot/Missing Fields.md", "---\nlayer: 2\n---\n\n## Idea\nx\n"))
    S.append(W("Garden Plot/Layer Nine.md", fm(id="20261101-090001-cccccccc", layer=9, type="fact", summary='"x"', up='"[[Garden Plot]]"', status="seed") + "\nx\n"))
    S.append(n2("Garden Plot/Wrong Type.md", "Wrong Type", layer=3, typ="concept", up="Water before 9 am"))
    S.append(n2("Pests/Cycle A.md", "Cycle A", up="Cycle B"))
    S.append(n2("Pests/Cycle B.md", "Cycle B", up="Cycle A"))
    S.append(W("Crowded/Crowded.md", fm(id="20261101-090002-dddddddd", layer=1, type="domain", summary='"many"', up='"[[MAP]]"', aliases="[]",
                                       status="seed", created="2026-11-01") + "\n## Branches\n"))
    for i in range(13):
        S.append(n2(f"Crowded/Concept {i:02d}.md", f"Concept {i:02d}", up="Crowded"))
    S.append(n2("Garden Plot/Bad System.md", "Bad System", extra={"system": "Ubuntu 20"}))
    S.append(n2("Garden Plot/Bad Contract.md", "Bad Contract", extra={
        "verify_intent": "vibes", "verify_keywords": "notalist", "verify": "check the weather"}))
    S.append(n2("Garden Plot/Bad Status.md", "Bad Status", status="weird", i="bad-id"))
    S.append(n2("Garden Plot/Dup Id.md", "Dup Id", i="20261030-120949-f69f06d4"))
    S.append(n2("Garden Plot/Odd #title^.md", "Odd #title^"))
    S.append(n2("Garden Plot/" + "x" * 85 + ".md", "x" * 85))
    S.append(n2("Pests/Dup Title.md", "Dup Title"))
    S.append(n2("Garden Plot/Dup Title.md", "Dup Title"))
    S.append(n2("Garden Plot/Lost Parent.md", "Lost Parent", up="Nowhere"))
    S.append(W("Garden Plot/No Up.md", fm(id="20261101-090003-eeeeeeee", layer=2, type="concept", summary='"no up"', status="seed") + "\nx\n"))
    S.append(W("Elsewhere/Misplaced.md", fm(id="20261101-090004-ffffffff", layer=1, type="domain", summary='"misplaced"', up='"[[MAP]]"',
                                           aliases="[]", status="seed", created="2026-11-01") + "\n"))
    S.append(n2("Garden Plot/Tool Concept.md", "Tool Concept", typ="tool"))
    S.append(n2("Pests/Wrong Folder Leaf.md", "Wrong Folder Leaf", layer=3, typ="fact", up="Water before 9 am"))
    S.append(n2("Garden Plot/Bad External.md", "Bad External", extra={
        "external": '["obsidian://open?vault=Kitchen%20Cortex&file=Jars", "not a uri"]'}))
    S.append(n2("Garden Plot/Not Mapped.md", "Not Mapped", up="MAP"))
    S.append(W("_brain/config.json", json.dumps({"vault": "Broken Cortex", "siblings": {"Kitchen Cortex": "../kitchen-cortex"},
                                                 "warn_dependency_on": ["Kitchen Cortex"], "half_life_days": 30,
                                                 "allowed_addresses": {"OK@example.org": "owner"}}, indent=2) + "\n"))
    return S


def fixable_steps():
    """Notes that lint --fix repairs: no id, no created, no status, no type, null aliases/external."""
    S = [{"mtime_all": MTIME}]
    S.append(W("Garden Plot/Fixme One.md", "---\nlayer: 2\nsummary: \"needs fixing\"\nup: \"[[Garden Plot]]\"\naliases:\nexternal:\n---\n\n## Idea\nx\n"))
    S.append(W("Garden Plot/Fixme Two.md", "---\nlayer: 3\nsummary: \"needs fixing too\"\nup: \"[[Water before 9 am]]\"\ncreated: 2026-01-02\n---\n\nx\n"))
    S.append(W("Garden Plot/Fixme Three.md", "---\nlayer: 1\nsummary: \"a domain\"\nup: \"[[MAP]]\"\n---\n\nx\n"))
    S.append(W("Garden Plot/Plain.md", "no frontmatter\n"))
    S.append({"mtime": {"path": "Garden Plot/Fixme One.md", "epoch": MTIME + 86400 * 3}})
    return S


# --------------------------------------------------------------------------- cases
def cases():
    out = []

    def add(name, vault, cmd, steps=None, activity=False):
        out.append({"name": name, "vault": vault, "dirname": vault, "steps": steps or [], "cmd": cmd, "activity": activity})

    def C(name, **args):
        return {"name": name, "args": args}

    # the read commands on every vault as they are
    for v in SOURCES:
        s = v.replace("-", "_")
        add(f"stats_{s}", v, C("stats"))
        add(f"lint_{s}", v, C("lint"))
        add(f"lint_quiet_{s}", v, C("lint", quiet=True))
        add(f"affinity_{s}", v, C("affinity"))
        add(f"layers_{s}", v, C("layers"))
        add(f"ideas_dry_{s}", v, C("ideas", dry_run=True))
        add(f"ideas_dry_min2_{s}", v, C("ideas", dry_run=True, min_count=2, limit=3))
        add(f"questions_status_{s}", v, C("questions", action="status"))
        add(f"questions_todo_{s}", v, C("questions", action="todo", limit=3))
        add(f"externals_{s}", v, C("externals"))
        add(f"session_status_{s}", v, C("session", action="status"))
        add(f"doctor_{s}", v, C("doctor"))
    # lint on the deliberately broken vault
    add("lint_broken", "fern-cortex", C("lint"), steps=broken_steps())
    add("lint_broken_quiet", "fern-cortex", C("lint", quiet=True), steps=broken_steps())
    add("stats_broken", "fern-cortex", C("stats"), steps=broken_steps())
    add("affinity_broken", "fern-cortex", C("affinity"), steps=broken_steps())
    add("questions_status_broken", "fern-cortex", C("questions", action="status"), steps=broken_steps())
    add("ideas_dry_broken", "fern-cortex", C("ideas", dry_run=True, min_count=2), steps=broken_steps())
    add("externals_broken", "fern-cortex", C("externals"), steps=broken_steps())
    add("doctor_broken", "fern-cortex", C("doctor"), steps=broken_steps())
    # skill notes: their keys and the files they specify
    add("lint_skills_good", "fern-cortex", C("lint"), steps=skill_steps_good())
    add("lint_skills_broken", "fern-cortex", C("lint"), steps=skill_steps_broken())
    # a badly saved note, a conflict left in one, provisional notes nobody settled
    add("lint_unsettled", "fern-cortex", C("lint"), steps=unsettled_steps())
    add("lint_unsettled_quiet", "fern-cortex", C("lint", quiet=True), steps=unsettled_steps())
    add("stats_unsettled", "fern-cortex", C("stats"), steps=unsettled_steps())
    add("doctor_unsettled", "fern-cortex", C("doctor"), steps=unsettled_steps())
    # more than 200 findings
    flood = [n2(f"Garden Plot/Flood {i:03d}.md", f"Flood {i:03d}", up="Nowhere", i=f"2026110{i % 10}-0900{i % 60:02d}-{i:08x}") for i in range(130)]
    add("lint_flood", "fern-cortex", C("lint"), steps=flood)
    add("lint_flood_quiet", "fern-cortex", C("lint", quiet=True), steps=flood)
    # lint --fix
    add("lint_fix", "fern-cortex", C("lint", fix=True), steps=fixable_steps())
    add("lint_fix_quiet", "fern-cortex", C("lint", fix=True, quiet=True), steps=fixable_steps())
    add("lint_fix_clean_vault", "kitchen-cortex", C("lint", fix=True), steps=[{"mtime_all": MTIME}])
    add("lint_fix_twice", "fern-cortex", C("lint", fix=True), steps=fixable_steps() + [
        {"cmd": C("lint", fix=True)}, {"now": "2026-11-21T08:00:00"}])
    # four layers
    four = [W("_brain/config.json", json.dumps({"vault": "Fern Cortex", "layers": 4}) + "\n"),
            n2("Garden Plot/Water before 9 am/The drip timer runs 20 minutes at 7 am/Drip detail.md", "Drip detail", layer=4, typ="fact",
               up="The drip timer runs 20 minutes at 7 am"),
            n2("Garden Plot/Water before 9 am/Direct L4.md", "Direct L4", layer=4, typ="fact", up="Water before 9 am")]
    add("lint_four_layers", "fern-cortex", C("lint"), steps=four)
    add("layers_four", "fern-cortex", C("layers"), steps=four)
    add("layers_bad_count", "fern-cortex", C("layers"), steps=[W("_brain/config.json", json.dumps({"vault": "x", "layers": 9}) + "\n")])
    add("lint_layers_bool", "fern-cortex", C("lint"), steps=[W("_brain/config.json", json.dumps({"vault": "x", "layers": True}) + "\n")])
    add("doctor_bad_layers", "fern-cortex", C("doctor"), steps=[W("_brain/config.json", json.dumps({"vault": "x", "layers": 7, "schema": 9}) + "\n")])
    # layers --to
    add("layers_to_same", "fern-cortex", C("layers", to=3))
    add("layers_to_fewer", "fern-cortex", C("layers", to=2), steps=four)
    add("layers_to_many", "fern-cortex", C("layers", to=6))
    add("layers_to_4_fern", "fern-cortex", C("layers", to=4))
    add("layers_to_5_fern", "fern-cortex", C("layers", to=5))
    add("layers_to_4_template", "template-vault", C("layers", to=4))
    add("layers_to_5_template", "template-vault", C("layers", to=5))
    add("layers_to_5_after_4", "template-vault", C("layers", to=5), steps=[{"cmd": C("layers", to=4)}])
    add("layers_to_4_template_no_extras", "template-vault", C("layers", to=4), steps=[
        {"delete": "_brain/Layers.base"}, {"delete": ".obsidian/graph.json"}])
    # usage-driven: affinity, ideas, stats
    keys = ["Water before 9 am", "Soil pH is 6.4", "Slugs are the main pest", "Bed B gets afternoon shade", "Garden Plot"]
    use = [{"now": "2026-11-10T09:00:00"}]
    for i, (t1, t2) in enumerate([(keys[0], keys[1]), (keys[0], keys[2]), (keys[1], keys[2]), (keys[3], keys[2]), (keys[3], keys[4])]):
        for t in (t1, t2):
            use.append({"usage": {"k_title": t, "e": "used", "session": f"s{i}", "group": f"g{i}"}})
        use.append({"usage": {"k_title": t1, "e": "read", "session": f"r{i}"}})
        use.append({"usage": {"k_title": t2, "e": "read", "session": f"r{i}"}})
        use.append({"now": f"2026-11-{11 + i:02d}T09:00:00"})
    use += [{"usage": {"k_title": keys[0], "e": "validated", "session": "v"}}, {"usage": {"k_title": keys[2], "e": "activated", "session": "v"}},
            {"now": DEFAULT_NOW}]
    add("affinity_usage", "fern-cortex", C("affinity"), steps=use)
    add("affinity_usage_kitchen", "kitchen-cortex", C("affinity"), steps=[
        {"now": "2026-11-15T09:00:00"}, {"usage": {"k_title": "Preserving", "e": "used", "session": "a", "group": "g"}},
        {"usage": {"k_title": "Green tomatoes become chutney", "e": "used", "session": "a", "group": "g"}}, {"now": DEFAULT_NOW}])
    add("affinity_halflife_7", "fern-cortex", C("affinity"), steps=use + [W("_brain/config.json", json.dumps({"vault": "Fern Cortex", "half_life_days": 7}) + "\n")])
    add("affinity_bad_usage_lines", "fern-cortex", C("affinity"), steps=use + [
        W("_brain/state/usage.jsonl", open_usage_extra())])
    # tokens read
    reads = {"20261030-120949-f69f06d4": 1200, "t:nonexistent note": 40, "20261030-120949-d9105233": 1200, "zzz": 5}
    add("stats_tokens_read", "fern-cortex", C("stats"), steps=[W("_brain/state/tokens_read.json", json.dumps(reads))])
    add("stats_tokens_read_corrupt", "fern-cortex", C("stats"), steps=[W("_brain/state/tokens_read.json", "{not json")])
    # ideas with co-activation and shared words, written to _inbox
    link_use = [{"now": "2026-11-15T09:00:00"}]
    for g in range(2):
        for t in ("Soil pH is 6.4", "Surplus harvest goes to the kitchen"):
            link_use.append({"usage": {"k_title": t, "e": "used", "session": f"x{g}", "group": f"gg{g}"}})
    link_use.append({"now": DEFAULT_NOW})
    add("ideas_links_dry", "fern-cortex", C("ideas", dry_run=True, min_count=2), steps=link_use)
    add("ideas_links_write", "fern-cortex", C("ideas", min_count=2), steps=link_use)
    add("ideas_links_write_twice", "fern-cortex", C("ideas", min_count=2), steps=link_use + [{"cmd": C("ideas", min_count=2)}])
    add("ideas_links_dismissed", "fern-cortex", C("ideas", min_count=2), steps=link_use + [
        {"cmd": C("ideas", min_count=2)}, {"delete": "_inbox/2026-11-20 Idea- link Soil pH is 6.4 and Surplus harvest goes to the kitchen.md"}])
    for v in ("synth-a", "synth-b", "synth-c"):
        s = v.replace("-", "_")
        add(f"ideas_write_{s}", v, C("ideas", min_count=3, limit=2))
        add(f"ideas_write_twice_{s}", v, C("ideas", min_count=3, limit=2), steps=[{"cmd": C("ideas", min_count=3, limit=2)}])
        add(f"ideas_limit_neg_{s}", v, C("ideas", dry_run=True, min_count=3, limit=-1))
        add(f"ideas_min1_{s}", v, C("ideas", dry_run=True, min_count=1, limit=50))
    add("ideas_write_broken", "fern-cortex", C("ideas", min_count=2, limit=3), steps=broken_steps())
    # questions
    fern_ids = {"Water before 9 am": "20261030-120949-f69f06d4", "Garden Plot": "20261030-120949-d9105233"}
    q_lines = [
        {"id": fern_ids["Water before 9 am"], "en": ["How early are beds watered?", "  ", "When is watering done"] + ["q"] * 12,
         "es": ["¿Cuándo se riega?", "riego"]},
        {"id": fern_ids["Garden Plot"], "en": ["What is in the plot"], "es": []},
        {"id": "no-such-id", "en": ["x"], "es": ["y"]},
        {"id": fern_ids["Garden Plot"], "en": [], "es": []},
        {"id": fern_ids["Garden Plot"], "en": ["The password: hunter2x is on the shed"], "es": []},
        {"id": 12345, "en": ["a"]},
    ]
    qfile = W("_log/qimport.jsonl", "\n".join(json.dumps(x, ensure_ascii=False) for x in q_lines[:2]) + "\nnot json at all\n\n" +
              "\n".join(json.dumps(x, ensure_ascii=False) for x in q_lines[2:]) + "\n")
    good = W("_log/qgood.jsonl", "\n".join(json.dumps(x, ensure_ascii=False) for x in q_lines[:2]) + "\n")
    add("questions_import_mixed", "fern-cortex", C("questions", action="import", file="{root}/_log/qimport.jsonl"), steps=[qfile])
    add("questions_import_good", "fern-cortex", C("questions", action="import", file="{root}/_log/qgood.jsonl"), steps=[good])
    add("questions_import_only_bad", "fern-cortex", C("questions", action="import", file="{root}/_log/qbad.jsonl"), steps=[
        W("_log/qbad.jsonl", "nope\n" + json.dumps(q_lines[2]) + "\n")])
    add("questions_import_no_file", "fern-cortex", C("questions", action="import"))
    add("questions_status_after_import", "fern-cortex", C("questions", action="status"), steps=[good, {"cmd": C("questions", action="import", file="{root}/_log/qgood.jsonl")}])
    add("questions_todo_after_import", "fern-cortex", C("questions", action="todo", limit=2), steps=[good, {"cmd": C("questions", action="import", file="{root}/_log/qgood.jsonl")}])
    add("questions_todo_stale", "fern-cortex", C("questions", action="todo", limit=50), steps=[good, {"cmd": C("questions", action="import", file="{root}/_log/qgood.jsonl")},
        W("Garden Plot/Water before 9 am.md", fern_water_changed())])
    add("questions_status_stale", "fern-cortex", C("questions", action="status"), steps=[good, {"cmd": C("questions", action="import", file="{root}/_log/qgood.jsonl")},
        W("Garden Plot/Water before 9 am.md", fern_water_changed())])
    kq = W("_log/kall.jsonl", "".join(json.dumps({"id": i, "en": ["q"], "es": ["p"]}) + "\n" for i in all_ids(SOURCES["kitchen-cortex"])))
    add("questions_todo_none", "kitchen-cortex", C("questions", action="todo"), steps=[
        kq, {"cmd": C("questions", action="import", file="{root}/_log/kall.jsonl")}])
    add("questions_status_all_done", "kitchen-cortex", C("questions", action="status"), steps=[
        kq, {"cmd": C("questions", action="import", file="{root}/_log/kall.jsonl")}])
    add("questions_import_drops_deleted", "fern-cortex", C("questions", action="import", file="{root}/_log/qgood.jsonl"), steps=[
        W("_brain/questions.jsonl", json.dumps({"key": "gone", "hash": "x", "en": ["a"], "es": []}) + "\n" + "garbage\n"), good])
    add("questions_import_overwrites_unicode", "fern-cortex", C("questions", action="import", file="{root}/_log/qu.jsonl"), steps=[
        W("_log/qu.jsonl", json.dumps({"id": fern_ids["Garden Plot"], "en": ["Naïve ünïcode — ☃ \U0001F33F?"], "es": ["¿Qué tal?"]}) + "\n")])
    add("questions_todo_limit_zero", "fern-cortex", C("questions", action="todo", limit=0))
    # activity
    nodes = W("_log/nodes.txt", "Water before 9 am\n  soil ph is 6.4  \n20261030-120949-d9105233\nunknown thing\n\nwater before 9 am\n")
    add("activity_plain", "fern-cortex", C("activity", event="rested"), activity=True)
    add("activity_note_alarm", "fern-cortex", C("activity", event="measured", note="The bench fell \u2014 \u00f1" + "x" * 200, alarm=True), activity=True)
    add("activity_nodes", "fern-cortex", C("activity", event="dreamed", nodes="{root}/_log/nodes.txt", note="dreaming"), steps=[nodes], activity=True)
    add("activity_append_twice", "fern-cortex", C("activity", event="rested", note="second"), steps=[
        nodes, {"cmd": C("activity", event="dreamed", nodes="{root}/_log/nodes.txt")}, {"now": "2026-11-20T10:31:00"},
        {"cmd": C("activity", event="dreamed", nodes="{root}/_log/nodes.txt")}], activity=True)
    add("activity_existing_events", "fern-cortex", C("activity", event="rested"), steps=[
        W("_brain/state/activity.js", 'window.BRAIN_ACTIVITY = {"vault":"Fern Cortex","updated":"2026-11-19T10:00:00","events":[{"t":"2026-11-19T10:00:00","s":null,"e":"recall","q":"hello; world","n":2,"i":41},{"t":"x","e":"read","title":"Ünï","layer":3,"i":42}]};\n')], activity=True)
    add("activity_garbage_existing", "fern-cortex", C("activity", event="rested"), steps=[W("_brain/state/activity.js", "garbage")], activity=True)
    add("activity_cap_400", "fern-cortex", C("activity", event="rested"), steps=[
        W("_brain/state/activity.js", "window.BRAIN_ACTIVITY = " + json.dumps({"vault": "x", "updated": "t", "events": [
            {"t": "t", "s": None, "e": "read", "title": f"n{i}", "layer": 3, "i": i} for i in range(1, 401)]}, separators=(",", ":")) + ";\n")], activity=True)
    # sessions
    for mode in ("quick", "normal", "deep"):
        add(f"session_new_{mode}", "fern-cortex", C("session", action="new", mode=mode))
        add(f"session_new_by_{mode}", "fern-cortex", C("session", action="new", mode=mode, by="Claude Code"))
    add("session_new_by_replaces", "fern-cortex", C("session", action="new", by="claude-code"), steps=[
        {"cmd": C("session", action="new", by="claude-code")}])
    add("session_new_by_auto_credit", "fern-cortex", C("session", action="new", by="claude-code"), steps=[
        {"cmd": C("session", action="new", by="claude-code")}, {"visit": {"by": "claude-code", "title": "Soil pH is 6.4"}}])
    add("session_close_by", "fern-cortex", C("session", action="close", by="claude-code"), steps=[{"cmd": C("session", action="new", by="claude-code")}])
    add("session_close_by_credit", "fern-cortex", C("session", action="close", by="claude-code"), steps=[
        {"cmd": C("session", action="new", by="claude-code")}, {"visit": {"by": "claude-code", "title": "Soil pH is 6.4"}}])
    add("session_close_nothing_open", "fern-cortex", C("session", action="close", by="codex"))
    add("session_close_needs_arg", "fern-cortex", C("session", action="close"))
    add("session_close_unknown_sid", "fern-cortex", C("session", action="close", session="sdoesnotexist"))
    add("session_close_bad_sid", "fern-cortex", C("session", action="close", session="../x"))
    add("session_status_by", "fern-cortex", C("session", action="status", by="claude-code"), steps=[{"cmd": C("session", action="new", by="claude-code", mode="deep")}])
    add("session_status_by_closed_then_none", "fern-cortex", C("session", action="status", by="claude-code"), steps=[
        {"cmd": C("session", action="new", by="claude-code")}, {"cmd": C("session", action="close", by="claude-code")}])
    add("session_status_unknown_sid", "fern-cortex", C("session", action="status", session="snope"))
    ptr_ok = {"sid": "s20261120-100000-abcd", "touched": 4102444800}
    sess = {"mode": "normal", "created": "2026-11-20T10:00:00", "queries": 3, "query_bodies": 2, "total_bodies": 4,
            "visited": ["a", "b", "c"], "credited": False}
    add("session_status_auto_pointer", "fern-cortex", C("session", action="status"), steps=[
        W("_brain/state/sessions/auto.json", json.dumps(ptr_ok)), W("_brain/state/sessions/s20261120-100000-abcd.json", json.dumps(sess))])
    add("session_status_auto_pointer_by", "fern-cortex", C("session", action="status", by="Some Agent"), steps=[
        W("_brain/state/sessions/auto-some-agent.json", json.dumps(ptr_ok)), W("_brain/state/sessions/s20261120-100000-abcd.json", json.dumps({**sess, "closed": True, "mode": "quick"}))])
    add("session_status_auto_idle", "fern-cortex", C("session", action="status"), steps=[
        W("_brain/state/sessions/auto.json", json.dumps({"sid": "s20261120-100000-abcd", "touched": 1})), W("_brain/state/sessions/s20261120-100000-abcd.json", json.dumps(sess))])
    add("session_status_auto_missing_file", "fern-cortex", C("session", action="status"), steps=[W("_brain/state/sessions/auto.json", json.dumps(ptr_ok))])
    add("session_status_explicit", "fern-cortex", C("session", action="status", session="s20261120-100000-abcd"), steps=[
        W("_brain/state/sessions/s20261120-100000-abcd.json", json.dumps(sess))])
    # externals
    add("externals_ok_sibling", "fern-cortex", C("externals"), steps=[])
    add("externals_clean_ok", "fern-cortex", C("externals", clean=True))
    ext_bad = [n2("Garden Plot/Ext Bad.md", "Ext Bad", extra={"external": '["obsidian://open?vault=Kitchen%20Cortex&file=Nope", "obsidian://open?vault=Ghost&file=x", "junk"]'})]
    add("externals_list_bad", "fern-cortex", C("externals"), steps=ext_bad)
    add("externals_clean_bad", "fern-cortex", C("externals", clean=True), steps=ext_bad)
    add("externals_clean_missing_sibling", "fern-cortex", C("externals", clean=True), steps=ext_bad + [
        W("_brain/config.json", json.dumps({"vault": "Fern Cortex", "siblings": {"Kitchen Cortex": "../kitchen-cortex", "Gone": "../gone"},
                                            "warn_dependency_on": ["Gone", "Kitchen Cortex"], "learner": "x"}) + "\n")])
    add("externals_clean_missing_sibling_only", "fern-cortex", C("externals", clean=True), steps=[
        W("_brain/config.json", json.dumps({"vault": "Fern Cortex", "siblings": {"Gone": "../gone"}, "warn_dependency_on": ["Gone"]}) + "\n")])
    add("externals_no_siblings_key", "fern-cortex", C("externals"), steps=ext_bad + [W("_brain/config.json", "{}\n")])
    add("externals_accented", "fern-cortex", C("externals"), steps=[
        n2("Garden Plot/Ext Accent.md", "Ext Accent", extra={"external": '["obsidian://open?vault=Kitchen%20Cortex&file=Green%20tomatoes%20become%20chutney", "obsidian://open?vault=Kitchen%20Cortex&file=Pr%C3%A9serving"]'})])
    # doctor
    git_ok = [{"git": ["init", "-q"]}, {"git": ["config", "user.email", "dev@example.org"]}, {"git": ["config", "user.name", "Dev"]},
              {"git": ["config", "core.hooksPath", ".githooks"]}, W(".githooks/pre-commit", "#!/bin/sh\n"), W(".githooks/pre-push", "#!/bin/sh\n"),
              {"git": ["remote", "add", "origin", "ssh://git@git.example.org/team/vault.git"]},
              {"git": ["remote", "add", "local", "../elsewhere.git"]},
              W(".obsidian/app.json", "{}\n"), W("CLAUDE.md", "# L0\n"), {"scripts": "fern-cortex"}, {"scripts": "kitchen-cortex"},
              W("_brain/config.json", json.dumps({"vault": "Fern Cortex", "schema": 3, "siblings": {"Kitchen Cortex": "../kitchen-cortex"}}) + "\n")]
    add("doctor_all_green", "fern-cortex", C("doctor"), steps=git_ok)
    add("doctor_sibling_other_files", "fern-cortex", C("doctor"), steps=git_ok + [
        {"write_in": "kitchen-cortex", "path": "_brain/scripts/panel.html", "text": "<html>different</html>\n"}])
    add("doctor_sibling_other_version", "fern-cortex", C("doctor"), steps=git_ok + [
        {"write_in": "kitchen-cortex", "path": "_brain/scripts/brain_core.py", "text": 'VERSION = "1.0.0"\n'}])
    add("doctor_sibling_no_version_in_core", "fern-cortex", C("doctor"), steps=git_ok + [
        {"write_in": "kitchen-cortex", "path": "_brain/scripts/brain_core.py", "text": "x = 1\n"}])
    add("doctor_sibling_core_missing", "fern-cortex", C("doctor"), steps=git_ok + [
        {"write_in": "kitchen-cortex", "path": "_brain/scripts/brain.py", "text": 'VERSION = "2.38.2"\n'}])
    add("doctor_schema_old", "fern-cortex", C("doctor"), steps=git_ok + [W("_brain/config.json", json.dumps({"vault": "x", "schema": 1}) + "\n")])
    add("doctor_schema_newer", "fern-cortex", C("doctor"), steps=git_ok + [W("_brain/config.json", json.dumps({"vault": "x", "schema": "7"}) + "\n")])
    add("doctor_schema_junk", "fern-cortex", C("doctor"), steps=git_ok + [W("_brain/config.json", json.dumps({"vault": "x", "schema": "abc"}) + "\n")])
    add("doctor_no_config", "fern-cortex", C("doctor"), steps=git_ok + [{"delete": "_brain/config.json"}])
    add("doctor_git_no_identity", "fern-cortex", C("doctor"), steps=[{"git": ["init", "-q"]}])
    add("doctor_git_hooks_wrong", "fern-cortex", C("doctor"), steps=[{"git": ["init", "-q"]}, {"git": ["config", "core.hooksPath", "hooks"]}, {"git": ["config", "user.email", "a@b.org"]}])
    hot = [{"now": "2026-11-12T09:00:00"}, {"usage": {"k_title": "Water before 9 am", "e": "read", "session": "a"}},
           {"usage": {"k_title": "Soil pH is 6.4", "e": "read", "session": "a"}}, {"now": "2026-11-13T09:00:00"},
           {"usage": {"k_title": "Water before 9 am", "e": "used", "session": "b"}},
           {"usage": {"k_title": "Soil pH is 6.4", "e": "used", "session": "a"}},
           {"usage": {"k_title": "Soil pH is 6.4", "e": "read", "session": "c"}}, {"now": DEFAULT_NOW}]
    wk = "20261030-120949-f69f06d4"
    hot_file = W("_brain/state/hot.jsonl", json.dumps({"t": "2026-11-12T08:00:00", "keys": [wk]}) + "\n" +
                 json.dumps({"t": "2026-11-13T08:30:00", "keys": [wk, "x"]}) + "\n")
    add("doctor_hot_stats", "fern-cortex", C("doctor"), steps=hot + [hot_file])
    add("doctor_hot_stats_empty", "fern-cortex", C("doctor"), steps=hot + [W("_brain/state/hot.jsonl", "")])
    add("doctor_hot_stats_bad_time", "fern-cortex", C("doctor"), steps=hot + [W("_brain/state/hot.jsonl", json.dumps({"t": "garbage", "keys": [wk]}) + "\n")])
    add("doctor_git_forge_free_remote_list", "fern-cortex", C("doctor"), steps=git_ok + [{"git": ["remote", "add", "other", "/tmp/some/path"]},
                                                                                          {"git": ["remote", "add", "win", "C:\\repos\\vault"]}])
    return out


def open_usage_extra():
    lines = ['{"t": "2026-11-11T09:00:00", "s": "z", "e": "used", "k": "t:soil ph is 6.4", "g": "gz"}',
             "not json", '{"t": "garbage", "e": "used", "k": "x"}', '{"t": "2026-11-11T09:00:00", "e": "used", "k": ""}',
             '{"t": "2026-11-11", "s": "z", "e": "read", "k": "t:soil ph is 6.4"}', '{"t": "2026-11-11T09:00:00", "s": "z", "e": "weird", "k": "q"}']
    return "\n".join(lines) + "\n"


def fern_water_changed():
    src = (ROOT / "examples" / "fern-cortex" / "Garden Plot" / "Water before 9 am.md").read_text(encoding="utf-8")
    return src.replace("never in the evening", "never in the evening or at noon")


def all_ids(src):
    ids = []
    for p in sorted(Path(src).rglob("*.md")):
        rel = p.relative_to(src).as_posix()
        if rel.startswith("_") or "/" not in rel:
            continue
        m = re.search(r"^id: (\S+)", p.read_text(encoding="utf-8"), re.M)
        if m:
            ids.append(m.group(1))
    return ids


def main():
    tmp = Path(tempfile.mkdtemp(prefix="maint-golden-")).resolve()
    try:
        res = {"now": DEFAULT_NOW, "mtime": MTIME, "cases": []}
        for case in cases():
            case_dir = tmp / case["name"]
            case_dir.mkdir()
            src = SOURCES[case["vault"]]
            shutil.copytree(src, case_dir / case["dirname"], ignore=shutil.ignore_patterns("__pycache__", ".git", "*.pyc", "tests"))
            if case["vault"] in SIBLINGS:
                shutil.copytree(SOURCES[SIBLINGS[case["vault"]]], case_dir / SIBLINGS[case["vault"]])
            root = case_dir / case["dirname"]
            before = snapshot(root, tmp)
            set_now(DEFAULT_NOW)
            for st in case["steps"]:
                run_step(root, case_dir, st, tmp)
            result = run_cmd(root, tmp, case["cmd"])
            after = snapshot(root, tmp)
            changed = {k: v for k, v in after.items() if before.get(k) != v}
            deleted = sorted(k for k in before if k not in after)
            entry = dict(case, result=result, files=changed, deleted=deleted)
            if case["activity"]:
                p = root / "_brain" / "state" / "activity.js"
                entry["activity_js"] = norm_text(p.read_text(encoding="utf-8"), tmp) if p.exists() else None
            res["cases"].append(entry)
        out = ROOT / "rust" / "fixtures" / "golden" / "maint.json"
        out.write_text(json.dumps(res, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
        ok = sum(1 for c in res["cases"] if c["result"]["err"] is None)
        print(f"{len(res['cases'])} cases ({ok} ok, {len(res['cases']) - ok} errors) -> {out}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
