"""Golden fixture for the generation and side-file commands (`build`, `precommit`, `prepush`, `consolidate`,
`external add`, `import-memory`, `migrate`) and for the hooks behind them (`write_hot` + hot.md, `log_activity` +
activity.js through Telemetry.record). Runs a scripted scenario with brain_core on temp COPIES of
examples/fern-cortex, examples/kitchen-cortex, template-vault and rust/fixtures/vaults/synth-a (never inside the
originals). For each case it stores the steps that set it up, the command, its stdout, error message and exit code, and
the bytes of every file it changed, the generated files (_brain/generated/*, Panel.md, Panel.html, MAP.md) and the state
files Python and Rust both write (usage.jsonl, hot.jsonl, history.csv, activity.js) included. The Rust test
(crates/cortex-index/tests/build_golden.rs) replays each case on a fresh copy and compares exactly.

Determinism: the same clock shim as gen_golden_maint.py (`dt.datetime.now`, `dt.date.today` and `time.time` return a
fixed instant that a `now` step moves; Rust reads it from CORTEX_FAKE_NOW, tests only). Random hex of ids, session ids
and usage groups, abbreviated git hashes and temp paths are normalised on both sides; CRLF becomes LF (Python's
`Path.write_text` writes the platform newline on Windows). Git runs with a fixed identity and no global config.
`prepush` against a public forge needs the network, so the forge logic is covered through `remote_visibility` with a
stubbed fetch (the `remote` table); the commands use hosts that are not forges.

Usage: python rust/tools/gen_golden_build.py
"""
import contextlib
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
sys.path.insert(0, HERE)
import gen_golden_maint as M  # noqa: E402  (installs the clock shim on brain_core)

b = M.b
ROOT = M.ROOT
SCRIPTS = M.SCRIPTS
DEFAULT_NOW = M.DEFAULT_NOW
SOURCES = {k: v for k, v in M.SOURCES.items() if k in ("fern-cortex", "kitchen-cortex", "template-vault", "synth-a")}
SIBLINGS = M.SIBLINGS
GIT_ENV = {"GIT_AUTHOR_NAME": "Golden", "GIT_AUTHOR_EMAIL": "golden@example.com", "GIT_COMMITTER_NAME": "Golden",
           "GIT_COMMITTER_EMAIL": "golden@example.com", "GIT_AUTHOR_DATE": "2026-11-01T09:00:00",
           "GIT_COMMITTER_DATE": "2026-11-01T09:00:00"}
os.environ.update(GIT_ENV)
HASH = re.compile(r"\b[0-9a-f]{7}\b(?=`| \d{4}-| ·|\"|$)")
KEEP_STATE = {"_brain/state/usage.jsonl", "_brain/state/tokens_read.json", "_brain/state/hot.jsonl",
              "_brain/state/history.csv", "_brain/state/activity.js"}
ENV_KEYS = ("CORTEX_ALLOW_UNVERIFIED_PUSH",)


def norm_text(t, tmp=None):
    t = M.norm_text(t, tmp)
    t = re.sub(r'(`)[0-9a-f]{7}(` \d{4}-)', r"\1#######\2", t)
    return re.sub(r'("hash":")[0-9a-f]{7}(")', r"\1#######\2", t)


def snapshot(root, tmp):
    out = {}
    for p in sorted(Path(root).rglob("*")):
        if not p.is_file():
            continue
        rel = p.relative_to(root).as_posix()
        if rel.startswith("_brain/state/") and rel not in KEEP_STATE:
            continue
        if rel.startswith(".git/") or "__pycache__" in rel or rel.endswith((".lock", ".tmp", ".pyc")):
            continue
        if rel.startswith("_brain/scripts/"):
            continue
        out[rel] = norm_text(p.read_bytes().decode("utf-8", "replace"), tmp)
    return out


def fill(s, root, case_dir):
    if isinstance(s, list):
        return [fill(x, root, case_dir) for x in s]
    return s.replace("{root}", str(root)).replace("{case}", str(case_dir)) if isinstance(s, str) else s


def titles_keys(v, titles):
    return [v.node(t).key for t in titles]


def run_cmd(root, case_dir, tmp, cmd):
    root = Path(root)
    v = b.Vault(root)
    b.PANEL_TEMPLATE = SCRIPTS / "panel.html"
    a = {k: fill(x, root, case_dir) for k, x in cmd.get("args", {}).items()}
    name = cmd["name"]
    out, err = io.StringIO(), io.StringIO()
    errmsg, code = None, 0
    try:
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            if name == "build":
                code = b.cmd_build(v, SimpleNamespace(quiet=a.get("quiet", False))) or 0
            elif name == "precommit":
                code = b.cmd_precommit(v, SimpleNamespace(quiet=False)) or 0
            elif name == "prepush":
                code = b.cmd_prepush(v, SimpleNamespace(remote=a["remote"], url=a["url"])) or 0
            elif name == "consolidate":
                code = b.cmd_consolidate(v, SimpleNamespace(apply=a.get("apply", False))) or 0
            elif name == "external":
                code = b.cmd_external(v, SimpleNamespace(action="add", title=a["title"], in_vault=a["in_vault"], note=a["note"])) or 0
            elif name == "import_memory":
                code = b.cmd_import_memory(v, SimpleNamespace(folders=a["folders"], label=a.get("label"), by=a.get("by"),
                                                              commit=a.get("commit", False))) or 0
            elif name == "migrate":
                code = b.cmd_migrate(v, SimpleNamespace(dry_run=a.get("dry_run", False), commit=a.get("commit", False), dir=None)) or 0
            elif name == "write_hot":
                with v.lock():
                    hot = b.write_hot(v, b.Telemetry(v))
                print("\n".join(n.title for n in hot))
            elif name == "record":
                keys = titles_keys(v, a.get("titles", []))
                b.Telemetry(v).record(a["event"], keys, a.get("session"), group=a.get("group"), query=a.get("query"),
                                      extra=a.get("extra"))
            else:
                raise ValueError(name)
    except b.BrainError as e:
        errmsg, code = str(e), e.code
    stderr = err.getvalue().strip()
    if errmsg is None and stderr:
        errmsg = stderr[2:] if stderr.startswith("\u2716") else stderr
        errmsg = errmsg.strip()
    return {"out": norm_text(out.getvalue(), tmp), "err": None if errmsg is None else norm_text(errmsg, tmp), "code": code}


