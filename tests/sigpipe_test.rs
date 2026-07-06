// Regression test for the SIGPIPE crash bug: `rtk proxy <big output> | head`
// used to panic/abort (SIGABRT) when the downstream reader closed the pipe
// early, because Rust's runtime ignores SIGPIPE by default (writes return
// Err(BrokenPipe)) and rtk's output paths use `print!`/`println!`, which
// panic on write errors.
//
// The fix restores the default SIGPIPE disposition at process startup
// (`libc::signal(SIGPIPE, SIG_DFL)` on unix), so a closed downstream pipe
// terminates the process cleanly via the signal itself (exit via signal 13,
// conventionally reported as 141 by a shell) instead of panicking.

#[cfg(unix)]
#[test]
fn proxy_with_early_pipe_close_does_not_panic() {
    use std::io::{Read, Write};
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, Stdio};

    // Build a big-enough file that a single `print!` of its full contents
    // will exceed the OS pipe buffer (typically 64KB), guaranteeing the
    // write is still in flight when we close our end of the pipe below.
    let dir = std::env::temp_dir();
    let file_path = dir.join(format!("rtk-sigpipe-test-{}.txt", std::process::id()));
    {
        let mut f = std::fs::File::create(&file_path).expect("create fixture file");
        let line = "x".repeat(200);
        for _ in 0..50_000 {
            writeln!(f, "{}", line).unwrap();
        }
    }

    let bin = env!("CARGO_BIN_EXE_rtk");
    let mut child = Command::new(bin)
        .args(["proxy", "cat", file_path.to_str().unwrap()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn rtk proxy");

    // Simulate `| head`: read a small prefix, then close our end of the
    // pipe by dropping the handle, while rtk is still writing.
    {
        let mut stdout = child.stdout.take().expect("child stdout");
        let mut buf = [0u8; 64];
        let _ = stdout.read(&mut buf);
        // `stdout` (and its underlying fd) is closed here when dropped.
    }

    let mut stderr_buf = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut stderr_buf);
    }

    let status = child.wait().expect("failed to wait on rtk proxy");

    let _ = std::fs::remove_file(&file_path);

    // The key assertion: no Rust panic/abort noise on stderr.
    assert!(
        !stderr_buf.contains("panicked"),
        "rtk proxy should not panic on broken pipe, stderr was: {stderr_buf}"
    );
    assert!(
        !stderr_buf.to_lowercase().contains("broken pipe"),
        "rtk proxy should not surface a Broken pipe panic message, stderr was: {stderr_buf}"
    );

    // Either the process was cleanly terminated by SIGPIPE (13, the
    // expected outcome once the write races past the closed pipe), or it
    // happened to finish writing before we closed our end (exit 0). Both
    // are "did not crash/panic" outcomes. A panic with `panic = "abort"`
    // would show up as SIGABRT (signal 6) or a nonstandard/garbage exit.
    let signal = status.signal();
    let code = status.code();
    assert!(
        signal == Some(13) || code == Some(0),
        "expected clean SIGPIPE termination or a full clean exit, got signal={signal:?} code={code:?}"
    );
}
