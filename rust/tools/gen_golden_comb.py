"""Golden fixture for combined cortexes in the Rust MCP server (rust/crates/cortex-mcp).

Starts the PYTHON server on temp COPIES of examples/fern-cortex and examples/kitchen-cortex (each with the template
engine in its _brain/scripts, as installed vaults have; nothing is ever written inside examples/), configures them as
siblings of each other, replays scripted conversations over HTTP and stores every request with the normalised answer in
rust/fixtures/golden/comb.json. The Rust test (rust/crates/cortex-mcp/tests/comb.rs) replays the same requests against
the Rust server on fresh copies and compares exactly.

Scenarios (each on its own fresh copy of both vaults):
  config-names    scripts/cortex_mcp.py --http: no hub, so the siblings are the config's (read mode); the config keys
                  are the vaults' own names ("Kitchen Cortex"), which is not the folder name a `vault=` takes
  config-folders  the same, the config keys are the folder names
  bridges-read    the hub's service with an enabled `read` combination (hub_bridges.Store): cross-cortex co-reads
                  (+0.25) and joint credits (+1.0) land in bridge_telemetry.jsonl, a peer's feed says who touched it
  bridges-maintain  the same with a `maintain` combination: learnings and finish's learnings land in the peer
  bridges-approvals  the same hub with an approvals store: a write to a peer's graph (cortex_curate vault=<peer>) waits
                  for the peer's owner, its request naming the asking agent and the cortex it comes from
After each scenario the telemetry lines (without their instant) and the peer-* events of both vaults' feeds are kept.

Usage: python rust/tools/gen_golden_comb.py
"""
import json
import shutil
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gen_golden_mcp as g  # noqa: E402

ROOT = g.ROOT
OUT = ROOT / "rust" / "fixtures" / "golden" / "comb.json"
FERN, KITCHEN = "fern-cortex", "kitchen-cortex"
BRIDGES_SERVER = Path(__file__).with_name("bridges_server.py")
MCP = f"/mcp/{FERN}"
BY = f"{MCP}?by=tester"
HERMES = f"{MCP}?by=hermes"
NORMALIZE = g.NORMALIZE + [
    [r"on \d{4}-\d{2}-\d{2}, not yet", "on <date>, not yet"],
    [r"\d+ (min|h|d) ago", "<ago>"],
    [r"[Rr]equest [0-9a-f]{8}\b", "request <id>"],
    [r"approval=\\\"[0-9a-f]{8}\\\"", "approval=<id>"],
    [r"does not exist at (?:[^\\\"]|\\\\)*", "does not exist at <path>"],
]
SIBLINGS = {
    "names": {FERN: {"Kitchen Cortex": "../kitchen-cortex"}, KITCHEN: {"Fern Cortex": "../fern-cortex"}},
    "folders": {FERN: {KITCHEN: "../kitchen-cortex"}, KITCHEN: {FERN: "../fern-cortex"}},
}


def group(mode):
    return {"groups": [{"id": "br-golden", "name": "", "vaults": [FERN, KITCHEN], "mode": mode, "enabled": True,
                        "created": "2026-01-01T00:00:00", "updated": "2026-01-01T00:00:00"}], "managed": {}}


