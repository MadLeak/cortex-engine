#!/usr/bin/env python3
"""APPRAISAL's deterministic router: one Routing Decision per Blueprint unit.

Usage: route.py <blueprint.json> <estimates.json> [--inventory F] [--policy F] [--prefs F]
  estimates.json: {"<unit id>": {"category": "...", "size": "small|medium|large"}, ...}
  prefs.json (optional, RESONANCE): {"when.prefer_direct": -1..1}; it only breaks ties.
  inventory: --inventory F, else ~/.raphael/runtime-inventory.json (scripts/inventory.py --write), else the shipped defaults.
Prints a JSON array of decisions (raphael.routing.v1).
"""
import importlib.util
import json
import os
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
SKILL = HERE.parent
_spec = importlib.util.spec_from_file_location("vb", HERE / "validate_blueprint.py")
vb = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vb)
SIZES = ("small", "medium", "large")
LOCAL_INVENTORY = Path.home() / ".raphael/runtime-inventory.json"


def tier(name, rank):
    """The ladder alias inside a configured model name ("claude-opus-5-5", "opus[1m]" -> "opus"); None when unknown."""
    return next((a for a in rank if a in str(name or "").lower()), None)


def decide(unit, est, blueprint, policy, inventory, prefs=None, in_flight_writes=()):
    prefs = prefs or {}
    cat_name, size = est["category"], est["size"]
    cat = policy["categories"][cat_name]
    rank = policy["model_cost_rank"]
    force = inventory.get("model_force_env") or os.environ.get("CLAUDE_CODE_SUBAGENT_MODEL_FORCE") == "1"
    blocked = [a["id"] for a in blueprint.get("ambiguities", []) if a["material"] and a["resolution"] == "ask"]

    def out(mechanism, model, effort, rule, why):
        return {"protocol": "raphael.routing.v1", "unit_id": unit["id"], "category": cat_name, "size": size,
                "mechanism": mechanism, "model": model, "effort": effort, "rule": rule, "rationale": why,
                "verify": cat["verify"], "blocked_by": blocked, "policy_version": policy["policy_version"],
                "confidence": None}

    # 1. high risk stays in the parent
    if unit["risk"] == "high" or cat_name == "high_risk":
        return out("direct", "parent", "inherit", "R1-high-risk",
                   "high risk stays in the parent at full capability")
    # 2. shared writes with work in flight run after it
    if vb.overlap(unit["writes"], in_flight_writes):
        return out("serialize", "parent", "inherit", "R2-shared-writes",
                   "writes overlap a sibling in flight; run after it")
    # 3. needs the conversation: fork only when isolating the work pays for re-reading the parent context
    if unit["needs_history"]:
        if not inventory["fork"]["available"]:
            return out("direct", "parent", "inherit", "R3-no-fork",
                       "needs history and no fork is available; never a fresh agent")
        if size == "large":
            return out("fork", "parent", "inherit", "R3-fork",
                       "needs history and would flood the parent; fork re-reads the parent context once")
        return out("direct", "parent", "inherit", "R3-direct",
                   "needs history; a fork's floor is the whole parent context, larger than this unit")
    # non-delegable categories stay home
    if not cat["delegable"]:
        return out("direct", "parent", "inherit", "R0-not-delegable", f"category {cat_name} is not delegable")
    model = cat["model"]
    parent_rank = rank.get(tier(inventory.get("parent_model_setting"), rank))
    # an unknown cost on either side is never counted as a saving
    cheaper = rank.get(model) is not None and parent_rank is not None and rank[model] < parent_rank
    # 4. large self-contained work goes fresh
    if size == "large":
        if force:
            return out("fresh", "parent", "inherit", "R4-fresh-forced",
                       "large self-contained unit; per-call model forced off, delegated only to keep the parent context small")
        return out("fresh", model, cat["effort"] or "inherit", "R4-fresh",
                   f"large self-contained unit on {model}; keeps the parent context small")
    # 5. medium: fresh only with a real model saving and no lean toward direct
    if size == "medium":
        lean_direct = prefs.get("when.prefer_direct", 0) > 0
        if cheaper and not force and not lean_direct:
            return out("fresh", model, cat["effort"] or "inherit", "R5-fresh-cheaper",
                       f"medium unit; {model} is cheaper than the parent")
        return out("direct", "parent", "inherit", "R5-direct",
                   "medium unit without a model saving that repays the fresh-agent floor")
    # 6. small stays home
    return out("direct", "parent", "inherit", "R6-small",
               f"small unit cannot repay the ~{policy['fresh_agent_floor_tokens']} token fresh-agent floor")


def check_estimates(blueprint, estimates, policy):
    """Everything wrong with the estimates, at once."""
    ids = [u["id"] for u in blueprint["units"]]
    errs = [f"{uid}: no such unit" for uid in estimates if uid not in ids]
    for uid in ids:
        est = estimates.get(uid)
        if not isinstance(est, dict):
            errs.append(f"{uid}: no estimate")
            continue
        if est.get("category") not in policy["categories"]:
            errs.append(f"{uid}: category {est.get('category')!r}, must be one of {', '.join(policy['categories'])}")
        if est.get("size") not in SIZES:
            errs.append(f"{uid}: size {est.get('size')!r}, must be one of {', '.join(SIZES)}")
    if errs:
        raise ValueError("; ".join(errs))


def route(blueprint, estimates, policy, inventory, prefs=None):
    check_estimates(blueprint, estimates, policy)
    decisions, writing = [], []
    by_id = {u["id"]: u for u in blueprint["units"]}
    parallel = {uid for g in blueprint["parallel_groups"] for uid in g}
    for unit in blueprint["units"]:
        d = decide(unit, estimates[unit["id"]], blueprint, policy, inventory, prefs,
                   in_flight_writes=writing if unit["id"] in parallel else ())
        decisions.append(d)
        if unit["id"] in parallel and d["mechanism"] in ("fork", "fresh"):
            writing += by_id[unit["id"]]["writes"]
    return decisions


def main(argv):
    args, opts = vb.split_args(argv, ("--policy", "--inventory", "--prefs"))
    if len(args) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    policy = vb.read(opts.get("--policy") or SKILL / "policies/routing-policy.json")
    inventory = vb.read(opts.get("--inventory") or (LOCAL_INVENTORY if LOCAL_INVENTORY.is_file() else SKILL / "policies/runtime-inventory.json"))
    prefs = vb.read(opts["--prefs"]) if "--prefs" in opts else {}
    print(json.dumps(route(vb.read(args[0]), vb.read(args[1]), policy, inventory, prefs), indent=1, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(vb.cli(main, __doc__))
