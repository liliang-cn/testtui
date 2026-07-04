use std::process::Command;

/// Run the built binary on a case and return (exit code, stdout).
fn run_case(path: &str, extra: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_testtui"))
        .arg("run")
        .arg(path)
        .args(extra)
        .output()
        .expect("run testtui");
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn streaming_case_passes() {
    let (code, out) = run_case("tests/cases/stream.tui.yaml", &["--no-color"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("PASS"));
}

#[test]
fn color_case_passes() {
    let (code, out) = run_case("tests/cases/color.tui.yaml", &["--no-color"]);
    assert_eq!(code, 0, "{out}");
}

#[test]
fn snapshot_creates_then_passes() {
    // clean any prior snapshot
    let _ = std::fs::remove_dir_all("tests/cases/snapshot.tui.snap");
    // first run: creates snapshot -> exit 0 (Updated is not a failure)
    let (code1, _) = run_case("tests/cases/snapshot.tui.yaml", &["--no-color"]);
    assert_eq!(code1, 0);
    // second run: matches -> pass
    let (code2, out2) = run_case("tests/cases/snapshot.tui.yaml", &["--no-color"]);
    assert_eq!(code2, 0, "{out2}");
    assert!(out2.contains("PASS"));
    // the golden should have the masked duration
    let golden = std::fs::read_to_string("tests/cases/snapshot.tui.snap/totals.txt").unwrap();
    assert!(golden.contains("<dur>"), "golden: {golden}");
}