def steps_for(approvals=False):
    S = []

    def post(name, path, body, **kw):
        S.append({"name": name, "method": "POST", "path": path,
                  "headers": {**g.AUTH, **g.JSON}, "body": body, **kw})

    c = g.call
    post("initialize says what is combined", MCP, g.rpc(1, "initialize", {"protocolVersion": "2025-06-18",
                                                                          "capabilities": {}}))
    post("brief shows the peer's hot nodes", BY, c(2, {"action": "brief"}))
    post("brief with a question searches the peer too", BY, c(3, {"action": "brief", "query": "green tomatoes chutney"}))
    post("brief with all=false stays here", BY, c(4, {"action": "brief", "all": False}))
    post("recall --all where only the peer answers", BY, c(60, {"action": "recall", "query": "cilantro parsley", "all": True,
                                                                "no_body": True}))
    post("ask reads the peer's node when only it answers", BY, c(61, {"action": "ask", "query": "cilantro parsley"}))
    post("ask reads two nodes", BY, c(62, {"action": "ask", "query": "preserving jars", "reads": 2, "all": True}))
    post("recall --all", BY, c(5, {"action": "recall", "query": "green tomatoes chutney", "all": True}))
    post("recall --all with nothing in the peer", BY, c(6, {"action": "recall", "query": "slugs in bed B", "all": True}))
    post("recall in the peer", BY, c(7, {"action": "recall", "query": "chutney", "vault": KITCHEN}))
    post("recall in a peer by its vault name", BY, c(8, {"action": "recall", "query": "chutney", "vault": "Kitchen Cortex"}))
    post("recall in this cortex by its folder", BY, c(9, {"action": "recall", "query": "pests", "vault": FERN}))
    post("read a node of the peer", BY, c(10, {"action": "read", "title": "Green tomatoes become chutney",
                                               "vault": KITCHEN}))
    post("read it again", BY, c(11, {"action": "read", "title": "Green tomatoes become chutney", "vault": KITCHEN}))
    post("read a peer's node that is not there", BY, c(12, {"action": "read", "title": "Green tomato", "vault": KITCHEN}))
    post("read a node here after the peer's", BY, c(13, {"action": "read", "title": "Surplus harvest goes to the kitchen"}))
    post("read another node here", BY, c(14, {"action": "read", "title": "Pests"}))
    post("read a second node of the peer", BY, c(15, {"action": "read", "title": "Preserving", "vault": KITCHEN}))
    post("ask searches both and reads the best", BY, c(16, {"action": "ask", "query": "green tomato chutney"}))
    post("ask with all=false", BY, c(17, {"action": "ask", "query": "green tomato chutney", "all": False}))
    post("ask in the peer", BY, c(18, {"action": "ask", "query": "chutney recipe", "vault": KITCHEN}))
    post("ask names its titles", BY, c(19, {"action": "ask", "query": "chutney", "titles": ["Garden Plot"], "all": True}))
    post("ask with no reads", BY, c(20, {"action": "ask", "query": "tomatoes", "reads": 0}))
    post("credit across both cortexes", BY, c(21, {"action": "credit", "used": [
        "Soil pH is 6.4", f"{KITCHEN}::Green tomatoes become chutney"]}))
    post("credit a node of the peer alone", BY, c(22, {"action": "credit", "used": [f"{KITCHEN}::Preserving"]}))
    post("credit a node of this cortex by its folder", BY, c(23, {"action": "credit", "used": [f"{FERN}::Pests"]}))
    post("credit a node of the peer that is not there", BY, c(24, {"action": "credit", "used": [
        "Pests", f"{KITCHEN}::No such node"]}))
    post("credit a cortex that is not combined", BY, c(25, {"action": "credit", "used": ["Pests", "Nowhere::X"]}))
    post("credit with an empty title", BY, c(26, {"action": "credit", "used": [f"{KITCHEN}::"]}))
    post("credit with an empty cortex", BY, c(27, {"action": "credit", "used": ["::X"]}))
    post("credit in the peer with vault=", BY, c(28, {"action": "credit", "used": ["Preserving"], "vault": KITCHEN}))
    post("stats of the peer", BY, c(29, {"action": "stats", "vault": KITCHEN}))
    post("session of the peer", BY, c(30, {"action": "session", "vault": KITCHEN}))
    post("health of the peer", BY, c(31, {"action": "health", "vault": KITCHEN}))
    post("brief of the peer", BY, c(32, {"action": "brief", "vault": KITCHEN}))
    post("brief of the peer with a question", BY, c(33, {"action": "brief", "vault": KITCHEN, "query": "chutney"}))
    post("vault= on a verb that cannot take it", BY, c(34, {"action": "batch", "vault": KITCHEN,
                                                           "steps": [{"action": "stats"}]}))
    post("vault= must be a plain name", BY, c(35, {"action": "recall", "query": "x", "vault": "../kitchen-cortex"}))
    post("batch with a peer's read", BY, c(36, {"action": "batch", "steps": [
        {"action": "recall", "query": "chutney", "vault": KITCHEN},
        {"action": "read", "title": "Preserving", "vault": KITCHEN}]}))
    learn = {"up": "Green tomatoes become chutney", "title": "Chutney keeps a year",
             "summary": "Jarred chutney keeps a year.", "content": "Chutney in sterilised jars kept a full year.",
             "evidence": "Opened a jar in March.", "truth": "historical"}
    post("learn in the peer", BY, c(37, dict(learn, action="learn", vault=KITCHEN)))
    post("learn in a cortex that is not combined", BY, c(38, dict(learn, action="learn", vault="Agents Cortex")))
    post("learn in this cortex by its name", BY, c(39, dict(learn, action="learn", vault=FERN, up="Water before 9 am",
                                                            title="Hose reel by the tap")))
    post("recall finds a peer's learning", BY, c(40, {"action": "recall", "query": "chutney keeps a year",
                                                      "vault": KITCHEN}))
    post("finish with a learning for the peer", BY, c(41, {
        "action": "finish", "used": [f"{KITCHEN}::Preserving", "Pests"],
        "learnings": [dict(learn, title="Chutney needs sterile jars", summary="Sterile jars keep chutney.",
                           vault=KITCHEN)]}))
    post("finish with a learning for a cortex that is not combined", BY, c(42, {
        "action": "finish", "learnings": [dict(learn, vault="Agents Cortex")]}))
    post("finish with a vault= for every learning", BY, c(43, {
        "action": "finish", "vault": KITCHEN, "learnings": [dict(learn, title="Jars need new lids")]}))
    post("curate in the peer", BY, g.call(44, {"verb": "lint", "args": {"quiet": True}, "vault": KITCHEN},
                                           "cortex_curate"))
    post("curate in a cortex that is not combined", BY, g.call(45, {"verb": "lint", "vault": "Agents Cortex"},
                                                               "cortex_curate"))
    post("a peer's session after the credits", BY, c(46, {"action": "session", "vault": KITCHEN}))
    post("another agent's brief shows what the first did", HERMES, c(47, {"action": "brief"}))
    post("another agent's brief with a question", HERMES, c(48, {"action": "brief", "query": "when to pick tomatoes"}))
    post("the first agent's own brief hides its own events", BY, c(49, {"action": "brief"}))
    post("an agent with no name: ask", MCP, c(50, {"action": "ask", "query": "chutney"}))
    post("an agent with no name: credit", MCP, c(51, {"action": "credit", "used": [f"{KITCHEN}::Preserving", "Pests"]}))
    post("tools/list", MCP, g.rpc(52, "tools/list"))
    if approvals:
        new = {"layer": 3, "type": "fact", "up": "Green tomatoes become chutney", "title": "Jars keep in the dark",
               "summary": "Chutney jars keep better in the dark.", "verify_intent": "behavior",
               "verify_keywords": ["jar", "dark", "chutney"]}
        cur = lambda i, verb, args, **kw: g.call(i, dict({"verb": verb, "args": args}, **kw), "cortex_curate")
        post("curate in the peer waits for its owner", BY, cur(60, "new", new, vault=KITCHEN),
             save={"T1": r"Request (\w+) is waiting"})
        post("the same request again is the same one", BY, cur(61, "new", new, vault=KITCHEN))
        post("an approval that does not exist", BY, cur(62, "new", new, vault=KITCHEN, approval="nope"))
        post("an approval that is still pending", BY, cur(63, "new", new, vault=KITCHEN, approval="$T1"))
        post("create in the peer waits too", BY, cur(64, "create", dict(new, title="Lids hold the seal"), vault=KITCHEN))
        post("a verb that writes nothing runs in the peer", BY, cur(65, "lint", {"quiet": True}, vault=KITCHEN))
        post("a write here waits for this cortex's owner", BY, cur(66, "new", dict(new, up="Water before 9 am")),
             save={"T2": r"Request (\w+) is waiting"})
        post("a batch step in the peer", BY, c(67, {"action": "batch", "steps": [
            {"verb": "status", "args": {"title": "No such node", "status": "seed"}, "vault": KITCHEN}]}))
        post("a cortex that is not combined", BY, cur(68, "new", new, vault="Agents Cortex"))
        post("another agent sees the peer's feed", HERMES, c(69, {"action": "brief"}))
    return S


