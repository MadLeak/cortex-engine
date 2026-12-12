"""Golden fixture for the Rust MCP server (rust/crates/cortex-mcp).

Starts the PYTHON server (scripts/cortex_mcp.py --http, --require-token) on a temp COPY of examples/fern-cortex (with
the template engine in its _brain/scripts, as an installed vault has), replays a scripted conversation over HTTP and
stores every request with the normalised response in rust/fixtures/golden/mcp.json. The Rust test
(rust/crates/cortex-mcp/tests/golden.rs) replays the same requests against the Rust server on a fresh copy and compares.

Also writes rust/crates/cortex-mcp/curate_spec.json: the engine's verbs as its own parser defines them (what
cortex_mcp.engine_spec reads at start), which the Rust server embeds for the cortex_curate schema.

A step with "pending" is something the Rust server has not ported yet: the Python answer is kept, the Rust test checks
the "not yet ported" answer instead.

Usage: python rust/tools/gen_golden_mcp.py
"""
import http.client
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SERVER = ROOT / "scripts" / "cortex_mcp.py"
TOKEN = "test-token-fern"
VAULT = "fern-cortex"
MCP = f"/mcp/{VAULT}"
BY = f"{MCP}?by=tester"
OUT = ROOT / "rust" / "fixtures" / "golden" / "mcp.json"
SPEC_OUT = ROOT / "rust" / "crates" / "cortex-mcp" / "curate_spec.json"
MODERN = "2026-07-28"
META = {"io.modelcontextprotocol/protocolVersion": MODERN, "io.modelcontextprotocol/clientCapabilities": {}}

# what differs between two runs: session ids, learn ids, instants
NORMALIZE = [
    [r"s\d{8}-\d{6}-[0-9a-f]{4}", "s########-######-####"],
    [r"\d{8}-\d{6}-[0-9a-f]{8}", "########-######-########"],
    [r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?", "<instant>"],
    [r"\d{4}-\d{2}-\d{2} \d{4}", "<date> <hhmm>"],
    [r"mcp-golden-\w+", "mcp-golden-<tmp>"],
    [r"does not exist at (?:[^\\\"]|\\\\)*", "does not exist at <path>"],   # recall --all names a sibling folder that is not there
]
PENDING = "not yet ported in the Rust engine"


def rpc(i, method, params=None):
    m = {"jsonrpc": "2.0", "id": i, "method": method}
    if params is not None:
        m["params"] = params
    return m


def call(i, args, name="cortex"):
    return rpc(i, "tools/call", {"name": name, "arguments": args})


AUTH = {"Authorization": "Bearer $TOKEN"}
JSON = {"Content-Type": "application/json"}
STEPS = []


def step(name, method, path, body=None, headers=None, raw=None, pending=None, token=True, save=None):
    h = dict(AUTH if token else {})
    h.update(headers or {})
    if body is not None or raw is not None:
        h.update(JSON)
    s = {"name": name, "method": method, "path": path, "headers": h}
    if body is not None:
        s["body"] = body
    if raw is not None:
        s["raw"] = raw
    if pending:
        s["pending"] = pending
    if save:
        s["save"] = save   # {"T1": regex}: the first group of the answer's text is kept as $T1 for later steps
    STEPS.append(s)


def post(name, path, body, **kw):
    step(name, "POST", path, body=body, **kw)


# ---- HTTP level
step("health", "GET", "/health", token=False)
step("mcp health", "GET", "/mcp/health", token=False)
step("get on a vault path is 405", "GET", MCP, token=False)
step("get elsewhere is 404", "GET", "/oauth/whatever", token=False)
step("delete is 405", "DELETE", MCP, token=False)
post("no token is 401", MCP, rpc(1, "ping"), token=False)
post("wrong token is 401", MCP, rpc(1, "ping"), headers={"Authorization": "Bearer nope"}, token=False)
post("token of the wrong scheme is 401", MCP, rpc(1, "ping"), headers={"Authorization": "Basic $TOKEN"}, token=False)
post("unknown vault is 404 before the token", "/mcp/nope", rpc(1, "ping"), token=False)
post("foreign origin is 403", MCP, rpc(1, "ping"), headers={"Origin": "https://evil.example"})
post("local origin is fine", MCP, rpc(1, "ping"), headers={"Origin": "http://localhost:3000"})
post("a path that is not /mcp/<vault> is 404", "/mcp", rpc(1, "ping"))
post("a bad role is 400", MCP + "?role=boss", rpc(1, "ping"))
step("a body that is not json is 400", "POST", MCP, raw="{not json")
post("a batch answers a list", MCP, [rpc(1, "ping"), rpc(2, "ping"), 5])
post("a notification gets 202 and no body", MCP, {"jsonrpc": "2.0", "method": "notifications/initialized"})

# ---- protocol
post("initialize echoes a known revision", MCP, rpc(1, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                                                    "clientInfo": {"name": "t", "version": "0"}}))
post("initialize answers its own revision to an unknown one", BY,
     rpc(2, "initialize", {"protocolVersion": "2099-01-01", "capabilities": {}}))
