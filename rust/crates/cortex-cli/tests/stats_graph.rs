use std::process::Command;

fn run(vault: &str) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_cortex"))
        .args(["stats-graph", vault])
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn stats_graph_on_fern_cortex() {
    let vault = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../examples/fern-cortex");
    let (ok, out, err) = run(vault);
    assert!(ok, "{err}");
    assert!(out.contains("notes="), "{out}");
    let line = out.lines().find(|l| l.starts_with("communities=")).unwrap();
    let count: usize = line["communities=".len()..]
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(count >= 1);
    let q: f64 = line.split("Q=").nth(1).unwrap().trim().parse().unwrap();
    assert!((-0.5..=1.0).contains(&q), "{line}");
    assert!(out.contains("pagerank from"), "{out}");
    assert!(out.contains("betweenness:"), "{out}");
    let (_, again, _) = run(vault);
    assert_eq!(out, again, "output must be deterministic");
}

#[test]
fn stats_graph_without_argument_fails() {
    let out = Command::new(env!("CARGO_BIN_EXE_cortex"))
        .arg("stats-graph")
        .output()
        .unwrap();
    assert!(!out.status.success());
}
