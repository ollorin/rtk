// End-to-end regression tests for `rtk grep`, run against the actual built
// binary so they exercise whichever backend is active on the test machine
// (ripgrep, or the system `grep` fallback when `rg` isn't installed - which
// is how the --include silent-filtering gap in the fallback path was
// actually caught during development of this fix).

use std::process::Command;

fn run_rtk(args: &[&str]) -> (String, String, i32) {
    let bin = env!("CARGO_BIN_EXE_rtk");
    let output = Command::new(bin)
        .args(args)
        .output()
        .expect("failed to run rtk");
    (
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
        output.status.code().unwrap_or(-1),
    )
}

/// Bug 1: `rtk grep -A5 'pattern' file` (and -B/-C, attached or separate
/// numeric arg) used to fail with a clap "unexpected argument '-A' found"
/// error because the flag preceded the positional `pattern` argument.
#[test]
fn grep_accepts_context_flags_before_pattern() {
    let dir = std::env::temp_dir().join(format!("rtk-cli-ctx-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("sample.txt");
    std::fs::write(
        &file,
        "line1\nline2\nTARGET_LINE matched here\nline4\nline5\n",
    )
    .unwrap();

    let (stdout, stderr, code) = run_rtk(&[
        "grep",
        "-A2",
        "TARGET_LINE",
        file.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(!stdout.contains("unexpected argument"));
    assert!(stdout.contains("TARGET_LINE"), "stdout: {stdout}");
    // The -A2 trailing context lines (line4, line5) must actually be
    // rendered, not just accepted-and-ignored. This is what the naive
    // combined-output text parser got wrong when the search path itself
    // contained a hyphen (e.g. this very temp dir, "rtk-cli-ctx-<pid>").
    assert!(stdout.contains("line4"), "stdout: {stdout}");
    assert!(stdout.contains("line5"), "stdout: {stdout}");

    // Attached numeric form: -A2 already covered above; also check -B/-C.
    let (stdout2, stderr2, code2) = run_rtk(&[
        "grep",
        "-B",
        "1",
        "-C",
        "1",
        "TARGET_LINE",
        file.to_str().unwrap(),
    ]);
    assert_eq!(code2, 0, "stderr: {stderr2}");
    assert!(!stdout2.contains("unexpected argument"));

    let _ = std::fs::remove_dir_all(&dir);
}

/// Bug 4: `rtk grep -r 'known-present-string' --include='*.js' dir/`
/// produced wrong/zero-filtered results: the `-r` flag preceding the
/// pattern caused a clap parse error in the buggy version, and even once
/// parsing was fixed, --include wasn't wired into either the ripgrep
/// (`--glob`) or the system-grep fallback (`--include`) invocation, so the
/// glob filter was silently dropped.
#[test]
fn grep_recursive_include_glob_filters_by_extension() {
    let dir = std::env::temp_dir().join(format!("rtk-cli-include-{}", std::process::id()));
    let sub = dir.join("nested/sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("app.js"), "const needleValue = 1;\n").unwrap();
    std::fs::write(sub.join("notes.txt"), "needleValue also appears here\n").unwrap();

    let (stdout, stderr, code) = run_rtk(&[
        "grep",
        "-r",
        "needleValue",
        "--include=*.js",
        dir.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(
        stdout.contains("app.js"),
        "expected match in app.js, stdout: {stdout}"
    );
    assert!(
        !stdout.contains("notes.txt"),
        "--include='*.js' must filter out notes.txt, stdout: {stdout}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Bug 2: grepping files with multibyte UTF-8 content (em-dashes,
/// box-drawing characters, emoji) used to panic with "byte index N is not
/// a char boundary" when truncating/formatting match lines.
#[test]
fn grep_multibyte_fixture_does_not_panic() {
    let dir = std::env::temp_dir().join(format!("rtk-cli-utf8-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("multibyte.md");
    let padding = "x".repeat(70);
    std::fs::write(
        &file,
        format!("{padding}MATCHME—━━━📁emoji━text more padding past eighty chars total—end\n"),
    )
    .unwrap();

    let (stdout, stderr, code) = run_rtk(&["grep", "MATCHME", file.to_str().unwrap()]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(
        !stderr.contains("panicked"),
        "must not panic on multibyte content, stderr: {stderr}"
    );
    assert!(stdout.contains("MATCHME"));
}
