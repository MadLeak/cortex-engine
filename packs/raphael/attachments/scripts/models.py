#!/usr/bin/env python3
"""Which model each tier of the routing policy means in the agent running this copy of the skill.

The policy names tiers (light, standard, strong, top), never models. A model map says, for one agent, the model of each
tier, the efforts that can be asked of it and its cost order. A copy uses the map its owner approved, kept in ~/.raphael
under this copy's own name; a copy under a .claude folder starts with the shipped map of Claude Code; any other copy has
none, and then nothing is ever sent to another model.

Usage:
  models.py show [--models F]                     the map in use and what each category gets
  models.py check <map.json>                      everything wrong with a map, or "ok"
  models.py changed <model>[,<model>...]          whether the models the agent offers are not the ones the map was rated on
  models.py save <map.json> --approved-by NAME    puts a map in use; the one before is kept beside it
"""
import datetime
import importlib.util
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("vb", HERE / "validate_blueprint.py")
vb = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vb)

SKILL = HERE.parent
TIERS = ("light", "standard", "strong", "top")
ROUTED = TIERS[:3]   # the router never picks the top tier: the owner asks for it
EFFORTS = ("low", "medium", "high", "xhigh", "max")
SHIPPED = SKILL / "policies/models-claude-code.json"
LOCAL = vb.inventory_file().with_name(vb.inventory_file().name.replace("runtime-inventory", "models"))


def policy():
    return vb.read(SKILL / "policies/routing-policy.json")


def errors(m):
    """Everything wrong with a map, at once."""
    errs = [msg for _, msg in vb.schema_errors(m, vb.read(SKILL / "schemas/model-map.schema.json"))]
    if errs:
        return errs
    known = policy()["categories"]
    for name, own in m.get("categories", {}).items():
        if name not in known:
            errs.append(f"categories: no category {name}")
        elif not known[name]["delegable"]:
            errs.append(f"categories: {name} stays in the parent")
        else:
            errs += [msg for _, msg in vb.schema_errors(own, {
                "type": "object", "additionalProperties": False,
                "properties": {"tier": {"enum": list(ROUTED)}, "effort": {"enum": list(EFFORTS)}}}, f"categories.{name}")]
    costs = [m["tiers"][t]["cost"] for t in ROUTED if m["tiers"][t]["cost"] is not None]
    if costs != sorted(costs):
        errs.append("tiers: a higher tier costs less than a lower one; swap them")
    if m.get("available"):
        errs += [f"tiers.{t}: {x['model']} is not one of the available models" for t, x in m["tiers"].items() if x["model"] not in m["available"]]
    return errs


def load(path=None):
    """The map in use, or None when this agent has none."""
    if path is None:
        path = LOCAL if LOCAL.is_file() else SHIPPED if ".claude" in HERE.parts else None
    if path is None:
        return None
    m = vb.read(path)
    errs = errors(m)
    if errs:
        raise ValueError(f"model map {path}: {'; '.join(errs)}")
    return m


def tier_of(m, name):
    """The tier a configured model name belongs to ("claude-opus-5-5", "opus[1m]" -> strong); None when unknown."""
    name = str(name or "").lower()
    hits = [(len(a), -i, t) for i, t in enumerate(TIERS) if t in m["tiers"]
            for a in m["tiers"][t].get("names", [m["tiers"][t]["model"]]) if a.lower() in name]
    return max(hits)[2] if hits else None


def cost_of(m, tier):
    return m["tiers"][tier]["cost"] if tier else None


def wanted(m, category, cat):
    """The tier and effort of a category: the policy's, unless this agent's map says otherwise."""
    own = m.get("categories", {}).get(category, {})
    return own.get("tier", cat["tier"]), own.get("effort", cat["effort"])


def resolve(m, tier, effort):
    """(model, effort) to ask for: the nearest effort at or under the wanted one, "inherit" when none can be asked."""
    t = m["tiers"][tier]
    can = [e for e in EFFORTS if e in t["efforts"]]
    if not can or effort is None:
        return t["model"], "inherit"
    under = [e for e in can if EFFORTS.index(e) <= EFFORTS.index(effort)]
    return t["model"], under[-1] if under else can[0]


def next_effort(m, model, effort):
    """The next effort this model accepts, or None."""
    tier = tier_of(m, model)
    if tier is None or effort not in EFFORTS:
        return None
    return next((e for e in EFFORTS[EFFORTS.index(effort) + 1:] if e in m["tiers"][tier]["efforts"]), None)


def next_model(m, model):
    """The model of the next tier that is really another one; "parent" after the last; None when the model is unknown."""
    tier = tier_of(m, model)
    if tier not in ROUTED:
        return None
    here = m["tiers"][tier]["model"]
    return next((m["tiers"][t]["model"] for t in ROUTED[ROUTED.index(tier) + 1:] if m["tiers"][t]["model"] != here), "parent")


def table(m):
    out = {}
    for name, cat in policy()["categories"].items():
        out[name] = "parent" if not cat["delegable"] else " ".join(resolve(m, *wanted(m, name, cat)))
    return out


def save(path, approver, target=None):
    if not approver or approver is True:
        raise ValueError("a map needs --approved-by: the owner decides, never the agent")
    target = Path(target or LOCAL)
    m = vb.read(path)
    errs = errors(m)
    if errs:
        raise ValueError("; ".join(errs))
    m = {**m, "status": "approved", "approved_by": approver, "installed": datetime.date.today().isoformat()}
    target.parent.mkdir(parents=True, exist_ok=True)
    if target.is_file():
        target.replace(target.with_suffix(".previous.json"))
    target.write_text(json.dumps(m, indent=2, ensure_ascii=False) + "\n", "utf-8")
    return target


def main(argv):
    args, opts = vb.split_args(argv, ("--models", "--approved-by"))
    if args == ["show"]:
        m = load(opts.get("--models"))
        print(json.dumps({"harness": m["harness"], "status": m["status"], "rated": m["rated"], "categories": table(m)} if m else
                         {"harness": None, "note": "no model map: every unit runs on the parent's model"}, indent=1, ensure_ascii=False))
        return 0
    if len(args) == 2 and args[0] == "check":
        errs = errors(vb.read(args[1]))
        print("\n".join(errs) or "ok")
        return 1 if errs else 0
    if len(args) == 2 and args[0] == "changed":
        m, now = load(opts.get("--models")), {x.strip() for x in args[1].split(",") if x.strip()}
        had = set(m.get("available", [])) if m else set()
        print(json.dumps({"changed": now != had, "new": sorted(now - had), "gone": sorted(had - now)}, ensure_ascii=False))
        return 0
    if len(args) == 2 and args[0] == "save":
        print(save(args[1], opts.get("--approved-by")))
        return 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(vb.cli(main, __doc__))
