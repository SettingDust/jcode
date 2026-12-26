use crate::tool::hashline;
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Operation {
    op: String,
    anchor_start: Option<String>,
    anchor_end: Option<String>,
    anchor_after: Option<String>,
    lines: Option<Vec<String>>,
    pattern: Option<String>,
    replacement: Option<String>,
    flags: Option<String>,
}

struct Change {
    start: usize,
    end: usize, // exclusive
    text: String,
}

fn sed_template(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if chars.peek().is_some_and(char::is_ascii_digit) => {
                out.push_str("${");
                while let Some(digit) = chars.next_if(char::is_ascii_digit) {
                    out.push(digit);
                }
                out.push('}');
            }
            '\\' if matches!(chars.peek(), Some('&' | '\\')) => out.push(chars.next().unwrap()),
            '$' if chars.next_if_eq(&'&').is_some() => out.push_str("${0}"),
            '$' if chars.peek().is_some_and(char::is_ascii_digit) => {
                out.push_str("${");
                while let Some(digit) = chars.next_if(char::is_ascii_digit) {
                    out.push(digit);
                }
                out.push('}');
            }
            '$' => {
                chars.next_if_eq(&'$');
                out.push_str("$$");
            }
            '&' => out.push_str("${0}"),
            _ => out.push(ch),
        }
    }
    out
}

fn ending(line: &str) -> &'static str {
    if line.ends_with("\r\n") {
        "\r\n"
    } else if line.ends_with('\n') {
        "\n"
    } else {
        ""
    }
}

impl Operation {
    fn plan(
        &self,
        session: &str,
        path: &Path,
        text: &str,
        rows: &[&str],
        warnings: &mut Vec<String>,
    ) -> Result<Change> {
        let insert = self.op == "ins";
        let sed = self.op == "sed";
        let needs_lines = insert || self.op == "replace";
        ensure!(
            needs_lines || sed || self.op == "del",
            "[E_BAD_SHAPE] unknown op {}",
            self.op
        );
        for (field, ignored) in [
            ("anchor_start", insert && self.anchor_start.is_some()),
            ("anchor_end", insert && self.anchor_end.is_some()),
            ("anchor_after", !insert && self.anchor_after.is_some()),
            ("lines", !needs_lines && self.lines.is_some()),
            ("pattern", !sed && self.pattern.is_some()),
            ("replacement", !sed && self.replacement.is_some()),
            ("flags", !sed && self.flags.is_some()),
        ] {
            if ignored {
                warnings.push(format!("{} ignored {field}", self.op));
            }
        }
        let (start, end) = if insert {
            let after = self
                .anchor_after
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("[E_BAD_SHAPE] ins requires anchor_after"))?;
            let anchor = if let Some((key, hint)) = after.split_once(':')
                && key.parse::<usize>().is_err()
                && hint.parse::<usize>().is_err()
            {
                warnings.push("[E_BAD_REF] using only anchor from pasted anchor_after".into());
                key
            } else {
                after
            };
            let index = hashline::resolve(session, path, text, anchor)? + 1;
            (index, index)
        } else {
            let first = self.anchor_start.as_deref().ok_or_else(|| {
                anyhow::anyhow!("[E_BAD_SHAPE] {} requires anchor_start", self.op)
            })?;
            if let Some(last) = &self.anchor_end {
                let range = hashline::resolve_range(session, path, text, first, last)?;
                ensure!(!range.is_empty(), "[E_BAD_SHAPE] reversed range");
                (*range.start(), *range.end() + 1)
            } else {
                let index = hashline::resolve(session, path, text, first)?;
                (index, index + 1)
            }
        };
        ensure!(end <= rows.len(), "[E_STALE] anchor outside file");
        let mut output = String::new();
        if sed {
            let (Some(pattern), Some(replacement)) = (&self.pattern, &self.replacement) else {
                bail!("[E_BAD_SHAPE] sed requires pattern and replacement")
            };
            let flags = self.flags.as_deref().unwrap_or_default();
            ensure!(
                flags.chars().all(|c| "gims".contains(c)) && !replacement.contains(['\r', '\n']),
                "[E_BAD_SHAPE] sed accepts gims flags and a single-line replacement"
            );
            let regex = regex::RegexBuilder::new(pattern)
                .case_insensitive(flags.contains('i'))
                .multi_line(flags.contains('m'))
                .dot_matches_new_line(flags.contains('s'))
                .build()?;
            let template = sed_template(replacement);
            for row in &rows[start..end] {
                let suffix = ending(row);
                output.push_str(&regex.replacen(
                    &row[..row.len() - suffix.len()],
                    usize::from(!flags.contains('g')),
                    template.as_str(),
                ));
                output.push_str(suffix);
            }
        } else if needs_lines {
            let lines = self
                .lines
                .as_ref()
                .filter(|lines| !lines.is_empty())
                .ok_or_else(|| {
                    anyhow::anyhow!("[E_BAD_SHAPE] {} requires nonempty lines", self.op)
                })?;
            let suffix = ending(rows[end - 1]);
            let eol = if !suffix.is_empty() {
                suffix
            } else if text.contains("\r\n") {
                "\r\n"
            } else {
                "\n"
            };
            if insert && suffix.is_empty() {
                output.push_str(eol);
            }
            for (i, line) in lines.iter().enumerate() {
                if i > 0 {
                    output.push_str(eol);
                }
                output.push_str(&line.replace("\r\n", "\n").replace('\n', eol));
            }
            if suffix.is_empty()
                && lines
                    .last()
                    .is_some_and(|line| line.is_empty() || line.ends_with('\n'))
            {
                output.push_str(eol);
            } else {
                output.push_str(suffix);
            }
        }
        Ok(Change {
            start,
            end,
            text: output,
        })
    }
}

