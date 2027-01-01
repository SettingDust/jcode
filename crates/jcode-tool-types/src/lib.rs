#![deny(unsafe_code)]

mod changes;
pub mod failure;
pub mod recovery;

pub use changes::confirmed_line_changes;

#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub output: String,
    pub title: Option<String>,
    pub metadata: Option<serde_json::Value>,
    pub images: Vec<ToolImage>,
}

#[derive(Debug, Clone)]
pub struct ToolImage {
    pub media_type: String,
    pub data: String,
    pub label: Option<String>,
}

/// A returned tool invocation can still represent a failed or pending process.
/// Aggregates keep the most conservative result, independent of completion order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExecutionStatus {
    #[default]
    Succeeded,
    Unconfirmed,
    Failed,
}

pub fn requires_execution_receipt(name: &str) -> bool {
    matches!(
        resolve_tool_name(name),
        "bash" | "exec_command" | "batch" | "codemode" | "bg" | "terminal"
    )
}

impl ExecutionStatus {
    pub fn is_error(self) -> Option<bool> {
        match self {
            Self::Succeeded => Some(false),
            Self::Failed => Some(true),
            Self::Unconfirmed => None,
        }
    }
}

impl ToolOutput {
    pub fn with_execution_status(mut self, status: ExecutionStatus) -> Self {
        self.metadata.get_or_insert_with(|| serde_json::json!({}))["execution_status"] =
            match status {
                ExecutionStatus::Succeeded => "succeeded",
                ExecutionStatus::Failed => "failed",
                ExecutionStatus::Unconfirmed => "unconfirmed",
            }
            .into();
        self
    }

    /// Use only the producing tool's receipt. Stdout can contain arbitrary exit messages.
    pub fn execution_status(&self, name: &str) -> ExecutionStatus {
        use ExecutionStatus::*;
        let meta = self.metadata.as_ref().unwrap_or(&serde_json::Value::Null);
        if meta["background"] == true
            || meta["bash_outcome_unknown"] == true
            || meta["timeout_promoted"] == true
        {
            return Unconfirmed;
        }
        match resolve_tool_name(name) {
            "bash" | "exec_command" => match meta["exit_code"].as_i64() {
                Some(0) => Succeeded,
                Some(_) => Failed,
                None if meta["timed_out"] == true => Failed,
                None => Unconfirmed,
            },
            "batch" | "codemode" | "terminal" => match meta["execution_status"].as_str() {
                Some("succeeded") => Succeeded,
                Some("failed") => Failed,
                _ => Unconfirmed,
            },
            "bg" => {
                let status = |task: &serde_json::Value| match task["is_success"].as_bool() {
                    Some(true) => Succeeded,
                    Some(false) => Failed,
                    None => Unconfirmed,
                };
                match meta["tasks"].as_array() {
                    Some(tasks) => tasks.iter().map(status).max().unwrap_or(Unconfirmed),
                    None => status(&meta["task"]),
                }
            }
            _ => Succeeded,
        }
    }

    pub fn new(output: impl Into<String>) -> Self {
        Self {
            output: output.into(),
            title: None,
            metadata: None,
            images: Vec::new(),
        }
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn with_metadata(mut self, metadata: serde_json::Value) -> Self {
        self.metadata = Some(metadata);
        self
    }

    pub fn with_image(mut self, media_type: impl Into<String>, data: impl Into<String>) -> Self {
        self.images.push(ToolImage {
            media_type: media_type.into(),
            data: data.into(),
            label: None,
        });
        self
    }

    pub fn with_labeled_image(
        mut self,
        media_type: impl Into<String>,
        data: impl Into<String>,
        label: impl Into<String>,
    ) -> Self {
        self.images.push(ToolImage {
            media_type: media_type.into(),
            data: data.into(),
            label: Some(label.into()),
        });
        self
    }
}

/// A dispatched action has no authoritative result. It is not an ordinary
/// tool error: do not replay it or assume downstream work can proceed. A live
/// hosted agent can consume the uncertainty as a failed tool result.
pub struct UnknownToolOutcome {
    reason: String,
    // Keep partial tool data out of transport errors and diagnostic logs.
    partial: Option<ToolOutput>,
}

impl UnknownToolOutcome {
    /// Stable across serialized task failures and transport error chains.
    pub const MARKER: &'static str = "tool outcome unknown:";

    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            partial: None,
        }
    }

    pub fn with_partial(mut self, partial: ToolOutput) -> Self {
        self.partial = Some(partial);
        self
    }

    pub fn take_partial(&mut self) -> Option<ToolOutput> {
        self.partial.take()
    }
}