post("initialize as a reader", MCP + "?role=reader", rpc(3, "initialize", {"protocolVersion": "2025-11-25"}))
post("tools/list", MCP, rpc(4, "tools/list"))
post("tools/list for a reader has no curate tool", MCP + "?role=reader", rpc(5, "tools/list"))
post("ping", MCP, rpc(6, "ping"))
post("an unknown method says what the server answers", MCP, rpc(7, "prompts/list"))
post("a tool it lacks is a jsonrpc error", MCP, call(8, {}, "other"))
post("a reader has no curate tool", MCP + "?role=reader", call(9, {"verb": "lint"}, "cortex_curate"))
post("modern tools/list", MCP, rpc(10, "tools/list", {"_meta": META}),
     headers={"MCP-Protocol-Version": MODERN})
post("modern without capabilities is 400", MCP,
     rpc(11, "tools/list", {"_meta": {"io.modelcontextprotocol/protocolVersion": MODERN}}))
post("modern without a revision is 400", MCP, rpc(12, "tools/list"), headers={"MCP-Protocol-Version": MODERN})
post("modern with a revision it does not speak", MCP,
     rpc(13, "tools/list", {"_meta": {**META, "io.modelcontextprotocol/protocolVersion": "2099-01-01"}}))
post("modern with a mismatched header", MCP, rpc(14, "tools/list", {"_meta": META}),
     headers={"MCP-Protocol-Version": "2099-01-01"})
post("modern with a method it does not answer", MCP, rpc(15, "ping", {"_meta": META}))
post("modern tools/call", MCP, call(16, {"action": "nothing"}) | {"params": {"name": "cortex",
     "arguments": {"action": "nothing"}, "_meta": META}}, headers={"MCP-Protocol-Version": MODERN})

# ---- tools: argument errors first, they touch nothing
post("no action", MCP, call(20, {}))
post("a bad action", MCP, call(21, {"action": "explode"}))
post("arguments that are not an object", MCP, rpc(22, "tools/call", {"name": "cortex", "arguments": ["x"]}))
post("an argument the action does not take", MCP, call(23, {"action": "recall", "query": "x", "bogus": 1}))
post("recall needs a query", MCP, call(24, {"action": "recall"}))
post("credit needs titles", MCP, call(25, {"action": "credit", "used": []}))
post("vault= on an action that cannot take it", MCP, call(26, {"action": "learn", "vault": "Agents Cortex", "up": "a",
                                                           "title": "b", "summary": "c", "content": "d", "evidence": "e"}))
