use super::{App, DisplayMessage};

impl App {
    pub(super) fn handle_fastsh_command(&mut self, input: &str) -> bool {
        if input.split_whitespace().next() != Some("/fastsh") {
            return false;
        }
        let message = if input.trim() != "/fastsh" {
            DisplayMessage::system("Usage: /fastsh".to_string())
        } else {
            match launch_dashboard() {
                Ok(()) => DisplayMessage::system("Starting local fastsh dashboard…".to_string()),
                Err(error) => DisplayMessage::error(error),
            }
        };
        self.push_display_message(message);
        true
    }
}

#[cfg(not(windows))]
fn launch_dashboard() -> Result<(), String> {
    Err("/fastsh requires a Windows client.".to_string())
}

#[cfg(windows)]
fn launch_dashboard() -> Result<(), String> {
    let path = crate::tool::fastsh_path()
        .ok_or("fastsh.exe not found in ~/.local/bin or PATH.")?;
    dashboard_command(&path)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not start fastsh ui: {error}"))
}

#[cfg(any(windows, test))]
fn dashboard_command(path: &std::path::Path) -> std::process::Command {
    use std::process::{Command, Stdio};
    let mut command = Command::new(path);
    command
        .arg("ui")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    command
}

#[test]
fn fastsh_dashboard_uses_ui_without_shell_or_extra_arguments() {
    let path = std::path::Path::new("local bin/fastsh.exe");
    let command = dashboard_command(path);
    assert_eq!(command.get_program(), path.as_os_str());
    assert!(command.get_args().eq([std::ffi::OsStr::new("ui")]));
}

#[test]
fn fastsh_dashboard_registered_as_client_command() {
    assert!(super::registered_command_names().any(|name| name == "/fastsh"));
    assert!(super::commands_dispatch::ssh_presentation_command("/fastsh"));
    assert!(!super::commands_dispatch::ssh_presentation_command("/fastshell"));
}