impl std::fmt::Debug for UnknownToolOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl std::fmt::Display for UnknownToolOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {} Verify the effects before repeating the tool.",
            Self::MARKER,
            self.reason
        )
    }
}
impl std::error::Error for UnknownToolOutcome {}

/// Resolve tool name aliases to their canonical internal names.
///
/// Providers can present tools with Claude Code aliases (e.g. `file_grep`,
/// `shell_exec`) or API namespace prefixes (e.g. `functions.bash`). Models can
/// repeat those names in sub-tool calls such as `batch`, while our registry
/// uses canonical internal names (`agentgrep`, `bash`). This mapping ensures
/// all of those forms resolve correctly.
///
/// This lives in `jcode-tool-types` (rather than the tool `Registry`) so that
/// low-level crates such as config can normalize tool names without depending
/// on the full tool subsystem.
pub fn resolve_tool_name(name: &str) -> &str {
    // Some function-calling APIs expose a recipient such as `functions.bash`.
    // Models occasionally preserve that transport namespace when constructing
    // a nested tool call, especially inside `batch`.
    let name = name.strip_prefix("functions.").unwrap_or(name);

    match name {
        "communicate" => "swarm",
        "task" | "task_runner" => "subagent",
        "shell" => "bash",
        "shell_exec" => "bash",
        "read_file" => "read",
        "file_read" => "read",
        "write_file" => "write",
        "file_write" => "write",
        "edit_file" => "edit",
        "file_edit" => "edit",
        // `multiedit` merged into `edit` (which accepts an `edits` array), and
        // `patch` merged into `apply_patch` (which accepts unified diffs).
        "multiedit" | "MultiEdit" | "multi_edit" => "edit",
        "patch" | "Patch" => "apply_patch",
        // The native grep tool was removed in favor of agentgrep, but models
        // still frequently call `grep` (and OAuth's `file_grep`). agentgrep's
        // grep mode accepts `pattern` as an alias for `query`, so these calls
        // work as-is.
        "grep" | "file_grep" => "agentgrep",
        "skill" | "Skill" => "skill_manage",
        "todoread" | "todowrite" | "timeline" | "todo_read" | "todo_write" | "todos" => "todo",
        // The Anthropic OAuth surface advertises PascalCase tool names and
        // reverse-maps them provider-side for top-level calls, but nested
        // `batch` subcall names bypass that mapping and resolve here (issue
        // #486). Keep these in sync with anthropic_map_tool_name_from_oauth.
        "Bash" => "bash",
        "Read" => "read",
        "Write" => "write",
        "Edit" => "edit",
        "Grep" => "agentgrep",
        "Agent" => "subagent",
        "ScheduleWakeup" => "schedule",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_tool_name;

    #[test]
    fn resolve_tool_name_strips_function_namespace_before_alias_resolution() {
        assert_eq!(resolve_tool_name("functions.bash"), "bash");
        assert_eq!(resolve_tool_name("functions.shell_exec"), "bash");
        assert_eq!(resolve_tool_name("functions.file_grep"), "agentgrep");
    }

    #[test]
    fn resolve_tool_name_does_not_strip_unrecognized_namespaces() {
        assert_eq!(
            resolve_tool_name("mcp.functions.bash"),
            "mcp.functions.bash"
        );
    }

    #[test]
    fn resolve_tool_name_maps_pascalcase_oauth_aliases() {
        // Anthropic OAuth advertises PascalCase names; batch subcalls resolve
        // through here rather than the provider-side reverse map (issue #486).
        assert_eq!(resolve_tool_name("Read"), "read");
        assert_eq!(resolve_tool_name("Bash"), "bash");
        assert_eq!(resolve_tool_name("Write"), "write");
        assert_eq!(resolve_tool_name("Edit"), "edit");
        assert_eq!(resolve_tool_name("multiedit"), "edit");
        assert_eq!(resolve_tool_name("MultiEdit"), "edit");
        assert_eq!(resolve_tool_name("patch"), "apply_patch");
        assert_eq!(resolve_tool_name("Grep"), "agentgrep");
        assert_eq!(resolve_tool_name("Agent"), "subagent");
        assert_eq!(resolve_tool_name("ScheduleWakeup"), "schedule");
        assert_eq!(resolve_tool_name("Skill"), "skill_manage");
        assert_eq!(resolve_tool_name("functions.Read"), "read");
    }
}
