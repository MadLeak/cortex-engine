//! The vault panel's two 3D views: `/v/<cortex>/organic.html` (the nebula) and `/v/<cortex>/growth.html` (the growth
//! playback simulated by cortex-growth on an in-memory copy), and the quiet links the panel gets to them.
mod common;
use common::*;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

const VAULT: &str = "Mint Cortex";
const NOTES: usize = 36;

/// A ring of notes with a few chords, in three topics.
fn fill(root: &Path) {
    for i in 0..NOTES {
        let links: Vec<String> = [(i + 1) % NOTES, (i + 7) % NOTES]
            .iter()
            .map(|j| format!("[[Note {j}]]"))
            .collect();
        let text = format!(
            "---\nlayer: 3\nstatus: seed\n---\n# Note {i}\n\nTopic {} {}\n",
            i / 12,
            links.join(" ")
        );
        let p = root.join(VAULT).join(format!("Topic {}", i / 12));
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join(format!("Note {i}.md")), text).unwrap();
    }
    std::fs::create_dir_all(root.join(VAULT).join("_brain")).unwrap();
    std::fs::write(
        root.join(VAULT).join("_brain/Panel.html"),
        "<html><body>panel</body></html>",
    )
    .unwrap();
}

/// Every file under `dir`, with its bytes.
fn snapshot(dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            snapshot(&p, out);
        } else {
            out.insert(p.display().to_string(), std::fs::read(&p).unwrap());
        }
    }
}

/// The JSON literal that follows `marker` in the page, up to the end of its line.
fn literal(page: &str, marker: &str) -> Value {
    let start = page.find(marker).unwrap() + marker.len();
    let rest = &page[start..];
    let end = rest.find("\n").unwrap();
    let line = rest[..end].trim_end_matches(';');
    serde_json::from_str(line.split(",G=").next().unwrap()).unwrap()
}

fn growth_literal(page: &str) -> Value {
    let start = page.find(",G=").unwrap() + 3;
    let rest = &page[start..];
    let end = rest.find(",NAME=").unwrap();
    serde_json::from_str(&rest[..end]).unwrap()
}