def run_step(root, case_dir, step, tmp):
    if "usage" in step and ("extra" in step["usage"]):
        u = step["usage"]
        v = b.Vault(root)
        key = v.node(u["k_title"]).key if "k_title" in u else u["k"]
        b.Telemetry(v).record(u["e"], [key], u.get("session"), group=u.get("group"), extra=u["extra"])
    elif "mark" in step:
        p = Path(root) / "_brain" / "proposals.md"
        lines = []
        for line in p.read_text(encoding="utf-8").splitlines():
            if any(line.startswith(f"- [ ] {k} ::") for k in step["mark"]):
                line = "- [x]" + line[5:]
            lines.append(line)
        p.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    elif "memory" in step:   # a Claude Code memory folder next to the vault
        base = Path(case_dir) / step["memory"]["dir"]
        for rel, text in step["memory"]["files"].items():
            f = base / rel
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_text(text, encoding="utf-8", newline="\n")
    elif "layers_to" in step:
        with contextlib.redirect_stdout(io.StringIO()):
            b.cmd_layers(b.Vault(root), SimpleNamespace(to=step["layers_to"]))
    elif "gitinit" in step:
        for args in (["init", "-q"], ["config", "user.name", "Golden"], ["config", "user.email", "golden@example.com"],
                     ["add", "-A"], ["commit", "-q", "-m", "baseline"]):
            M.subprocess.run(["git", "-C", str(root), *args], capture_output=True, check=True)
    elif "cmd" in step:
        run_cmd(root, case_dir, tmp, step["cmd"])
    else:
        M.run_step(root, case_dir, step, tmp)


# --------------------------------------------------------------------------- scenario pieces
W, n2, fm = M.W, M.n2, M.fm


def used(title, group, now=None):
    return [x for x in ({"now": now} if now else None, {"usage": {"k_title": title, "e": "used", "group": group}}) if x]


def usage(*items):
    return [x for it in items for x in it if x]


def read(title, session, now=None):
    return [x for x in ({"now": now} if now else None, {"usage": {"k_title": title, "e": "read", "session": session}}) if x]


def fern_usage():
    S = []
    S += read("Water before 9 am", "s1", "2026-11-10T08:00:00")
    S += read("Soil pH is 6.4", "s1")
    S += used("Water before 9 am", "g1", "2026-11-12T09:00:00")
    S += used("Soil pH is 6.4", "g1")
    S += used("Water before 9 am", "g2", "2026-11-14T09:00:00")
    S += used("Soil pH is 6.4", "g2")
    S += used("Water before 9 am", "g3", "2026-11-16T09:00:00")
    S += used("Soil pH is 6.4", "g3")
    S += read("Slugs are the main pest", "s2", "2026-11-18T07:00:00")
    S += read("Copper tape kept slugs off bed B", "s2")
    S += read("The drip timer runs 20 minutes at 7 am", "s3", "2026-11-19T10:00:00")
    S += [{"now": "2026-11-20T09:00:00"}, {"usage": {"k_title": "Bed B gets afternoon shade", "e": "validated"}},
          {"usage": {"k_title": "Pests", "e": "used", "group": "g9"}}]
    S.append({"now": DEFAULT_NOW})
    return S


def kitchen_usage():
    S = []
    S += read("Green tomatoes become chutney", "k1", "2026-11-17T08:00:00")
    S += read("Green tomato chutney recipe", "k1")
    S += used("Green tomato chutney recipe", "kg1", "2026-11-18T09:00:00")
    S += [{"now": DEFAULT_NOW}]
    return S


def synth_usage():
    ids = ["Alert Latency Token Report", "Alert Layer Vault Schedule", "Commit Graph Alert Dashboard", "Container Alert",
           "Config Container Login Docker", "Customer Docker Repair Concept", "Dashboard Crash Search",
           "Dashboard Timeout Token", "Deploy Invoice Restore Crash", "Detail Report Alert", "Login Deploy Error",
           "Rollback Retry"]
    S = []
    for i, t in enumerate(ids):
        S += read(t, "sy1", f"2026-11-{10 + i:02d}T08:00:00")
        for j in range(i % 4):
            S += used(t, f"sg{i}-{j}")
    return S + [{"now": DEFAULT_NOW}]


def history_rows():
    head = "date,l1,l2,l3,seeds,consolidated,obsolete,synapses,cold\n"
    rows = [f"2026-{m:02d}-{d:02d},1,{m % 5 + 2},{m + d},3,1,0,{m},{d % 3}" for m, d in
            ((9, 1), (9, 8), (9, 15), (9, 22), (9, 29), (10, 6), (10, 13), (10, 20), (10, 27), (11, 3), (11, 10), (11, 17))]
    return head + "\n".join(rows) + "\nbroken,row\n2026-11-20,0,0,0,0,0,0,0,0\n"


FERN_BROKEN = M.broken_steps()
INBOX = [W("_inbox/2026-11-01 meeting notes.md", "---\ncaptured: 2026-11-01\n---\n\nsome raw notes\n"),
         W("_inbox/second capture.md", "raw\n"), W("_log/session.md", "log\n"), W("_sources/paper.md", "# paper\n")]


def lines_of(n):
    return "\n".join(f"line {i}" for i in range(n))


