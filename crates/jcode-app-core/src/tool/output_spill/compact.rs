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
    files: usize,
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
        let raw = raw.strip_suffix('\n').unwrap_or(raw);
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if self.previous == raw {
            self.repeats += 1;
        } else {
            self.flush_run();
            self.previous.clear();
            self.previous.push_str(raw);
            self.repeats = 1;
        }
        self.n += 1;
        let s = raw.trim_start();
        if s.starts_with("test result: ") {
            excerpt(&mut self.results, 1024, self.n, s);
            self.cargo += 1;
        } else if s.starts_with("error[")
            || s.starts_with("error:")
            || s.contains(" panicked at ")
            || (s.starts_with("test ") && s.ends_with(" ... FAILED"))
        {
            self.errors += 1;
            excerpt(&mut self.failures, 4096, self.n, raw);
            self.context = 2;
        } else if self.context > 0 {
            self.context -= 1;
            excerpt(&mut self.failures, 4096, self.n, raw);
        } else if s.starts_with("diff --git ") {
            self.files += 1;
            excerpt(&mut self.hints, 2048, self.n, raw);
        } else if s.starts_with("Compiling ")
            || s.starts_with("Checking ")
            || (s.starts_with("test ") && s.ends_with(" ... ok"))
        {
            self.cargo += 1;
        } else if s.starts_with("warning:") || s.starts_with("@@ ") {
            excerpt(&mut self.hints, 2048, self.n, raw);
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
        let kind = if self.cargo >= 8 || !self.results.is_empty() {
            "Build/test"
        } else if self.files > 0 {
            "Git diff"
        } else if self.repeated >= self.n / 2 {
            "Repeated output"
        } else {
            return None;
        };
        Some(format!(
            "{kind} highlights (original line numbers, {} error markers, {} diff headers, {} repeated lines)\n{}{}{}",
            self.errors, self.files, self.repeated, self.results, self.failures, self.hints
        ))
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
}
