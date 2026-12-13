"""Fixtures doradas del registro de uso: pesos, co-activación y activación ACT-R con el tiempo congelado."""
import datetime as dt, json, os, random, shutil, sys, tempfile
from pathlib import Path
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..")
sys.path.insert(0, os.path.join(ROOT, "template-vault", "_brain", "scripts"))
import brain_core as b

REF = dt.datetime(2026, 12, 1, 12, 0, 0)
random.seed(21)
tmp = Path(tempfile.mkdtemp(prefix="cortex-golden-"))
out = {"ref": REF.isoformat(), "vaults": {}}
try:
    for name in ("synth-a", "fern-cortex"):
        src = Path(ROOT) / "rust" / "fixtures" / "vaults" / name if name.startswith("synth") else Path(ROOT) / "examples" / name
        dst = tmp / name
        shutil.copytree(src, dst)
        v = b.Vault(dst)
        keys = [n.key for n in v.net.values()]
        events, sid = [], 0
        for _ in range(260):
            t = REF - dt.timedelta(seconds=random.randint(0, 90 * 86400))
            ev = random.choice(["activated", "read", "read", "used", "validated", "planted", "recalled"])
            k = random.choice(keys)
            e = {"t": t.isoformat(), "s": f"s{random.randint(1, 12)}", "e": ev, "k": k}
            if ev == "used" and random.random() < .8:
                e["g"] = f"g{random.randint(1, 25)}"
            events.append(e)
        events.sort(key=lambda e: e["t"])
        lines = [json.dumps(e) for e in events] + ["not json", json.dumps({"t": "bad", "e": "read", "k": keys[0]}), json.dumps({"t": REF.isoformat(), "e": "read"})]
        text = "\n".join(lines) + "\n"
        tel = b.Telemetry(v)
        tel.path.parent.mkdir(parents=True, exist_ok=True)
        tel.path.write_text(text, encoding="utf-8")
        real = b.decay
        b.decay = lambda instant, hl, reference=None: real(instant, hl, REF)
        w = tel.weights_from_log()
        co = tel.coactivation_from_log()
        b.decay = real
        act = tel.activation(at=REF.timestamp())
        out["vaults"][name] = {"events": text, "weights": w, "co": [[a, c, x] for (a, c), x in sorted(co.items())],
                               "activation": act, "half_life": float(v.cfg.get("half_life_days", 30))}
finally:
    shutil.rmtree(tmp, ignore_errors=True)
json.dump(out, open(os.path.join(ROOT, "rust", "fixtures", "golden", "usage.json"), "w", encoding="utf-8", newline="\n"), indent=1, sort_keys=True)
print({k: (len(v["weights"]), len(v["co"]), len(v["activation"])) for k, v in out["vaults"].items()})