def consolidate_world():
    """Notes that trigger most proposal classes on fern-cortex."""
    S = []
    S.append(n2("Garden Plot/Big Idea.md", "Big Idea", body="## Idea\n" + " ".join(f"word{i}" for i in range(340)) + "\n"))
    S.append(n2("Garden Plot/Historical Episode.md", "Historical Episode", layer=3, typ="example", up="Water before 9 am",
                extra={"truth": "historical"}, body="## Idea\n" + " ".join(f"w{i}" for i in range(340)) + "\n"))
    S.append(n2("Garden Plot/Old Seed.md", "Old Seed", created="2026-06-01", updated="2026-06-01"))
    S.append(n2("Garden Plot/Twin Alpha.md", "Twin Alpha", summary="Compost heaps need turning every week."))
    S.append(n2("Garden Plot/Twin Beta.md", "Twin Beta", summary="Compost heaps need turning every week."))
    S.append(n2("Garden Plot/Lonely Concept.md", "Lonely Concept", created="2026-06-01", updated="2026-06-01"))
    S.append(n2("Garden Plot/Learned One.md", "Learned One", layer=3, typ="fact", up="Water before 9 am", status="provisional",
                learned_by="tester", created="2026-11-01"))
    S.append(n2("Garden Plot/Learned Old.md", "Learned Old", layer=3, typ="fact", up="Water before 9 am", status="provisional",
                created="2026-09-01"))
    S.append(n2("Garden Plot/Learned Clash.md", "Learned Clash", layer=3, typ="fact", up="Water before 9 am", status="provisional",
                learned_by="tester", created="2026-11-01",
                body="\n## Connections\n- contradicts:: [[Soil pH is 6.4]] — disagrees\n"))
    S.append(n2("Garden Plot/Confirmed One.md", "Confirmed One", layer=3, typ="fact", up="Water before 9 am", confirmed="2026-11-15"))
    S.append(n2("Garden Plot/Wanderer.md", "Wanderer", body="\n## Connections\n- related:: [[Old Seed]] — a link\n"))
    S.append(W("Crowded/Crowded.md", fm(id="20261101-090002-dddddddd", layer=1, type="domain", summary='"many"', up='"[[MAP]]"',
                                       aliases="[]", status="seed", created="2026-11-01", updated="2026-10-01") + "\n## Branches\n"))
    for i in range(13):
        S.append(n2(f"Crowded/Concept {i:02d}.md", f"Concept {i:02d}", up="Crowded", summary=f"Distinct concept number {chr(97 + i) * 4}."))
    S += INBOX
    return S