pub(crate) fn apply(
    session: &str,
    path: &Path,
    text: &str,
    ops: &[Operation],
    warnings: &mut Vec<String>,
) -> Result<String> {
    ensure!(!ops.is_empty(), "[E_BAD_SHAPE] empty edits");
    let absolute = std::path::absolute(path)?;
    let path = absolute.as_path();
    let rows: Vec<_> = text.split_inclusive('\n').collect();
    let mut changes = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        changes.push(
            op.plan(session, path, text, &rows, warnings)
                .map_err(|error| {
                    anyhow::anyhow!(
                        "[E_BATCH_ABORT] {} edit {}: {error:#}",
                        path.display(),
                        i + 1
                    )
                })?,
        );
    }
    // Stable sort keeps multiple insertions at the same boundary in request order.
    changes.sort_by_key(|change| (change.start, change.end));
    let mut output = String::new();
    let mut cursor = 0;
    for change in changes {
        ensure!(
            change.start >= cursor,
            "[E_BATCH_ABORT] [E_BATCH_CONFLICT] overlap at line {}",
            change.start + 1
        );
        output.extend(rows[cursor..change.start].iter().copied());
        output.push_str(&change.text);
        cursor = change.end;
    }
    output.extend(rows[cursor..].iter().copied());
    Ok(output)
}

pub(crate) fn append_anchors(body: &mut String, session: &str, path: &Path, old: &str, new: &str) {
    use similar::{ChangeTag, TextDiff};
    use std::fmt::Write;
    let Ok(path) = std::path::absolute(path) else {
        return;
    };
    let diff = TextDiff::from_lines(old, new);
    let mut indices = std::collections::BTreeSet::new();
    for change in diff.iter_all_changes() {
        if change.tag() == ChangeTag::Insert
            && let Some(index) = change.new_index()
        {
            indices.insert(index);
            if indices.len() == 40 {
                break;
            }
        }
    }
    if indices.is_empty()
        && let Some(op) = diff
            .ops()
            .iter()
            .find(|op| op.tag() != similar::DiffTag::Equal)
    {
        let index = op.new_range().start;
        indices.insert(index.saturating_sub(1));
        indices.insert(index);
    }
    let shown: Vec<_> = new
        .lines()
        .enumerate()
        .filter(|(i, line)| indices.contains(i) && line.len() <= 1024)
        .collect();
    let indices: Vec<_> = shown.iter().map(|(i, _)| *i).collect();
    if !indices.is_empty() {
        for (anchor, (index, line)) in hashline::serve_many(session, &path, new, &indices)
            .into_iter()
            .zip(shown)
        {
            if anchor.is_empty() {
                continue;
            }
            let _ = write!(body, "\n{anchor}:{}|{line}", index + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn original_coordinates_preserve_endings_and_reject_interior_insertions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        let text = "aaa\r\nbbb\r\nccc";
        let keys = hashline::serve_many("batch", &path, text, &[0, 1, 2]);
        let run = |index: usize| {
            let ops:Vec<Operation>=serde_json::from_value(json!([
                {"op":"ins","anchor_after":keys[index],"lines":["new",""]},
                {"op":"replace","anchor_start":keys[0],"anchor_end":keys[1],"lines":["one"]},
                {"op":"sed","anchor_start":keys[2],"pattern":"(C)","replacement":r"\1$1&$&","flags":"ig"}
            ])).unwrap();
            apply("batch", &path, text, &ops, &mut Vec::new())
        };
        assert!(run(0).unwrap_err().to_string().contains("E_BATCH_CONFLICT"));
        assert_eq!(run(1).unwrap(), "one\r\nnew\r\n\r\ncccccccccccc");
    }
}
