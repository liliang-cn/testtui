use crate::keys::key_bytes;
use crate::matcher::{eval_criterion, eval_cursor, eval_style};
use crate::model::{Idle, SnapSpec, Step, TestFile};
use crate::report::{FileOutcome, Status, StepOutcome};
use crate::session::PtySession;
use crate::snapshot::{compare, render, Snap, SnapResult};
use std::path::Path;
use std::time::{Duration, Instant};

pub struct RunOpts {
    pub update: bool,
    pub timeout_scale: f64,
}

pub fn run_file(test: &TestFile, path: &Path, opts: &RunOpts) -> FileOutcome {
    if !test.pty {
        // Pipe mode is not implemented in v1. Surface it explicitly (exit 2)
        // instead of silently opening a real PTY and doing the wrong thing.
        return FileOutcome {
            name: test.name.clone(), path: path.display().to_string(),
            status: Status::Error,
            steps: vec![StepOutcome {
                index: 0, kind: "config".into(), status: Status::Error,
                message: Some("pty: false (pipe mode) is not implemented in v1; remove it or use pty: true".into()),
                screen: None, diff: None,
            }],
        };
    }
    let snap_dir = snap_dir_for(path);
    let mut steps_out = Vec::new();

    let mut sess = match PtySession::spawn(test) {
        Ok(s) => s,
        Err(e) => {
            steps_out.push(StepOutcome {
                index: 0, kind: "spawn".into(), status: Status::Error,
                message: Some(format!("spawn failed: {e}")), screen: None, diff: None,
            });
            return FileOutcome {
                name: test.name.clone(), path: path.display().to_string(),
                status: Status::Error, steps: steps_out,
            };
        }
    };

    let default_to = scale(test.default_timeout.get(), opts.timeout_scale);
    let quiescence = test.quiescence.get();

    for (i, step) in test.steps.iter().enumerate() {
        let out = run_step(&mut sess, step, i, default_to, quiescence, opts, &snap_dir);
        let failed = matches!(out.status, Status::Failed | Status::Error);
        steps_out.push(out);
        if failed {
            break; // stop this file on first failure
        }
    }

    let status = FileOutcome::compute_status(&steps_out);
    FileOutcome { name: test.name.clone(), path: path.display().to_string(), status, steps: steps_out }
}

fn run_step(
    sess: &mut PtySession, step: &Step, i: usize,
    default_to: Duration, quiescence: Duration, opts: &RunOpts, snap_dir: &Path,
) -> StepOutcome {
    let kind = step_kind(step);
    match step {
        Step::WaitFor(crit) | Step::AssertText(crit) => {
            let to = crit_timeout(crit).map(|d| scale(d, opts.timeout_scale)).unwrap_or(default_to);
            poll(sess, to, |g| eval_criterion(g, crit), i, kind)
        }
        Step::ExpectStdout(crit) | Step::ExpectStderr(crit) => {
            // In pty mode both streams feed the screen; evaluate against the grid.
            let to = crit_timeout(crit).map(|d| scale(d, opts.timeout_scale)).unwrap_or(default_to);
            poll(sess, to, |g| eval_criterion(g, crit), i, kind)
        }
        Step::AssertCursor(c) => {
            poll(sess, default_to, |g| eval_cursor(g, c), i, kind)
        }
        Step::AssertStyle(a) => {
            let to = a.timeout.map(|d| scale(d.get(), opts.timeout_scale)).unwrap_or(default_to);
            poll(sess, to, |g| eval_style(g, a), i, kind)
        }
        Step::Send(text) => {
            match sess.write_bytes(unescape(text).as_bytes()) {
                Ok(()) => ok(i, kind),
                Err(e) => err(i, kind, format!("write failed: {e}")),
            }
        }
        Step::SendKeys(names) => {
            for name in names {
                match key_bytes(name) {
                    Ok(bytes) => { if let Err(e) = sess.write_bytes(&bytes) { return err(i, kind, format!("write failed: {e}")); } }
                    Err(e) => return err(i, kind, e),
                }
            }
            ok(i, kind)
        }
        Step::WaitIdle(idle) => {
            let (quiet, to) = idle_params(idle, quiescence, default_to, opts.timeout_scale);
            wait_idle(sess, quiet, to, i, kind)
        }
        Step::Snapshot(spec) => run_snapshot(sess, spec, quiescence, opts, snap_dir, i, kind),
        Step::Resize([c, r]) => {
            match sess.resize(*c, *r) {
                Ok(()) => ok(i, kind),
                Err(e) => err(i, kind, format!("resize failed: {e}")),
            }
        }
        Step::Sleep(d) => { std::thread::sleep(d.get()); ok(i, kind) }
        Step::ExpectExit(code) => {
            match sess.wait_exit(default_to) {
                Some(actual) if actual == *code => ok(i, kind),
                Some(actual) => fail(sess, i, kind, format!("exited {actual}, expected {code}")),
                None => fail(sess, i, kind, "process did not exit before timeout".into()),
            }
        }
    }
}