post("a vault that is not combined", MCP, call(27, {"action": "recall", "query": "slugs", "vault": "Agents Cortex"}))
post("the forum is the hub's", MCP, call(28, {"action": "forum", "op": "list"}))
post("finish needs something", MCP, call(29, {"action": "finish"}))
post("finish refuses a forbidden title before anything is written", MCP,
     call(30, {"action": "finish", "learnings": [{"title": "a/b: c"}]}))
post("a curate verb that does not exist", MCP, call(31, {"verb": "explode"}, "cortex_curate"))
post("a curate verb needs its arguments", MCP, call(32, {"verb": "lint", "args": {"bogus": 1}}, "cortex_curate"))

# ---- the funnel, one agent (by=tester) through a task
post("brief opens the task session", BY, call(40, {"action": "brief"}))
post("brief with a question answers it too", BY, call(41, {"action": "brief", "query": "when should I water the ferns"}))
post("recall", BY, call(42, {"action": "recall", "query": "slugs in bed B"}))
post("recall with no_body", BY, call(43, {"action": "recall", "query": "soil pH", "no_body": True}))
post("recall that matches nothing", BY, call(44, {"action": "recall", "query": "zzqqxx"}))
post("read", BY, call(45, {"action": "read", "title": "Last frost date is April 20"}))
post("read a node twice", BY, call(46, {"action": "read", "title": "Last frost date is April 20"}))
post("read a node that is not there, with a hint", BY, call(47, {"action": "read", "title": "Last frost date"}))
post("read with a bad session", BY, call(48, {"action": "read", "title": "Soil pH is 6.4", "session": "nope"}))
post("ask reads what recall points at", BY, call(49, {"action": "ask", "query": "copper tape slugs"}))
post("ask with titles", BY, call(50, {"action": "ask", "query": "frost", "titles": ["Garden Plot"]}))
post("ask with reads out of range", BY, call(51, {"action": "ask", "query": "frost", "reads": 3}))
post("credit", BY, call(52, {"action": "credit", "used": ["Soil pH is 6.4", "No such note"]}))
post("learn", BY, call(53, {
    "action": "learn", "up": "Water before 9 am", "title": "Hose washers harden in frost",
    "summary": "Rubber hose washers crack after a frost night.",
    "content": "The hose washers cracked after the frost of March 3.", "evidence": "Seen on the plot hose on March 4.",
    "truth": "historical"}))
post("learn with a missing field", BY, call(54, {"action": "learn", "up": "Water before 9 am", "title": "x"}))
post("learn under a concept that does not exist", BY, call(55, {
    "action": "learn", "up": "No such concept", "title": "Another thing", "summary": "One line.",
    "content": "Some content.", "evidence": "Seen today.", "truth": "historical"}))
post("finish credits, learns and closes the session", BY, call(56, {
    "action": "finish", "used": ["Soil pH is 6.4"],
    "learnings": [{"up": "Water before 9 am", "title": "Evening watering also works",
                   "summary": "Evening is fine for ferns in July.", "content": "Evening watering worked in July.",
                   "evidence": "Tried on July 9.", "truth": "historical", "type": "procedure"}]}))
post("finish with a session that is not open", BY, call(57, {"action": "finish", "used": ["Pests"], "session": "nope"}))
post("brief again after finish", BY, call(58, {"action": "brief"}))
post("batch runs steps in order", MCP, call(59, {"action": "batch", "steps": [
    {"action": "recall", "query": "pests"}, {"action": "read", "title": "Pests"}]}))
post("batch stops at the first failure", MCP, call(60, {"action": "batch", "steps": [
    {"action": "read", "title": "No such node"}, {"action": "recall", "query": "pests"}]}))
post("batch refuses a batch inside it", MCP, call(61, {"action": "batch", "steps": [{"action": "batch", "steps": []}]}))
post("an agent with no name: brief", MCP, call(62, {"action": "brief"}))
post("an agent with no name: recall", MCP, call(63, {"action": "recall", "query": "ferns"}))
post("an agent with no name: read", MCP, call(64, {"action": "read", "title": "Fern Procedures"}))

