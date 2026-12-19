"""Golden fixture for the owner's combinations of cortexes (rust/crates/cortex-mcp, bridges.rs, tests/bridges_store.rs):
scripts/hub_bridges.py's `Store` (create, enabled, mode, delete, list, peers, and `sync`, which makes each member's
`_brain/config.json` siblings follow the enabled groups) run by PYTHON over a sequence of calls on temporary vaults. Each
call records what it returned or the error it raised; after each call the groups file and every config.json are recorded.
Group ids are random and instants are the run's: both are normalised (`$G1`, `<T>`). The Rust test replays the calls.

Usage: python rust/tools/gen_golden_bridges.py
"""
import json
import re
import shutil
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import hub_bridges  # noqa: E402

OUT = ROOT / "rust" / "fixtures" / "golden" / "bridges.json"
VAULTS = {"Fern Cortex": {"vault": "Fern", "siblings": {"own": "../Other Cortex"}, "n": 1.0}, "Kale Cortex": {}, "Mint Cortex": {"x": ["ñ", 2]}, "Odd": "not an object"}
# each call: [method, args...]; "$G1" is the id of the first group created, "$G2" the second, and so on
CALLS = [
    ["list"],
    ["create", "nope", "read", None], ["create", ["Fern Cortex"], "read", None], ["create", ["Fern Cortex", "  "], "read", None],
    ["create", ["Fern Cortex", "Fern Cortex"], "read", None], ["create", ["Fern Cortex", "Ghost"], "read", None],
    ["create", ["Fern Cortex", "Kale Cortex"], "write", None], ["create", ["Fern Cortex", 5], "read", None],
    ["create", ["Fern Cortex", "Kale Cortex"], "read", "  Garden and kale  "],
    ["create", ["Kale Cortex", "Fern Cortex"], "read", None],
    ["create", ["Fern Cortex", "Mint Cortex"], "maintain", "x" * 80],
    ["create", [f"V{i}" for i in range(13)], "read", None],
    ["list"], ["peers", "Fern Cortex"],
    ["set_enabled", "$G1", True], ["peers", "Fern Cortex"], ["peers", "Kale Cortex"], ["sync"],
    ["set_enabled", "$G2", True], ["peers", "Fern Cortex"], ["sync"],
    ["set_enabled", "$G2", "yes"], ["set_mode", "$G1", "maintain"], ["set_mode", "$G1", "root"], ["peers", "Fern Cortex"], ["sync"],
    ["set_enabled", "$G1", False], ["sync"], ["set_enabled", "$G2", False], ["sync"],
    ["set_enabled", "$NOPE", True], ["delete", "$NOPE"], ["delete", "$G1"], ["list"], ["sync"],
]


def norm(text: str, ids: dict) -> str:
    def sub(m):
        return ids.setdefault(m.group(0), f"$G{len(ids) + 1}")
    text = re.sub(r"br-[0-9a-f]{6}", sub, text)
    return re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d", "<T>", text)


def main():
    base = Path(tempfile.mkdtemp(prefix="bridges-golden-"))
    try:
        for n, cfg in VAULTS.items():
            (base / "vaults" / n / "_brain").mkdir(parents=True)
            (base / "vaults" / n / "_brain" / "config.json").write_text(json.dumps(cfg, ensure_ascii=False), encoding="utf-8")
        root, path = base / "vaults", base / "data" / "bridges.json"
        store = hub_bridges.Store(path)
        ids, made, steps = {}, [], []
        known = set(VAULTS)
        for call in CALLS:
            m, args = call[0], [made[int(a[2:]) - 1] if isinstance(a, str) and re.fullmatch(r"\$G\d+", a) else a for a in call[1:]]
            args = [("br-ffffff" if a == "$NOPE" else a) for a in args]
            try:
                if m == "create":
                    out = store.create(args[0], args[1], args[2], known)
                    made.append(out["id"])
                elif m == "sync":
                    out = store.sync(root)
                else:
                    out = getattr(store, m)(*args)
                    if m == "delete":
                        out = None
                res = {"ok": out}
            except (ValueError, KeyError) as e:
                res = {"error": type(e).__name__, "message": str(e)}
            files = {"bridges": path.read_text(encoding="utf-8") if path.exists() else None,
                     "configs": {n: (root / n / "_brain" / "config.json").read_text(encoding="utf-8") for n in VAULTS}}
            steps.append({"call": call, "res": json.loads(norm(json.dumps(res, ensure_ascii=False), ids)),
                          "files": json.loads(norm(json.dumps(files, ensure_ascii=False), ids))})
        OUT.write_text(json.dumps({"vaults": VAULTS, "steps": steps}, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
        print(len(steps), "calls ->", OUT)
    finally:
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