def fresh(tmp, name, style):
    vaults = tmp / name
    for v in (FERN, KITCHEN):
        dest = vaults / v
        shutil.copytree(ROOT / "examples" / v, dest)
        shutil.copytree(ROOT / "template-vault" / "_brain" / "scripts", dest / "_brain" / "scripts",
                        ignore=shutil.ignore_patterns("tests", "__pycache__", "migrations"))
        (dest / "_brain" / "state").mkdir(parents=True, exist_ok=True)
        cfg = dest / "_brain" / "config.json"
        data = json.loads(cfg.read_text(encoding="utf-8"))
        data["siblings"] = SIBLINGS[style][v]
        cfg.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8", newline="\n")
    (vaults / FERN / "_brain" / "state" / "mcp.token").write_text(g.TOKEN + "\n", encoding="utf-8")
    return vaults


def feed_events(vault):
    try:
        text = (vault / "_brain" / "state" / "activity.js").read_text(encoding="utf-8")
        data = json.loads(text[len("window.BRAIN_ACTIVITY = "):].rstrip().rstrip(";"))
    except (OSError, ValueError):
        return []
    return [{k: v for k, v in e.items() if k != "t"} for e in data["events"] if str(e.get("e", "")).startswith("peer-")]


def telemetry(path):
    out = []
    try:
        for line in path.read_text(encoding="utf-8").splitlines():
            e = json.loads(line)
            e.pop("t", None)
            out.append(e)
    except OSError:
        pass
    return out