def cases():
    out = []

    def add(name, vault, cmd, steps=None):
        out.append({"name": name, "vault": vault, "dirname": vault, "steps": steps or [], "cmd": cmd})

    def C(name, **args):
        return {"name": name, "args": args}

    BUILD, CONS = C("build"), C("consolidate")
    # build on every vault as it is, and quietly
    for v in SOURCES:
        add(f"build_{v.replace('-', '_')}", v, BUILD)
    add("build_quiet", "fern-cortex", C("build", quiet=True))
    # usage: hot memory, co-activation, weights, validated and planted events
    add("build_fern_usage", "fern-cortex", BUILD, steps=fern_usage())
    add("build_kitchen_usage", "kitchen-cortex", BUILD, steps=kitchen_usage())
    add("build_synth_usage", "synth-a", BUILD, steps=synth_usage())
    add("build_planted_seed", "fern-cortex", BUILD, steps=[
        {"now": "2026-11-19T09:00:00"}, {"usage": {"k_title": "Soil pH is 6.4", "e": "planted", "extra": {"st": "seed"}}},
        {"usage": {"k_title": "Water before 9 am", "e": "planted", "extra": {"st": "consolidated"}}}, {"now": DEFAULT_NOW}])
    add("build_hot_excludes_status", "fern-cortex", BUILD, steps=[
        W("Garden Plot/Prov Hot.md", fm(id="20261101-090900-aaaaaaa1", layer=3, type="fact", summary='"prov"', up='"[[Water before 9 am]]"',
                                        aliases="[]", status="provisional", created="2026-11-01", updated="2026-11-01") + "\nx\n"),
        W("Garden Plot/Obsolete Hot.md", fm(id="20261101-090900-aaaaaaa2", layer=3, type="fact", summary='"obs"', up='"[[Water before 9 am]]"',
                                            aliases="[]", status="obsolete", created="2026-11-01", updated="2026-11-01") + "\nx\n"),
        {"now": "2026-11-20T09:00:00"},
        {"usage": {"k_title": "Prov Hot", "e": "used", "group": "x1"}}, {"usage": {"k_title": "Obsolete Hot", "e": "used", "group": "x2"}},
        {"usage": {"k_title": "Garden Plot", "e": "used", "group": "x3"}}, {"usage": {"k_title": "Soil pH is 6.4", "e": "used", "group": "x4"}},
        {"now": DEFAULT_NOW}])
    add("build_hot_stale_activation", "fern-cortex", BUILD, steps=[
        {"now": "2026-08-01T09:00:00"}, {"usage": {"k_title": "Soil pH is 6.4", "e": "read", "session": "old"}}, {"now": DEFAULT_NOW}])
    add("build_hot_future_event", "fern-cortex", BUILD, steps=[
        {"now": "2026-12-25T09:00:00"}, {"usage": {"k_title": "Soil pH is 6.4", "e": "read", "session": "fut"}}, {"now": DEFAULT_NOW}])
    # history
    add("build_history_existing", "fern-cortex", BUILD, steps=[W("_brain/state/history.csv", history_rows())])
    add("build_history_twice_same_day", "fern-cortex", BUILD, steps=[{"cmd": BUILD}])
    add("build_history_next_day", "fern-cortex", BUILD, steps=[{"cmd": BUILD}, {"now": "2026-11-21T10:00:00"}])
    add("build_history_one_week_only", "kitchen-cortex", BUILD, steps=[W("_brain/state/history.csv", "date,l1\nnot enough\n")])
    # hot.md rewrite only on change, hot.jsonl records changes
    add("build_hot_unchanged_second", "fern-cortex", BUILD, steps=fern_usage() + [{"cmd": BUILD}])
    add("build_hot_changed_second", "fern-cortex", BUILD, steps=fern_usage() + [{"cmd": BUILD}] + read("Lettuce bolted in bed A in July", "s9", "2026-11-20T10:00:00"))
    # things the panels list
    add("build_lint_errors", "fern-cortex", BUILD, steps=FERN_BROKEN)
    add("build_cold_ring", "fern-cortex", BUILD, steps=INBOX)
    add("build_external_refs", "fern-cortex", BUILD, steps=[
        {"cmd": C("external", title="Surplus harvest goes to the kitchen", in_vault="Kitchen Cortex", note="Green tomato chutney recipe")}])
    add("build_unicode", "fern-cortex", BUILD, steps=[
        n2("Garden Plot/Ñandú & más.md", "Ñandú & más", summary="Ünï — 日本語 </script> & <b> más", extra={"aliases": '["Ñ alias", "b"]'}),
        n2("Garden Plot/Tabs.md", "Tabs", summary="a\tb")])
    add("build_layers5", "template-vault", BUILD, steps=[
        {"layers_to": 5},
        W("Alpha/Alpha.md", fm(id="20261101-090000-00000001", layer=1, type="domain", summary='"Alpha domain"', up='"[[MAP]]"', aliases="[]",
                               status="seed", created="2026-11-01", updated="2026-11-01") + "\n## Branches\n- [[Beta]]\n"),
        n2("Alpha/Beta.md", "Beta", up="Alpha"),
        n2("Alpha/Beta/Gamma.md", "Gamma", layer=3, typ="fact", up="Beta"),
        n2("Alpha/Beta/Gamma/Delta.md", "Delta", layer=4, typ="fact", up="Gamma", body="\n## Connections\n- related:: [[Beta]] — loop\n"),
        n2("Alpha/Beta/Gamma/Delta/Epsilon.md", "Epsilon", layer=5, typ="fact", up="Delta", status="provisional")])
    add("build_many_domains", "fern-cortex", BUILD, steps=[
        step for i in range(36) for step in (
            W(f"Domain {i:02d}/Domain {i:02d}.md", fm(id=f"20261101-0900{i:02d}-0000{i:04x}", layer=1, type="domain", summary=f'"Domain number {i}"',
                                                       up='"[[MAP]]"' if i % 5 else '"[[Domain 00]]"', aliases="[]", status="seed",
                                                       created="2026-11-01", updated="2026-11-01") + "\n## Branches\n"),)])
    add("build_with_commits", "fern-cortex", BUILD, steps=[{"gitinit": True}])
    add("build_two_siblings_synapses", "fern-cortex", BUILD, steps=fern_usage() + [
        n2("Garden Plot/Linker.md", "Linker", body="\n## Connections\n- related:: [[Soil pH is 6.4]] — x\n- contradicts:: [[Water before 9 am]] — y\n- depends_on:: [[Pests]] — z\n")])
    add("build_template_empty_usage_state", "template-vault", BUILD, steps=[{"now": "2026-11-20T10:30:00"}])
    add("build_no_brain_state_dir", "fern-cortex", BUILD, steps=[{"delete": "_brain/glossary.json"}])
    # precommit
    add("precommit_ok", "fern-cortex", C("precommit"))
    add("precommit_ok_kitchen", "kitchen-cortex", C("precommit"))
    add("precommit_ok_synth", "synth-a", C("precommit"))
    add("precommit_errors", "fern-cortex", C("precommit"), steps=FERN_BROKEN)
    add("precommit_errors_no_files", "fern-cortex", C("precommit"), steps=[W("Stray.md", "# stray\n")])
    add("precommit_tracked_token", "fern-cortex", C("precommit"), steps=[
        {"gitinit": True}, W("_brain/state/some.token", "not a real one\n"), {"git": ["add", "-f", "_brain/state/some.token"]}])
    add("precommit_after_usage", "fern-cortex", C("precommit"), steps=fern_usage())
    # prepush: hosts that are not public forges are not asked
    for name, url in (("local", "/srv/git/vault.git"), ("relative", "../vault.git"), ("windows_path", "C:\\git\\vault.git"),
                      ("file_url", "file:///srv/git/vault.git"), ("ssh_unknown", "git@git.example.org:me/vault.git"),
                      ("https_unknown", "https://git.example.org/me/vault.git"), ("empty_like", "vault")):
        add(f"prepush_{name}", "fern-cortex", C("prepush", remote="origin", url=url))
    # consolidate
    for v in SOURCES:
        add(f"consolidate_{v.replace('-', '_')}", v, CONS)
    add("consolidate_later", "fern-cortex", CONS, steps=[{"now": "2027-03-01T10:00:00"}])
    add("consolidate_later_usage", "fern-cortex", CONS, steps=fern_usage() + [{"now": "2027-03-01T10:00:00"}])
    add("consolidate_world", "fern-cortex", CONS, steps=consolidate_world() + [{"now": "2027-03-01T10:00:00"}])
    add("consolidate_world_now", "fern-cortex", CONS, steps=consolidate_world())
    add("consolidate_coactivation", "fern-cortex", CONS, steps=usage(
        used("Soil pH is 6.4", "c1"), used("Lettuce bolted in bed A in July", "c1"),
        used("Soil pH is 6.4", "c2"), used("Lettuce bolted in bed A in July", "c2"),
        used("Soil pH is 6.4", "c3"), used("Lettuce bolted in bed A in July", "c3"),
        used("Slugs are the main pest", "c4"), used("Garden Plot", "c4")))
    add("consolidate_provisional_used", "fern-cortex", CONS, steps=consolidate_world() + [
        {"now": "2026-11-20T09:00:00"}, {"usage": {"k_title": "Learned Old", "e": "used", "session": "a", "group": "u1"}},
        {"usage": {"k_title": "Learned Old", "e": "used", "session": "b", "group": "u2"}},
        {"usage": {"k_title": "Learned One", "e": "used", "group": "u3"}}, {"now": "2027-03-01T10:00:00"}])
    add("consolidate_promote", "fern-cortex", CONS, steps=[
        n2(f"Garden Plot/Detail {i}.md", f"Detail {i}", layer=3, typ="fact", up="Soil pH is 6.4", summary=f"Unrelated detail {chr(97 + i) * 5}.") for i in range(6)
    ] + usage(*[used("Soil pH is 6.4", f"p{i}") for i in range(6)], *[used("Detail 0", f"q{i}") for i in range(6)]))
    add("consolidate_empty_inbox_only", "kitchen-cortex", CONS, steps=INBOX[:2])
    add("consolidate_twice", "fern-cortex", CONS, steps=consolidate_world() + [{"cmd": CONS}])
    # --apply
    add("consolidate_apply_no_file", "fern-cortex", C("consolidate", apply=True))
    add("consolidate_apply_nothing_marked", "fern-cortex", C("consolidate", apply=True), steps=consolidate_world() + [
        {"now": "2027-03-01T10:00:00"}, {"cmd": CONS}])
    add("consolidate_apply_archive_prune", "fern-cortex", C("consolidate", apply=True), steps=consolidate_world() + [
        n2("Garden Plot/Prune Source.md", "Prune Source", created="2026-06-01", updated="2026-06-01",
           body="\n## Connections\n- related:: [[Old Seed]] — old link\n- related:: [[Lonely Concept]] — other\n"),
        {"now": "2027-03-01T10:00:00"}, {"cmd": CONS}, {"mark": ["archive", "prune"]}])
    add("consolidate_apply_children_skipped", "fern-cortex", C("consolidate", apply=True), steps=[
        {"now": "2027-03-01T10:00:00"}, W("_brain/proposals.md",
                                          "# P\n\n- [x] archive :: [[Soil pH is 6.4]] — x\n- [X] archive :: [[Pests]] — y\n- [ ] archive :: [[Old Seed]]\n- [x] archive :: [[No Such Note]] — z\n")])
    add("consolidate_apply_missing_node", "fern-cortex", C("consolidate", apply=True), steps=[
        W("_brain/proposals.md", "- [x] prune :: [[Soil pH is 6.4]] -> [[Water before 9 am]] — gone\n- [x] archive :: [[Nope Nope]] — y\n")])
    add("consolidate_apply_prune_only", "fern-cortex", C("consolidate", apply=True), steps=[
        n2("Garden Plot/Prune Source.md", "Prune Source", body="\n## Connections\n- related:: [[Soil pH is 6.4]] — keep?\n- related:: [[Water before 9 am]] — drop\n"),
        W("_brain/proposals.md", "- [x] prune :: [[Prune Source]] -> [[Water before 9 am]] — x\n")])
    add("consolidate_apply_alias_title", "fern-cortex", C("consolidate", apply=True), steps=[
        n2("Garden Plot/Aliased.md", "Aliased", extra={"aliases": '["Other Name"]'}, created="2026-06-01"),
        W("_brain/proposals.md", "- [x] archive :: [[other name]] — x\n")])
    # external add
    ext = lambda **kw: C("external", **kw)   # noqa: E731
    add("external_add", "fern-cortex", ext(title="Soil pH is 6.4", in_vault="Kitchen Cortex", note="Green tomato chutney recipe"))
    add("external_add_kitchen", "kitchen-cortex", ext(title="Green tomato chutney recipe", in_vault="Fern Cortex", note="Soil pH is 6.4"))
    add("external_add_by_alias", "fern-cortex", ext(title="soil ph IS 6.4", in_vault="Kitchen Cortex", note="green tomato chutney recipe"))
    add("external_add_twice", "fern-cortex", ext(title="Soil pH is 6.4", in_vault="Kitchen Cortex", note="Green tomato chutney recipe"),
        steps=[{"cmd": ext(title="Soil pH is 6.4", in_vault="Kitchen Cortex", note="Green tomato chutney recipe")}])
    add("external_add_second_note", "fern-cortex", ext(title="Soil pH is 6.4", in_vault="Kitchen Cortex", note="Preserving"),
        steps=[{"cmd": ext(title="Soil pH is 6.4", in_vault="Kitchen Cortex", note="Green tomato chutney recipe")}])
    add("external_unknown_sibling", "fern-cortex", ext(title="Soil pH is 6.4", in_vault="Nowhere", note="x"))
    add("external_sibling_dir_missing", "fern-cortex", ext(title="Soil pH is 6.4", in_vault="Kitchen Cortex", note="x"),
        steps=[W("_brain/config.json", json.dumps({"vault": "Fern Cortex", "siblings": {"Kitchen Cortex": "../gone"}}, indent=2) + "\n")])
    add("external_unknown_title", "fern-cortex", ext(title="Soil pH is 6.5", in_vault="Kitchen Cortex", note="x"))
    add("external_unknown_note", "fern-cortex", ext(title="Soil pH is 6.4", in_vault="Kitchen Cortex", note="Green tomato chutney recip"))
    add("external_scalar_existing", "fern-cortex", ext(title="Soil pH is 6.4", in_vault="Kitchen Cortex", note="Preserving"), steps=[
        n2("Garden Plot/Soil pH is 6.4.md", "Soil pH is 6.4", extra={"external": '"obsidian://open?vault=X&file=Y"'}, i="20261030-120949-f69f06d4")])
    # import-memory
    mem = import_cases(add, C)
    # migrate
    migrate_cases(add, C)
    # hooks
    hook_cases(add, C)
    return out