# ---- what used to be pending: health, stats, session and a curate verb are ported now (recall --all is not: it is the last step)
post("health", MCP, call(70, {"action": "health"}))
post("stats", MCP, call(71, {"action": "stats"}))
post("session", MCP, call(72, {"action": "session"}))
post("a curate verb", MCP, call(73, {"verb": "lint", "args": {}}, "cortex_curate"))

# ---- stats, session and health (read only)
post("stats takes nothing", MCP, call(75, {"action": "stats", "bogus": 1}))
post("session of the agent with a name", BY, call(76, {"action": "session"}))
post("session that is not there", BY, call(77, {"action": "session", "session": "nope"}))
post("session of a vault that is not combined", MCP, call(78, {"action": "session", "vault": "Agents Cortex"}))
post("health of the agent with a name", BY, call(80, {"action": "health"}))
post("health takes nothing", MCP, call(81, {"action": "health", "bogus": 1}))
post("health of a vault that is not combined", MCP, call(82, {"action": "health", "vault": "Agents Cortex"}))

# ---- cortex_curate: the engine's maintenance verbs
cur = lambda i, verb, args=None, **kw: call(i, dict({"verb": verb}, **({"args": args} if args is not None else {}), **kw),
                                            "cortex_curate")
post("curate: lint", MCP, cur(90, "lint", {"quiet": True}))
post("curate: lint in full", MCP, cur(91, "lint"))
post("curate: affinity", MCP, cur(93, "affinity"))
post("curate: layers shows them", MCP, cur(94, "layers"))
post("curate: layers cannot go below the three", MCP, cur(95, "layers", {"to": 2}))
post("curate: ideas, dry run", MCP, cur(96, "ideas", {"dry_run": True}))
post("curate: questions status", MCP, cur(97, "questions", {"action": "status"}))
post("curate: questions with an action it lacks", MCP, cur(98, "questions", {"action": "ask"}))
post("curate: activity", MCP, cur(99, "activity", {"event": "rested", "note": "golden"}))
post("curate: activity with an event it lacks", MCP, cur(100, "activity", {"event": "slept"}))
post("curate: activity cannot read stdin", MCP, cur(101, "activity", {"event": "dreamed", "nodes": "-"}))
post("curate: externals", MCP, cur(102, "externals"))
post("curate: a verb that takes nothing", MCP, cur(103, "doctor", {"x": 1}))
post("curate: affinity takes nothing either", MCP, cur(104, "affinity", {"quiet": True}))
post("curate: a list where one value goes", MCP, cur(105, "ideas", {"limit": [1, 2]}))
post("curate: externals takes clean, not a word", MCP, cur(106, "externals", {"fix": True}))

# ---- cortex_curate: the graph's writes, on the temp copy
new3 = {"layer": 3, "type": "fact", "up": "Water before 9 am", "title": "Mulch keeps the soil damp",
        "summary": "Two centimetres of mulch hold the morning's water into the afternoon.",
        "verify_intent": "behavior", "verify_keywords": ["mulch", "soil", "water"]}
post("curate: new", MCP, cur(110, "new", new3))
post("curate: new with a title that exists", MCP, cur(111, "new", new3))
post("curate: new under a concept that does not exist", MCP,
     cur(112, "new", dict(new3, title="Another one", up="No such concept")))
post("curate: new with a layer the vault lacks", MCP, cur(113, "new", dict(new3, layer=9)))
post("curate: new needs a title", MCP, cur(114, "new", {"layer": 3, "summary": "s"}))
post("curate: new with a type it lacks", MCP, cur(115, "new", dict(new3, title="Odd", verify_intent="mood")))
post("curate: link", MCP, cur(116, "link", {"source": "Mulch keeps the soil damp", "target": "Soil pH is 6.4",
                                            "type": "related", "reason": "mulch changes how the soil holds water"}))
