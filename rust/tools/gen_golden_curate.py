"""Golden fixture for the graph-writing commands (`new`, `link`, `unlink`, `move`, `promote`, `demote`, `rename`,
`status`, `edit`). Runs a scripted scenario with brain_core on temp COPIES of examples/fern-cortex and
examples/kitchen-cortex (never inside examples/) and stores, for each case, the steps that set it up, the operation
(inputs), the result (message or error and exit code) and the bytes of every file the case changed, deleted or added,
plus the folders that appeared or vanished. The Rust test (cortex-index/tests/curate_golden.rs) replays each case on a
fresh copy and compares exactly.

Both example vaults are copied side by side into one case folder, so the `siblings` of their config.json resolve and
`rename` can rewrite the obsidian:// links the other vault holds.

Determinism: the clock shim of gen_golden_write.py (`dt.datetime.now` and `dt.date.today` return a fixed instant, which
a `now` step moves); Rust gets the same instant through CORTEX_FAKE_NOW (tests only). The 8 random hex digits of a new
id are normalised to `YYYYMMDD-HHMMSS-########` on both sides. CRLF becomes LF.

Usage: python rust/tools/gen_golden_curate.py
"""
import contextlib
import io
import json
import os
import shutil
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import gen_golden_write as gw  # noqa: E402  (installs the clock shim on brain_core)

b = gw.b
ROOT = gw.ROOT
DEFAULT_NOW = gw.DEFAULT_NOW
norm_text = gw.norm_text
set_now = gw.set_now

DEFAULTS = {
    "new": dict(layer=None, type=None, up=None, title=None, summary=None, aliases=None, source=None, system=None,
                verify_intent=None, verify_keywords=None, verify=None),
    "link": dict(source=None, target=None, type=None, reason=None),
    "unlink": dict(source=None, target=None),
    "move": dict(title=None, up=None),
    "promote": dict(title=None),
    "demote": dict(title=None, up=None, type=None),
    "rename": dict(old=None, new=None),
    "edit": dict(title=None, section=None, text=None, append=None, summary=None),
    "status": dict(title=None, status=None),
}
FUNCS = {k: getattr(b, "cmd_" + k) for k in DEFAULTS}


def snapshot(case_dir):
    """rel -> text of every file except the volatile state (usage.jsonl is kept), and the set of folders."""
    files, dirs = {}, set()
    base = Path(case_dir)
    for p in sorted(base.rglob("*")):
        rel = p.relative_to(base).as_posix()
        if "/_brain/state" in "/" + rel and rel.rsplit("/", 1)[-1] != "usage.jsonl":
            continue
        if "/_brain" in "/" + rel and p.is_dir():
            continue
        if p.is_dir():
            dirs.add(rel)
            continue
        if "__pycache__" in rel or rel.endswith((".lock", ".tmp")):
            continue
        files[rel] = norm_text(p.read_bytes().decode("utf-8"))
    return files, sorted(dirs)


def run_cmd(vault_root, kind, args):
    ns = SimpleNamespace(**{**DEFAULTS[kind], **args})
    v = b.Vault(vault_root)
    out = io.StringIO()
    try:
        with contextlib.redirect_stdout(out):
            FUNCS[kind](v, ns)
        return {"ok": True, "text": norm_text(out.getvalue().rstrip("\n")), "code": 0}
    except b.BrainError as e:
        return {"ok": False, "text": norm_text(str(e)), "code": e.code}


def run_step(case_dir, vault, step):
    if "now" in step:
        set_now(step["now"])
    elif "write" in step:
        p = Path(case_dir) / step["write"]
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(step["text"], encoding="utf-8", newline="\n")
    elif "mkdir" in step:
        (Path(case_dir) / step["mkdir"]).mkdir(parents=True, exist_ok=True)
    elif "cmd" in step:
        c = step["cmd"]
        run_cmd(Path(case_dir) / c.get("vault", vault), c["kind"], c["args"])
    else:
        raise ValueError(step)


def play(case_dir, case):
    set_now(DEFAULT_NOW)
    for st in case.get("steps", []):
        run_step(case_dir, case["vault"], st)
    op = case["op"]
    return run_cmd(Path(case_dir) / case["vault"], op["kind"], op["args"])


# --------------------------------------------------------------------------------------------- cases
F, K = "fern-cortex", "kitchen-cortex"


def cfg(**kw):
    base = {"vault": "Fern Cortex", "siblings": {"Kitchen Cortex": "../kitchen-cortex"}, "warn_dependency_on": [],
            "half_life_days": 30, "allowed_addresses": {}, "learner": "fern"}
    base.update(kw)
    return {"write": f"{F}/_brain/config.json", "text": json.dumps(base, indent=2) + "\n"}


def W(rel, text):
    return {"write": rel, "text": text}


def note(layer, typ, title, summary, up, body, status="seed", extra="", nid="20261030-120000-aaaaaaaa"):
    idl = f"id: {nid}\n" if nid else ""
    return (f"---\n{idl}layer: {layer}\ntype: {typ}\nsummary: \"{summary}\"\nup: \"[[{up}]]\"\naliases: []\nstatus: {status}\n"
            f"source:\nexternal: []\ncreated: 2026-10-30\nupdated: 2026-10-30\nreviewed:\n{extra}---\n{body}")


CONN = "\n## Connections\n%% Format: - type:: link to target — reason. %%\n"


