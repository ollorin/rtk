// Regression tests for the "rtk hides a proxied command's failure" bug
// class: several subcommands ran a child process, printed a summary/result
// based on whether it succeeded, but then unconditionally returned Ok(())
// from main - so rtk itself always exited 0 regardless of whether the
// wrapped command actually failed. That's a serious correctness bug for any
// CI/automation that checks rtk's own exit code.
//
// Each test here spawns the real built binary (not an in-process call)
// since exit-code propagation can only be observed from outside the
// process.

use std::process::Command;

fn rtk_bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtk")
}

fn run_rtk(args: &[&str]) -> (String, String, i32) {
    let output = Command::new(rtk_bin())
        .args(args)
        .output()
        .expect("failed to run rtk");
    (
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
        output.status.code().unwrap_or(-1),
    )
}

// `rtk err`/`rtk test`/`rtk summary` take a trailing Vec<String> of command
// words and rejoin them with a single space before handing the result to
// `sh -c <joined>` (see runner.rs/summary.rs). To avoid that rejoin losing
// shell quoting in these tests (`["sh", "-c", "exit 7"]` would rejoin to
// `sh -c exit 7`, which `sh -c` parses completely differently), pass the
// whole snippet as one already-final argument so the join is a no-op.

#[test]
fn err_propagates_failing_child_exit_code() {
    let (stdout, _stderr, code) = run_rtk(&["err", "exit 7"]);
    assert_eq!(code, 7, "rtk err must propagate the child's exit code");
    assert!(stdout.contains("failed") || stdout.contains("Command failed"));
}

#[test]
fn err_reports_success_as_zero() {
    let (_stdout, _stderr, code) = run_rtk(&["err", "exit 0"]);
    assert_eq!(code, 0);
}

#[test]
fn test_cmd_propagates_failing_child_exit_code() {
    let (_stdout, _stderr, code) = run_rtk(&["test", "exit 3"]);
    assert_eq!(code, 3, "rtk test must propagate the child's exit code");
}

#[test]
fn test_cmd_reports_success_as_zero() {
    let (_stdout, _stderr, code) = run_rtk(&["test", "exit 0"]);
    assert_eq!(code, 0);
}

#[test]
fn summary_propagates_failing_child_exit_code() {
    let (_stdout, _stderr, code) = run_rtk(&["summary", "exit 5"]);
    assert_eq!(code, 5, "rtk summary must propagate the child's exit code");
}

#[test]
fn summary_reports_success_as_zero() {
    let (_stdout, _stderr, code) = run_rtk(&["summary", "exit 0"]);
    assert_eq!(code, 0);
}

#[test]
fn diff_quiet_mode_exits_1_when_files_differ() {
    let dir = std::env::temp_dir().join(format!("rtk-exit-diff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "hello\n").unwrap();
    std::fs::write(&b, "world\n").unwrap();

    let (_stdout, _stderr, code) = run_rtk(&[
        "diff",
        "-q",
        a.to_str().unwrap(),
        b.to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "rtk diff -q must exit 1 when files differ");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn diff_quiet_mode_exits_0_when_files_identical() {
    let dir = std::env::temp_dir().join(format!("rtk-exit-diff-same-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "hello\n").unwrap();
    std::fs::write(&b, "hello\n").unwrap();

    let (_stdout, _stderr, code) = run_rtk(&[
        "diff",
        "-q",
        a.to_str().unwrap(),
        b.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn proxy_still_propagates_failing_child_exit_code() {
    // Pre-existing behavior (not part of this fix) - kept as a guard so the
    // exit-code sweep doesn't regress the one path that was already correct.
    let (_stdout, _stderr, code) = run_rtk(&["proxy", "sh", "-c", "exit 9"]);
    assert_eq!(code, 9);
}

#[test]
fn wget_propagates_failure_exit_code() {
    // No network access required: point wget at a port nothing listens on
    // so it fails fast with a connection error.
    let (_stdout, _stderr, code) = run_rtk(&["wget", "http://127.0.0.1:1/nonexistent"]);
    assert_ne!(code, 0, "rtk wget must not report success for a failed fetch");
}

#[test]
fn git_commit_propagates_failure_when_nothing_to_commit_reports_ok() {
    // Sanity: "nothing to commit" is treated as an ok (exit 0) case, not a
    // failure - make sure the sweep didn't turn a benign no-op into a
    // reported failure.
    let dir = std::env::temp_dir().join(format!("rtk-exit-git-clean-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .status()
        .unwrap();
    assert!(status.success());
    Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(&dir)
        .status()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test"])
        .current_dir(&dir)
        .status()
        .unwrap();

    let output = Command::new(rtk_bin())
        .args(["git", "commit", "-m", "empty"])
        .current_dir(&dir)
        .output()
        .expect("failed to run rtk git commit");
    assert_eq!(
        output.status.code().unwrap_or(-1),
        0,
        "an empty commit with nothing staged should still report ok, not a failure"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn git_push_propagates_failure_exit_code() {
    // A repo with no remote configured: `git push` fails immediately.
    let dir = std::env::temp_dir().join(format!("rtk-exit-git-push-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .status()
        .unwrap();

    let output = Command::new(rtk_bin())
        .args(["git", "push"])
        .current_dir(&dir)
        .output()
        .expect("failed to run rtk git push");
    assert_ne!(
        output.status.code().unwrap_or(0),
        0,
        "rtk git push must not report success when git push itself fails"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn git_fetch_propagates_failure_exit_code() {
    let dir = std::env::temp_dir().join(format!("rtk-exit-git-fetch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .status()
        .unwrap();
    // Point at a bogus remote so fetch fails deterministically, without
    // requiring network access to succeed.
    Command::new("git")
        .args(["remote", "add", "origin", "/nonexistent/path/does-not-exist"])
        .current_dir(&dir)
        .status()
        .unwrap();

    let output = Command::new(rtk_bin())
        .args(["git", "fetch"])
        .current_dir(&dir)
        .output()
        .expect("failed to run rtk git fetch");
    assert_ne!(
        output.status.code().unwrap_or(0),
        0,
        "rtk git fetch must not report success when git fetch itself fails"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
