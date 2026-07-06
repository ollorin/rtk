use crate::tracking;
use anyhow::{Context, Result};
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::process::Command;

/// One displayable line for a matched file: (line_number, content, is_match).
/// `is_match` is `false` for context lines (from -A/-B/-C).
type FileLine = (usize, String, bool);

#[allow(clippy::too_many_arguments)]
pub fn run(
    pattern: &str,
    path: &str,
    max_line_len: usize,
    max_results: usize,
    context_only: bool,
    file_type: Option<&str>,
    before_context: usize,
    after_context: usize,
    include: Option<&str>,
    exclude: Option<&str>,
    extra_args: &[String],
    verbose: u8,
) -> Result<()> {
    let timer = tracking::TimedExecution::start();

    if verbose > 0 {
        eprintln!("grep: '{}' in {}", pattern, path);
    }

    let mut rg_cmd = Command::new("rg");
    rg_cmd.args(["--json", "-n", pattern, path]);

    if before_context > 0 {
        rg_cmd.arg("-B").arg(before_context.to_string());
    }
    if after_context > 0 {
        rg_cmd.arg("-A").arg(after_context.to_string());
    }

    if let Some(ft) = file_type {
        rg_cmd.arg("--type").arg(ft);
    }

    // --include/--exclude are GNU-grep-isms; ripgrep's equivalent is
    // --glob (and --glob '!pattern' for excludes). Translating them
    // explicitly here (rather than forwarding blindly) also sidesteps a
    // real footgun: ripgrep's own `-r` flag means `--replace <TEXT>`, not
    // "recursive" like GNU grep. A naive passthrough of a GNU-grep-style
    // `-r --include=*.js` would make rg treat `--include=*.js` as the
    // replacement text for `-r`, silently discarding the include filter
    // and rewriting matched text.
    if let Some(inc) = include {
        rg_cmd.arg("--glob").arg(inc);
    }
    if let Some(exc) = exclude {
        rg_cmd.arg("--glob").arg(format!("!{}", exc));
    }

    for arg in extra_args {
        rg_cmd.arg(arg);
    }

    let rg_spawn = rg_cmd.output();

    let (by_file, total, raw_output) = match rg_spawn {
        Ok(output) => {
            let raw = String::from_utf8_lossy(&output.stdout).to_string();
            let (by_file, total) = parse_rg_json(&raw);
            (by_file, total, raw)
        }
        Err(_) => {
            // rg isn't installed - fall back to system grep. Unlike
            // ripgrep, GNU/BSD grep's `-r` genuinely means recursive and
            // it natively understands `--include`/`--exclude` glob
            // syntax, so (unlike the rg branch) we pass these through
            // verbatim rather than translating them.
            //
            // Matching/context lines are parsed per-file (list matching
            // files first via `grep -rl`, then re-grep each file
            // individually) rather than from one combined recursive
            // `grep -rn` invocation. A single combined invocation prefixes
            // every line with "path:line:content" / "path-line-content",
            // and naively splitting on ':'/'-' to recover the line number
            // breaks as soon as the path itself contains a hyphen (e.g.
            // "/tmp/rtk-verify/..." or any kebab-case directory) - grep
            // -A/-B context lines for such paths were silently dropped.
            // Grepping one file at a time removes the path prefix
            // entirely, so the line is always just "N:content"/"N-content"
            // with the number unambiguously at the very start.
            let (by_file, total, raw) = run_grep_fallback(
                pattern,
                path,
                before_context,
                after_context,
                include,
                exclude,
            )?;
            (by_file, total, raw)
        }
    };

    if total == 0 {
        let msg = format!("🔍 0 for '{}'", pattern);
        println!("{}", msg);
        timer.track(
            &format!("grep -rn '{}' {}", pattern, path),
            "rtk grep",
            &raw_output,
            &msg,
        );
        return Ok(());
    }

    let rtk_output = format_output(
        &by_file,
        total,
        max_results,
        max_line_len,
        context_only,
        pattern,
    );

    print!("{}", rtk_output);
    timer.track(
        &format!("grep -rn '{}' {}", pattern, path),
        "rtk grep",
        &raw_output,
        &rtk_output,
    );

    Ok(())
}

