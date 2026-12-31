//! Bounded, deterministic excerpts from the original output. No command parsing.
use std::fmt::Write;

const MAX_SCAN: usize = 10 * 1024 * 1024;
const MAX_LINE: usize = 4096;

#[derive(Default)]
pub(super) struct Scan {
    pending: Vec<u8>,
    n: usize,
    previous: String,
    repeats: usize,
    repeated: usize,
    cargo: usize,
    diff: Diff,
    compiler: bool,
    warnings: Vec<(usize, String, usize)>,
    advice: String,
    traces: usize,
    failed_cases: String,
    errors: usize,
    context: usize,
    hints: String,
    failures: String,
    results: String,
    disabled: bool,
}

fn excerpt(out: &mut String, limit: usize, n: usize, line: &str) {
    if out.len() >= limit {
        return;
    }
    let end = line.floor_char_boundary(320);
    let suffix = if end < line.len() { "…" } else { "" };
    let _ = writeln!(out, "L{n} {}{suffix}", &line[..end]);
}

impl Scan {
    pub(super) fn for_size(size: usize) -> Self {
        Self {
            disabled: size > MAX_SCAN,
            ..Self::default()
        }
    }

    pub(super) fn push(&mut self, bytes: &[u8]) {
        if self.disabled {
            return;
        }
        for chunk in bytes.split_inclusive(|&b| b == b'\n') {
            if self.pending.len() + chunk.len() > MAX_LINE || chunk.contains(&0) {
                self.disabled = true;
                return;
            }
            self.pending.extend_from_slice(chunk);
            if chunk.ends_with(b"\n") {
                self.line();
            }
        }
    }

    fn flush_run(&mut self) {
        if self.repeats >= 8 {
            self.repeated += self.repeats - 1;
            if self.hints.len() < 2048 {
                excerpt(
                    &mut self.hints,
                    2048,
                    self.n + 1 - self.repeats,
                    &format!("[{} identical lines] {}", self.repeats, self.previous),
                );
            }
        }
    }
    fn line(&mut self) {
        let mut bytes = std::mem::take(&mut self.pending);
        let Ok(raw) = std::str::from_utf8(&bytes) else {
            self.disabled = true;
            return;
        };
        let raw = raw.trim_end_matches(['\r', '\n']);
        let key = without_time(raw);
        if self.previous == key {
            self.repeats += 1;
        } else {
            self.flush_run();
            self.previous.clear();
            self.previous.push_str(key);
            self.repeats = 1;
        }
        self.n += 1;
        let n = self.n;
        let s = key.trim_start();
        self.diff.push(n, raw);
        if s.starts_with("test result: ") {
            excerpt(&mut self.results, 1024, n, s);
            self.cargo += 1;
            self.context = 0;
        } else if s.starts_with("test ") && s.ends_with(" ... FAILED") {
            excerpt(&mut self.failed_cases, 1024, n, s);
            self.errors += 1;
        } else if s.starts_with("warning:") || s.starts_with("warning[") {
            if let Some(item) = self.warnings.iter_mut().find(|(_, msg, _)| msg == s) {
                item.2 += 1;
            } else if self.warnings.len() < 12 {
                self.warnings.push((n, s.to_owned(), 1));
            }
        } else if s.starts_with("help:") || s.starts_with("= help:") || s.starts_with("= note:") {
            excerpt(&mut self.advice, 1024, n, s);
        } else if s.starts_with("Compiling ")
            || s.starts_with("Checking ")
            || (s.starts_with("test ") && s.ends_with(" ... ok"))
        {
            self.cargo += 1;
            self.context = 0;
        } else if s.starts_with("error[")
            || s.starts_with("error:")
            || s.contains(" panicked at ")
            || s.starts_with("Traceback (most recent call last):")
            || s.starts_with("Exception in thread ")
            || s.starts_with("ERROR ")
            || s.starts_with("[ERROR]")
            || s.starts_with("Caused by:")
        {
            self.errors += 1;
            self.compiler |= s.starts_with("error[E") || s.starts_with("error: could not compile");
            if self.repeats == 1 {
                excerpt(&mut self.failures, 5120, n, raw);
            }
            self.context = 6;
        } else if s.starts_with("---- ") && s.ends_with(" stdout ----") {
            excerpt(&mut self.failures, 5120, n, raw);
        } else if s.starts_with("File \"")
            || s.starts_with("at ")
            || s.contains("Error: ")
            || s.contains("Exception: ")
        {
            self.traces += 1;
            excerpt(&mut self.failures, 5120, n, raw);
        } else if self.context > 0 && !s.is_empty() {
            self.context -= 1;
            excerpt(&mut self.failures, 5120, n, raw);
        }
        bytes.clear();
        self.pending = bytes;
    }
    pub(super) fn finish(mut self) -> Option<String> {
        if !self.pending.is_empty() {
            self.line();
        }
        self.flush_run();
        if self.disabled || self.n < 30 {
            return None;
        }
        let kind = if self.diff.count > 0 {
            "Git diff"
        } else if self.cargo >= 8 || self.compiler || !self.results.is_empty() {
            "Build/test"
        } else if self.repeated >= self.n / 2 {
            "Repeated output"
        } else if self.errors > 0 && self.traces > 0 {
            "Exception"
        } else {
            return None;
        };
        let mut out = format!(
            "{kind} highlights (original line numbers, {} error markers, {} repeated lines)\n{}{}{}{}",
            self.errors, self.repeated, self.results, self.failed_cases, self.failures, self.advice
        );
        for (n, msg, count) in self.warnings {
            if out.len() > 9000 {
                break;
            }
            if count > 1 {
                excerpt(&mut out, 9000, n, &format!("[{count} occurrences] {msg}"));
            } else {
                excerpt(&mut out, 9000, n, &msg);
            }
        }
        if self.diff.count > 0 {
            out.push_str(&self.diff.finish());
        } else {
            out.push_str(&self.hints);
        }
        Some(out)
    }
}