post("curate: link with a type it lacks", MCP, cur(117, "link", {"source": "Mulch keeps the soil damp",
                                                                 "target": "Soil pH is 6.4", "type": "friends",
                                                                 "reason": "r"}))
post("curate: link to a node that is not there", MCP, cur(118, "link", {"source": "Mulch keeps the soil damp",
                                                                        "target": "No such node", "type": "related",
                                                                        "reason": "r"}))
post("curate: link needs a reason", MCP, cur(119, "link", {"source": "A", "target": "B", "type": "related"}))
post("curate: unlink", MCP, cur(120, "unlink", {"source": "Mulch keeps the soil damp", "target": "Soil pH is 6.4"}))
post("curate: unlink what is not linked", MCP, cur(121, "unlink", {"source": "Mulch keeps the soil damp",
                                                                   "target": "Soil pH is 6.4"}))
post("curate: edit the summary", MCP, cur(122, "edit", {"title": "Mulch keeps the soil damp",
                                                        "summary": "Two centimetres of mulch keep the soil damp all day."}))
post("curate: edit a section", MCP, cur(123, "edit", {"title": "Mulch keeps the soil damp", "section": "Evidence",
                                                      "append": "Checked by hand on July 20."}))
post("curate: edit with text and append", MCP, cur(124, "edit", {"title": "Mulch keeps the soil damp",
                                                                 "section": "Content", "text": "a", "append": "b"}))
post("curate: edit with nothing to edit", MCP, cur(125, "edit", {"title": "Mulch keeps the soil damp"}))
post("curate: edit a node that is not there", MCP, cur(126, "edit", {"title": "No such node", "summary": "s"}))
post("curate: move", MCP, cur(127, "move", {"title": "Mulch keeps the soil damp", "up": "Soil pH is 6.4"}))
post("curate: move under a node that is not there", MCP, cur(128, "move", {"title": "Mulch keeps the soil damp",
                                                                          "up": "No such node"}))
post("curate: rename", MCP, cur(129, "rename", {"old": "Mulch keeps the soil damp", "new": "Mulch holds the soil damp"}))
post("curate: rename onto a title that exists", MCP, cur(130, "rename", {"old": "Mulch holds the soil damp",
                                                                         "new": "Soil pH is 6.4"}))
post("curate: status", MCP, cur(131, "status", {"title": "Mulch holds the soil damp", "status": "seed"}))
post("curate: status the owner alone sets", MCP, cur(132, "status", {"title": "Mulch holds the soil damp",
                                                                      "status": "consolidated"}))
post("curate: status it lacks", MCP, cur(133, "status", {"title": "Mulch holds the soil damp", "status": "golden"}))
post("curate: promote", MCP, cur(134, "promote", {"title": "Mulch holds the soil damp"}))
post("curate: promote a domain", MCP, cur(135, "promote", {"title": "Garden Plot"}))
post("curate: demote under a node that is not there", MCP, cur(137, "demote", {"title": "Mulch holds the soil damp",
                                                                              "up": "No such node"}))
post("curate: demote", MCP, cur(136, "demote", {"title": "Mulch holds the soil damp", "up": "Soil pH is 6.4"}))
post("curate: create makes a node and its links", MCP, cur(138, "create", {
    "layer": 3, "type": "fact", "up": "Water before 9 am", "title": "Rain barrels fill by May",
    "summary": "The barrels at the shed are full by May in a normal year.", "verify_intent": "behavior",
    "verify_keywords": ["rain", "barrel", "water"],
    "links": [{"target": "Soil pH is 6.4", "type": "related", "reason": "rain is soft water"},
              {"target": "Pests", "type": "related", "reason": "wet corners hold slugs"}]}))