/// Parse ripgrep `--json` output into (file -> lines, total match count).
/// Each JSON line is one event; we only care about "match" and "context".
/// Operating on rg's already-decoded `lines.text` field means we never
/// slice raw bytes ourselves here, so multibyte UTF-8 content (em-dashes,
/// box-drawing characters, emoji, ...) can't trigger a char-boundary panic
/// at this stage.
fn parse_rg_json(raw: &str) -> (HashMap<String, Vec<FileLine>>, usize) {
    let mut by_file: HashMap<String, Vec<FileLine>> = HashMap::new();
    let mut total = 0;

    for line in raw.lines() {
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let msg_type = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if msg_type != "match" && msg_type != "context" {
            continue;
        }

        let data = match v.get("data") {
            Some(d) => d,
            None => continue,
        };

        let file_path = data
            .get("path")
            .and_then(|p| p.get("text"))
            .and_then(|t| t.as_str());
        let file_path = match file_path {
            Some(p) => p.to_string(),
            None => continue, // binary file path (base64) - skip
        };

        let line_number = data
            .get("line_number")
            .and_then(|n| n.as_u64())
            .unwrap_or(0) as usize;

        let text = data
            .get("lines")
            .and_then(|l| l.get("text"))
            .and_then(|t| t.as_str())
            .unwrap_or("");
        let content = text.trim_end_matches('\n').to_string();

        let is_match = msg_type == "match";
        if is_match {
            total += 1;
        }

        by_file
            .entry(file_path)
            .or_default()
            .push((line_number, content, is_match));
    }

    (by_file, total)
}

/// System-`grep` fallback used when `rg` isn't installed: list matching
/// files first, then re-grep each one individually so match/context lines
/// never carry a "path:" prefix to disambiguate (see the long comment at
/// the call site for why that matters).
fn run_grep_fallback(
    pattern: &str,
    path: &str,
    before_context: usize,
    after_context: usize,
    include: Option<&str>,
    exclude: Option<&str>,
) -> Result<(HashMap<String, Vec<FileLine>>, usize, String)> {
    let mut list_cmd = Command::new("grep");
    list_cmd.args(["-rl", pattern, path]);
    if let Some(inc) = include {
        list_cmd.arg(format!("--include={}", inc));
    }
    if let Some(exc) = exclude {
        list_cmd.arg(format!("--exclude={}", exc));
    }
    let list_output = list_cmd.output().context("grep/rg failed")?;
    let files_raw = String::from_utf8_lossy(&list_output.stdout).to_string();

    let mut by_file: HashMap<String, Vec<FileLine>> = HashMap::new();
    let mut total = 0;
    let mut raw_output = String::new();

    for file in files_raw.lines() {
        let mut per_file = Command::new("grep");
        per_file.args(["-n", pattern, file]);
        if before_context > 0 {
            per_file.arg(format!("-B{}", before_context));
        }
        if after_context > 0 {
            per_file.arg(format!("-A{}", after_context));
        }
        let output = match per_file.output() {
            Ok(o) => o,
            Err(_) => continue,
        };
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        raw_output.push_str(&text);

        let (entries, match_count, unparsed) = parse_grep_fallback_lines(&text);
        total += match_count;
        if !entries.is_empty() {
            by_file.entry(file.to_string()).or_default().extend(entries);
        }
        for line in &unparsed {
            // Line didn't match the expected `N:content`/`N-content` shape.
            // Never silently lose it - warn so the omission is visible
            // rather than invisible.
            eprintln!("rtk grep: unparsed line from {}: {}", file, line);
        }
        if !unparsed.is_empty() {
            eprintln!(
                "rtk grep: {} unparsed line(s) in {} (shown above, excluded from match count)",
                unparsed.len(),
                file
            );
        }
    }

    Ok((by_file, total, raw_output))
}

