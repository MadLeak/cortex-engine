"""The owner's approval of an agent's writes to any layer. Run: python3 -m unittest scripts/test_hub_approvals.py

The engine is the stub of test_cortex_mcp (it echoes the argv it got), so 'argv new ...' in an answer means the
engine ran the write and its absence means nothing reached the vault.
"""
import json
import shutil
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer
from pathlib import Path

import test_cortex_mcp as t   # the stub engine and the fake vault (sets CORTEX_UPDATE_CHECK=0)
import cortex_mcp
import cortex_hub
import hub_approvals

SPEC = cortex_mcp.engine_spec(t.ENGINE.parent / "brain.py")   # the template engine's verbs and arguments


def new_args(layer: int) -> dict:
    return {"layer": layer, "title": f"Node at L{layer}", "summary": "s", **({"up": "Parent"} if layer > 1 else {})}


class Base(unittest.TestCase):
    role = "curator"

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-approvals-"))
        self.v = t.fake_vault(self.tmp)
        self.store = hub_approvals.Store(None)
        self.st = cortex_mcp.Server(self.v, "hermes", 10.0, self.role, approvals=self.store)
        self.st.spec = SPEC          # the stub vault has no parser of its own

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def curate(self, verb, args, approval=None):
        a = {"verb": verb, "args": args, **({"approval": approval} if approval else {})}
        msg = {"method": "tools/call", "id": 1, "params": {"name": "cortex_curate", "arguments": a}}
        r = cortex_mcp.answer(msg, self.st)["result"]
        return not r["isError"], r["content"][0]["text"]

    def request_id(self, text):
        return text.split('approval="')[1].split('"')[0]