post("curate: create stops at a link that fails", MCP, cur(139, "create", {
    "layer": 3, "type": "fact", "up": "Water before 9 am", "title": "Hose reel hangs by the tap",
    "summary": "The hose reel hangs on the wall by the tap.", "verify_intent": "behavior",
    "verify_keywords": ["hose", "reel", "tap"],
    "links": [{"target": "No such node", "type": "related", "reason": "r"},
              {"target": "Pests", "type": "related", "reason": "r"}]}))
post("curate: create with links that are not a list", MCP, cur(140, "create", {
    "layer": 3, "title": "Never made", "summary": "s", "links": "Pests"}))
post("curate: create needs its node's fields", MCP, cur(141, "create", {"links": []}))
post("curate: a write to another cortex", MCP, cur(142, "lint", {}, vault="Agents Cortex"))
post("batch carries a curate step", MCP, call(143, {"action": "batch", "steps": [
    {"verb": "lint", "args": {"quiet": True}}, {"action": "stats"}, {"verb": "status", "args": {"title": "No such node",
                                                                                                 "status": "seed"}},
    {"action": "health"}]}))
post("health after the writes", MCP, call(144, {"action": "health"}))
post("stats after the writes", MCP, call(145, {"action": "stats"}))
post("recall finds what curate wrote", MCP, call(146, {"action": "recall", "query": "rain barrels May"}))

# ---- recall --all is ported (combined cortexes: rust/tools/gen_golden_comb.py replays it across two vaults); here the
# config's sibling is not beside this vault, which the answer says. It comes last: it counts a query of the session.
post("recall --all", MCP, call(74, {"action": "recall", "query": "ferns", "all": True}))
# ---- the engine's other verbs: Python's answer is kept, the Rust test expects the refusal. They come last because
# some of them change the vault, which the Rust server does not
post("curate: consolidate", MCP, cur(150, "consolidate"), pending="consolidate")
post("curate: external", MCP, cur(151, "external", {"action": "add", "title": "Soil pH is 6.4", "in_vault": "Kitchen Cortex",
                                                    "note": "n"}), pending="external")
post("curate: build", MCP, cur(152, "build", {"quiet": True}), pending="build")
post("curate: prepush", MCP, cur(153, "prepush", {"remote": "origin", "url": "https://example.com/x.git"}),
     pending="prepush")


# ---- the hub's forum: the same service with a forum store attached (rust/tools/forum_server.py), on a fresh vault
# copy. Ids are random, so a step may `save` one ($T1, ...) and later steps and the answers say <T1>; the hub's
# listing order goes by time, so the generator pauses between steps (PAUSE).
MAIN_STEPS, STEPS = STEPS, []
HERMES = f"{MCP}?by=hermes"
SPAM = f"{MCP}?by=spam"
NEWBIE = f"{MCP}?by=newbie"
FORUM_NORMALIZE = NORMALIZE + [[r"\d{4}-\d{2}-\d{2} \d{2}:\d{2}", "<date> <hh:mm>"],
                               [r"thread [0-9a-f]{8}\b", "thread <id>"], [r"\[[0-9a-f]{8}\]", "[<id>]"]]
fo = lambda i, **kw: call(i, dict({"action": "forum"}, **kw))
post("forum: list of none", BY, fo(200, op="list"))
post("forum: the brief of an agent with nothing new has no section", HERMES, call(201, {"action": "brief"}))
post("forum: post", BY, fo(202, op="post", category="question", title="Which synapse type?",
                          text="Is `supports` right for a fix that confirms a fact?"), save={"T1": r"posted thread (\w+)"})
post("forum: reply", HERMES, fo(203, op="reply", id="$T1", text="co-read, see Fern Procedures"))
post("forum: list", BY, fo(204, op="list"))
post("forum: list one category", BY, fo(205, op="list", category="question"))
post("forum: list a category with nothing", BY, fo(206, op="list", category="general"))
post("forum: list a category that is not a string", BY, fo(207, op="list", category=5))
post("forum: read", HERMES, fo(208, op="read", id="$T1"))
post("forum: post with the default category and more lines", BY, fo(
    209, op="post", category="handoff", title="  Review is   half done ", text="Strata judged the first domain.\n\nSecond   line stays out."),
     save={"T2": r"posted thread (\w+)"})
