use std::process::Command;

fn run(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_cortex"))
        .arg("growth-sim")
        .args(args)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn same_seed_is_byte_identical_and_prints_the_metrics() {
    let (ok, a, err) = run(&["--seed", "7", "--steps", "30"]);
    assert!(ok, "{err}");
    let (_, b, _) = run(&["--seed", "7", "--steps", "30"]);
    assert_eq!(a, b);
    let (_, c, _) = run(&["--seed", "8", "--steps", "30"]);
    assert_ne!(a, c);
    assert_eq!(a.lines().filter(|l| l.starts_with("step=")).count(), 30);
    let l = a.lines().find(|l| l.starts_with("step=30 ")).unwrap();
    for k in ["density=", "gini=", "q=", "orphans="] {
        assert!(l.contains(k), "{l}");
    }
    assert!(a.contains("summary "));
}

#[test]
fn controller_off_and_vault_modes_run() {
    let (ok, off, err) = run(&["--seed", "1", "--steps", "10", "--controller", "off"]);
    assert!(ok, "{err}");
    assert!(off.contains("controller=off"));
    let vault = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../examples/fern-cortex");
    let (ok, out, err) = run(&["--seed", "1", "--steps", "10", "--vault", vault]);
    assert!(ok, "{err}");
    let (_, again, _) = run(&["--seed", "1", "--steps", "10", "--vault", vault]);
    assert_eq!(out, again);
}

#[test]
fn bad_arguments_fail() {
    assert!(!run(&["--seed", "x"]).0);
    assert!(!run(&["--controller", "maybe"]).0);
}
