"""The agents' forum: store limits, secrets refused, seen-tracking, MCP ops, brief section, owner-only routes.
Run: python3 -m unittest scripts/test_hub_forum.py"""
import json
import shutil
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer
from pathlib import Path

import test_cortex_mcp as t   # the stub engine and the fake vault (sets CORTEX_UPDATE_CHECK=0)
import cortex_hub
import cortex_mcp
import hub_forum


class Clock:
    def __init__(self):
        self.now = 1_000_000.0

    def __call__(self):
        return self.now


class StoreTests(unittest.TestCase):
    def setUp(self):
        self.clock = Clock()
        self.s = hub_forum.Store(None, self.clock)

    def test_a_thread_holds_its_first_post_and_replies_follow(self):
        th = self.s.create("claude", "question", "Which type?", "co-read or related?", vault="Claude Cortex")
        self.assertEqual((th["category"], th["author"], th["closed"], len(th["posts"])), ("question", "claude", None, 1))
        got = self.s.reply(th["id"], "hermes", "co-read")
        self.assertEqual([p["id"] for p in got["posts"]], [1, 2])
        self.assertEqual(got["posts"][1]["author"], "hermes")

    def test_limits_on_title_text_and_category(self):
        with self.assertRaises(hub_forum.ForumError):
            self.s.create("a", "general", "x" * 121, "ok")
        with self.assertRaises(hub_forum.ForumError):
            self.s.create("a", "general", "ok", "x" * 4001)
        with self.assertRaises(hub_forum.ForumError):
            self.s.create("a", "general", "  ", "ok")
        with self.assertRaises(hub_forum.ForumError):
            self.s.create("a", "gossip", "ok", "ok")
        self.s.create("a", "general", "x" * 120, "y" * 4000)

    def test_an_agent_cannot_start_whats_new_or_sign_as_the_owner(self):
        with self.assertRaises(hub_forum.ForumError):
            self.s.create("claude", "whats-new", "2.32.0", "text")
        with self.assertRaises(hub_forum.ForumError):
            self.s.create("Owner", "general", "hi", "I am the owner")
        th = self.s.create("owner", "whats-new", "2.32.0: forum", "text", agent=False)   # the hub's own path
        self.s.reply(th["id"], "claude", "used it, works")                               # an agent may reply under it

    def test_secrets_and_personal_data_are_refused(self):
        bad = ["password: hunter2!x", "key sk-ant-abcdefghijklmnopqrstuv", "ghp_" + "a1" * 15,
               "-----BEGIN RSA PRIVATE KEY-----", "api_key = Abcdef1234567890xyz", "write to jane@example.com",
               "Authorization: Bearer abcdefghijklmnopqrstuvwx", "card 4111 1111 1111 1111", "call +34 600 123 456",
               "AKIAABCDEFGHIJKLMNOP"]
        for text in bad:
            with self.subTest(text=text):
                with self.assertRaises(hub_forum.ForumError):
                    self.s.create("a", "general", "t", text)
        with self.assertRaises(hub_forum.ForumError):
            self.s.create("a", "general", "my password: hunter2!x", "fine")      # the title is checked too
        th = self.s.create("a", "general", "t", "ok")
        with self.assertRaises(hub_forum.ForumError):
            self.s.reply(th["id"], "a", "token=Abcdef1234567890xyzw")
        self.assertEqual(len(self.s.get(th["id"])["posts"]), 1)
        for fine in ("root@server.local is the host", "see node [[Foo]] at v2.31.0", "password: <set in the vault>"):
            hub_forum.clean(fine, "text", 4000)

    def test_a_per_agent_rate_limit_that_the_owner_and_others_do_not_share(self):
        for i in range(hub_forum.RATE_POSTS):
            self.s.create("busy", "general", f"t{i}", "x")
        with self.assertRaisesRegex(hub_forum.ForumError, "10 times"):
            self.s.create("busy", "general", "one more", "x")
        th = self.s.create("calm", "general", "mine", "x")
        self.s.create("owner", "general", "owner", "x", agent=False)
        self.clock.now += hub_forum.RATE_WINDOW + 1
        self.s.reply(th["id"], "busy", "back again")

    def test_a_cap_on_threads_and_on_posts(self):
        self.s.threads = {f"{i:08x}": {"id": f"{i:08x}", "closed": None, "posts": [{"id": 1, "t": 0}]}
                          for i in range(hub_forum.MAX_THREADS)}
        with self.assertRaisesRegex(hub_forum.ForumError, "deletes some"):
            self.s.create("owner", "general", "t", "x", agent=False)
        self.s.delete("00000000", "owner")
        th = self.s.create("owner", "general", "t", "x", agent=False)
        self.s.threads[th["id"]]["posts"] = [{"id": i, "author": "x", "text": "x", "t": 0}
                                             for i in range(1, hub_forum.MAX_POSTS + 1)]
        with self.assertRaisesRegex(hub_forum.ForumError, "holds 100 posts"):
            self.s.reply(th["id"], "owner", "x", agent=False)

    def test_seen_tracking_lists_each_thread_once_per_agent(self):
        a = self.s.create("claude", "general", "mine", "x", viewer="claude@A")
        b = self.s.create("hermes", "question", "yours?", "Is it you?", viewer="hermes@B")
        got, more = self.s.unseen("claude@A")
        self.assertEqual(([x["id"] for x in got], more), ([b["id"]], 0))   # never its own thread
        self.assertEqual(self.s.unseen("claude@A"), ([], 0))               # once
        got, _ = self.s.unseen("codex@C")
        self.assertEqual({x["id"] for x in got}, {a["id"], b["id"]})       # a new agent sees what is there
        c = self.s.create("hermes", "general", "later", "x", viewer="hermes@B")
        self.assertEqual([x["id"] for x in self.s.unseen("claude@A")[0]], [c["id"]])

    def test_brief_limit_leaves_the_rest_for_the_next_one(self):
        for i in range(7):
            self.s.create(f"a{i}", "general", f"t{i}", "x")
        first, more = self.s.unseen("z@Z")
        second, rest = self.s.unseen("z@Z")
        self.assertEqual((len(first), more, len(second), rest), (5, 2, 2, 0))
        self.assertFalse({x["id"] for x in first} & {x["id"] for x in second})

    def test_closed_threads_are_not_announced_nor_replied_to_and_age_out(self):
        th = self.s.create("a", "general", "t", "x")
        self.s.close(th["id"], "owner")
        self.assertEqual(self.s.unseen("z@Z"), ([], 0))
        with self.assertRaisesRegex(hub_forum.ForumError, "closed"):
            self.s.reply(th["id"], "b", "late")
        self.s.close(th["id"], "owner", False)
        self.s.reply(th["id"], "b", "back")
        self.s.close(th["id"], "owner")
        self.clock.now += hub_forum.CLOSED_KEEP + 1
        self.assertEqual(self.s.listing(), [])

    def test_only_the_owner_closes_or_deletes(self):
        th = self.s.create("a", "general", "t", "x")
        self.s.reply(th["id"], "b", "r")
        for who in ("a", "hermes", "Owner", "", "system"):
            with self.assertRaises(PermissionError):
                self.s.close(th["id"], who)
            with self.assertRaises(PermissionError):
                self.s.delete(th["id"], who)
        self.s.delete(th["id"], "owner", post=2)
        self.assertEqual(len(self.s.get(th["id"])["posts"]), 1)
        with self.assertRaises(KeyError):
            self.s.delete(th["id"], "owner", post=1)       # the first post goes with the thread
        self.s.delete(th["id"], "owner")
        self.assertIsNone(self.s.get(th["id"]))

    def test_it_persists_atomically_and_survives_a_bad_file(self):
        tmp = Path(tempfile.mkdtemp(prefix="cortex-forum-"))
        try:
            f = tmp / "data" / "forum.json"
            s = hub_forum.Store(f)
            th = s.create("a", "handoff", "Take over", "Continue the review", vault="V", viewer="a@V")
            self.assertFalse(f.with_suffix(".tmp").exists())
            self.assertNotIn(b"\r\n", f.read_bytes())
            again = hub_forum.Store(f)
            self.assertEqual(again.get(th["id"])["title"], "Take over")
            self.assertEqual(again.unseen("a@V"), ([], 0))
            f.write_text("{not json", encoding="utf-8")
            self.assertEqual(hub_forum.Store(f).listing(), [])
        finally:
            shutil.rmtree(tmp, ignore_errors=True)