// Only strip a fixed-format clock prefix. Preserve message values and IDs.
fn without_time(raw: &str) -> &str {
    let base = raw.strip_prefix('[').unwrap_or(raw);
    let mut s = base;
    if let Some(date) = s.get(..11)
        && date.as_bytes().iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            10 => matches!(*b, b'T' | b' '),
            _ => b.is_ascii_digit(),
        })
    {
        s = &s[11..];
    }
    let Some(clock) = s.get(..8) else { return raw };
    if !clock.as_bytes().iter().enumerate().all(|(i, b)| {
        if i == 2 || i == 5 {
            *b == b':'
        } else {
            b.is_ascii_digit()
        }
    }) {
        return raw;
    }
    s = &s[8..];
    if s.starts_with(['.', ',']) {
        s = s[1..].trim_start_matches(|c: char| c.is_ascii_digit());
    }
    s = s.strip_prefix('Z').unwrap_or(s);
    if raw.starts_with('[') {
        let Some(rest) = s.strip_prefix(']') else {
            return raw;
        };
        s = rest;
    }
    s.strip_prefix(' ').filter(|v| !v.is_empty()).unwrap_or(raw)
}

#[derive(Default)]
struct Diff {
    count: usize,
    added: usize,
    removed: usize,
    file_added: usize,
    file_removed: usize,
    in_hunk: bool,
    header: String,
    sample: String,
    body: String,
}
impl Diff {
    fn flush(&mut self) {
        if self.count > 0 && self.body.len() < 4096 {
            let _ = writeln!(
                self.body,
                "{}  +{} -{}\n{}",
                self.header.trim_end(),
                self.file_added,
                self.file_removed,
                self.sample.trim_end()
            );
        }
        self.header.clear();
        self.sample.clear();
        self.file_added = 0;
        self.file_removed = 0;
        self.in_hunk = false;
    }
    fn push(&mut self, n: usize, line: &str) {
        if line.starts_with("diff --git ") {
            self.flush();
            self.count += 1;
            excerpt(&mut self.header, 400, n, line);
        } else if self.count > 0 && line.starts_with("@@ ") {
            if !self.in_hunk {
                excerpt(&mut self.sample, 400, n, line);
            }
            self.in_hunk = true;
        } else if self.in_hunk {
            let first = if line.starts_with('+') {
                self.added += 1;
                self.file_added += 1;
                self.file_added == 1
            } else if line.starts_with('-') {
                self.removed += 1;
                self.file_removed += 1;
                self.file_removed == 1
            } else {
                false
            };
            if first {
                excerpt(&mut self.sample, 1100, n, line);
            }
        }
    }
    fn finish(mut self) -> String {
        self.flush();
        format!(
            "{} files, +{} -{}\n{}",
            self.count, self.added, self.removed, self.body
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn digest(s: &str) -> Option<String> {
        let mut scan = Scan::for_size(s.len());
        for b in s.as_bytes().chunks(11) {
            scan.push(b);
        }
        scan.finish()
    }
    #[test]
    fn cargo_keeps_middle_failure_and_location() {
        let rows = (0..100)
            .map(|i| format!("test x{i} ... ok\r\n"))
            .collect::<String>();
        let s=digest(&format!("{rows}test 中文 ... FAILED\nerror[E0308]: mismatch\n --> src/lib.rs:1\n{rows}test result: FAILED")).unwrap();
        assert!(
            s.contains("L101 test 中文 ... FAILED")
                && s.contains("L103  --> src/lib.rs:1")
                && s.contains("L204 test result: FAILED")
        );
    }
    #[test]
    fn diff_and_repeated_runs_preserve_positions() {
        let rows = "中文\n".repeat(50);
        assert!(
            digest(&rows)
                .unwrap()
                .contains("L1 [50 identical lines] 中文")
        );
        let s = digest(&format!("diff --git a/a b/a\n{rows}diff --git a/b b/b")).unwrap();
        assert!(s.contains("L52 diff --git a/b b/b"));
    }
    #[test]
    fn unknown_and_binary_fall_back() {
        let rows = (0..100).map(|i| format!("event {i}\n")).collect::<String>();
        assert!(digest(&rows).is_none());
        assert!(digest(&format!("{}\0", "Checking a\n".repeat(40))).is_none());
        assert!(
            digest(&format!(
                "{}{}",
                "Checking a\n".repeat(40),
                "a".repeat(MAX_LINE + 1)
            ))
            .is_none()
        );
        let mut scan = Scan::for_size(MAX_SCAN + 1);
        scan.push("Checking a\n".repeat(40).as_bytes());
        assert!(scan.finish().is_none());
    }

    #[test]
    fn rust_failure_and_help_survive_noise() {
        let warnings = "warning: deprecated\n".repeat(100);
        let s=digest(&format!("{warnings}error[E0425]: missing\n  --> src/main.rs:7\n   |\n   | x\n   | ^\n\nhelp: try y\n---- name stdout ----\nthread 'name' panicked at lib.rs:2\nassertion failed\n  left: 42\n right: 37")).unwrap();
        for needle in [
            "[100 occurrences]",
            "help: try y",
            "lib.rs:2",
            "left: 42",
            "right: 37",
        ] {
            assert!(s.contains(needle), "{needle}");
        }
    }
    #[test]
    fn timestamp_runs_keep_changes_and_exceptions() {
        let rows = (0..50)
            .map(|i| format!("[2026-12-31T13:40:{i:02}.123Z] heartbeat\n"))
            .collect::<String>();
        let s = digest(&format!(
            "{rows}Traceback (most recent call last):\n  File \"a.py\", line 13\nValueError: bad"
        ))
        .unwrap();
        assert!(s.contains("50 identical lines") && s.contains("ValueError: bad"));
        assert_eq!(without_time("12:03:01 INFO item=12"), "INFO item=12");
        assert_eq!(without_time("12:03:01id"), "12:03:01id");
    }
    #[test]
    fn diff_counts_only_hunk_changes() {
        let rows = " context\n".repeat(50);
        let s=digest(&format!("diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-old\n+new\n{rows}diff --git a/b b/b\n@@ -2 +2 @@\n+next")).unwrap();
        assert!(
            s.contains("2 files, +2 -1")
                && s.contains("L5 -old")
                && s.contains("L6 +new")
                && s.contains("L59 +next")
        );
    }
}
