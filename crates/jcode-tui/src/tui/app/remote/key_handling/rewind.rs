use super::*;

pub(super) async fn handle_remote_rewind_command(
    app: &mut App,
    remote: &mut RemoteConnection,
    trimmed: &str,
) -> Result<bool> {
    if trimmed == "/rewind undo" {
        remote.rewind_undo().await?;
        app.pending_remote_rewind_notice = Some(PendingRemoteRewindNotice {
            undo: true,
            message_index: None,
            changed_messages: 0,
        });
        app.set_status_notice("Undoing rewind...");
        return Ok(true);
    }

    Ok(app.tree_slash(trimmed))
}