post("forum: the brief of another agent lists a new thread once", NEWBIE, call(210, {"action": "brief"}))
post("forum: ...and not again", NEWBIE, call(211, {"action": "brief"}))
post("forum: a brief with a query lists it too", HERMES, call(212, {"action": "brief", "query": "when should I water the ferns"}))
post("forum: the author's own brief has no section", BY, call(213, {"action": "brief"}))
post("forum: the agent with no name has its own seen list", MCP, call(214, {"action": "brief"}))
post("forum: a post with a secret is refused", BY, fo(215, op="post", title="t", text="password: hunter2!x"))
post("forum: a post with personal data is refused", BY, fo(216, op="post", title="t", text="write to jane@example.com"))
post("forum: whats-new is the owner's", BY, fo(217, op="post", category="whats-new", title="t", text="x"))
post("forum: a bad category", BY, fo(218, op="post", category="nonsense", title="t", text="x"))
post("forum: a post needs a title", BY, fo(219, op="post", text="x"))
post("forum: a post needs a text", BY, fo(220, op="post", title="t"))
post("forum: a title too long", BY, fo(221, op="post", title="t" * 121, text="x"))
post("forum: read a thread that is not there", BY, fo(222, op="read", id="nope"))
post("forum: read needs an id", BY, fo(223, op="read"))
post("forum: reply to a thread that is not there", BY, fo(224, op="reply", id="nope", text="x"))
post("forum: reply with nothing to say", BY, fo(225, op="reply", id="$T1", text=" "))
post("forum: an op it does not have", BY, fo(226, op="fly"))
post("forum: no op", BY, fo(227))
post("forum: an argument it does not take", BY, fo(228, op="list", bogus=1))
post("forum: there is no author argument", BY, fo(229, op="post", title="t", text="x", author="owner"))
post("forum: there is no close", BY, fo(230, op="close", id="$T1"))
post("forum: there is no delete", BY, fo(231, op="delete", id="$T1"))
post("forum: vault= is not for the forum", BY, fo(232, op="list", vault="Agents Cortex"))
post("forum: an agent that signs owner is refused", f"{MCP}?by=owner", fo(233, op="post", title="t", text="x"))
post("forum: a forum step runs inside a batch", BY, call(234, {"action": "batch", "steps": [
    {"action": "forum", "op": "post", "title": "In a batch", "text": "x"}, {"action": "forum", "op": "list"}]}))
post("forum: the instructions mention the forum", MCP, rpc(235, "initialize", {"protocolVersion": "2025-06-18",
                                                                               "capabilities": {}}))
post("forum: tools/list", MCP, rpc(236, "tools/list"))
for i in range(11):
    post(f"forum: the rate limit, post {i + 1} of one agent", SPAM, fo(240 + i, op="post", title=f"spam {i}", text="x"))
post("forum: the brief lists five and counts the rest", f"{MCP}?by=late", call(260, {"action": "brief"}))
post("forum: the list holds them all, most recent first", BY, fo(261, op="list"))
FORUM_STEPS, STEPS = STEPS, MAIN_STEPS
PAUSE = 0.06


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def normalise(text, rules=None):
    for pat, rep in (rules or NORMALIZE):
        text = re.sub(pat, rep, text)
    return text