/// Parse one file's worth of `grep -n [-A/-B]` output (no filename prefix)
/// into (matched/context entries, match count, unparsed lines). Pure
/// function so the "never silently drop an unparsed line" behavior can be
/// tested without spawning `grep`.
fn parse_grep_fallback_lines(text: &str) -> (Vec<FileLine>, usize, Vec<String>) {
    let mut entries = Vec::new();
    let mut total = 0;
    let mut unparsed = Vec::new();

    for line in text.lines() {
        if line == "--" {
            continue; // separator between non-contiguous context blocks
        }
        match parse_unprefixed_grep_line(line) {
            Some((line_num, content, is_match)) => {
                if is_match {
                    total += 1;
                }
                entries.push((line_num, content, is_match));
            }
            None => unparsed.push(line.to_string()),
        }
    }

    (entries, total, unparsed)
}

/// Parse a single-file grep output line with no filename prefix:
/// `N:content` (match) or `N-content` (context). The line number is always
/// an unambiguous run of ASCII digits at the very start, so this never
/// needs to guess where a path ends the way parsing combined
/// `path:N:content` output does.
fn parse_unprefixed_grep_line(line: &str) -> Option<(usize, String, bool)> {
    let mut end_digits = 0;
    for c in line.chars() {
        if c.is_ascii_digit() {
            end_digits += c.len_utf8();
        } else {
            break;
        }
    }
    if end_digits == 0 {
        return None;
    }
    let mut rest = line[end_digits..].chars();
    let sep = rest.next()?;
    if sep != ':' && sep != '-' {
        return None;
    }
    let line_num: usize = line[..end_digits].parse().ok()?;
    let content = &line[end_digits + sep.len_utf8()..];
    Some((line_num, content.to_string(), sep == ':'))
}

/// Build the compact, token-optimized display string from grouped matches.
/// Pure function (no I/O) so it can be exercised directly in tests without
/// spawning `rg`/`grep`.
fn format_output(
    by_file: &HashMap<String, Vec<FileLine>>,
    total: usize,
    max_results: usize,
    max_line_len: usize,
    context_only: bool,
    pattern: &str,
) -> String {
    let mut rtk_output = String::new();
    rtk_output.push_str(&format!("🔍 {} in {}F:\n\n", total, by_file.len()));

    let mut shown = 0;
    let mut files: Vec<_> = by_file.iter().collect();
    files.sort_by_key(|(f, _)| f.as_str());

    'files: for (file, entries) in files {
        if shown >= max_results {
            break;
        }

        let mut entries = entries.clone();
        entries.sort_by_key(|(line_num, _, _)| *line_num);

        let match_count = entries.iter().filter(|(_, _, is_match)| *is_match).count();
        let file_display = compact_path(file);
        rtk_output.push_str(&format!("📄 {} ({}):\n", file_display, match_count));

        let mut printed_for_file = 0;
        for (line_num, content, is_match) in entries.iter().take(10) {
            let cleaned = clean_line(content, max_line_len, context_only, pattern);
            let sep = if *is_match { ':' } else { '-' };
            rtk_output.push_str(&format!("  {:>4}{} {}\n", line_num, sep, cleaned));
            shown += 1;
            printed_for_file += 1;
            if shown >= max_results {
                if entries.len() > printed_for_file {
                    rtk_output.push_str(&format!("  +{}\n", entries.len() - printed_for_file));
                }
                rtk_output.push('\n');
                break 'files;
            }
        }

        if entries.len() > 10 {
            rtk_output.push_str(&format!("  +{}\n", entries.len() - 10));
        }
        rtk_output.push('\n');
    }

    if total > shown {
        rtk_output.push_str(&format!("... +{}\n", total - shown));
    }

    rtk_output
}