def memory_files():
    return {
        "-Users-me-Dev-garden/memory/MEMORY.md": (
            "# Memory\n\n- [Owner profile note](user_profile.md) — who the owner is\n- [Feedback: tests first](feedback_tests.md) — test first\n"
            "- [Project: Fern app](project_fern.md) — what the app is\n- [Refs](ref_links.md)\n- [Missing](ghost.md) — not a file\n"),
        "-Users-me-Dev-garden/memory/user_profile.md": (
            "---\nname: user-profile\ndescription: \"A gardener who writes Rust\"\nmetadata:\n  type: user\n---\n\nThe owner is a gardener. See [[feedback_tests]].\n"),
        "-Users-me-Dev-garden/memory/feedback_tests.md": (
            "---\nname: feedback-tests\ndescription: Write the test before the code\ntype: feedback\n---\n\nAlways test first. Related: [[project_fern|the fern app]] and [[nothing_here]].\n"),
        "-Users-me-Dev-garden/memory/project_fern.md": (
            "---\nname: project-fern\ndescription: 'The fern app tracks watering'\nmetadata:\n  type: project\n---\n\nThe app **tracks** watering.\n"),
        "-Users-me-Dev-garden/memory/ref_links.md": (
            "---\nname: ref-links\ndescription: Where the dashboards live\ntype: reference\n---\n\nDashboards are in the wiki.\n"),
        "-Users-me-Dev-garden/memory/loose_thing.md": "No front matter here, just a note about compost.\n",
        "-Users-me-Dev-garden/memory/odd_type.md": "---\nname: odd-type\ndescription: Something else entirely\ntype: weather\n---\n\nIt rains.\n",
    }