#[test]
fn the_nebula_and_the_growth_views_answer_with_their_data() {
    let s = site("nebula", |_| {});
    fill(&s.root);
    let path = format!("/v/{}/", VAULT.replace(' ', "%20"));

    let neb = s.get(&format!("{path}organic.html"), "");
    assert_eq!(neb.status, 200);
    assert!(neb.header("Content-Type").unwrap().starts_with("text/html"));
    let d = literal(&neb.body, "const D=");
    assert_eq!(d["nodes"].as_array().unwrap().len(), NOTES);
    assert_eq!(d["stats"]["nodes"], NOTES);
    // What the Diana layout needs from the server: each note's k-core number and PageRank percentile.
    for n in d["nodes"].as_array().unwrap() {
        assert!(n["coreness"].is_u64(), "{n}");
        let pct = n["pct"].as_f64().unwrap();
        assert!((0.0..=1.0).contains(&pct), "{n}");
    }
    assert!(neb.body.contains("data-m=\"diana\""));
    // Every [[link]] has a direction; the fixture links notes, so some edge carries one (1, 2 or 3).
    let dirs: Vec<u64> = d["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["dir"].as_u64())
        .collect();
    assert!(
        !dirs.is_empty() && dirs.iter().all(|x| (1..=3).contains(x)),
        "{dirs:?}"
    );
    assert!(neb.body.contains("G=null"));
    assert!(neb.body.contains(&format!("NAME=\"{VAULT}\"")));
    assert!(!neb.body.contains("__DATA__") && !neb.body.contains("__GROWTH__"));

    let gro = s.get(&format!("{path}growth.html"), "");
    assert_eq!(gro.status, 200);
    let g = growth_literal(&gro.body);
    let frames = g["frames"].as_array().unwrap();
    assert!(frames.len() > 10, "{} frames", frames.len());
    assert_eq!(g["seed"], 7);
    assert_eq!(frames[0]["step"], 1);
    assert!(frames
        .iter()
        .any(|f| !f["new"].as_array().unwrap().is_empty()));
    assert!(frames
        .iter()
        .any(|f| !f["add"].as_array().unwrap().is_empty()));
    assert!(frames
        .iter()
        .any(|f| !f["re"].as_array().unwrap().is_empty()));
    for k in ["density", "gini", "q", "orphans"] {
        assert!(frames[0][k].is_number(), "{k}");
    }
    assert!(g["bands"]["density_max"].is_number());
    // the same base layout travels with it
    assert_eq!(
        literal(&gro.body, "const D=")["nodes"]
            .as_array()
            .unwrap()
            .len(),
        NOTES
    );
    // a fixed seed gives the same replay every time
    let again = s.get(&format!("{path}growth.html"), "");
    assert_eq!(growth_literal(&again.body)["frames"], g["frames"]);
}

#[test]
fn an_unknown_vault_is_a_404_and_the_panel_carries_both_view_buttons() {
    let s = site("nebula404", |_| {});
    fill(&s.root);
    for p in ["organic.html", "growth.html"] {
        assert_eq!(s.get(&format!("/v/No%20Such/{p}"), "").status, 404, "{p}");
    }
    let panel = s.get(&format!("/v/{}/", VAULT.replace(' ', "%20")), "");
    assert_eq!(panel.status, 200);
    // Two more buttons in the panel's own view selector, next to 2D orbit and 3D sphere, which stay as they are.
    assert!(panel
        .body
        .contains("mk('v-nebula','Nebulosa','organic.html?embed=1')"));
    assert!(panel
        .body
        .contains("mk('v-tend','Pulso','growth.html?embed=1')"));
}

#[test]
fn growth_never_changes_the_vault() {
    let s = site("nebulaw", |_| {});
    fill(&s.root);
    let vault = s.root.join(VAULT);
    let (mut before, mut after) = (BTreeMap::new(), BTreeMap::new());
    snapshot(&vault, &mut before);
    let path = format!("/v/{}/", VAULT.replace(' ', "%20"));
    for p in ["growth.html", "organic.html", "growth.html"] {
        assert_eq!(s.get(&format!("{path}{p}"), "").status, 200);
    }
    snapshot(&vault, &mut after);
    assert_eq!(before, after);
}

#[test]
fn layered_nebula_cache_invalidation_and_multi_layer_contract() {
    let s = site("nebulalayers", |_| {});
    let vroot = s.root.join(VAULT);
    std::fs::create_dir_all(vroot.join("Domain A")).unwrap();
    std::fs::create_dir_all(vroot.join("Domain B")).unwrap();
    std::fs::create_dir_all(vroot.join("_brain/state")).unwrap();
    std::fs::write(
        vroot.join("_brain/Panel.html"),
        "<html><body>panel</body></html>",
    )
    .unwrap();
    std::fs::write(
        vroot.join("Domain A/Domain A.md"),
        "---\nlayer: 1\nstatus: seed\n---\n# Domain A\n\n[[Concept A1]]\n",
    )
    .unwrap();
    std::fs::write(
        vroot.join("Domain A/Concept A1.md"),
        "---\nlayer: 2\nup: \"[[Domain A]]\"\nstatus: consolidated\n---\n# Concept A1\n\n[[Detail A1]] [[Domain B]]\n",
    )
    .unwrap();
    std::fs::write(
        vroot.join("Domain A/Detail A1.md"),
        "---\nlayer: 3\nup: \"[[Concept A1]]\"\nstatus: provisional\n---\n# Detail A1\n\n[[Detail B1]]\n",
    )
    .unwrap();
    std::fs::write(
        vroot.join("Domain B/Domain B.md"),
        "---\nlayer: 1\nstatus: seed\n---\n# Domain B\n\n[[Detail B1]]\n",
    )
    .unwrap();
    std::fs::write(
        vroot.join("Domain B/Detail B1.md"),
        "---\nlayer: 3\nup: \"[[Domain B]]\"\nstatus: seed\n---\n# Detail B1\n\n[[Domain A]]\n",
    )
    .unwrap();
    std::fs::write(
        vroot.join("_brain/state/usage.jsonl"),
        "{\"t\": \"2026-12-13T12:00:00\", \"s\": \"s1\", \"e\": \"read\", \"k\": \"Detail A1\"}\n",
    )
    .unwrap();

    let path = format!("/v/{}/", VAULT.replace(' ', "%20"));
    let first = s.get(&format!("{path}organic.html"), "");
    assert_eq!(first.status, 200);
    let second = s.get(&format!("{path}organic.html"), "");
    assert_eq!(second.status, 200);
    assert_eq!(first.body, second.body, "cached response must match");

    let d1 = literal(&first.body, "const D=");
    assert_eq!(d1["nodes"].as_array().unwrap().len(), 5);
    assert_eq!(d1["shells"].as_array().unwrap().len(), 3);
    for n in d1["nodes"].as_array().unwrap() {
        assert!(!n["region_title"].as_str().unwrap().is_empty());
        assert!(n["sessions"].is_u64());
        let act = n["activity"].as_f64().unwrap();
        assert!((0.0..=1.0).contains(&act));
    }
    assert!(d1["edges"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["up"] == true));
    for marker in [
        "heatBtn",
        "sigToggle",
        "rstBtn",
        "CORE",
        "cortex-replay",
        "cortex-theme",
        "body.emb #th{display:none}",
        "combined-activity.json",
        "nsearch",
        "insp",
        "legPop",
    ] {
        assert!(first.body.contains(marker), "missing {marker}");
    }
    assert!(
        !first.body.contains("triggerPulse"),
        "pre-cooked pulse trigger must not exist"
    );

    // Adding a note invalidates the cached HTML automatically.
    std::fs::write(
        vroot.join("Domain B/Detail B2.md"),
        "---\nlayer: 3\nup: \"[[Domain B]]\"\nstatus: seed\n---\n# Detail B2\n\n[[Detail B1]]\n",
    )
    .unwrap();
    let third = s.get(&format!("{path}organic.html"), "");
    assert_eq!(third.status, 200);
    let d3 = literal(&third.body, "const D=");
    assert_eq!(d3["nodes"].as_array().unwrap().len(), 6);

    let panel = s.get(&path, "");
    assert_eq!(panel.status, 200);
    for marker in [
        "setLayerChips",
        "pointermove",
        "searchParams.set('view'",
        "cortex-replay",
        "cortex-theme",
        "cortex-uside",
        "nebula-full",
        "kpi-toggle",
    ] {
        assert!(panel.body.contains(marker), "missing {marker} in panel");
    }
}
