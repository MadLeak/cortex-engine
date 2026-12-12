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
    for view in ["force", "target", "aggregate", "ego", "planet"] {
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
fn force_2d_on_fern_cortex_is_inside_the_box_and_does_not_overlap() {
    let v = json(&[FERN, "--view", "force", "--dim", "2"]);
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
fn force_defaults_to_a_3d_ball_that_fills_its_volume() {
    let v = json(&[FERN, "--view", "force"]);
    assert_eq!(v["dim"], 3);
    assert_eq!(v["box"]["shape"], "ball");
    let nodes = v["nodes"].as_array().unwrap();
    let radii: Vec<f64> = nodes
        .iter()
        .map(|n| {
            let c = |k: &str| n[k].as_f64().unwrap();
            assert!(c("x").is_finite() && c("y").is_finite() && c("z").is_finite());
            (c("x").powi(2) + c("y").powi(2) + c("z").powi(2)).sqrt()
        })
        .collect();
    assert!(radii.iter().all(|&r| r <= 1.0 + 1e-9), "outside the ball");
    // Not a hollow shell: most notes sit well inside the surface.
    let inside = radii.iter().filter(|&&r| r < 0.9).count();
    assert!(
        inside * 2 > radii.len(),
        "{inside} of {} inside",
        radii.len()
    );
    assert_eq!(
        json(&[FERN, "--view", "force"]),
        v,
        "same seed, same output"
    );
}

#[test]
fn unknown_view_fails() {
    let (ok, _, err) = run(&[FERN, "--view", "bogus"]);
    assert!(!ok);
    assert!(err.contains("--view"), "{err}");
}

const SYNTH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/vaults/synth-a");

#[test]
fn constellation_of_two_cortex_is_deterministic_and_does_not_overlap() {
    let args = [FERN, SYNTH, "--view", "constellation", "--seed", "3"];
    let (ok, a, err) = run(&args);
    assert!(ok, "{err}");
    let (_, b, _) = run(&args);
    assert_eq!(a, b);
    let v: Value = serde_json::from_str(&a).unwrap();
    let ps = v["planets"].as_array().unwrap();
    assert_eq!(ps.len(), 2);
    let f = |p: &Value, k: &str| p[k].as_f64().unwrap();
    let d = ((f(&ps[0], "x") - f(&ps[1], "x")).powi(2) + (f(&ps[0], "y") - f(&ps[1], "y")).powi(2))
        .sqrt();
    assert!(d >= f(&ps[0], "r") + f(&ps[1], "r") - 1e-3);
}

#[test]
fn aggregate_node_count_is_the_community_count_and_ego_respects_the_budget() {
    let v = json(&[FERN, "--view", "aggregate"]);
    assert_eq!(
        v["nodes"].as_array().unwrap().len() as u64,
        v["stats"]["communities"].as_u64().unwrap()
    );
    let e = json(&[
        FERN,
        "--view",
        "ego",
        "--node",
        "Fern Procedures",
        "--hops",
        "3",
        "--budget",
        "4",
    ]);
    assert!(e["nodes"].as_array().unwrap().len() <= 4);
    let (ok, _, err) = run(&[FERN, "--view", "ego"]);
    assert!(!ok && err.contains("--node"), "{err}");
}