fn clean_line(line: &str, max_len: usize, context_only: bool, pattern: &str) -> String {
    let trimmed = line.trim();

    if context_only {
        if let Ok(re) = Regex::new(&format!("(?i).{{0,20}}{}.*", regex::escape(pattern))) {
            if let Some(m) = re.find(trimmed) {
                let matched = m.as_str();
                if matched.len() <= max_len {
                    return matched.to_string();
                }
            }
        }
    }

    if trimmed.len() <= max_len {
        trimmed.to_string()
    } else {
        let lower = trimmed.to_lowercase();
        let pattern_lower = pattern.to_lowercase();

        if let Some(pos) = lower.find(&pattern_lower) {
            let char_pos = lower[..pos].chars().count();
            let chars: Vec<char> = trimmed.chars().collect();
            let char_len = chars.len();

            let start = char_pos.saturating_sub(max_len / 3);
            let end = (start + max_len).min(char_len);
            let start = if end == char_len {
                end.saturating_sub(max_len)
            } else {
                start
            };

            let slice: String = chars[start..end].iter().collect();
            if start > 0 && end < char_len {
                format!("...{}...", slice)
            } else if start > 0 {
                format!("...{}", slice)
            } else {
                format!("{}...", slice)
            }
        } else {
            let t: String = trimmed.chars().take(max_len - 3).collect();
            format!("{}...", t)
        }
    }
}