class EveryLayerTests(Base):
    def test_a_write_to_each_layer_is_refused_without_approval_and_runs_with_it(self):
        for layer in (1, 2, 3, 4, 5):
            with self.subTest(layer=layer):
                ok, got = self.curate("new", new_args(layer))
                self.assertFalse(ok)
                self.assertIn(f"writing L{layer}", got)
                self.assertNotIn("argv", got)              # the engine was never asked
                rid = self.request_id(got)
                ok, got = self.curate("new", new_args(layer), rid)
                self.assertFalse(ok)
                self.assertIn("still waiting", got)        # asking is not approving
                self.store.decide(rid, "approve", "owner")
                ok, got = self.curate("new", new_args(layer), rid)
                self.assertTrue(ok, got)
                self.assertIn(f"argv new --layer {layer}", got)
                self.assertIn(f"--title Node at L{layer}", got)
                ok, got = self.curate("new", new_args(layer), rid)
                self.assertFalse(ok)                       # an approval works once
                self.assertIn("used", got)

    def test_editing_a_nodes_text_waits_for_the_approval_too(self):
        args = {"title": "Cold One", "section": "Content", "text": "The new text."}
        ok, got = self.curate("edit", args)
        self.assertFalse(ok)
        self.assertIn("(edit) needs its owner's approval", got)
        self.assertNotIn("argv", got)
        rid = self.request_id(got)
        self.store.decide(rid, "approve", "owner")
        ok, got = self.curate("edit", args, rid)
        self.assertTrue(ok, got)
        self.assertIn("argv edit Cold One --section Content --text The new text.", got)
        ok, got = self.curate("edit", dict(args, text="Other text."), rid)
        self.assertFalse(ok)                       # the approval is bound to that exact text

    def test_create_and_its_links_wait_for_the_approval_too(self):
        args = dict(new_args(2), links=[{"target": "Other", "type": "related", "reason": "r"}])
        ok, got = self.curate("create", args)
        self.assertFalse(ok)
        self.assertNotIn("argv", got)
        rid = self.request_id(got)
        self.store.decide(rid, "approve", "owner")
        ok, got = self.curate("create", args, rid)
        self.assertTrue(ok, got)
        self.assertIn("argv new --layer 2", got)
        self.assertIn("argv link Node at L2 Other", got)

    def test_a_denied_request_never_runs(self):
        ok, got = self.curate("new", new_args(1))
        rid = self.request_id(got)
        self.store.decide(rid, "deny", "owner")
        ok, got = self.curate("new", new_args(1), rid)
        self.assertFalse(ok)
        self.assertIn("denied", got)
        self.assertNotIn("argv", got)

    def test_asking_again_for_a_denied_write_says_it_was_denied_and_adds_no_request(self):
        ok, got = self.curate("new", new_args(1))
        self.store.decide(self.request_id(got), "deny", "owner")
        before = len(self.store.items)
        ok, got = self.curate("new", new_args(1))
        self.assertFalse(ok)
        self.assertIn("owner denied this write", got)
        self.assertNotIn("Review view", got)
        self.assertEqual(len(self.store.items), before)

    def test_an_approval_is_bound_to_the_exact_write(self):
        ok, got = self.curate("new", new_args(3))
        rid = self.request_id(got)
        self.store.decide(rid, "approve", "owner")
        ok, got = self.curate("new", new_args(1), rid)    # another layer with the same id
        self.assertFalse(ok)
        self.assertIn("another write", got)
        ok, got = self.curate("new", new_args(3), rid)
        self.assertTrue(ok, got)

    def test_moves_between_layers_say_which_layers(self):
        d = self.v / "Domain"
        d.mkdir()
        (d / "Deep Node.md").write_text("---\nlayer: 4\nstatus: seed\n---\n# Deep Node\n", encoding="utf-8")
        for verb, args, said in (("promote", {"title": "Deep Node"}, "L4 -> L3"),
                                 ("demote", {"title": "Deep Node", "up": "X"}, "L4 -> L5"),
                                 ("rename", {"old": "Deep Node", "new": "Other"}, "writing L4"),
                                 ("status", {"title": "Deep Node", "status": "obsolete"}, "writing L4"),
                                 ("link", {"source": "Deep Node", "target": "B", "type": "related", "reason": "r"},
                                  "writing L4"),
                                 ("move", {"title": "Ghost", "up": "X"}, "writing a node")):
            with self.subTest(verb=verb):
                ok, got = self.curate(verb, args)
                self.assertFalse(ok)
                self.assertIn(said, got)
                rid = self.request_id(got)
                self.store.decide(rid, "approve", "owner")
                ok, got = self.curate(verb, args, rid)
                self.assertTrue(ok, got)
                self.assertIn(f"argv {verb}", got)

    def test_consolidated_stays_the_owners_own_even_with_an_approval(self):
        ok, got = self.curate("status", {"title": "T", "status": "consolidated"})
        self.assertFalse(ok)
        self.assertIn("only the vault's owner", got)
        self.assertEqual(self.store.listing({self.v.name}), [])   # not even queued

    def test_housekeeping_and_reads_need_no_approval(self):
        ok, got = self.curate("lint", {"quiet": True})
        self.assertTrue(ok, got)
        ok, got = self.curate("layers", {})
        self.assertTrue(ok, got)                               # shows the layers: writes nothing
        ok, got = self.curate("layers", {"to": 5})
        self.assertFalse(ok)                                   # adds layers: a write
        msg = {"method": "tools/call", "id": 1, "params": {"name": "cortex", "arguments": {
            "action": "learn", "up": "C", "title": "T", "summary": "s", "content": "c", "evidence": "e"}}}
        self.assertIn("argv learn", cortex_mcp.answer(msg, self.st)["result"]["content"][0]["text"])

    def test_asking_twice_queues_one_request(self):
        _, a = self.curate("new", new_args(2))
        _, b = self.curate("new", new_args(2))
        self.assertEqual(self.request_id(a), self.request_id(b))
        self.assertEqual(len(self.store.listing({self.v.name})), 1)

    def test_the_tool_offers_approval_and_says_so(self):
        tools = cortex_mcp.answer({"method": "tools/list", "id": 1}, self.st)["result"]["tools"]
        cur = next(x for x in tools if x["name"] == "cortex_curate")
        self.assertIn("approval", cur["inputSchema"]["properties"])
        self.assertIn("owner's approval", cur["description"])