def import_cases(add, C):
    files = memory_files()
    mem = {"memory": {"dir": "mem", "files": files}}
    folder = "{case}/mem/-Users-me-Dev-garden/memory"
    imp = lambda **kw: C("import_memory", **kw)   # noqa: E731
    add("import_basic", "fern-cortex", imp(folders=[folder]), steps=[mem])
    add("import_parent_folder", "fern-cortex", imp(folders=["{case}/mem/-Users-me-Dev-garden"]), steps=[mem])
    add("import_label_by", "fern-cortex", imp(folders=[folder], label="Garden app", by="  tester "), steps=[mem])
    add("import_twice_known", "fern-cortex", imp(folders=[folder]), steps=[mem, {"cmd": imp(folders=[folder])}])
    add("import_kitchen", "kitchen-cortex", imp(folders=[folder]), steps=[mem])
    add("import_sensitive_skipped", "fern-cortex", imp(folders=[folder]), steps=[
        mem, {"memory": {"dir": "mem", "files": {"-Users-me-Dev-garden/memory/secret.md":
              "---\nname: secret\ndescription: A login\ntype: user\n---\n\nThe password: hunter2x is on the sticky note.\n"}}}])
    add("import_email_allowed", "fern-cortex", imp(folders=[folder]), steps=[
        mem, {"memory": {"dir": "mem", "files": {"-Users-me-Dev-garden/memory/mail.md":
              "---\nname: mail\ndescription: Contact\ntype: user\n---\n\nWrite to bob@example.com.\n"}}},
        W("_brain/config.json", json.dumps({"vault": "Fern Cortex", "siblings": {}, "allowed_addresses": {"Bob@Example.com": "owner"}}) + "\n")])
    add("import_big_to_inbox", "fern-cortex", imp(folders=[folder]), steps=[
        mem, {"memory": {"dir": "mem", "files": {"-Users-me-Dev-garden/memory/big.md":
              "---\nname: big\ndescription: A long one\ntype: project\n---\n\n" + " ".join(f"word{i}" for i in range(320)) + "\n"}}}])
    add("import_big_twice", "fern-cortex", imp(folders=[folder]), steps=[
        mem, {"memory": {"dir": "mem", "files": {"-Users-me-Dev-garden/memory/big.md":
              "---\nname: big\ndescription: A long one\ntype: project\n---\n\n" + " ".join(f"word{i}" for i in range(320)) + "\n"}}},
        {"cmd": imp(folders=[folder])}])
    add("import_same_title_two_projects", "fern-cortex", imp(folders=["{case}/mem/-Users-me-Dev-garden/memory", "{case}/mem2/-Users-me-OfficialRepos-fernapp/memory"]), steps=[
        mem, {"memory": {"dir": "mem2", "files": {"-Users-me-OfficialRepos-fernapp/memory/project_fern.md":
              "---\nname: project-fern\ndescription: The other fern app\ntype: project\n---\n\nAnother app.\n",
              "-Users-me-OfficialRepos-fernapp/memory/MEMORY.md": "- [Project: Fern app](project_fern.md) — other\n"}}}])
    add("import_domain_not_l1", "fern-cortex", imp(folders=[folder]), steps=[
        mem, n2("Garden Plot/Owner profile.md", "Owner profile", layer=2)])
    add("import_domain_exists_l1", "fern-cortex", imp(folders=[folder]), steps=[
        mem, W("Owner profile/Owner profile.md", fm(id="20261101-090000-00000042", layer=1, type="domain", summary='"mine"', up='"[[MAP]]"',
                                                   aliases="[]", status="seed", created="2026-11-01", updated="2026-11-01") + "\n## Branches\n")])
    add("import_reserved_titles", "fern-cortex", imp(folders=[folder]), steps=[
        {"memory": {"dir": "mem", "files": {"-Users-me-Dev-garden/memory/a.md": "---\nname: map\ndescription: m\ntype: user\n---\n\nbody a\n",
                                              "-Users-me-Dev-garden/memory/b.md": "---\nname: weird:name/with#bad^chars\ndescription: w\ntype: user\n---\n\nbody b\n",
                                              "-Users-me-Dev-garden/memory/c.md": "---\ndescription: c\n---\n\nbody c\n"}}}])
    add("import_summary_long", "fern-cortex", imp(folders=[folder]), steps=[
        {"memory": {"dir": "mem", "files": {"-Users-me-Dev-garden/memory/long.md":
              "---\nname: long\ndescription: " + " ".join(["alpha beta gamma delta"] * 10) + "\ntype: user\n---\n\nshort body\n"}}}])
    add("import_no_folder", "fern-cortex", imp(folders=["{case}/nowhere"]))
    add("import_empty_folder", "fern-cortex", imp(folders=["{case}/empty/proj/memory"]), steps=[
        {"memory": {"dir": "empty", "files": {"proj/memory/MEMORY.md": "# nothing\n"}}}])
    add("import_commit", "fern-cortex", imp(folders=[folder], commit=True), steps=[mem, {"gitinit": True}])
    add("import_commit_staged_elsewhere", "fern-cortex", imp(folders=[folder], commit=True), steps=[
        mem, {"gitinit": True}, W("Garden Plot/Staged.md", "x\n"), {"git": ["add", "Garden Plot/Staged.md"]}])
    add("import_commit_nothing_new", "fern-cortex", imp(folders=[folder], commit=True), steps=[
        mem, {"gitinit": True}, {"cmd": imp(folders=[folder])}, {"git": ["add", "-A"]}, {"git": ["commit", "-q", "-m", "after"]}])
    add("import_commit_no_git", "fern-cortex", imp(folders=[folder], commit=True), steps=[mem])
    add("import_link_to_big_stays_plain", "fern-cortex", imp(folders=[folder]), steps=[
        mem, {"memory": {"dir": "mem", "files": {"-Users-me-Dev-garden/memory/zbig.md":
              "---\nname: zbig\ndescription: Big\ntype: project\n---\n\n" + " ".join(f"w{i}" for i in range(320)) + "\n",
              "-Users-me-Dev-garden/memory/zlink.md": "---\nname: zlink\ndescription: Links\ntype: project\n---\n\nSee [[zbig]] and [[feedback-tests]].\n"}}}])