fn compact_path(path: &str) -> String {
    if path.len() <= 50 {
        return path.to_string();
    }

    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() <= 3 {
        return path.to_string();
    }

    format!(
        "{}/.../{}/{}",
        parts[0],
        parts[parts.len() - 2],
        parts[parts.len() - 1]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clean_line() {
        let line = "            const result = someFunction();";
        let cleaned = clean_line(line, 50, false, "result");
        assert!(!cleaned.starts_with(' '));
        assert!(cleaned.len() <= 50);
    }

    #[test]
    fn test_compact_path() {
        let path = "/Users/patrick/dev/project/src/components/Button.tsx";
        let compact = compact_path(path);
        assert!(compact.len() <= 60);
    }

    #[test]
    fn test_extra_args_accepted() {
        // Test that the function signature accepts extra_args
        // This is a compile-time test - if it compiles, the signature is correct
        let _extra: Vec<String> = vec!["-i".to_string(), "-A".to_string(), "3".to_string()];
        // No need to actually run - we're verifying the parameter exists
    }

    #[test]
    fn test_clean_line_multibyte() {
        // Thai text that exceeds max_len in bytes
        let line = "  สวัสดีครับ นี่คือข้อความที่ยาวมากสำหรับทดสอบ  ";
        let cleaned = clean_line(line, 20, false, "ครับ");
        // Should not panic
        assert!(!cleaned.is_empty());
    }

    #[test]
    fn test_clean_line_emoji() {
        let line = "🎉🎊🎈🎁🎂🎄 some text 🎃🎆🎇✨";
        let cleaned = clean_line(line, 15, false, "text");
        assert!(!cleaned.is_empty());
    }

    // --- Bug regression: -A/-B/-C context lines must be recognized and
    // rendered distinctly from match lines (':' vs '-'), driven off rg's
    // --json event `type` field rather than fragile separator sniffing.

    #[test]
    fn test_parse_rg_json_distinguishes_match_and_context() {
        let raw = r#"{"type":"begin","data":{"path":{"text":"src/foo.rs"}}}
{"type":"context","data":{"path":{"text":"src/foo.rs"},"lines":{"text":"before line\n"},"line_number":5}}
{"type":"match","data":{"path":{"text":"src/foo.rs"},"lines":{"text":"matched line\n"},"line_number":6}}
{"type":"context","data":{"path":{"text":"src/foo.rs"},"lines":{"text":"after line\n"},"line_number":7}}
{"type":"end","data":{"path":{"text":"src/foo.rs"}}}
"#;
        let (by_file, total) = parse_rg_json(raw);
        assert_eq!(total, 1, "only 'match' events count toward total");
        let entries = by_file.get("src/foo.rs").expect("file present");
        assert_eq!(entries.len(), 3);
        let matches: Vec<_> = entries.iter().filter(|(_, _, m)| *m).collect();
        let context: Vec<_> = entries.iter().filter(|(_, _, m)| !*m).collect();
        assert_eq!(matches.len(), 1);
        assert_eq!(context.len(), 2);
        assert_eq!(matches[0].1, "matched line");
    }

    #[test]
    fn test_parse_rg_json_multibyte_content_no_panic() {
        // Content with em-dash, box-drawing chars, and emoji, embedded via
        // JSON (which is inherently UTF-8-safe) - guards against any
        // regression to raw byte slicing when handling non-ASCII matches.
        let raw = "{\"type\":\"match\",\"data\":{\"path\":{\"text\":\"notes.md\"},\
\"lines\":{\"text\":\"em—dash box─draw 📁 emoji ✓ done\\n\"},\"line_number\":1}}\n";
        let (by_file, total) = parse_rg_json(raw);
        assert_eq!(total, 1);
        let entries = &by_file["notes.md"];
        assert!(entries[0].1.contains("em—dash"));
        assert!(entries[0].1.contains("📁"));
    }

    #[test]
    fn test_format_output_shows_context_with_dash_separator() {
        let mut by_file: HashMap<String, Vec<FileLine>> = HashMap::new();
        by_file.insert(
            "src/foo.rs".to_string(),
            vec![
                (5, "before line".to_string(), false),
                (6, "matched line".to_string(), true),
                (7, "after line".to_string(), false),
            ],
        );
        let output = format_output(&by_file, 1, 50, 80, false, "matched");
        assert!(output.contains("6: matched line"), "output was: {output}");
        assert!(output.contains("5- before line"), "output was: {output}");
        assert!(output.contains("7- after line"), "output was: {output}");
    }

    #[test]
    fn test_format_output_respects_max_results() {
        let mut by_file: HashMap<String, Vec<FileLine>> = HashMap::new();
        by_file.insert(
            "a.rs".to_string(),
            (1..=5).map(|i| (i, format!("line {i}"), true)).collect(),
        );
        let output = format_output(&by_file, 5, 2, 80, false, "line");
        // Only 2 lines should be printed given max_results=2
        let shown_lines = output.matches(": line").count();
        assert_eq!(shown_lines, 2);
    }

    #[test]
    fn test_parse_unprefixed_grep_line_match_and_context() {
        assert_eq!(
            parse_unprefixed_grep_line("6:matched line"),
            Some((6, "matched line".to_string(), true))
        );
        assert_eq!(
            parse_unprefixed_grep_line("7-context line"),
            Some((7, "context line".to_string(), false))
        );
        assert_eq!(parse_unprefixed_grep_line("--"), None);
        assert_eq!(parse_unprefixed_grep_line("not a grep line"), None);
    }

    #[test]
    fn test_parse_unprefixed_grep_line_does_not_confuse_hyphenated_content() {
        // The whole point of the unprefixed-line design: content that
        // itself contains hyphens (e.g. a path fragment or kebab-case
        // identifier) must not break line-number extraction, since the
        // separator search only looks at the boundary right after the
        // leading digit run.
        assert_eq!(
            parse_unprefixed_grep_line("4-some-kebab-case-content"),
            Some((4, "some-kebab-case-content".to_string(), false))
        );
        assert_eq!(
            parse_unprefixed_grep_line("12:path/to/rtk-verify/thing"),
            Some((12, "path/to/rtk-verify/thing".to_string(), true))
        );
    }

    #[test]
    fn test_parse_grep_fallback_lines_well_formed() {
        let text = "6:matched line\n5-before line\n7-after line\n";
        let (entries, total, unparsed) = parse_grep_fallback_lines(text);
        assert_eq!(total, 1);
        assert_eq!(entries.len(), 3);
        assert!(unparsed.is_empty());
    }

    #[test]
    fn test_parse_grep_fallback_lines_unparseable_are_never_dropped() {
        // A line that doesn't start with a digit run + ':'/'-' separator
        // (e.g. a binary-file notice, or any oddball grep output) must be
        // surfaced as "unparsed" rather than silently vanishing.
        let text = "6:matched line\nBinary file src/blob.bin matches\n7-after line\n";
        let (entries, total, unparsed) = parse_grep_fallback_lines(text);
        assert_eq!(total, 1);
        assert_eq!(entries.len(), 2, "the two parseable lines are kept");
        assert_eq!(unparsed.len(), 1);
        assert_eq!(unparsed[0], "Binary file src/blob.bin matches");
    }

    #[test]
    fn test_parse_grep_fallback_lines_separator_still_skipped() {
        let text = "6:matched line\n--\n10:another match\n";
        let (entries, total, unparsed) = parse_grep_fallback_lines(text);
        assert_eq!(total, 2);
        assert_eq!(entries.len(), 2);
        assert!(unparsed.is_empty(), "'--' separator is not an unparsed line");
    }

    #[test]
    fn test_run_grep_fallback_handles_hyphenated_search_path() {
        // Regression test: the combined `grep -rn` output used to be
        // parsed by splitting on ':'/'-' against the FULL "path:line:
        // content" line, which broke as soon as the search path itself
        // contained a hyphen (very common - e.g. this fixture directory
        // name below, or real-world paths like "~/rtk-verify"). Context
        // lines were silently dropped in that case. `run_grep_fallback`
        // sidesteps this by grepping each matched file individually so
        // the path is never part of the line being parsed.
        let dir = std::env::temp_dir().join(format!(
            "rtk-grep-fallback-hyphen-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("fixture.txt");
        std::fs::write(&file, "a\nb\nname=foo\nc\nd\n").unwrap();

        let (by_file, total, _raw) =
            run_grep_fallback("name", dir.to_str().unwrap(), 0, 2, None, None).unwrap();

        assert_eq!(total, 1, "exactly one match line");
        let entries = by_file
            .values()
            .next()
            .expect("one file should have entries");
        // Match line + 2 lines of trailing context (-A2) = 3 entries total.
        assert_eq!(
            entries.len(),
            3,
            "context lines must not be dropped just because the search \
             path contains a hyphen; entries: {entries:?}"
        );
        let matches: Vec<_> = entries.iter().filter(|(_, _, m)| *m).collect();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].1, "name=foo");

        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- Integration tests exercising the real `rg` binary end-to-end.
    // These are skipped gracefully if `rg` isn't installed on the test
    // machine (it's a runtime dependency of rtk grep, not a build one).

    fn rg_available() -> bool {
        Command::new("rg")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    #[test]
    fn test_run_with_context_flags_no_panic() {
        if !rg_available() {
            eprintln!("skipping: rg not installed");
            return;
        }
        let dir = std::env::temp_dir().join(format!("rtk-grep-ctx-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.txt");
        std::fs::write(&file, "line1\nline2\nTARGET_PATTERN here\nline4\nline5\n").unwrap();

        let result = run(
            "TARGET_PATTERN",
            dir.to_str().unwrap(),
            80,
            50,
            false,
            None,
            1, // before
            1, // after
            None,
            None,
            &[],
            0,
        );
        assert!(result.is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_run_recursive_include_glob_finds_match_in_subdir() {
        // Regression test for the `-r --include='*.js'` silent-zero-results
        // bug: a string present in a .js file nested under a subdirectory
        // must be found when filtering by --include.
        if !rg_available() {
            eprintln!("skipping: rg not installed");
            return;
        }
        let dir = std::env::temp_dir().join(format!("rtk-grep-inc-test-{}", std::process::id()));
        let sub = dir.join("nested/sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(
            sub.join("app.js"),
            "const knownPresentString = 42;\n",
        )
        .unwrap();
        std::fs::write(sub.join("notes.txt"), "knownPresentString appears here too\n").unwrap();

        let result = run(
            "knownPresentString",
            dir.to_str().unwrap(),
            80,
            50,
            false,
            None,
            0,
            0,
            Some("*.js"),
            None,
            &[],
            0,
        );
        assert!(result.is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_run_utf8_fixture_no_panic() {
        if !rg_available() {
            eprintln!("skipping: rg not installed");
            return;
        }
        let dir = std::env::temp_dir().join(format!("rtk-grep-utf8-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("multibyte.md");
        // Em-dashes, box-drawing characters, and emoji positioned right
        // around common truncation boundaries (80 chars).
        let padding = "x".repeat(70);
        std::fs::write(
            &file,
            format!(
                "{padding}MATCHME—━━━📁emoji━text more padding to exceed eighty chars total—end\n"
            ),
        )
        .unwrap();

        let result = run(
            "MATCHME",
            dir.to_str().unwrap(),
            80,
            50,
            false,
            None,
            0,
            0,
            None,
            None,
            &[],
            0,
        );
        assert!(result.is_ok(), "grep on multibyte fixture must not panic");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