class ReaderTests(EveryLayerTests):
    """A reader agent (Agents Cortex, Hermes...) curates too on the hub, under the same approvals."""
    role = "reader"

    def test_a_reader_is_offered_the_curate_tool_on_the_hub(self):
        tools = cortex_mcp.answer({"method": "tools/list", "id": 1}, self.st)["result"]["tools"]
        self.assertEqual([x["name"] for x in tools], ["cortex", "cortex_curate"])


class NoStoreTests(Base):
    """A server with no approval store (an owner's own stdio server) keeps today's behaviour."""

    def setUp(self):
        super().setUp()
        self.st.approvals = None

    def test_a_curator_writes_at_once(self):
        ok, got = self.curate("new", new_args(1))
        self.assertTrue(ok, got)
        self.assertIn("argv new --layer 1", got)

    def test_a_reader_still_does_not_curate(self):
        self.st.role = "reader"
        msg = {"method": "tools/call", "id": 1, "params": {"name": "cortex_curate", "arguments": {
            "verb": "new", "args": new_args(1)}}}
        self.assertIn("error", cortex_mcp.answer(msg, self.st))   # not offered: no such tool here


class StoreTests(unittest.TestCase):
    def test_it_survives_a_restart_and_lapses(self):
        tmp = Path(tempfile.mkdtemp(prefix="cortex-approvals-"))
        try:
            s = hub_approvals.Store(tmp / "approvals.json")
            r = s.ask("V", "a", "new", {"layer": 1}, "L1")
            s.decide(r["id"], "approve", "owner")
            s2 = hub_approvals.Store(tmp / "approvals.json")
            self.assertEqual(s2.get(r["id"])["status"], "approved")
            s2.items[r["id"]]["decided_t"] = time.time() - hub_approvals.APPROVED_LIFE - 1
            ok, why = s2.use(r["id"], "V", "new", {"layer": 1})
            self.assertFalse(ok)
            self.assertIn("lapsed", why)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    def test_an_approval_holds_only_while_the_node_is_unchanged(self):
        s = hub_approvals.Store(None)
        args = {"title": "T", "status": "seed"}
        r = s.ask("V", "a", "status", args, "L3", None, "hash1", {"summary": "what it says"})
        self.assertEqual(s.get(r["id"])["node"]["summary"], "what it says")
        s.decide(r["id"], "approve", "owner")
        ok, why = s.use(r["id"], "V", "status", args, "hash2")
        self.assertFalse(ok)
        self.assertIn("node changed after the owner approved", why)
        self.assertTrue(s.use(r["id"], "V", "status", args, "hash1")[0])

    def test_a_refused_write_gives_its_approval_back(self):
        s = hub_approvals.Store(None)
        r = s.ask("V", "a", "new", {"layer": 1}, "L1")
        s.decide(r["id"], "approve", "owner")
        self.assertTrue(s.use(r["id"], "V", "new", {"layer": 1})[0])
        self.assertFalse(s.use(r["id"], "V", "new", {"layer": 1})[0])
        s.refund(r["id"])
        self.assertTrue(s.use(r["id"], "V", "new", {"layer": 1})[0])

    def test_a_lapsed_request_says_to_ask_again_and_a_denied_one_does_not(self):
        s = hub_approvals.Store(None)
        r = s.ask("V", "a", "new", {"layer": 1}, "L1")
        s.decide(r["id"], "deny", "owner")
        said = s.use(r["id"], "V", "new", {"layer": 1})[1]
        self.assertIn("denied", said)
        self.assertNotIn("ask for it again;", said)
        r2 = s.ask("V", "a", "new", {"layer": 2}, "L2")
        s.decide(r2["id"], "approve", "owner")
        s.items[r2["id"]]["decided_t"] -= hub_approvals.APPROVED_LIFE + 1
        self.assertIn("ask for it again", s.use(r2["id"], "V", "new", {"layer": 2})[1])

    def test_a_denied_write_asked_again_gets_the_denial_not_a_new_request(self):
        s = hub_approvals.Store(None)
        r = s.ask("V", "a", "new", {"layer": 1}, "L1", state="h1")
        s.decide(r["id"], "deny", "owner")
        again = s.ask("V", "a", "new", {"layer": 1}, "L1", state="h1")
        self.assertEqual((again["id"], again["status"]), (r["id"], "denied"))
        self.assertEqual(len(s.items), 1)
        changed = s.ask("V", "a", "new", {"layer": 1}, "L1", state="h2")   # the node changed: the owner may think otherwise
        self.assertEqual(changed["status"], "pending")
        s.items[r["id"]]["decided_t"] -= hub_approvals.DENIED_COOLDOWN + 1   # a day later it may be asked again
        later = s.ask("V", "a", "new", {"layer": 1}, "L1", state="h1")
        self.assertEqual(later["status"], "pending")
        self.assertNotEqual(later["id"], r["id"])

    def test_a_request_is_decided_once_and_for_its_own_cortex(self):
        s = hub_approvals.Store(None)
        r = s.ask("V", "a", "new", {"layer": 1}, "L1")
        s.decide(r["id"], "deny", "owner")
        with self.assertRaises(ValueError):
            s.decide(r["id"], "approve", "owner")
        r2 = s.ask("V", "a", "new", {"layer": 2}, "L2")
        s.decide(r2["id"], "approve", "owner")
        self.assertFalse(s.use(r2["id"], "Other", "new", {"layer": 2})[0])

    def test_the_queue_has_a_ceiling(self):
        s = hub_approvals.Store(None)
        for i in range(hub_approvals.MAX_PENDING):
            s.ask("V", "a", "new", {"layer": 3, "i": i}, "L3")
        with self.assertRaises(OverflowError):
            s.ask("V", "a", "new", {"layer": 3, "i": "one more"}, "L3")

    def test_decide_many_reports_each_item_and_never_stops(self):
        s = hub_approvals.Store(None)
        a, b, c, d = (s.ask("V", "a", "new", new_args(i), f"L{i}") for i in (1, 2, 3, 4))
        s.ask("Other", "a", "new", new_args(1), "L1")
        o = [r for r in s.items.values() if r["vault"] == "Other"][0]
        s.decide(c["id"], "deny", "owner")
        s.items[d["id"]]["status"], s.items[d["id"]]["decided_t"] = "approved", time.time() - hub_approvals.APPROVED_LIFE - 1
        got = s.decide_many([{"id": a["id"], "decision": "approve"}, {"id": b["id"], "decision": "deny"},
                             {"id": c["id"], "decision": "approve"}, {"id": d["id"], "decision": "deny"},
                             {"id": "nope", "decision": "deny"}, {"id": o["id"], "decision": "approve"},
                             {"id": a["id"], "decision": "maybe"}, "junk"], "owner", lambda v: v == "V")
        self.assertEqual([r["result"] for r in got], ["applied", "applied", "already_decided", "lapsed", "lapsed",
                                                       "forbidden", "error", "error"])
        self.assertEqual((s.get(a["id"])["status"], s.get(b["id"])["status"]), ("approved", "denied"))
        self.assertEqual(s.get(o["id"])["status"], "pending")      # a request the caller may not decide is untouched
        self.assertEqual(s.get(a["id"])["decided_by"], "owner")