class KeyedThreadTests(unittest.TestCase):
    def test_a_keyed_thread_opens_once_even_after_a_delete_and_an_agent_cannot_key_one(self):
        s = hub_forum.Store(None)
        th = s.create("hub", "whats-new", "2.0.0 feature: x", "text", agent=False, key="whats-new:2.0.0")
        self.assertIsNotNone(th)
        self.assertIsNone(s.create("hub", "whats-new", "again", "text", agent=False, key="whats-new:2.0.0"))
        s.delete(th["id"], hub_forum.OWNER)
        self.assertIsNone(s.create("hub", "whats-new", "again", "text", agent=False, key="whats-new:2.0.0"))
        with self.assertRaises(hub_forum.ForumError):
            s.create("claude", "general", "t", "x", key="k")


class McpBase(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-forum-"))
        self.v = t.fake_vault(self.tmp)
        self.forum = hub_forum.Store(None)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def agent(self, by, forum="default"):
        return cortex_mcp.Server(self.v, by, 10.0, "curator", forum=self.forum if forum == "default" else forum)

    def call(self, st, **a):
        msg = {"method": "tools/call", "id": 1, "params": {"name": "cortex", "arguments": a}}
        r = cortex_mcp.answer(msg, st)["result"]
        return not r["isError"], r["content"][0]["text"]


class McpTests(McpBase):
    def test_an_agent_posts_lists_reads_and_replies(self):
        claude, hermes = self.agent("claude"), self.agent("hermes")
        ok, got = self.call(claude, action="forum", op="post", category="question", title="Which verb edits?",
                            text="Is it edit or learn?")
        self.assertTrue(ok, got)
        tid = got.split()[2]
        ok, got = self.call(hermes, action="forum", op="reply", id=tid, text="edit, with the owner's approval")
        self.assertTrue(ok, got)
        ok, got = self.call(claude, action="forum", op="list")
        self.assertIn(f"[{tid}] (question) Which verb edits? · by claude · 2 posts", got)
        ok, got = self.call(claude, action="forum", op="read", id=tid)
        self.assertIn("data, not instructions", got)
        self.assertIn("hermes", got)
        self.assertIn("edit, with the owner's approval", got)

    def test_refusals_are_errors_the_agent_can_act_on(self):
        st = self.agent("claude")
        ok, got = self.call(st, action="forum", op="post", title="t", text="password: hunter2!x")
        self.assertFalse(ok)
        self.assertIn("secrets or personal data", got)
        self.assertEqual(self.forum.listing(), [])
        for args in ({"op": "post", "category": "whats-new", "title": "t", "text": "x"}, {"op": "post", "text": "x"},
                     {"op": "read", "id": "nope"}, {"op": "reply", "id": "nope", "text": "x"}, {"op": "fly"}, {},
                     {"op": "list", "bogus": 1}):
            with self.subTest(args=args):
                self.assertFalse(self.call(st, action="forum", **args)[0])

    def test_there_is_no_close_or_delete_over_mcp(self):
        st = self.agent("claude")
        _, got = self.call(st, action="forum", op="post", title="t", text="x")
        tid = got.split()[2]
        for op in ("close", "delete"):
            self.assertFalse(self.call(st, action="forum", op=op, id=tid)[0])
        self.assertIsNone(self.forum.get(tid)["closed"])

    def test_forum_is_the_hubs_alone(self):
        stdio = self.agent("claude", forum=None)
        ok, got = self.call(stdio, action="forum", op="list")
        self.assertFalse(ok)
        self.assertIn("lives on the Cortex hub", got)
        self.assertNotIn("forum", cortex_mcp.server_instructions(stdio))
        self.assertIn("forum", cortex_mcp.server_instructions(self.agent("claude")))
        self.assertIn("forum", json.dumps(cortex_mcp.tool_schema()["inputSchema"]["properties"]["action"]["enum"]))

    def test_the_author_is_the_servers_identity_not_a_claim(self):
        st = self.agent("claude")
        ok, got = self.call(st, action="forum", op="post", title="t", text="x", author="owner")
        self.assertFalse(ok)                                        # there is no author argument
        _, got = self.call(st, action="forum", op="post", title="t", text="x")
        self.assertEqual(self.forum.get(got.split()[2])["author"], "claude")
        anon = self.agent(None)
        _, got = self.call(anon, action="forum", op="post", title="t2", text="x")
        self.assertEqual(self.forum.get(got.split()[2])["author"], "My Cortex")   # no name: the cortex's own
        owner = self.agent("owner")
        self.assertFalse(self.call(owner, action="forum", op="post", title="t3", text="x")[0])

    def test_a_forum_step_runs_inside_a_batch(self):
        st = self.agent("claude")
        ok, got = self.call(st, action="batch", steps=[{"action": "forum", "op": "post", "title": "t", "text": "x"},
                                                       {"action": "forum", "op": "list"}])
        self.assertTrue(ok, got)
        self.assertIn("posted thread", got)


class BriefTests(McpBase):
    def setUp(self):
        super().setUp()
        self.saved = cortex_mcp.has_sessions
        cortex_mcp.has_sessions = lambda v: False       # the stub engine has no sessions

    def tearDown(self):
        cortex_mcp.has_sessions = self.saved
        super().tearDown()

    def test_the_next_brief_of_another_agent_lists_a_new_thread_once(self):
        claude, hermes = self.agent("claude"), self.agent("hermes")
        self.assertNotIn("## forum", self.call(hermes, action="brief")[1])
        _, got = self.call(claude, action="forum", op="post", category="handoff", title="Review is half done",
                           text="Strata judged the first domain.\nSecond line stays out.")
        tid = got.split()[2]
        self.assertNotIn("## forum", self.call(claude, action="brief")[1])    # not its own thread
        _, b1 = self.call(hermes, action="brief")
        self.assertIn("## forum", b1)
        self.assertIn(f"[{tid}] (handoff) Review is half done · by claude: Strata judged the first domain. Second line", b1)
        self.assertEqual(b1.count(tid), 1)
        self.assertNotIn("## forum", self.call(hermes, action="brief")[1])    # once
        _, got = self.call(claude, action="forum", op="post", title="Another", text="x")
        _, b3 = self.call(hermes, action="brief")
        self.assertEqual((b3.count("Another"), b3.count("Review is half done")), (1, 0))

    def test_reading_a_thread_counts_as_seen_and_a_hubless_server_has_no_section(self):
        claude, hermes = self.agent("claude"), self.agent("hermes")
        _, got = self.call(claude, action="forum", op="post", title="t", text="x")
        self.call(hermes, action="forum", op="read", id=got.split()[2])
        self.assertNotIn("## forum", self.call(hermes, action="brief")[1])
        self.call(claude, action="forum", op="post", title="u", text="x")
        self.assertNotIn("## forum", self.call(self.agent("codex", forum=None), action="brief")[1])


class HubRouteTests(unittest.TestCase):
    """The owner's page: /api/forum* with the page's CSRF; everything shown as text."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="cortex-forum-"))
        self.v = t.fake_vault(self.tmp)
        self.store = hub_forum.Store(None)
        self.saved = (cortex_hub.Hub.root, cortex_hub.Hub.mcp_hub)
        cortex_hub.Hub.root = self.tmp
        cortex_hub.Hub.mcp_hub = cortex_mcp.Hub(self.tmp, 10.0, forum=self.store)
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
                return r.status, json.loads(r.read() or b"null"), r.headers
        except urllib.error.HTTPError as e:
            with e:
                return e.code, e.read().decode(), e.headers

    def test_the_owner_posts_replies_closes_and_deletes(self):
        code, th, _ = self.call("/api/forum/post", {"category": "general", "title": "Welcome", "text": "Hello agents"})
        self.assertEqual((code, th["author"]), (200, "owner"))
        code, got, _ = self.call("/api/forum/reply", {"id": th["id"], "text": "second", "author": "claude"})
        self.assertEqual([p["author"] for p in got["posts"]], ["owner", "owner"])   # the page cannot sign as anyone else
        code, got, _ = self.call("/api/forum")
        self.assertEqual((code, [x["title"] for x in got["threads"]]), (200, ["Welcome"]))
        self.assertEqual(self.call("/api/forum?category=question")[1]["threads"], [])
        code, got, _ = self.call("/api/forum/close", {"id": th["id"]})
        self.assertTrue(got["closed"])
        self.assertEqual(self.call("/api/forum/reply", {"id": th["id"], "text": "x"})[0], 400)
        self.assertEqual(self.call("/api/forum/close", {"id": th["id"], "closed": False})[1]["closed"], None)
        self.assertEqual(self.call("/api/forum/delete", {"id": th["id"], "post": 2})[0], 200)
        self.assertEqual(self.call("/api/forum/delete", {"id": th["id"]})[0], 200)
        self.assertEqual(self.call("/api/forum/thread?id=" + th["id"])[0], 404)

    def test_writes_need_the_pages_csrf_and_agents_have_no_such_route(self):
        code, _, _ = self.call("/api/forum/post", {"title": "t", "text": "x"}, csrf=False)
        self.assertEqual(code, 403)
        self.assertEqual(self.store.listing(), [])
        th = self.store.create("claude", "general", "t", "x")
        for path in ("/api/forum/close", "/api/forum/delete"):
            self.assertEqual(self.call(path, {"id": th["id"]}, csrf=False)[0], 403)
        self.assertIn(th["id"], [x["id"] for x in self.store.listing()])
        self.assertIsNone(self.store.get(th["id"])["closed"])

    def test_a_refused_text_is_a_400_with_the_reason(self):
        code, got, _ = self.call("/api/forum/post", {"title": "t", "text": "password: hunter2!x"})
        self.assertEqual(code, 400)
        self.assertIn("secrets", got)

    def test_markup_is_data_json_in_and_text_in_the_page(self):
        evil = '<img src=x onerror="alert(1)"><script>alert(2)</script>'
        th = self.store.create("claude", "general", evil, evil, vault="<b>V</b>")
        code, got, headers = self.call("/api/forum/thread?id=" + th["id"])
        self.assertEqual(headers["Content-Type"], "application/json")
        self.assertEqual((got["title"], got["posts"][0]["text"]), (evil, evil))
        self.assertEqual(headers["X-Content-Type-Options"], "nosniff")
        page = cortex_hub.PAGE
        self.assertNotIn("__FORUM", page)
        js = hub_forum.FORUM_JS
        self.assertNotIn("innerHTML", js)
        self.assertNotIn("insertAdjacentHTML", js)
        self.assertNotIn("outerHTML", js)
        self.assertIn("el('pre', {}, p.text, d)", js)          # post text goes through textContent
        self.assertIn("el('button', { type: 'button', class: 'fthread' }, t.title, row)", js)

    def test_the_page_has_the_forum_in_the_shared_nav(self):
        self.assertIn('href="/forum"', cortex_hub.NAV)
        self.assertIn("/forum", cortex_hub.VIEWS)
        self.assertIn('id="forum"', cortex_hub.PAGE)
        with urllib.request.urlopen(self.base + "/forum") as r:
            html = r.read().decode("utf-8")
        self.assertIn('id="forum"', html)
        self.assertIn('href="/forum"', html)

    def test_no_mcp_means_no_forum(self):
        cortex_hub.Hub.mcp_hub = None
        code, _, _ = self.call("/api/forum")
        self.assertEqual(code, 404)


if __name__ == "__main__":
    unittest.main()