def send(port, s, token, rules=None, saved=None):
    saved = {} if saved is None else saved
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
    headers = {k: v.replace("$TOKEN", token) for k, v in s["headers"].items()}
    body = s.get("raw")
    if "body" in s:
        body = json.dumps(s["body"])
    path = s["path"]
    for k, v in saved.items():
        body = body.replace("$" + k, v) if body is not None else body
        path = path.replace("$" + k, v)
    c.request(s["method"], path, body=body.encode("utf-8") if body is not None else None, headers=headers)
    r = c.getresponse()
    data = r.read().decode("utf-8")
    keep = {k.lower(): v for k, v in r.getheaders() if k.lower() in ("www-authenticate", "allow")}
    c.close()
    out = {"status": r.status, "headers": keep}
    if data:
        for name, ident in saved.items():
            data = data.replace(ident, f"<{name}>")
        for name, pat in (s.get("save") or {}).items():
            got = json.loads(data)
            m = re.search(pat, got["result"]["content"][0]["text"])
            if not m:
                sys.exit(f"step {s['name']}: nothing to save as {name}")
            saved[name] = m.group(1)
            data = data.replace(m.group(1), f"<{name}>")
        out["body"] = json.loads(normalise(data, rules))
    return out


def start_server(argv, port):
    proc = subprocess.Popen(argv, stderr=subprocess.DEVNULL,
                            env={**os.environ, "PYTHONUTF8": "1", "CORTEX_SYSTEM": "windows"})
    for _ in range(100):
        try:
            socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
            return proc
        except OSError:
            time.sleep(0.1)
    proc.terminate()
    sys.exit("the python server did not start")


def fresh_vault(tmp, name):
    vault = tmp / name / VAULT
    shutil.copytree(ROOT / "examples" / VAULT, vault)
    shutil.copytree(ROOT / "template-vault" / "_brain" / "scripts", vault / "_brain" / "scripts",
                    ignore=shutil.ignore_patterns("tests", "__pycache__", "migrations"))
    (vault / "_brain" / "state").mkdir(parents=True, exist_ok=True)
    (vault / "_brain" / "state" / "mcp.token").write_text(TOKEN + "\n", encoding="utf-8")
    return tmp / name


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    tmp = Path(tempfile.mkdtemp(prefix="mcp-golden-"))
    proc = None
    try:
        vaults = fresh_vault(tmp, "vaults")
        port = free_port()
        proc = start_server([sys.executable, str(SERVER), "--http", f"127.0.0.1:{port}", "--vaults", str(vaults),
                             "--require-token"], port)
        steps = []
        for s in STEPS:
            got = send(port, s, TOKEN)
            steps.append({**s, "expect": got})
        proc.terminate()
        proc.wait(timeout=10)
        proc = None
        fvaults = fresh_vault(tmp, "forum-vaults")
        fport = free_port()
        proc = start_server([sys.executable, str(Path(__file__).with_name("forum_server.py")), f"127.0.0.1:{fport}",
                             str(fvaults), str(tmp / "forum" / "forum.json")], fport)
        forum_steps, saved = [], {}
        for s in FORUM_STEPS:
            time.sleep(PAUSE)
            got = send(fport, s, TOKEN, FORUM_NORMALIZE, saved)
            forum_steps.append({**s, "expect": got})
        sys.path.insert(0, str(ROOT / "scripts"))
        import cortex_mcp
        spec = cortex_mcp.engine_spec(ROOT / "template-vault" / "_brain" / "scripts" / "brain.py")
        SPEC_OUT.write_text(json.dumps(spec, ensure_ascii=False, indent=1, sort_keys=True) + "\n", encoding="utf-8", newline="\n")
        OUT.write_text(json.dumps({
            "note": "generated by rust/tools/gen_golden_mcp.py from scripts/cortex_mcp.py over HTTP; "
                    "steps with pending are not ported to Rust yet",
            "token": TOKEN, "vault": VAULT, "normalize": NORMALIZE, "pending_text": PENDING, "steps": steps,
            "forum_normalize": FORUM_NORMALIZE, "forum_steps": forum_steps,
        }, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
        print(f"{len(steps)} steps + {len(forum_steps)} forum steps -> {OUT}")
    finally:
        if proc is not None:
            proc.terminate()
            proc.wait(timeout=10)
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