fn run_snapshot(
    sess: &mut PtySession, spec: &SnapSpec, quiescence: Duration,
    opts: &RunOpts, snap_dir: &Path, i: usize, kind: String,
) -> StepOutcome {
    // settle: wait until idle for the quiescence window (best-effort, capped)
    let cap = Instant::now() + Duration::from_secs(5);
    while sess.idle_for() < quiescence && Instant::now() < cap {
        std::thread::sleep(Duration::from_millis(10));
    }
    let snap = Snap::from_spec(spec);
    let grid = sess.grid();
    let rendered = match render(&grid, &snap) {
        Ok(r) => r,
        Err(e) => return err(i, kind, e),
    };
    match compare(snap_dir, &snap, &rendered, opts.update) {
        Ok(SnapResult::Passed) => ok(i, kind),
        Ok(SnapResult::Updated) => StepOutcome { index: i, kind, status: Status::Updated, message: Some(format!("snapshot '{}' written", snap.name)), screen: None, diff: None },
        Ok(SnapResult::Mismatch { expected, actual }) => StepOutcome {
            index: i, kind, status: Status::Failed,
            message: Some(format!("snapshot '{}' mismatch", snap.name)),
            screen: None, diff: Some(crate::snapshot::diff(&expected, &actual)),
        },
        Err(e) => err(i, kind, format!("snapshot io error: {e}")),
    }
}

