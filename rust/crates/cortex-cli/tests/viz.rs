use serde_json::Value;
use std::process::Command;

const FERN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../examples/fern-cortex");

fn run(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_cortex"))
        .arg("viz")
        .args(args)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn json(args: &[&str]) -> Value {
    let (ok, out, err) = run(args);
    assert!(ok, "{err}");
    serde_json::from_str(&out).unwrap()
}

#[test]
fn same_seed_is_byte_identical_for_every_view() {
    for view in ["force", "target", "aggregate", "ego"] {
        let args = [
            FERN,
            "--view",
            view,
            "--seed",
            "5",
            "--node",
            "Fern Procedures",
        ];
        let (ok, a, err) = run(&args);
        assert!(ok, "{view}: {err}");
        let (_, b, _) = run(&args);
        assert_eq!(a, b, "{view} must be byte-identical");
        assert!(a.ends_with('\n'));
    }
}

#[test]
fn force_on_fern_cortex_is_inside_the_box_and_does_not_overlap() {
    let v = json(&[FERN, "--view", "force"]);
    assert_eq!(v["schema"], "cortex-viz");
    assert_eq!(v["version"], 1);
    let nodes = v["nodes"].as_array().unwrap();
    assert!(nodes.len() >= 10);
    let f = |n: &Value, k: &str| n[k].as_f64().unwrap();
    for n in nodes {
        let (x, y, r) = (f(n, "x"), f(n, "y"), f(n, "r"));
        assert!(x.is_finite() && y.is_finite());
        assert!(x - r >= -1e-3 && x + r <= 1.0 + 1e-3, "{x} {r}");
        assert!(y - r >= -1e-3 && y + r <= 1.0 + 1e-3, "{y} {r}");
    }
    for (i, a) in nodes.iter().enumerate() {
        for b in &nodes[i + 1..] {
            let d = ((f(a, "x") - f(b, "x")).powi(2) + (f(a, "y") - f(b, "y")).powi(2)).sqrt();
            let s = f(a, "r") + f(b, "r");
            assert!(
                (s - d) / s < 0.05,
                "{} / {} overlap",
                a["title"],
                b["title"]
            );
        }
    }
}

#[test]
fn unknown_view_fails() {
    let (ok, _, err) = run(&[FERN, "--view", "bogus"]);
    assert!(!ok);
    assert!(err.contains("--view"), "{err}");
}