def run(tmp, scenario, style, bridges, approvals=False):
    vaults = fresh(tmp, scenario, style)
    port = g.free_port()
    data = tmp / (scenario + "-data")
    if bridges:
        data.mkdir()
        (data / "bridges.json").write_text(json.dumps(group(bridges)), encoding="utf-8")
        argv = [sys.executable, str(BRIDGES_SERVER), f"127.0.0.1:{port}", str(vaults), str(data / "bridges.json")]
        if approvals:
            argv.append(str(data / "approvals.json"))
    else:
        argv = [sys.executable, str(g.SERVER), "--http", f"127.0.0.1:{port}", "--vaults", str(vaults),
                "--require-token"]
    proc = g.start_server(argv, port)
    try:
        out, saved = [], {}
        for s in steps_for(approvals):
            out.append({**s, "expect": g.send(port, s, g.TOKEN, NORMALIZE, saved)})
    finally:
        proc.terminate()
        proc.wait(timeout=10)
    return {"name": scenario, "siblings": SIBLINGS[style], "bridges": group(bridges) if bridges else None,
            "approvals": approvals, "steps": out,
            "after": {"telemetry": telemetry(data / "bridge_telemetry.jsonl"),
                      "feeds": {FERN: feed_events(vaults / FERN), KITCHEN: feed_events(vaults / KITCHEN)}}}


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    tmp = Path(tempfile.mkdtemp(prefix="mcp-golden-"))
    try:
        scenarios = [run(tmp, "config-names", "names", None), run(tmp, "config-folders", "folders", None),
                     run(tmp, "bridges-read", "folders", "read"), run(tmp, "bridges-maintain", "folders", "maintain"),
                     run(tmp, "bridges-approvals", "folders", "maintain", True)]
        OUT.write_text(json.dumps({
            "note": "generated by rust/tools/gen_golden_comb.py from scripts/cortex_mcp.py over HTTP",
            "token": g.TOKEN, "normalize": NORMALIZE, "scenarios": scenarios,
        }, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
        print(sum(len(s["steps"]) for s in scenarios), "steps ->", OUT)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