def cases():
    out = []

    def add(name, kind, vault=F, steps=None, **args):
        out.append({"name": name, "vault": vault, "steps": steps or [], "op": {"kind": kind, "args": args}})

    def cmd(kind, vault=F, **args):
        return {"cmd": {"vault": vault, "kind": kind, "args": args}}

    # ---------------------------------------------------------------- new
    add("new_l1_domain_default_up", "new", layer=1, title="Tools", summary="Everything the garden needs to run.")
    add("new_l1_domain_typed_tools", "new", layer=1, type="tools", title="Equipment", summary="Kit and its upkeep.")
    add("new_l1_subdomain", "new", layer=1, title="Slug barriers", summary="What keeps slugs out.", up="Pests")
    add("new_l1_up_map_any_case", "new", layer=1, title="Seasons", summary="The year in the garden.", up="map")
    add("new_l1_with_system", "new", layer=1, title="Windows only", summary="A domain for one system.",
        system=["Windows", " Ubuntu "])
    add("new_l2_under_domain", "new", layer=2, title="Birds eat seedlings", summary="Sparrows raid the new rows.", up="Pests")
    add("new_l2_typed_tool_aliases_source", "new", layer=2, type="tool", title="Hand trowel", up="Garden Plot",
        summary="  The trowel lives in the shed.  ", aliases=["Trowel", "Spade, small"], source="Sam: 2026-11-01")
    add("new_l2_up_by_alias_and_case", "new", layer=2, title="Aphids on roses", summary="Aphids come in June.",
        up="pests", steps=[cmd("new", layer=1, title="Insects", summary="Six-legged pests.", aliases=["Bugs"]),
                           {"now": "2026-11-20T10:30:00"}])
    add("new_l2_under_alias", "new", layer=2, title="Aphids on roses", summary="Aphids come in June.", up="Bugs",
        steps=[cmd("new", layer=1, title="Insects", summary="Six-legged pests.", aliases=["Bugs"])])
    add("new_l2_verify_contract", "new", layer=2, title="Rain gauge reads 12 mm", summary="Gauge reading on Friday.",
        up="Garden Plot", verify_intent="file", verify_keywords=["rain", "gauge"],
        verify=["path Garden Plot/Soil pH is 6.4.md", 'key a.b in c.json = "x"'])
    add("new_l2_verify_keywords_only_ignored", "new", layer=2, title="Quiet note", summary="Keywords alone are dropped.",
        up="Garden Plot", verify_keywords=["a", "b"])
    add("new_l3_under_concept", "new", layer=3, title="Slugs hide under pots", summary="Pots shelter slugs by day.",
        up="Slugs are the main pest")
    add("new_l3_typed_with_verify", "new", layer=3, type="procedure", title="Check the drip filter",
        summary="Rinse the filter each Monday.", up="Water before 9 am", verify_intent="behavior",
        verify_keywords=["drip", "filter"], verify=["service drip active"], system=["Linux"])
    add("new_l3_in_other_vault", "new", vault=K, layer=3, title="Jars need a hot bath", summary="Seal jars in hot water.",
        up="Green tomatoes become chutney")
    add("new_default_up_for_l1_when_empty_up", "new", layer=1, title="Empty up", summary="An empty up means MAP.", up="")
    add("new_parent_without_section", "new", layer=3, title="Slug eggs look like pearls", summary="Pale pearls under bark.",
        up="Slugs are the main pest", steps=[W(f"{F}/Pests/Slugs are the main pest.md", note(
            2, "concept", "Slugs are the main pest", "Slugs cause most losses.", "Pests", "\n## Idea\nSlugs.\n" + CONN))])
    add("new_parent_without_section_nor_connections", "new", layer=3, title="Slug eggs look like pearls",
        summary="Pale pearls under bark.", up="Slugs are the main pest",
        steps=[W(f"{F}/Pests/Slugs are the main pest.md", note(
            2, "concept", "Slugs are the main pest", "Slugs cause most losses.", "Pests", "\n## Idea\nSlugs.\n"))])
    add("new_with_template_file", "new", layer=2, title="From a template", summary="Uses the vault template.",
        up="Pests", steps=[W(f"{F}/_templates/L2 Concept.md",
                              "---\nlayer: 2\n---\n# {{title}}\n\n## Idea\n{{title}} is here.\n\n## Details\n\n## Connections\n")])
    add("new_with_template_leading_newline", "new", layer=3, title="Templated leaf", summary="Leaf from a template.",
        up="Slugs are the main pest", steps=[W(f"{F}/_templates/L3 Detail.md", "\n# {{title}}\n\n## Content\n\n## Connections\n")])
    add("new_with_template_no_front_matter", "new", layer=1, title="Bare template", summary="No front matter in it.",
        steps=[W(f"{F}/_templates/L1 Domain.md", "# {{title}}\n\n## Branches\n")])
    add("new_layer4_in_five_layer_vault", "new", layer=4, title="Slug size", summary="How big the slugs are.",
        up="Copper tape kept slugs off bed B", steps=[cfg(layers=5)])
    add("new_layer5_in_five_layer_vault", "new", layer=5, title="Slug size at night", summary="Night measurements.",
        up="Slug size", steps=[cfg(layers=5), cmd("new", layer=4, title="Slug size", summary="How big the slugs are.",
                                                    up="Copper tape kept slugs off bed B")])
    add("new_layer4_wrong_parent", "new", layer=4, title="Slug size", summary="How big.", up="Slugs are the main pest",
        steps=[cfg(layers=4)])
    add("new_layers_config_not_int", "new", layer=4, title="Slug size", summary="How big.", up="Copper tape kept slugs off bed B",
        steps=[cfg(layers=4.0)])
    add("new_layers_config_bool", "new", layer=4, title="Slug size", summary="How big.", up="Copper tape kept slugs off bed B",
        steps=[cfg(layers=True)])
    # rejections
    add("new_reject_layer_not_in_vault", "new", layer=4, title="Deep", summary="Too deep.", up="Slugs are the main pest")
    add("new_reject_layer_5_not_in_vault", "new", layer=5, title="Deeper", summary="Too deep.", up="x")
    add("new_reject_bad_type_l1", "new", layer=1, type="concept", title="Wrong type", summary="Type mismatch.")
    add("new_reject_bad_type_l2", "new", layer=2, type="fact", title="Wrong type", summary="Type mismatch.", up="Pests")
    add("new_reject_bad_type_l3", "new", layer=3, type="tool", title="Wrong type", summary="Type mismatch.", up="Slugs are the main pest")
    add("new_reject_title_exists", "new", layer=2, title="soil ph is 6.4", summary="Duplicate.", up="Pests")
    add("new_reject_title_exists_in_inbox", "new", layer=2, title="Seen in inbox", summary="Duplicate.", up="Pests",
        steps=[W(f"{F}/_inbox/Seen in inbox.md", "x\n")])
    add("new_title_in_templates_is_fine", "new", layer=2, title="Only a template name", summary="Not a duplicate.", up="Pests",
        steps=[W(f"{F}/_templates/Only a template name.md", "x\n")])
    add("new_reject_title_reserved", "new", layer=1, title="Panel", summary="Reserved.")
    add("new_reject_title_forbidden", "new", layer=1, title="What? Why: [x]", summary="Forbidden characters.")
    add("new_reject_title_too_long", "new", layer=1, title="t" * 81, summary="Too long.")
    add("new_reject_title_spaces", "new", layer=1, title=" padded", summary="Spaces.")
    add("new_reject_summary_empty", "new", layer=1, title="No summary", summary="   ")
    add("new_reject_summary_long", "new", layer=1, title="Long summary", summary="s" * 141)
    add("new_reject_summary_links", "new", layer=1, title="Linked summary", summary="See [[Pests]] for more.")
    add("new_reject_up_required_l2", "new", layer=2, title="Orphan concept", summary="No parent given.")
    add("new_reject_up_required_l3", "new", layer=3, title="Orphan leaf", summary="No parent given.", up="")
    add("new_reject_up_missing_hint", "new", layer=2, title="Lost concept", summary="Parent typo.", up="Pest")
    add("new_reject_up_missing_nohint", "new", layer=2, title="Lost concept", summary="Parent typo.", up="zzzzzzzz")
    add("new_reject_l2_under_map", "new", layer=2, title="Rootless", summary="Under MAP.", up="MAP")
    add("new_reject_l3_under_map", "new", layer=3, title="Rootless", summary="Under MAP.", up="Map")
    add("new_reject_l1_under_concept", "new", layer=1, title="Backwards", summary="L1 under L2.", up="Slugs are the main pest")
    add("new_reject_l2_under_concept", "new", layer=2, title="Backwards", summary="L2 under L2.", up="Soil pH is 6.4")
    add("new_reject_l3_under_domain", "new", layer=3, title="Backwards", summary="L3 under L1.", up="Pests")
    add("new_reject_l3_under_leaf", "new", layer=3, title="Backwards", summary="L3 under L3.", up="Copper tape kept slugs off bed B")
    add("new_reject_verify_on_domain", "new", layer=1, title="Contracted", summary="Domains carry no contract.",
        verify_intent="file")
    add("new_reject_verify_bad_form", "new", layer=2, title="Contracted", summary="Bad check.", up="Pests",
        verify_intent="file", verify=["check the weather"])
    add("new_reject_verify_no_intent", "new", layer=2, title="Contracted", summary="Check without intent.", up="Pests",
        verify=["path x"])
    add("new_reject_verify_too_many", "new", layer=2, title="Contracted", summary="Too many checks.", up="Pests",
        verify_intent="file", verify=["path a"] * 6)

    # ---------------------------------------------------------------- link
    for t in ("depends_on", "contradicts", "supersedes", "causes", "example_of", "related"):
        add(f"link_{t}", "link", source="Soil pH is 6.4", target="Water before 9 am", type=t, reason="  Both feed the beds.  ")
    add("link_by_alias_and_case", "link", source="soil PH is 6.4", target="Bugs", type="related", reason="Same plot.",
        steps=[cmd("new", layer=1, title="Insects", summary="Six-legged pests.", aliases=["Bugs"])])
    add("link_from_domain", "link", source="Pests", target="Garden Plot", type="related", reason="Pests live in the plot.")
    add("link_across_layers", "link", source="Copper tape kept slugs off bed B", target="Soil pH is 6.4", type="example_of",
        reason="A measured case.")
    add("link_second_synapse_appends", "link", source="Slugs are the main pest", target="Soil pH is 6.4", type="related",
        reason="Slugs like damp soil.")
    add("link_note_without_connections", "link", source="Soil pH is 6.4", target="Pests", type="related", reason="x",
        steps=[W(f"{F}/Garden Plot/Soil pH is 6.4.md", note(2, "concept", "Soil pH is 6.4", "Soil is 6.4.", "Garden Plot",
                                                              "\n## Idea\nSoil.\n"))])
    add("link_connections_not_last", "link", source="Soil pH is 6.4", target="Pests", type="related", reason="x",
        steps=[W(f"{F}/Garden Plot/Soil pH is 6.4.md", note(2, "concept", "Soil pH is 6.4", "Soil is 6.4.", "Garden Plot",
                                                              "\n## Connections\n%% c %%\n\n## Details\n- [[x]] — y\n"))])
    add("link_in_kitchen", "link", vault=K, source="Green tomato chutney recipe", target="The household avoids cilantro",
        type="depends_on", reason="Recipes follow the taste rules.")
    add("link_reject_type", "link", source="Soil pH is 6.4", target="Pests", type="friend", reason="x")
    add("link_reject_no_reason", "link", source="Soil pH is 6.4", target="Pests", type="related", reason="   ")
    add("link_reject_empty_reason", "link", source="Soil pH is 6.4", target="Pests", type="related", reason="")
    add("link_reject_source_missing", "link", source="Soil pH", target="Pests", type="related", reason="x")
    add("link_reject_target_missing", "link", source="Soil pH is 6.4", target="Pestz", type="related", reason="x")
    add("link_reject_target_missing_nohint", "link", source="Soil pH is 6.4", target="qqqqqqqq", type="related", reason="x")
    add("link_reject_self", "link", source="Soil pH is 6.4", target="soil ph is 6.4", type="related", reason="x")
    add("link_reject_self_by_alias", "link", source="Insects", target="Bugs", type="related", reason="x",
        steps=[cmd("new", layer=1, title="Insects", summary="Six-legged pests.", aliases=["Bugs"])])
    add("link_reject_duplicate", "link", source="Slugs are the main pest", target="Water before 9 am", type="related", reason="x")
    add("link_reject_duplicate_after_link", "link", source="Soil pH is 6.4", target="Pests", type="causes", reason="y",
        steps=[cmd("link", source="Soil pH is 6.4", target="Pests", type="related", reason="x")])
    add("link_reason_with_special_chars", "link", source="Soil pH is 6.4", target="Pests", type="related",
        reason="Más: \"quoted\" — dash [x] #tag")

    # ---------------------------------------------------------------- unlink
    add("unlink_happy", "unlink", source="Slugs are the main pest", target="Water before 9 am")
    add("unlink_target_case_and_accents", "unlink", source="slugs are the main pest", target="WATER before 9 AM")
    add("unlink_after_link", "unlink", source="Soil pH is 6.4", target="Pests",
        steps=[cmd("link", source="Soil pH is 6.4", target="Pests", type="related", reason="x")])
    add("unlink_removes_every_bullet_to_target", "unlink", source="Soil pH is 6.4", target="Pests",
        steps=[W(f"{F}/Garden Plot/Soil pH is 6.4.md", note(2, "concept", "Soil pH is 6.4", "Soil is 6.4.", "Garden Plot",
            "\n## Idea\nSoil.\n" + CONN + "- related:: [[Pests]] — one\n* causes:: [[Pests|the pests]] — two\n"
            "- related:: [[Garden Plot]] — keep\n- plain text [[Pests]] mention\n\n## Other\n- related:: [[Pests]] — outside\n"))])
    add("unlink_archived_note", "unlink", source="Old idea", target="Pests",
        steps=[W(f"{F}/_archive/Old idea.md", note(2, "concept", "Old idea", "Old.", "Pests", "\n## Idea\nx\n" + CONN +
                                                    "- related:: [[Pests]] — then\n"))])
    add("unlink_reject_none", "unlink", source="Soil pH is 6.4", target="Pests")
    add("unlink_reject_target_not_linked", "unlink", source="Slugs are the main pest", target="Pests")
    add("unlink_reject_source_missing", "unlink", source="Slugz are the main pest", target="Pests")
    add("unlink_reject_no_connections_section", "unlink", source="Soil pH is 6.4", target="Pests",
        steps=[W(f"{F}/Garden Plot/Soil pH is 6.4.md", note(2, "concept", "Soil pH is 6.4", "Soil is 6.4.", "Garden Plot",
                                                              "\n## Idea\nSoil.\n"))])
    add("unlink_does_not_touch_details_section", "unlink", source="Slugs are the main pest", target="Copper tape kept slugs off bed B")

    # ---------------------------------------------------------------- move
    add("move_l3_to_other_concept", "move", title="Copper tape kept slugs off bed B", up="Water before 9 am")
    add("move_l3_same_parent", "move", title="Copper tape kept slugs off bed B", up="Slugs are the main pest")
    add("move_l3_parent_by_alias", "move", title="Copper tape kept slugs off bed B", up="Drip",
        steps=[cmd("new", layer=2, title="Drip line", summary="The drip line.", up="Garden Plot", aliases=["Drip"])])
    add("move_l3_to_new_empty_concept", "move", title="Copper tape kept slugs off bed B", up="Drip line",
        steps=[cmd("new", layer=2, title="Drip line", summary="The drip line.", up="Garden Plot")])
    add("move_l3_old_parent_missing", "move", title="Orphan leaf", up="Soil pH is 6.4",
        steps=[W(f"{F}/Pests/Orphan leaf.md", note(3, "fact", "Orphan leaf", "No parent.", "Ghost", "\n## Content\nx\n" + CONN))])
    add("move_l2_to_other_domain_with_details", "move", title="Slugs are the main pest", up="Garden Plot")
    add("move_l2_to_other_domain_no_details", "move", title="Ask Sam before buying supplies", up="Pests")
    add("move_l2_to_other_domain_stray_folder", "move", title="Ask Sam before buying supplies", up="Pests",
        steps=[{"mkdir": f"{F}/Fern Procedures/Ask Sam before buying supplies"}])
    add("move_l1_becomes_subdomain", "move", title="Pests", up="Garden Plot")
    add("move_l1_subdomain_back_to_map", "move", title="Pests", up="MAP",
        steps=[cmd("move", title="Pests", up="Garden Plot")])
    add("move_l1_between_subdomains", "move", title="Pests", up="Fern Procedures",
        steps=[cmd("move", title="Pests", up="Garden Plot")])
    add("move_l1_same_place_map", "move", title="Pests", up="MAP")
    add("move_l1_domain_with_children_to_subdomain", "move", title="Garden Plot", up="Fern Procedures")
    add("move_after_subdomain_l2_into_it", "move", title="Soil pH is 6.4", up="Pests",
        steps=[cmd("move", title="Pests", up="Garden Plot")])
    add("move_kitchen_l2", "move", vault=K, title="The household avoids cilantro", up="Preserving")
    add("move_reject_under_itself", "move", title="Pests", up="Pests")
    add("move_reject_under_descendant", "move", title="Garden Plot", up="Pests",
        steps=[cmd("move", title="Pests", up="Garden Plot")])
    add("move_reject_l1_under_concept", "move", title="Pests", up="Soil pH is 6.4")
    add("move_reject_l2_to_map", "move", title="Soil pH is 6.4", up="MAP")
    add("move_reject_l2_under_concept", "move", title="Soil pH is 6.4", up="Water before 9 am")
    add("move_reject_l3_under_domain", "move", title="Copper tape kept slugs off bed B", up="Pests")
    add("move_reject_l3_to_map", "move", title="Copper tape kept slugs off bed B", up="map")
    add("move_reject_missing_title", "move", title="Cooper tape", up="Pests")
    add("move_reject_missing_up", "move", title="Soil pH is 6.4", up="Pestz")
    add("move_reject_folder_exists", "move", title="Pests", up="Garden Plot",
        steps=[{"write": f"{F}/Garden Plot/Pests/readme.txt", "text": "stray\n"}])
    add("move_reject_leaf_target_exists_after_old_saved", "move", title="Copper tape kept slugs off bed B",
        up="Water before 9 am",
        steps=[{"mkdir": f"{F}/Garden Plot/Water before 9 am/Copper tape kept slugs off bed B.md"}])

    # ---------------------------------------------------------------- promote
    add("promote_l3_to_l2", "promote", title="Copper tape kept slugs off bed B")
    add("promote_l3_to_l2_with_stray_files_left", "promote", title="Copper tape kept slugs off bed B",
        steps=[{"write": f"{F}/Pests/Slugs are the main pest/notes.txt", "text": "stay\n"}])
    add("promote_l3_leaf_in_other_concept", "promote", title="The drip timer runs 20 minutes at 7 am")
    add("promote_l2_to_l1_with_details", "promote", title="Slugs are the main pest")
    add("promote_l2_to_l1_no_details", "promote", title="Ask Sam before buying supplies")
    add("promote_l2_to_l1_details_folder_empty_dir", "promote", title="Ask Sam before buying supplies",
        steps=[{"mkdir": f"{F}/Fern Procedures/Ask Sam before buying supplies"}])
    add("promote_l2_with_blank_lines_in_details", "promote", title="Ask Sam before buying supplies",
        steps=[W(f"{F}/Fern Procedures/Ask Sam before buying supplies.md", note(
            2, "concept", "Ask Sam before buying supplies", "Ask.", "Fern Procedures",
            "\n## Idea\nx\n\n## Details  \n\n\n## Other\ny\n" + CONN))])
    add("promote_l2_kitchen", "promote", vault=K, title="Green tomatoes become chutney")
    add("promote_then_demote_roundtrip", "demote", title="Slugs are the main pest", up="Soil pH is 6.4",
        steps=[cmd("promote", title="Copper tape kept slugs off bed B")])
    add("promote_reject_l1", "promote", title="Pests")
    add("promote_reject_missing", "promote", title="Pestz")
    add("promote_reject_leaf_with_children", "promote", title="Copper tape kept slugs off bed B",
        steps=[W(f"{F}/Pests/Slugs are the main pest/Copper tape kept slugs off bed B/Refinement.md", note(
            3, "fact", "Refinement", "Under a leaf.", "Copper tape kept slugs off bed B", "\n## Content\nx\n" + CONN))])
    add("promote_reject_refinement", "promote", title="Refinement",
        steps=[cfg(layers=4), W(f"{F}/Pests/Slugs are the main pest/Copper tape kept slugs off bed B/Refinement.md", note(
            4, "fact", "Refinement", "Under a leaf.", "Copper tape kept slugs off bed B", "\n## Content\nx\n" + CONN))])
    add("promote_reject_leaf_parent_not_under_l1", "promote", title="Orphan leaf",
        steps=[W(f"{F}/Pests/Orphan leaf.md", note(3, "fact", "Orphan leaf", "Under a domain.", "Pests", "\n## Content\nx\n" + CONN))])
    add("promote_reject_leaf_without_parent", "promote", title="Orphan leaf",
        steps=[W(f"{F}/Pests/Orphan leaf.md", note(3, "fact", "Orphan leaf", "No parent.", "Ghost", "\n## Content\nx\n" + CONN))])
    add("promote_reject_concept_not_under_l1", "promote", title="Odd concept",
        steps=[W(f"{F}/Pests/Odd concept.md", note(2, "concept", "Odd concept", "Under a concept.", "Slugs are the main pest",
                                                    "\n## Details\n" + CONN))])
    add("promote_reject_concept_without_parent", "promote", title="Odd concept",
        steps=[W(f"{F}/Pests/Odd concept.md", note(2, "concept", "Odd concept", "No parent.", "Ghost", "\n## Details\n" + CONN))])

    # ---------------------------------------------------------------- demote
    add("demote_l2_to_l3", "demote", title="Ask Sam before buying supplies", up="Soil pH is 6.4")
    add("demote_l2_to_l3_typed", "demote", title="Ask Sam before buying supplies", up="Planting dates count from the last frost",
        type="procedure")
    add("demote_removes_empty_details_folder", "demote", title="Ask Sam before buying supplies", up="Soil pH is 6.4",
        steps=[{"mkdir": f"{F}/Fern Procedures/Ask Sam before buying supplies"}])
    add("demote_keeps_nonempty_details_folder", "demote", title="Ask Sam before buying supplies", up="Soil pH is 6.4",
        steps=[{"write": f"{F}/Fern Procedures/Ask Sam before buying supplies/x.txt", "text": "stay\n"}])
    add("demote_kitchen", "demote", vault=K, title="The household avoids cilantro", up="Green tomatoes become chutney",
        type="decision")
    add("demote_parent_missing", "demote", title="Odd concept", up="Soil pH is 6.4",
        steps=[W(f"{F}/Pests/Odd concept.md", note(2, "concept", "Odd concept", "No parent.", "Ghost", "\n## Details\n" + CONN))])
    add("demote_reject_l1", "demote", title="Pests", up="Soil pH is 6.4")
    add("demote_reject_l3", "demote", title="Copper tape kept slugs off bed B", up="Soil pH is 6.4")
    add("demote_reject_has_details", "demote", title="Slugs are the main pest", up="Soil pH is 6.4")
    add("demote_reject_new_parent_domain", "demote", title="Ask Sam before buying supplies", up="Garden Plot")
    add("demote_reject_new_parent_leaf", "demote", title="Ask Sam before buying supplies", up="Copper tape kept slugs off bed B")
    add("demote_reject_new_parent_self", "demote", title="Ask Sam before buying supplies", up="Ask Sam before buying supplies")
    add("demote_reject_bad_type", "demote", title="Ask Sam before buying supplies", up="Soil pH is 6.4", type="concept")
    add("demote_reject_missing_up", "demote", title="Ask Sam before buying supplies", up="Soil pH")
    add("demote_reject_missing_title", "demote", title="Ask Sam", up="Soil pH is 6.4")

    # ---------------------------------------------------------------- rename
    add("rename_l3", "rename", old="Copper tape kept slugs off bed B", new="Copper tape stopped slugs on bed B")
    add("rename_l3_by_alias", "rename", old="Copper", new="Copper tape stopped slugs on bed B",
        steps=[W(f"{F}/Pests/Slugs are the main pest/Copper tape kept slugs off bed B.md", note(
            3, "fact", "Copper tape kept slugs off bed B", "Tape.", "Slugs are the main pest", "\n## Content\nx\n" + CONN).replace(
            "aliases: []", "aliases:\n  - Copper"))])
    add("rename_l2_with_details_folder", "rename", old="Slugs are the main pest", new="Slugs cause the losses")
    add("rename_l2_without_details_folder", "rename", old="Ask Sam before buying supplies", new="Ask Sam first")
    add("rename_l1_domain_folder", "rename", old="Pests", new="Garden pests")
    add("rename_l1_garden_plot", "rename", old="Garden Plot", new="The plot")
    add("rename_kitchen_updates_fern_uri", "rename", vault=K, old="Green tomatoes become chutney", new="Chutney from green tomatoes")
    add("rename_fern_updates_kitchen_uri", "rename", old="Surplus harvest goes to the kitchen", new="Gluts go to the kitchen")
    add("rename_uri_new_title_unicode_and_symbols", "rename", old="Surplus harvest goes to the kitchen",
        new="Überschuss & Café (100%) = 5+5")
    add("rename_sibling_uri_other_vault_name_untouched", "rename", old="Surplus harvest goes to the kitchen", new="Gluts go to the kitchen",
        steps=[cfg(vault="Fern Cortex Renamed")])
    add("rename_sibling_missing_dir_skipped", "rename", old="Soil pH is 6.4", new="Soil acidity",
        steps=[cfg(siblings={"Kitchen Cortex": "../kitchen-cortex", "Nope": "../does-not-exist"})])
    add("rename_no_siblings_key", "rename", old="Soil pH is 6.4", new="Soil acidity",
        steps=[W(f"{F}/_brain/config.json", json.dumps({"vault": "Fern Cortex"}) + "\n")])
    add("rename_case_only", "rename", old="Soil pH is 6.4", new="soil ph is 6.4")
    add("rename_accents_only", "rename", old="Soil pH is 6.4", new="Soïl pH is 6.4")
    add("rename_link_variants", "rename", old="Soil pH is 6.4", new="Soil acidity", steps=[
        W(f"{F}/_inbox/links.md", "# links\n[[Soil pH is 6.4]] [[soil ph is 6.4|alias]] [[Soil pH is 6.4#Idea]] "
          "[[Soil pH is 6.4^block]] ![[Soil pH is 6.4]] [[Garden Plot/Soil pH is 6.4.md]] [[Soil pH is 6.4.MD|x]] "
          "[[Other note]] [[Soil pH is 6.45]] [[ Soil pH is 6.4 ]] [[a/b/Soil pH is 6.4]] ![[Soil pH is 6.4.png]]\n"
          "multi [[Soil pH is 6.4\n]] line `[[Soil pH is 6.4]]`\n"),
        W(f"{F}/_brain/notes.md", "keep [[Soil pH is 6.4]] in _brain\n"),
        W(f"{F}/_brain/generated/skipped.md", "never [[Soil pH is 6.4]] here\n"),
        W(f"{F}/Garden Plot/generated/also skipped.md", "never [[Soil pH is 6.4]] here either\n"),
        W(f"{F}/_templates/L2 Concept.md", "tpl [[Soil pH is 6.4]]\n"),
        W(f"{F}/_log/2026-11-01.md", "log [[Soil pH is 6.4]]\n"),
        W(f"{F}/_sources/src.md", "src [[Soil pH is 6.4]]\n"),
        W(f"{F}/notes in the root.md", "root [[Soil pH is 6.4]]\n"),
        W(f"{F}/.hidden/x.md", "hidden [[Soil pH is 6.4]]\n"),
        W(f"{F}/node_modules/x.md", "ignored [[Soil pH is 6.4]]\n"),
        W(f"{F}/MAP.md", "[[Soil pH is 6.4]] in MAP\n"),
        W(f"{K}/Preserving/The household avoids cilantro.md", "sibling [[Soil pH is 6.4]] is not rewritten\n")])
    add("rename_crlf_file_converted", "rename", old="Soil pH is 6.4", new="Soil acidity",
        steps=[W(f"{F}/_inbox/crlf.md", "a [[Soil pH is 6.4]]\r\nb\r\n"), W(f"{F}/_inbox/crlf2.md", "no link here\r\nb\r\n")])
    add("rename_archived_note", "rename", old="Old idea", new="Older idea",
        steps=[W(f"{F}/_archive/Old idea.md", note(2, "concept", "Old idea", "Old.", "Pests", "\n## Idea\nx\n" + CONN)),
               W(f"{F}/_inbox/mentions.md", "see [[Old idea]]\n")])
    add("rename_archived_domain_named_folder", "rename", old="Old domain", new="Older domain",
        steps=[W(f"{F}/_archive/Old domain/Old domain.md", note(1, "domain", "Old domain", "Old.", "MAP", "\n## Branches\n" + CONN))])
    add("rename_live_note_wins_over_archived", "rename", old="Soil pH is 6.4", new="Soil acidity",
        steps=[W(f"{F}/_archive/Soil pH is 6.4.md", note(2, "concept", "Soil pH is 6.4", "Old.", "Pests", "\n## Idea\nx\n"))])
    add("rename_then_link_to_new_name", "link", source="Soil acidity", target="Pests", type="related", reason="x",
        steps=[cmd("rename", old="Soil pH is 6.4", new="Soil acidity")])
    add("rename_reject_title_exists", "rename", old="Soil pH is 6.4", new="water before 9 am")
    add("rename_reject_title_exists_in_archive", "rename", old="Soil pH is 6.4", new="Old idea",
        steps=[W(f"{F}/_archive/Old idea.md", "x\n")])
    add("rename_reject_reserved", "rename", old="Soil pH is 6.4", new="Claude")
    add("rename_reject_forbidden", "rename", old="Soil pH is 6.4", new="Soil/pH")
    add("rename_reject_empty", "rename", old="Soil pH is 6.4", new="")
    add("rename_reject_spaces", "rename", old="Soil pH is 6.4", new="Soil ")
    add("rename_reject_too_long", "rename", old="Soil pH is 6.4", new="n" * 81)
    add("rename_reject_missing", "rename", old="Soil pH", new="Soil acidity")
    add("rename_title_with_regex_chars", "rename", old="Soil pH is 6.4", new="Soil (pH) $1 ${x} $$ is 6.4")

    # ---------------------------------------------------------------- status
    for st in ("provisional", "seed", "consolidated", "obsolete"):
        add(f"status_{st}", "status", title="Copper tape kept slugs off bed B", status=st)
    add("status_consolidated_records_validated", "status", title="Soil pH is 6.4", status="consolidated")
    add("status_consolidated_by_alias", "status", title="Dirt", status="consolidated",
        steps=[cmd("new", layer=2, title="Soil texture", summary="Loam.", up="Garden Plot", aliases=["Dirt"])])
    add("status_consolidated_without_id", "status", title="Soil pH is 6.4", status="consolidated",
        steps=[W(f"{F}/Garden Plot/Soil pH is 6.4.md", note(2, "concept", "Soil pH is 6.4", "Soil is 6.4.", "Garden Plot",
                                                              "\n## Idea\nSoil.\n" + CONN, nid=""))])
    add("status_twice_keeps_first_review_date", "status", title="Soil pH is 6.4", status="consolidated",
        steps=[cmd("status", title="Soil pH is 6.4", status="consolidated"), {"now": "2026-12-01T08:00:00"}])
    add("status_other_day", "status", title="Soil pH is 6.4", status="seed", steps=[{"now": "2027-01-02T00:00:00"}])
    add("status_kitchen", "status", vault=K, title="Preserving", status="consolidated")
    add("status_reject_missing", "status", title="Soil pH", status="seed")
    add("status_note_without_front_matter_keys", "status", title="Bare", status="consolidated",
        steps=[W(f"{F}/Pests/Bare.md", "---\nlayer: 3\ntype: fact\nup: \"[[Pests]]\"\n---\n\n## Content\nx\n")])

    # ---------------------------------------------------------------- edit
    L3 = "Copper tape kept slugs off bed B"
    add("edit_replace_section", "edit", title=L3, section="Content", text="A new first line.\nAnd a second one.")
    add("edit_append_section", "edit", title=L3, section="Evidence", append="Confirmed again in July.")
    add("edit_section_hash_prefix_stripped", "edit", title=L3, section="## Evidence", append="Extra.")
    add("edit_section_case_insensitive_match", "edit", title=L3, section="content", text="lower case heading")
    add("edit_new_section_before_connections", "edit", title=L3, section="Notes", text="A brand new section.")
    add("edit_new_section_append", "edit", title=L3, section="Why it matters", append="Because slugs.")
    add("edit_new_section_when_no_connections", "edit", title=L3, section="Notes", text="Fresh.",
        steps=[W(f"{F}/Pests/Slugs are the main pest/{L3}.md", note(3, "fact", L3, "Tape.", "Slugs are the main pest",
                                                                      "\n## Content\nx\n"))])
    add("edit_replace_last_section_no_trailing_blank", "edit", title=L3, section="Evidence", text="Replaced last.",
        steps=[W(f"{F}/Pests/Slugs are the main pest/{L3}.md", note(3, "fact", L3, "Tape.", "Slugs are the main pest",
                                                                      "\n## Content\nx\n\n## Evidence\nold evidence"))])
    add("edit_replace_middle_section_keeps_blank", "edit", title=L3, section="Content", text="Replaced.")
    add("edit_append_after_blank_lines", "edit", title=L3, section="Content", append="Tail.",
        steps=[W(f"{F}/Pests/Slugs are the main pest/{L3}.md", note(3, "fact", L3, "Tape.", "Slugs are the main pest",
                                                                      "\n## Content\nline one\n\n\nline two\n\n\n## Evidence\ne\n" + CONN))])
    add("edit_replace_with_empty_text", "edit", title=L3, section="Evidence", text="")
    add("edit_replace_with_whitespace_text", "edit", title=L3, section="Evidence", text="   \n ")
    add("edit_text_stripped", "edit", title=L3, section="Content", text="  \n padded text \n\n")
    add("edit_multiline_text_with_list", "edit", title=L3, section="Content", text="1. one\n2. two\n\n- three")
    add("edit_summary_only", "edit", title=L3, summary="  Copper tape stopped slug damage on bed B.  ")
    add("edit_summary_updates_parent_line", "edit", title="Slugs are the main pest", summary="Slugs cause the most losses each spring.")
    add("edit_summary_updates_parent_line_bare_mark", "edit", title=L3, summary="New summary here.",
        steps=[W(f"{F}/Pests/Slugs are the main pest.md", note(
            2, "concept", "Slugs are the main pest", "Slugs cause most losses.", "Pests",
            f"\n## Idea\nx\n\n## Details\n- [[{L3}]]\n- [[{L3}]] — old one\n- [[{L3}]]x — keep\n- see [[{L3}]] — keep\n" + CONN))])
    add("edit_summary_parent_without_line", "edit", title=L3, summary="New summary here.",
        steps=[W(f"{F}/Pests/Slugs are the main pest.md", note(2, "concept", "Slugs are the main pest", "S.", "Pests",
                                                                  "\n## Details\nnothing listed\n" + CONN))])
    add("edit_summary_without_parent", "edit", title="Orphan leaf", summary="New summary here.",
        steps=[W(f"{F}/Pests/Orphan leaf.md", note(3, "fact", "Orphan leaf", "No parent.", "Ghost", "\n## Content\nx\n" + CONN))])
    add("edit_summary_and_text", "edit", title=L3, section="Content", text="New content.", summary="Both change at once.")
    add("edit_summary_same_text_changed", "edit", title=L3, section="Content", text="New content.",
        summary="A 5 cm copper tape round bed B in May 2026 stopped slug damage there for four weeks.")
    add("edit_summary_same_nothing_changed", "edit", title=L3,
        summary="A 5 cm copper tape round bed B in May 2026 stopped slug damage there for four weeks.")
    add("edit_text_same_nothing_changed", "edit", title=L3, section="Evidence", text="Sam's photos and notes, May to June 2026.")
    add("edit_l1_section", "edit", title="Pests", section="Synthesis", text="Slugs and little else.")
    add("edit_l2_section", "edit", title="Soil pH is 6.4", section="Idea", append="Re-tested in autumn.")
    add("edit_l1_summary_updates_nothing_above", "edit", title="Pests", summary="Everything that attacks the plot.")
    add("edit_kitchen", "edit", vault=K, title="Green tomato chutney recipe", section="Content", append="Add a pinch of salt.")
    add("edit_by_alias_and_case", "edit", title="drip", section="Content", append="Check the filter.",
        steps=[cmd("new", layer=3, title="Drip filter", summary="Filter.", up="Water before 9 am", aliases=["Drip"])])
    add("edit_word_cap_exactly_ok", "edit", title="Orphan leaf", section="Content", text=" ".join(["word"] * 299),
        steps=[W(f"{F}/Pests/Orphan leaf.md", note(3, "fact", "Orphan leaf", "No parent.", "Ghost", "\n## Content\nx\n" + CONN))])
    add("edit_word_cap_over", "edit", title="Orphan leaf", section="Content", text=" ".join(["word"] * 300),
        steps=[W(f"{F}/Pests/Orphan leaf.md", note(3, "fact", "Orphan leaf", "No parent.", "Ghost", "\n## Content\nx\n" + CONN))])
    add("edit_word_cap_ignores_connections", "edit", title="Orphan leaf", section="Content", text=" ".join(["word"] * 280),
        steps=[W(f"{F}/Pests/Orphan leaf.md", note(3, "fact", "Orphan leaf", "No parent.", "Ghost",
                                                    "\n## Content\nx\n" + CONN + "- related:: [[Pests]] — " + " ".join(["why"] * 200) + "\n"))])
    add("edit_word_cap_l1", "edit", title="Pests", section="Synthesis", text=" ".join(["word"] * 251))
    add("edit_word_cap_l1_under", "edit", title="Pests", section="Synthesis", text=" ".join(["word"] * 200))
    add("edit_connections_with_odd_heading_spacing", "edit", title="Orphan leaf", section="Content", text=" ".join(["word"] * 290),
        steps=[W(f"{F}/Pests/Orphan leaf.md", note(3, "fact", "Orphan leaf", "No parent.", "Ghost",
                                                    "\n## Content\nx\n\n##   Connections   \n" + " ".join(["why"] * 100) + "\n\n## Evidence\ne\n"))])
    add("edit_reject_both_text_and_append", "edit", title=L3, section="Content", text="a", append="b")
    add("edit_reject_nothing", "edit", title=L3)
    add("edit_reject_section_only", "edit", title=L3, section="Content")
    add("edit_reject_text_without_section", "edit", title=L3, text="x")
    add("edit_reject_append_without_section", "edit", title=L3, append="x", section="")
    add("edit_reject_bad_section_heading", "edit", title=L3, section="Content!", text="x")
    add("edit_reject_section_too_long", "edit", title=L3, section="A" * 42, text="x")
    add("edit_section_41_chars_ok", "edit", title=L3, section="A" * 41, text="x")
    add("edit_reject_section_starts_with_digit", "edit", title=L3, section="1 Content", text="x")
    add("edit_reject_section_hash_only", "edit", title=L3, section="###", text="x")
    add("edit_reject_connections", "edit", title=L3, section="connections", text="x")
    add("edit_reject_connections_hash", "edit", title=L3, section="## Connections", append="x")
    add("edit_reject_details_on_l2", "edit", title="Slugs are the main pest", section="Details", text="x")
    add("edit_reject_branches_on_l1", "edit", title="Pests", section="BRANCHES", text="x")
    add("edit_reject_refinements_on_l3", "edit", title=L3, section="Refinements", text="x")
    add("edit_details_on_l3_is_fine", "edit", title=L3, section="Details", text="x")
    add("edit_branches_on_l2_is_fine", "edit", title="Soil pH is 6.4", section="Branches", text="x")
    add("edit_reject_append_blank", "edit", title=L3, section="Content", append="   ")
    add("edit_reject_links", "edit", title=L3, section="Content", text="See [[Pests]].")
    add("edit_reject_headings_in_text", "edit", title=L3, section="Content", text="ok\n## Sneaky\nmore")
    add("edit_reject_h1_in_text", "edit", title=L3, section="Content", text="# Title")
    add("edit_hash_without_space_in_text_is_fine", "edit", title=L3, section="Content", text="#tag and C# are fine")
    add("edit_reject_spanish_text", "edit", title=L3, section="Content", text="El riego de la mañana con la manguera")
    add("edit_reject_spanish_summary", "edit", title=L3, summary="El riego de la mañana")
    add("edit_reject_summary_empty", "edit", title=L3, summary="  ")
    add("edit_reject_summary_long", "edit", title=L3, summary="s" * 141)
    add("edit_reject_summary_links", "edit", title=L3, summary="See [[Pests]]")
    add("edit_reject_sensitive_text", "edit", title=L3, section="Content", text="The login is password: hunter2x here")
    add("edit_reject_sensitive_summary", "edit", title=L3, summary="Ask bob@example.com")
    add("edit_allowed_address_by_config", "edit", title=L3, section="Content", text="Ask bob@example.com",
        steps=[cfg(allowed_addresses={"Bob@Example.com": "owner"})])
    add("edit_reject_missing_node", "edit", title="Copper", section="Content", text="x")
    add("edit_reject_replace_empty_missing_section", "edit", title=L3, section="Nowhere", text="")
    add("edit_append_empty_missing_section", "edit", title=L3, section="Nowhere", append="")
    add("edit_spanish_check_order_summary_first", "edit", title=L3, section="Content", text="El riego de la mañana",
        summary="x" * 141)

    # ---------------------------------------------------------------- sequences
    add("sequence_grow_a_branch", "edit", title="Aphids on roses", section="Content", append="Seen on three bushes.", steps=[
        cmd("new", layer=1, title="Roses", summary="The rose bed and what ails it."),
        cmd("new", layer=2, title="Aphids on roses", summary="Aphids come in June.", up="Roses"),
        cmd("new", layer=3, title="Soap spray works", summary="Soapy water clears them.", up="Aphids on roses", type="procedure"),
        cmd("link", source="Aphids on roses", target="Pests", type="related", reason="Both are plot pests."),
        cmd("move", title="Aphids on roses", up="Pests"),
        cmd("status", title="Soap spray works", status="consolidated"),
        cmd("rename", old="Soap spray works", new="Soapy water works"),
        cmd("unlink", source="Aphids on roses", target="Pests"),
        cmd("promote", title="Soapy water works"),
        cmd("demote", title="Soapy water works", up="Slugs are the main pest")])
    add("sequence_new_then_rename_then_move_domain", "move", title="Roses", up="Garden Plot", steps=[
        cmd("new", layer=1, title="Rose bed", summary="The rose bed."),
        cmd("new", layer=2, title="Aphids on roses", summary="Aphids come in June.", up="Rose bed"),
        cmd("rename", old="Rose bed", new="Roses")])
    return out


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    tmp = Path(tempfile.mkdtemp(prefix="curate-golden-"))
    try:
        res = {"now": DEFAULT_NOW, "cases": []}
        names = set()
        for case in cases():
            assert case["name"] not in names, case["name"]
            names.add(case["name"])
            case_dir = tmp / case["name"]
            for v in (F, K):
                shutil.copytree(Path(ROOT) / "examples" / v, case_dir / v)
            before_files, before_dirs = snapshot(case_dir)
            result = play(case_dir, case)
            after_files, after_dirs = snapshot(case_dir)
            changed = {k: v for k, v in after_files.items() if before_files.get(k) != v}
            deleted = sorted(k for k in before_files if k not in after_files)
            res["cases"].append(dict(case, result=result, files=changed, deleted=deleted,
                                     dirs_added=sorted(set(after_dirs) - set(before_dirs)),
                                     dirs_removed=sorted(set(before_dirs) - set(after_dirs))))
            shutil.rmtree(case_dir, ignore_errors=True)
        out = Path(ROOT) / "rust" / "fixtures" / "golden" / "curate.json"
        out.write_text(json.dumps(res, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
        ok = sum(1 for c in res["cases"] if c["result"]["ok"])
        by_kind = {}
        for c in res["cases"]:
            k = c["op"]["kind"]
            by_kind.setdefault(k, [0, 0])[0 if c["result"]["ok"] else 1] += 1
        print(f"{len(res['cases'])} cases ({ok} ok, {len(res['cases']) - ok} rejected) -> {out}")
        for k, (o, r) in sorted(by_kind.items()):
            print(f"  {k:8} ok={o:3} rejected={r:3}")
        if "-v" in sys.argv:
            for c in res["cases"]:
                print(("OK  " if c["result"]["ok"] else "ERR "), c["name"], "|", c["result"]["text"][:110])
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
