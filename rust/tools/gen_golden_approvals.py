"""Golden fixture for the hub's approvals (rust/crates/cortex-hub, approvals.rs). Runs a scripted scenario against
scripts/hub_approvals.py (the PYTHON store, on a temp dir, with a fixed clock and counting ids) and stores every call
with its result and the approvals.json it left on disk (line ends as '\n': Python writes the platform's own). The Rust
test (rust/crates/cortex-hub/tests/approvals.rs) replays the calls and compares results and file text.

Usage: python rust/tools/gen_golden_approvals.py
"""
import json
import shutil
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import hub_approvals  # noqa: E402

OUT = ROOT / "rust" / "fixtures" / "golden" / "approvals.json"
T0 = 1700000000.0
OPS = []


def op(name, now=None, **kw):
    d = {"op": name, **kw}
    if now is not None:
        d["now"] = now
    OPS.append(d)


def ask(now, vault, by, verb, args, layer="L2", origin=None, **bound):
    """bound: state and node, what the write is tied to when the node already exists."""
    op("ask", now, vault=vault, by=by, verb=verb, args=args, layer=layer, origin=origin, **bound)


def rid(n):
    return f"{n:08x}"


NEW = {"layer": 2, "title": "Node at L2", "summary": "s", "up": "Parent"}
# ---- fingerprints of awkward arguments
for i, args in enumerate([{}, {"b": 1, "a": [1, 2, {"z": None, "y": True}]}, {"a": 1, "b": {"y": 1, "x": 2}},
                          {"b": {"x": 2, "y": 1}, "a": 1}, {"t": "ñandú 日本語 ✓ \"q\" \\ \n\t\x01"}, {"f": 1.5, "g": -0.25, "h": 10},
                          {"k": "é", "K": "E", "é": 1, "z": 2}, {"empty": [], "o": {}}, {"big": 12345678901234567890}]):
    op("fingerprint", vault="Claude Cortex", verb="new", args=args)
# ---- asking
ask(T0, "Claude Cortex", "hermes", "new", NEW)                                            # 1
ask(T0 + 1, "Claude Cortex", "hermes", "new", NEW)                                        # the same request
ask(T0 + 2, "Claude Cortex", None, "edit", {"title": "Cold One", "text": "ñ"}, "L3")       # 2, by agent
ask(T0 + 3, "Hermes Cortex", "claude", "link", {"source": "A", "target": "B"}, "L3", origin="Claude Cortex")  # 3
ask(T0 + 4, "Claude Cortex", "", "demote", {"title": "x", "up": "y"}, "L2->L3")            # 4
op("get", T0 + 5, id=rid(1))
op("get", T0 + 5, id="nope")
op("use", T0 + 6, id=rid(1), vault="Claude Cortex", verb="new", args=NEW)                  # still waiting
op("use", T0 + 6, id="nope", vault="Claude Cortex", verb="new", args=NEW)
op("decide", T0 + 7, id=rid(1), decision="maybe", who="owner")
op("decide", T0 + 7, id="nope", decision="approve", who="owner")
op("decide", T0 + 8, id=rid(1), decision="approve", who="Adhonys")
op("decide", T0 + 9, id=rid(1), decision="deny", who="Adhonys")                            # already approved
ask(T0 + 10, "Claude Cortex", "hermes", "new", NEW)                                       # the approved one is returned
op("use", T0 + 11, id=rid(1), vault="Other", verb="new", args=NEW)
op("use", T0 + 11, id=rid(1), vault="Claude Cortex", verb="edit", args=NEW)
op("use", T0 + 11, id=rid(1), vault="Claude Cortex", verb="new", args=dict(NEW, layer=3))
op("use", T0 + 12, id=rid(1), vault="Claude Cortex", verb="new", args={"summary": "s", "up": "Parent", "title": "Node at L2", "layer": 2})
op("use", T0 + 13, id=rid(1), vault="Claude Cortex", verb="new", args=NEW)                 # used
op("decide", T0 + 14, id=rid(2), decision="deny", who="owner")
op("use", T0 + 15, id=rid(2), vault="Claude Cortex", verb="edit", args={"title": "Cold One", "text": "ñ"})
ask(T0 + 16, "Claude Cortex", None, "edit", {"title": "Cold One", "text": "ñ"}, "L3")     # denied: the same denial
ask(T0 + 16, "Claude Cortex", None, "edit", {"title": "Cold One", "text": "n"}, "L3")     # another text: a new request (5)
op("listing", T0 + 17, vaults=["Claude Cortex"])
op("listing", T0 + 17, vaults=["Claude Cortex", "Hermes Cortex"])
op("listing", T0 + 17, vaults=[])
op("reload")
op("get", T0 + 18, id=rid(5))
# ---- batches
op("decide_many", T0 + 20, who="Adhonys", forbid=["Hermes Cortex"], decisions=[
    {"id": rid(3), "decision": "approve"}, {"id": rid(4), "decision": "deny"}, {"id": rid(1), "decision": "approve"},
    {"id": "nope", "decision": "approve"}, {"id": rid(5), "decision": "later"}, {"id": 5, "decision": "approve"},
    "not an object", {"id": rid(5)}, {"id": rid(5), "decision": "approve"}])
