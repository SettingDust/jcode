use super::{GrepArgs, Path, ToolContext, render_grep_output};
use ::agentgrep::search::GrepResult;

const MATCH_PREFIX: &str = "      - @ ";

pub(super) fn render_grep(
    result: &GrepResult,
    args: &GrepArgs,
    max_regions: Option<usize>,
    root: &Path,
    ctx: &ToolContext,
) -> String {
    let rendered = render_grep_output(result, args, max_regions);
    if args.paths_only || result.files.is_empty() {
        return rendered;
    }

    // The renderer applies both global and per-file caps. Only inspect its
    // visible file blocks, in result order, never paths parsed from output.
    let mut lines: Vec<_> = rendered.split('\n').map(str::to_owned).collect();
    let mut cursor = result.query.split('\n').count() + 1;
    let single_file = root.is_file();
    for file in &result.files {
        if !lines.get(cursor).is_some_and(String::is_empty)
            || lines.get(cursor + 1) != Some(&file.path)
        {
            break;
        }
        cursor += 2;
        let start = cursor;
        while lines.get(cursor).is_some_and(|line| !line.is_empty()) {
            cursor += 1;
        }
        if file.path_bytes.is_some() {
            continue;
        }
        let path = if single_file {
            root.to_owned()
        } else {
            root.join(&file.path)
        };
        if let Ok(path) = std::path::absolute(path) {
            annotate_matches(&mut lines[start..cursor], &path, &ctx.session_id);
        }
    }
    lines.join("\n")
}

fn annotate_matches(lines: &mut [String], path: &Path, session: &str) {
    let mut rows: Vec<_> = lines
        .iter()
        .enumerate()
        .filter_map(|(row, line)| {
            let (number, _) = line.strip_prefix(MATCH_PREFIX)?.split_once(' ')?;
            Some((number.parse::<usize>().ok()?.checked_sub(1)?, row))
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    if text.contains('\0') {
        return;
    }

    // Match groups can reorder lines. Walk the source once, excluding stale
    // results and compacted previews rather than binding them to unseen text.
    rows.sort_unstable();
    let mut source = text.lines().enumerate().peekable();
    rows.retain(|&(index, row)| {
        while source.peek().is_some_and(|(i, _)| *i < index) {
            source.next();
        }
        source.peek().is_some_and(|&(i, original)| {
            i == index
                && lines[row][MATCH_PREFIX.len()..]
                    .split_once(' ')
                    .is_some_and(|(_, shown)| shown == original)
        })
    });
    if rows.is_empty() {
        return;
    }
    let indices: Vec<_> = rows.iter().map(|&(index, _)| index).collect();
    let anchors = crate::tool::hashline::serve_many(session, path, &text, &indices);
    for ((index, row), anchor) in rows.into_iter().zip(anchors) {
        if !anchor.is_empty() {
            let number = index + 1;
            let start = MATCH_PREFIX.len();
            lines[row].replace_range(
                start..start + number.to_string().len() + 1,
                &format!("{anchor}:{number}|"),
            );
        }
    }
}