def migrate_cases(add, C):
    mig = lambda **kw: C("migrate", **kw)   # noqa: E731
    add("migrate_fresh_fern", "fern-cortex", mig())
    add("migrate_fresh_template", "template-vault", mig())
    add("migrate_dry_run", "fern-cortex", mig(dry_run=True))
    add("migrate_up_to_date", "fern-cortex", mig(), steps=[{"cmd": mig()}])
    add("migrate_gitignore_no_newline", "fern-cortex", mig(), steps=[W(".gitignore", "node_modules/\n*.log")])
    add("migrate_gitignore_partial", "fern-cortex", mig(), steps=[W(".gitignore", "# mine\n_brain/state/usage.jsonl\n_brain/state/remote.token\n")])
    add("migrate_gitignore_complete", "fern-cortex", mig(), steps=[W(".gitignore", "\n".join(
        ["_brain/state/sessions/", "_brain/state/usage.jsonl", "_brain/state/.lock", "_brain/state/cache.json", "_brain/state/activity.js",
         "_brain/state/mcp.token", "_brain/state/*.pickle", "*.tmp", "__pycache__/", "_brain/state/remote.token"]) + "\n")])
    add("migrate_schema_1", "fern-cortex", mig(), steps=[W("_brain/config.json", json.dumps({"vault": "Fern Cortex", "siblings": {}, "schema": 1}, indent=2) + "\n")])
    add("migrate_schema_3_current", "fern-cortex", mig(), steps=[W("_brain/config.json", json.dumps({"vault": "Fern Cortex", "schema": 3, "layers": 3}, indent=2) + "\n")])
    add("migrate_schema_newer", "fern-cortex", mig(), steps=[W("_brain/config.json", json.dumps({"vault": "Fern Cortex", "schema": 9}, indent=2) + "\n")])
    add("migrate_schema_garbage", "fern-cortex", mig(), steps=[W("_brain/config.json", json.dumps({"vault": "Fern Cortex", "schema": "x"}, indent=2) + "\n")])
    add("migrate_layers_already", "fern-cortex", mig(), steps=[W("_brain/config.json", json.dumps({"vault": "Fern Cortex", "layers": 4}, indent=2) + "\n")])
    add("migrate_no_config", "fern-cortex", mig(), steps=[{"delete": "_brain/config.json"}])
    add("migrate_unicode_config", "fern-cortex", mig(), steps=[W("_brain/config.json", json.dumps({"vault": "Fern Çortex ñ", "siblings": {}}, indent=2, ensure_ascii=False) + "\n")])
    add("migrate_git_clean", "fern-cortex", mig(), steps=[{"gitinit": True}])
    add("migrate_git_commit", "fern-cortex", mig(commit=True), steps=[{"gitinit": True}])
    add("migrate_git_dirty_waits", "fern-cortex", mig(), steps=[{"gitinit": True}, W("_brain/config.json", json.dumps({"vault": "Fern Cortex", "x": 1}) + "\n")])
    add("migrate_git_untracked_ok", "fern-cortex", mig(), steps=[{"gitinit": True}, W(".gitignore", "x\n")])
    add("migrate_git_staged_elsewhere", "fern-cortex", mig(commit=True), steps=[
        {"gitinit": True}, W("Garden Plot/Staged.md", "x\n"), {"git": ["add", "Garden Plot/Staged.md"]}])
    add("migrate_commit_without_git", "fern-cortex", mig(commit=True))
    add("migrate_lint_errors_stay_equal", "fern-cortex", mig(), steps=FERN_BROKEN)
    add("migrate_dry_run_up_to_date", "fern-cortex", mig(dry_run=True), steps=[{"cmd": mig()}])