op("decide_many", T0 + 21, who="Adhonys", forbid=["Claude Cortex"], decisions=[{"id": rid(5), "decision": "deny"}])
# ---- lapsing and pruning
ask(T0 + 100, "Claude Cortex", "hermes", "new", dict(NEW, title="Lapses"))                  # 6
op("decide", T0 + 101, id=rid(6), decision="approve", who="owner")
op("use", T0 + 101 + 86400 + 1, id=rid(6), vault="Claude Cortex", verb="new", args=dict(NEW, title="Lapses"))
op("decide_many", T0 + 101 + 86400 + 2, who="owner", forbid=[], decisions=[{"id": rid(6), "decision": "approve"}])
ask(T0 + 200, "Claude Cortex", "hermes", "new", dict(NEW, title="Never decided"))            # 7
op("listing", T0 + 200 + 7 * 86400 + 1, vaults=["Claude Cortex", "Hermes Cortex"])
op("listing", T0 + 300 + 40 * 86400, vaults=["Claude Cortex", "Hermes Cortex"])
op("reload")
# ---- the queue has a ceiling per cortex
base = T0 + 3000000
for i in range(52):
    ask(base + i, "Busy Cortex", "agent", "edit", {"n": i}, "L1")
ask(base + 60, "Quiet Cortex", "agent", "edit", {"n": 0}, "L1")
op("decide", base + 61, id=rid(8), decision="deny", who="owner")
ask(base + 62, "Busy Cortex", "agent", "edit", {"n": 100}, "L1")
op("listing", base + 63, vaults=["Busy Cortex"])


# ---- an approval is tied to the node as it was; a refused write gives it back; a denial lasts a day
EDIT, SNAP = {"title": "Fern", "text": "t"}, {"layer": "2", "status": "seed", "summary": "ñ says so"}
last = base + 100
ask(last, "Node Cortex", "hermes", "edit", EDIT, "L2", state="aaaa", node=SNAP)
node1 = rid(8 + 53)
ask(last + 1, "Node Cortex", "hermes", "edit", EDIT, "L2", state="aaaa", node=SNAP)           # the same request
ask(last + 2, "Node Cortex", "hermes", "edit", EDIT, "L2", state="bbbb", node=SNAP)           # the node changed: another
node2 = rid(8 + 54)
op("get", last + 3, id=node1)
op("get", last + 3, id=node2)
op("decide", last + 4, id=node1, decision="approve", who="owner")
op("use", last + 5, id=node1, vault="Node Cortex", verb="edit", args=EDIT, state="bbbb")
op("use", last + 6, id=node1, vault="Node Cortex", verb="edit", args=EDIT, state="aaaa")
op("refund", last + 7, id=node1)
op("refund", last + 7, id="nope")
op("use", last + 8, id=node1, vault="Node Cortex", verb="edit", args=EDIT, state="aaaa")
op("use", last + 9, id=node1, vault="Node Cortex", verb="edit", args=EDIT, state="aaaa")
op("decide", last + 10, id=node2, decision="deny", who="owner")
op("refund", last + 11, id=node2)
ask(last + 12, "Node Cortex", "hermes", "edit", EDIT, "L2", state="bbbb", node=SNAP)          # denied: the same denial
ask(last + 10 + 86400 + 1, "Node Cortex", "hermes", "edit", EDIT, "L2", state="bbbb", node=SNAP)   # a day later: a new one
op("reload")
op("listing", last + 90000, vaults=["Node Cortex"])


class Ids:
    def __init__(self):
        self.n = 0

    def token_hex(self, k):
        self.n += 1
        return f"{self.n:08x}"


def run():
    tmp = Path(tempfile.mkdtemp(prefix="approvals-golden-"))
    try:
        path = tmp / "data" / "approvals.json"
        clock = SimpleNamespace(now=T0)
        hub_approvals.time = SimpleNamespace(time=lambda: clock.now)
        hub_approvals.secrets = Ids()
        store = hub_approvals.Store(path)
        out = []
        for o in OPS:
            o = dict(o)
            if "now" in o:
                clock.now = o["now"]
            k = o["op"]
            try:
                if k == "ask":
                    r = store.ask(o["vault"], o["by"], o["verb"], o["args"], o["layer"], o["origin"], o.get("state", ""), o.get("node"))
                elif k == "get":
                    r = store.get(o["id"])
                elif k == "use":
                    ok, why = store.use(o["id"], o["vault"], o["verb"], o["args"], o.get("state", ""))
                    r = [ok, why]
                elif k == "refund":
                    r = store.refund(o["id"])
                elif k == "decide":
                    r = store.decide(o["id"], o["decision"], o["who"])
                elif k == "decide_many":
                    r = store.decide_many(o["decisions"], o["who"], lambda v: v not in o["forbid"])
                elif k == "listing":
                    r = store.listing(set(o["vaults"]))
                elif k == "fingerprint":
                    r = hub_approvals.fingerprint(o["vault"], o["verb"], o["args"])
                elif k == "reload":
                    store = hub_approvals.Store(path)
                    r = None
                else:
                    raise SystemExit(k)
                res = {"ok": r}
            except KeyError as e:
                res = {"err": ["KeyError", e.args[0]]}
            except ValueError as e:
                res = {"err": ["ValueError", str(e)]}
            except OverflowError as e:
                res = {"err": ["OverflowError", str(e)]}
            o["expect"] = res
            o["file"] = path.read_bytes().decode("utf-8").replace("\r\n", "\n") if path.is_file() else None
            out.append(o)
        return out
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ops = run()
    OUT.write_text(json.dumps({
        "note": "generated by rust/tools/gen_golden_approvals.py from scripts/hub_approvals.py; each op carries "
                "Python's result and the approvals.json it left on disk", "t0": T0, "ops": ops}, ensure_ascii=False,
        indent=1) + "\n", encoding="utf-8", newline="\n")
    print(f"{len(ops)} ops -> {OUT}")


if __name__ == "__main__":
    main()
