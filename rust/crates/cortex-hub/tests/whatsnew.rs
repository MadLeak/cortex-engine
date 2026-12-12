//! Replays rust/fixtures/golden/whatsnew.json (recorded from scripts/hub_whatsnew.py by rust/tools/gen_golden_whatsnew.py):
//! parse, version keys, file problems, load, thread text and publish (the versions opened, what was refused and the
//! forum.json left on disk, byte for byte).
use cortex_hub::forum::Store;
use cortex_hub::whatsnew::*;
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

fn s(v: &Value) -> String {
    v.as_str().unwrap().to_string()
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(s).collect()
}

#[test]
fn the_rust_whats_new_reads_and_publishes_what_python_does() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/whatsnew.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let tmp = std::env::temp_dir().join(format!("whatsnew-golden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let folder = tmp.join("whats-new");
    std::fs::create_dir_all(&folder).unwrap();
    for (name, text) in g["files"].as_object().unwrap() {
        std::fs::write(folder.join(name), s(text).as_bytes()).unwrap();
    }

    for c in g["parse"].as_array().unwrap() {
        let (meta, body) = parse(&s(&c[0]));
        let want = c[1].as_array().unwrap();
        let want_meta: Vec<(String, String)> = want[0]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), s(v)))
            .collect();
        assert_eq!(meta, want_meta, "parse meta of {:?}", c[0]);
        assert_eq!(body, s(&want[1]), "parse body of {:?}", c[0]);
    }
    for c in g["vkeys"].as_array().unwrap() {
        let want: Vec<u128> = c[1]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_u64().unwrap() as u128)
            .collect();
        assert_eq!(vkey(&s(&c[0])), want);
    }
    for (name, want) in g["problems"].as_object().unwrap() {
        assert_eq!(problems(&folder.join(name)), strs(want), "{name}");
    }
    let posts = load(&folder);
    let want = g["load"].as_array().unwrap();
    assert_eq!(posts.len(), want.len());
    for (p, w) in posts.iter().zip(want) {
        assert_eq!(
            (&p.version, &p.date, &p.kind, &p.title, &p.body, &p.file),
            (
                &s(&w["version"]),
                &s(&w["date"]),
                &s(&w["kind"]),
                &s(&w["title"]),
                &s(&w["body"]),
                &s(&w["file"])
            )
        );
    }
    assert!(load(&tmp.join("nope")).is_empty());
    for (p, w) in posts.iter().zip(g["titles"].as_array().unwrap()) {
        assert_eq!(thread_title(p), s(&w[0]));
        assert_eq!(thread_text(p), s(&w[1]));
    }

    let path = tmp.join("data").join("forum.json");
    for run in g["publish"].as_array().unwrap() {
        if run["fresh"].as_bool().unwrap() {
            let _ = std::fs::remove_file(&path);
        }
        let counter = Arc::new(AtomicU64::new(0));
        let c = counter.clone();
        let store = Store::with(
            Some(path.clone()),
            Box::new(|| 1700000000.0),
            Box::new(move || format!("{:08x}", c.fetch_add(1, Ordering::SeqCst) + 1)),
        );
        let engine = run["engine"].as_str();
        let (opened, refused) = publish(&store, &folder, engine);
        let label = s(&run["label"]);
        assert_eq!(opened, strs(&run["opened"]), "{label}: opened");
        assert_eq!(refused, strs(&run["printed"]), "{label}: refused");
        let disk = std::fs::read_to_string(&path).ok();
        assert_eq!(
            disk.as_deref(),
            run["forum"].as_str(),
            "{label}: forum.json"
        );
    }
    let _ = std::fs::remove_dir_all(&tmp);
}