def hook_cases(add, C):
    rec = lambda **kw: C("record", **kw)   # noqa: E731
    add("hook_activity_recall_query", "fern-cortex", rec(event="activated", titles=["Water before 9 am", "Soil pH is 6.4"], session="s1", query="when do I water?"))
    add("hook_activity_query_long", "fern-cortex", rec(event="activated", titles=["Soil pH is 6.4"], session="s1", query="é" * 200))
    add("hook_activity_query_no_keys", "fern-cortex", rec(event="activated", titles=[], session="s1", query="nothing found"))
    add("hook_activity_no_keys_no_query", "fern-cortex", rec(event="read", titles=[], session="s1"))
    add("hook_activity_read_title_layer", "fern-cortex", rec(event="read", titles=["Soil pH is 6.4"], session="s1"))
    add("hook_activity_used_group", "fern-cortex", rec(event="used", titles=["Soil pH is 6.4", "Water before 9 am"], session="s1", group="abcd1234"))
    add("hook_activity_appends", "fern-cortex", rec(event="read", titles=["Pests"], session="s2"), steps=[
        {"cmd": rec(event="read", titles=["Soil pH is 6.4"], session="s1")}, {"now": "2026-11-20T10:31:00"},
        {"cmd": rec(event="activated", titles=["Pests"], session="s1", query="pests")}])
    add("hook_activity_cap_400", "fern-cortex", rec(event="read", titles=["Pests"], session="s2"), steps=[
        W("_brain/state/activity.js", "window.BRAIN_ACTIVITY = " + json.dumps({"vault": "x", "updated": "t", "events": [
            {"t": "t", "s": None, "e": "read", "title": f"n{i}", "layer": 3, "i": i} for i in range(1, 400)]}, separators=(",", ":")) + ";\n")])
    add("hook_activity_garbage_file", "fern-cortex", rec(event="read", titles=["Pests"], session="s2"), steps=[W("_brain/state/activity.js", "garbage")])
    add("hook_activity_kitchen", "kitchen-cortex", rec(event="validated", titles=["Preserving"]))
    add("hook_hot_write", "fern-cortex", C("write_hot"), steps=fern_usage())
    add("hook_hot_none_yet", "fern-cortex", C("write_hot"))
    add("hook_hot_synth", "synth-a", C("write_hot"), steps=synth_usage())
    add("hook_hot_unchanged", "fern-cortex", C("write_hot"), steps=fern_usage() + [{"cmd": C("write_hot")}])
    add("hook_hot_changed", "fern-cortex", C("write_hot"), steps=fern_usage() + [{"cmd": C("write_hot")}] + read("Lettuce bolted in bed A in July", "s9", "2026-11-20T10:00:00"))
    add("hook_hot_old_file_other_text", "fern-cortex", C("write_hot"), steps=fern_usage() + [W("_brain/generated/hot.md", "stale\n")])


def remote_table():
    urls = ["https://github.com/me/vault.git", "git@github.com:me/vault.git", "ssh://git@github.com:22/me/vault", "https://GitLab.com/group/sub/proj.git/",
            "https://codeberg.org/me/v", "https://bitbucket.org/me/v.git", "https://git.example.org/me/v.git", "git@git.example.org:me/v.git",
            "/srv/git/v.git", "./v.git", "../v.git", "C:\\git\\v.git", "C:/git/v.git", "file:///srv/v.git", "vault", "", "  https://github.com/me/v  ",
            "https://user@github.com/me/v.git", "https://github.com:443/me/v.git", "http://github.com/me/space name.git", "github.com/me/v"]
    table = []
    for u in urls:
        row = {"url": u, "parse": b.parse_remote(u), "vis": {}}
        for label, stub in (("200", lambda x: 200), ("404", lambda x: 404), ("401", lambda x: 401), ("403", lambda x: 403),
                            ("500", lambda x: 500), ("none", None)):
            if stub is None:
                def stub(x):
                    raise OSError("no network")
            row["vis"][label] = b.remote_visibility(u, fetch=stub)
        seen = []
        b.remote_visibility(u, fetch=lambda x: seen.append(x) or 200)
        row["api"] = seen
        table.append(row)
    return table


def main():
    tmp = Path(tempfile.mkdtemp(prefix="build-golden-")).resolve()
    try:
        res = {"now": DEFAULT_NOW, "cases": [], "remote": remote_table()}
        for case in cases():
            case_dir = tmp / case["name"]
            case_dir.mkdir()
            shutil.copytree(SOURCES[case["vault"]], case_dir / case["dirname"],
                            ignore=shutil.ignore_patterns("__pycache__", ".git", "*.pyc", "tests"))
            if case["vault"] in SIBLINGS:
                shutil.copytree(SOURCES[SIBLINGS[case["vault"]]], case_dir / SIBLINGS[case["vault"]])
            root = case_dir / case["dirname"]
            M.set_now(DEFAULT_NOW)
            for st in case["steps"]:
                run_step(root, case_dir, st, tmp)
            before = snapshot(root, tmp)
            result = run_cmd(root, case_dir, tmp, case["cmd"])
            after = snapshot(root, tmp)
            changed = {k: v for k, v in after.items() if before.get(k) != v}
            deleted = sorted(k for k in before if k not in after)
            res["cases"].append(dict(case, result=result, files=changed, deleted=deleted))
        out = ROOT / "rust" / "fixtures" / "golden" / "build.json"
        out.write_text(json.dumps(res, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
        ok = sum(1 for c in res["cases"] if c["result"]["err"] is None)
        print(f"{len(res['cases'])} cases ({ok} ok, {len(res['cases']) - ok} errors) -> {out}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