/// Poll a predicate against the live grid until it passes or the timeout fires.
fn poll(sess: &PtySession, timeout: Duration, mut pred: impl FnMut(&crate::screen::Grid) -> Result<(), String>, i: usize, kind: String) -> StepOutcome {
    let deadline = Instant::now() + timeout;
    loop {
        let g = sess.grid();
        let last_err = match pred(&g) {
            Ok(()) => return ok(i, kind),
            Err(e) => e,
        };
        // If the child has exited, the screen won't change again: don't burn the
        // full timeout. Do one final predicate check (in case the last bytes
        // arrived just before close) and fail fast if still unsatisfied.
        if sess.is_closed() {
            let g = sess.grid();
            if pred(&g).is_ok() {
                return ok(i, kind);
            }
            return StepOutcome {
                index: i, kind, status: Status::Failed,
                message: Some(format!("process exited before condition met: {last_err}")),
                screen: Some(sess.grid().text()), diff: None,
            };
        }
        if Instant::now() >= deadline {
            return StepOutcome {
                index: i, kind, status: Status::Failed,
                message: Some(last_err), screen: Some(sess.grid().text()), diff: None,
            };
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_idle(sess: &PtySession, quiet: Duration, timeout: Duration, i: usize, kind: String) -> StepOutcome {
    let deadline = Instant::now() + timeout;
    loop {
        if sess.idle_for() >= quiet {
            return ok(i, kind);
        }
        if Instant::now() >= deadline {
            return StepOutcome {
                index: i, kind, status: Status::Failed,
                message: Some(format!("still producing output after {timeout:?}")),
                screen: Some(sess.grid().text()), diff: None,
            };
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

// --- helpers ---

fn snap_dir_for(path: &Path) -> std::path::PathBuf {
    // login.tui.yaml -> login.tui.snap/
    let file = path.file_name().and_then(|s| s.to_str()).unwrap_or("test");
    let base = file.strip_suffix(".yaml").or_else(|| file.strip_suffix(".yml")).unwrap_or(file);
    path.with_file_name(format!("{base}.snap"))
}

fn scale(d: Duration, factor: f64) -> Duration {
    if factor <= 0.0 { d } else { Duration::from_secs_f64(d.as_secs_f64() * factor) }
}

fn crit_timeout(c: &crate::model::Criterion) -> Option<Duration> {
    match c {
        crate::model::Criterion::Detailed(spec) => spec.timeout.map(|d| d.get()),
        _ => None,
    }
}

fn idle_params(idle: &Idle, quiescence: Duration, default_to: Duration, scale_f: f64) -> (Duration, Duration) {
    match idle {
        Idle::Quiet(d) => (d.get(), scale(default_to, scale_f)),
        Idle::Detailed { quiet, timeout } => (
            quiet.map(|d| d.get()).unwrap_or(quiescence),
            timeout.map(|d| scale(d.get(), scale_f)).unwrap_or(scale(default_to, scale_f)),
        ),
    }
}

fn step_kind(s: &Step) -> String {
    match s {
        Step::WaitFor(_) => "wait_for", Step::WaitIdle(_) => "wait_idle",
        Step::Send(_) => "send", Step::SendKeys(_) => "send_keys",
        Step::AssertText(_) => "assert_text", Step::AssertStyle(_) => "assert_style",
        Step::AssertCursor(_) => "assert_cursor", Step::Snapshot(_) => "snapshot",
        Step::Resize(_) => "resize", Step::Sleep(_) => "sleep",
        Step::ExpectExit(_) => "expect_exit", Step::ExpectStdout(_) => "expect_stdout",
        Step::ExpectStderr(_) => "expect_stderr",
    }.to_string()
}

/// Interpret \n \r \t escapes in a `send` string.
fn unescape(s: &str) -> String {
    s.replace("\\n", "\n").replace("\\r", "\r").replace("\\t", "\t")
}

fn ok(i: usize, kind: String) -> StepOutcome {
    StepOutcome { index: i, kind, status: Status::Passed, message: None, screen: None, diff: None }
}
fn err(i: usize, kind: String, msg: String) -> StepOutcome {
    StepOutcome { index: i, kind, status: Status::Error, message: Some(msg), screen: None, diff: None }
}
fn fail(sess: &PtySession, i: usize, kind: String, msg: String) -> StepOutcome {
    StepOutcome { index: i, kind, status: Status::Failed, message: Some(msg), screen: Some(sess.grid().text()), diff: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_file;

    fn opts() -> RunOpts { RunOpts { update: false, timeout_scale: 1.0 } }

    #[test]
    fn wait_send_exit_flow() {
        // A shell that echoes a prompt, reads a line, then exits with that as status is complex;
        // keep it simple: print marker, then exit 0.
        let y = "name: t\ncmd: [sh, -c, \"printf ready\"]\nsize: [20, 3]\nsteps:\n  - wait_for: \"ready\"\n  - expect_exit: 0\n";
        let f = parse_file(y).unwrap();
        let out = run_file(&f, std::path::Path::new("/tmp/t.tui.yaml"), &opts());
        assert_eq!(out.status, Status::Passed, "{:?}", out.steps);
    }

    #[test]
    fn pty_false_is_config_error() {
        let y = "name: t\ncmd: [sh, -c, \"printf hi\"]\npty: false\nsteps:\n  - wait_for: \"hi\"\n";
        let f = parse_file(y).unwrap();
        let out = run_file(&f, std::path::Path::new("/tmp/t.tui.yaml"), &opts());
        assert_eq!(out.status, Status::Error, "{:?}", out.steps);
        assert_eq!(out.steps[0].kind, "config");
    }

    #[test]
    fn fails_fast_when_child_exits_early() {
        // Child prints something else and exits immediately; wait_for a missing
        // string should fail well before the (large) default timeout.
        let y = "name: t\ncmd: [sh, -c, \"printf nope\"]\ndefault_timeout: 30s\nsteps:\n  - wait_for: \"never\"\n";
        let f = parse_file(y).unwrap();
        let start = Instant::now();
        let out = run_file(&f, std::path::Path::new("/tmp/t.tui.yaml"), &opts());
        assert_eq!(out.status, Status::Failed, "{:?}", out.steps);
        assert!(start.elapsed() < Duration::from_secs(5), "should not burn the full timeout");
        assert!(out.steps[0].message.as_deref().unwrap().contains("process exited before condition met"));
    }

    #[test]
    fn wait_for_times_out_and_fails() {
        let y = "name: t\ncmd: [sh, -c, \"printf nope\"]\ndefault_timeout: 300ms\nsteps:\n  - wait_for: \"never\"\n";
        let f = parse_file(y).unwrap();
        let out = run_file(&f, std::path::Path::new("/tmp/t.tui.yaml"), &opts());
        assert_eq!(out.status, Status::Failed);
        assert!(out.steps[0].screen.is_some());
    }
}
