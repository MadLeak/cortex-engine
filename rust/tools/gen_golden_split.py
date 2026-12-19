"""Golden fixture for the combined panel's data and the Smart Split (rust/crates/cortex-mcp/src/bridge_views.rs,
rust/crates/cortex-hub-http/tests/split.rs): `GET /v/<cortex>/combined.json` and `combined-activity.json[?since=]`, and
`POST /api/bridges/split-preview` and `split`, from scripts/hub_bridges.py. Starts the PYTHON hub (scripts/cortex_hub.py --mcp,
plain HTTP, domain cortex.localhost) on real vaults made by scripts/new_vault.py (two from the examples, with a seeded
telemetry file and seeded live feeds), sends the requests below and records status, content type and body with ids, hashes,
today's date and temporary paths normalised. After the last request it also records what the split wrote: the transfer
notes, the archive proposals, the members' configs and the commits' authors and subjects. The Rust test makes the same
folders, starts the Rust binary and compares everything.

The telemetry is written with ages (seconds before now) and the cortexes' half life is made very long, so a pair's weight
does not move between this run and the test's.

Usage: python rust/tools/gen_golden_split.py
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
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
os.environ["CORTEX_STARTER_PACKS"] = "0"   # these recordings are of empty vaults
OUT = ROOT / "rust" / "fixtures" / "golden" / "split.json"
DOMAIN = "cortex.localhost"
ENV = {"CORTEX_GIT_NAME": "Ada Owner", "CORTEX_GIT_EMAIL": "ada@owner.test", "CORTEX_OWNER": "Ada",
       "PYTHONUTF8": "1", "PYTHONIOENCODING": "utf-8", "CORTEX_UPDATE_CHECK": "0"}
VAULTS = [{"name": "Fern Cortex", "from": "examples/fern-cortex"}, {"name": "Kitchen Cortex", "from": "examples/kitchen-cortex"},
          {"name": "Mint Cortex"}]
HALF_LIFE = 100000
F, K = "Fern Cortex", "Kitchen Cortex"
# [age in seconds, a, b, weight, kind, by]
TELEMETRY = [
    [3600, f"{F}::Surplus harvest goes to the kitchen", f"{K}::Green tomato chutney recipe", 2.0, "used", "ana"],
    [86400, f"{F}::Surplus harvest goes to the kitchen", f"{K}::Green tomato chutney recipe", 1.25, "co", "bo"],
    [7200, f"{F}::Water before 9 am", f"{K}::Preserving", 3.5, "used", "ana"],
    [100, f"{F}::Soil pH is 6.4", f"{K}::The household avoids cilantro", 1.0, "used", "ana"],
    [4000, f"{F}::Pests", f"{K}::The household avoids cilantro", 3.0, "used", "ana"],
    [5000, f"{F}::Bed B gets afternoon shade", f"{K}::Green tomatoes become chutney", 2.0, "used", "bo"],
    [6000, f"{F}::Soil pH is 6.4", f"{K}::Green tomatoes become chutney", 1.5, "co", "bo"],
    [6500, f"{F}::Soil pH is 6.4", "Mint Cortex::Elsewhere", 4.0, "used", "bo"],     # a cortex outside the group
    [6600, f"{F}::Gone node", f"{K}::Preserving", 5.0, "used", "bo"],               # a node that is no longer there
]
FEEDS = {
    F: [{"i": 1, "t": "2020-05-01T10:00:00", "e": "peer-read", "by": "agent-a", "from": K, "title": "Preserving"},
        {"i": 2, "t": "2020-05-01T10:05:00", "e": "learn", "by": "ana", "title": "Soil pH is 6.4"},
        {"i": 3, "t": "2020-05-01T10:06:00", "e": "peer-write", "by": "agent-a", "from": K, "title": "Green tomato chutney recipe"}],
    K: [{"i": 1, "t": "2020-05-01T10:02:00", "e": "peer-credit", "by": "agent-b", "from": F, "title": "Soil pH is 6.4"},
        {"i": 2, "t": "2020-05-01T10:05:00", "e": "read", "by": "bo", "title": "Preserving"},
        {"i": 3, "t": "2020-05-01T10:06:00", "e": "peer-read", "by": "agent-b", "from": F, "title": "Pests"}],
}
MIGRATE = f"{F}::Surplus harvest goes to the kitchen->{K}"
COPY = f"{K}::Green tomatoes become chutney->{F}"
KEEP = f"{F}::Soil pH is 6.4->{K}"
COPY2 = f"{F}::Water before 9 am->{K}"
MIGRATE2 = f"{K}::The household avoids cilantro->{F}"
FERN = "/v/Fern%20Cortex"
KITCHEN = "/v/Kitchen%20Cortex"
BR = "/api/bridges"

# [name, method, path, body (a dict, or a string sent as is), extra: {"csrf": False, "host": "...", "capture": "G"}]
REQUESTS = [
    ["combined: no combination yet", "GET", f"{FERN}/combined.json", None, {}],
    ["combined-activity: no combination yet", "GET", f"{FERN}/combined-activity.json", None, {}],
    ["create", "POST", f"{BR}/create", {"vaults": [F, K], "mode": "read", "name": "Garden and kitchen"}, {"capture": "G"}],
    ["combined: group off", "GET", f"{FERN}/combined.json", None, {}],
    ["split-preview: group off", "POST", f"{BR}/split-preview", {"id": "$G"}, {}],
    ["enable", "POST", f"{BR}/enabled", {"id": "$G", "enabled": True}, {}],
    ["combined: fern", "GET", f"{FERN}/combined.json", None, {}],
    ["combined: kitchen", "GET", f"{KITCHEN}/combined.json", None, {}],
    ["combined: mint is in no group", "GET", "/v/Mint%20Cortex/combined.json", None, {}],
    ["combined: a cortex that is not there", "GET", "/v/Ghost/combined.json", None, {}],
    ["combined: on the agent's own host", "GET", "/combined.json", None, {"host": "fern.cortex.localhost"}],
    ["combined-activity: on the agent's own host", "GET", "/combined-activity.json", None, {"host": "fern.cortex.localhost"}],
    ["combined-activity: fern", "GET", f"{FERN}/combined-activity.json", None, {}],
    ["combined-activity: kitchen", "GET", f"{KITCHEN}/combined-activity.json", None, {}],
    ["combined-activity: since", "GET", f"{FERN}/combined-activity.json?since=2020-05-01T10:03:00", None, {}],
    ["combined-activity: since blank", "GET", f"{FERN}/combined-activity.json?since=", None, {}],
    ["combined-activity: since too long", "GET", f"{FERN}/combined-activity.json?since=" + "9" * 40, None, {}],
    ["combined-activity: since far ahead", "GET", f"{FERN}/combined-activity.json?since=2999", None, {}],
    ["combined-activity: mint", "GET", "/v/Mint%20Cortex/combined-activity.json", None, {}],
    ["split-preview", "POST", f"{BR}/split-preview", {"id": "$G"}, {}],
    ["split-preview: an unknown combination", "POST", f"{BR}/split-preview", {"id": "br-nope"}, {}],
    ["split-preview: no id", "POST", f"{BR}/split-preview", {}, {}],
    ["split-preview: no csrf", "POST", f"{BR}/split-preview", {"id": "$G"}, {"csrf": False}],
    ["split: no items", "POST", f"{BR}/split", {"id": "$G"}, {}],
    ["split: items that are not text", "POST", f"{BR}/split", {"id": "$G", "items": [1]}, {}],
    ["split: items that are not a list", "POST", f"{BR}/split", {"id": "$G", "items": "x"}, {}],
    ["split: an item the preview does not know", "POST", f"{BR}/split", {"id": "$G", "items": [MIGRATE, "x", "y", "z", "w"]}, {}],
    ["split: an unknown combination", "POST", f"{BR}/split", {"id": "br-nope", "items": []}, {}],
    ["split: no csrf", "POST", f"{BR}/split", {"id": "$G", "items": []}, {"csrf": False}],
    ["still enabled after the refusals", "GET", BR, None, {}],
    ["split: a migration, a copy, a keep and a repeat", "POST", f"{BR}/split",
     {"id": "$G", "items": [MIGRATE, COPY, KEEP, MIGRATE, COPY2, MIGRATE2]}, {}],
    ["bridges after the split", "GET", BR, None, {}],
    ["combined: after the split", "GET", f"{FERN}/combined.json", None, {}],
    ["split-preview: after the split", "POST", f"{BR}/split-preview", {"id": "$G"}, {}],
    ["split: again", "POST", f"{BR}/split", {"id": "$G", "items": [MIGRATE, COPY]}, {}],
    ["split: nothing", "POST", f"{BR}/split", {"id": "$G", "items": []}, {}],
]


def make_vaults(root: Path):
    for v in VAULTS:
        cmd = [sys.executable, str(ROOT / "scripts" / "new_vault.py"), str(root / v["name"]), "--name", v["name"], "--agent", "tester",
               "--owner", "Ada", "--learner", "tester", "--git-name", "Base", "--git-email", "base@x.test"]
        if v.get("from"):
            cmd += ["--from", str(ROOT / v["from"])]
        r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8")
        assert r.returncode == 0, r.stdout + r.stderr
        cfg = root / v["name"] / "_brain" / "config.json"
        text = cfg.read_text(encoding="utf-8")
        assert '"half_life_days": 30,' in text
        cfg.write_text(text.replace('"half_life_days": 30,', f'"half_life_days": {HALF_LIFE},'), encoding="utf-8", newline="\n")


def seed(base: Path, root: Path):
    data = base / "data"
    data.mkdir(parents=True, exist_ok=True)
    now = time.time()
    with open(data / "bridge_telemetry.jsonl", "w", encoding="utf-8", newline="\n") as f:
        for age, a, b, w, k, by in TELEMETRY:
            f.write(json.dumps({"t": round(now - age, 3), "a": min(a, b), "b": max(a, b), "w": w, "k": k, "by": by}, separators=(",", ":")) + "\n")
    for name, events in FEEDS.items():
        p = root / name / "_brain" / "state" / "activity.js"
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text("window.BRAIN_ACTIVITY = " + json.dumps({"events": events}) + ";\n", encoding="utf-8", newline="\n")


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def normaliser(today: str):
    def norm(text: str) -> str:
        text = re.sub(r"(?:[A-Za-z]:)?[^\s\"']*?vaults[\\/]+", "<root>/", text)
        text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:[+-]\d\d:\d\d)?", lambda m: m.group(0) if m.group(0).startswith("2020-") else "<T>", text)
        text = text.replace(today, "<D>")
        text = re.sub(r"\bbr-[0-9a-f]{6}\b", "<G>", text)
        text = re.sub(r"\b[0-9a-f]{7,40}\b", "<H>", text)
        text = re.sub(r"localhost:\d{2,5}", "localhost:<P>", text)
        return text
    return norm


def after(root: Path, norm) -> dict:
    """What the split left in the cortexes."""
    out = {}
    for name in (F, K):
        v = root / name
        for p in sorted((v / "_inbox").glob("*")) if (v / "_inbox").is_dir() else []:
            out[norm(f"{name}/_inbox/{p.name}")] = norm(p.read_text(encoding="utf-8").replace("\r\n", "\n"))
        for rel in ("_brain/proposals.md", "_brain/config.json"):
            if (v / rel).is_file():
                out[f"{name}/{rel}"] = norm((v / rel).read_text(encoding="utf-8").replace("\r\n", "\n"))
        log = subprocess.run(["git", "log", "-n", "4", "--format=%an <%ae> | %s"], cwd=v, capture_output=True, text=True, encoding="utf-8").stdout
        out[f"{name}/git log"] = norm(log.replace("\r\n", "\n"))
    return out


def main():
    base = Path(tempfile.mkdtemp(prefix="split-golden-"))
    today = datetime.now().strftime("%Y-%m-%d")
    norm = normaliser(today)
    try:
        root = base / "vaults"
        root.mkdir()
        make_vaults(root)
        seed(base, root)
        port = free_port()
        env = dict(os.environ, **ENV)
        proc = subprocess.Popen([sys.executable, str(ROOT / "scripts" / "cortex_hub.py"), "--root", str(root), "--data", str(base / "data"),
                                 "--local-http", "--domain", DOMAIN, "--port", str(port), "--mcp"],
                                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        steps, ids = [], {}
        try:
            for _ in range(200):
                try:
                    socket.create_connection(("127.0.0.1", port), 0.2).close()
                    break
                except OSError:
                    time.sleep(0.1)
            host = f"127.0.0.1:{port}"
            c = http.client.HTTPConnection("127.0.0.1", port, timeout=120)
            c.request("GET", "/", headers={"Host": host})
            csrf = re.search(r'name="cortex-csrf" content="([^"]+)"', c.getresponse().read().decode("utf-8")).group(1)
            c.close()
            for name, method, path, body, extra in REQUESTS:
                headers = {"Host": f"{extra['host']}:{port}" if extra.get("host") else host}
                if method == "POST":
                    if extra.get("csrf", True):
                        headers["X-Cortex-Csrf"] = csrf
                    headers["Origin"] = f"http://{host}"
                raw = None
                if body is not None:
                    text = body if isinstance(body, str) else json.dumps(body)
                    for k, v in ids.items():
                        text = text.replace(f"${k}", v)
                    raw = text.encode("utf-8")
                    headers["Content-Type"] = "application/json"
                for k, v in ids.items():
                    path = path.replace(f"${k}", v)
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=300)
                c.request(method, path, headers=headers, body=raw)
                r = c.getresponse()
                answer = r.read().decode("utf-8", errors="replace")
                c.close()
                if extra.get("capture"):
                    ids[extra["capture"]] = json.loads(answer)["id"]
                steps.append({"name": name, "method": method, "path": path, "body": body, "extra": extra, "status": r.status,
                              "type": r.getheader("Content-Type"), "text": norm(answer)})
        finally:
            proc.terminate()
            proc.wait()
        OUT.write_text(json.dumps({"domain": DOMAIN, "env": ENV, "vaults": VAULTS, "half_life": HALF_LIFE, "telemetry": TELEMETRY,
                                   "feeds": FEEDS, "steps": steps, "after": after(root, norm)},
                                  ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
        print(len(steps), "steps ->", OUT)
    finally:
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