class HubRouteTests(unittest.TestCase):
    """The owner decides in the hub page: GET /api/approvals and POST /api/approvals/decide (with the page's CSRF)."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-approvals-"))
        self.v = t.fake_vault(self.tmp)
        self.store = hub_approvals.Store(None)
        self.saved = (cortex_hub.Hub.root, cortex_hub.Hub.mcp_hub)
        cortex_hub.Hub.root = self.tmp
        cortex_hub.Hub.mcp_hub = cortex_mcp.Hub(self.tmp, 10.0, approvals=self.store)
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), cortex_hub.Hub)
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}"

    def tearDown(self):
        self.httpd.shutdown()
        self.httpd.server_close()
        cortex_hub.Hub.root, cortex_hub.Hub.mcp_hub = self.saved
        shutil.rmtree(self.tmp, ignore_errors=True)

    def call(self, path, body=None, csrf=True):
        h = {"Origin": self.base, "Content-Type": "application/json"}
        if csrf:
            h["X-Cortex-Csrf"] = cortex_hub.Hub.csrf
        req = urllib.request.Request(self.base + path, data=None if body is None else json.dumps(body).encode(),
                                     headers=h)
        try:
            with urllib.request.urlopen(req) as r:
                return r.status, json.loads(r.read() or b"null")
        except urllib.error.HTTPError as e:
            with e:
                return e.code, e.read().decode()

    def test_the_owner_lists_and_approves_a_request(self):
        r = self.store.ask(self.v.name, "hermes", "new", new_args(1), "L1")
        code, got = self.call("/api/approvals")
        self.assertEqual((code, [i["id"] for i in got["items"]]), (200, [r["id"]]))
        self.assertNotIn("fp", got["items"][0])
        code, _ = self.call("/api/approvals/decide", {"id": r["id"], "decision": "approve"}, csrf=False)
        self.assertEqual(code, 403)                        # a stale page, or anything but the hub's own page
        self.assertEqual(self.store.get(r["id"])["status"], "pending")
        code, got = self.call("/api/approvals/decide", {"id": r["id"], "decision": "approve"})
        self.assertEqual((code, got["status"]), (200, "approved"))
        code, _ = self.call("/api/approvals/decide", {"id": "nope", "decision": "approve"})
        self.assertEqual(code, 404)

    def test_a_batch_decides_many_and_reports_each(self):
        rs = [self.store.ask(self.v.name, "hermes", "new", new_args(i), f"L{i}") for i in (1, 2, 3)]
        theirs = self.store.ask("Someone Else", "x", "new", new_args(1), "L1")
        self.store.decide(rs[2]["id"], "approve", "owner")
        body = {"decisions": [{"id": rs[0]["id"], "decision": "approve"}, {"id": rs[1]["id"], "decision": "deny"},
                              {"id": rs[2]["id"], "decision": "deny"}, {"id": theirs["id"], "decision": "approve"},
                              {"id": "nope", "decision": "approve"}]}
        code, _ = self.call("/api/approvals/decide-batch", body, csrf=False)
        self.assertEqual(code, 403)
        self.assertEqual(self.store.get(rs[0]["id"])["status"], "pending")
        real = cortex_hub.Hub.may
        cortex_hub.Hub.may = lambda me, right, vault: vault == self.v.name    # the caller manages this cortex only
        try:
            code, got = self.call("/api/approvals/decide-batch", body)
        finally:
            cortex_hub.Hub.may = real
        self.assertEqual(code, 200)
        self.assertEqual([r["result"] for r in got["results"]],
                         ["applied", "applied", "already_decided", "forbidden", "lapsed"])
        self.assertEqual(got["counts"], {"applied": 2, "already_decided": 1, "forbidden": 1, "lapsed": 1})
        self.assertEqual([self.store.get(r["id"])["status"] for r in rs[:2]], ["approved", "denied"])
        self.assertEqual(self.store.get(theirs["id"])["status"], "pending")

    def test_a_batch_is_capped_and_must_be_a_list(self):
        many = [{"id": "x%d" % i, "decision": "deny"} for i in range(hub_approvals.MAX_BATCH + 1)]
        self.assertEqual(self.call("/api/approvals/decide-batch", {"decisions": many})[0], 400)
        self.assertEqual(self.call("/api/approvals/decide-batch", {"decisions": []})[0], 400)
        self.assertEqual(self.call("/api/approvals/decide-batch", {"decisions": "x"})[0], 400)
        ok = many[:hub_approvals.MAX_BATCH]
        code, got = self.call("/api/approvals/decide-batch", {"decisions": ok})
        self.assertEqual((code, len(got["results"])), (200, hub_approvals.MAX_BATCH))

    def test_an_agent_cannot_approve_over_mcp(self):
        st = cortex_hub.Hub.mcp_hub.server("my", "hermes", "curator")
        self.assertIs(st.approvals, self.store)
        msg = {"method": "tools/call", "id": 1, "params": {"name": "cortex_curate", "arguments": {
            "verb": "new", "args": new_args(1), "approval": "deadbeef"}}}
        st.spec = SPEC
        got = cortex_mcp.answer(msg, st)["result"]
        self.assertTrue(got["isError"])
        self.assertNotIn("argv", got["content"][0]["text"])


if __name__ == "__main__":
    unittest.main()
