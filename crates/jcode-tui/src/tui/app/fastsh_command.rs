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
                Ok(()) => DisplayMessage::system("Opening fastsh dashboard in your default browser…".to_string()),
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
    let url = format!("http://127.0.0.1:{PORT}/");
    if !dashboard_ready()? {
        let path = crate::tool::fastsh_path()
            .ok_or("fastsh.exe not found in ~/.local/bin or PATH.")?;
        dashboard_command(&path)
            .spawn()
            .map_err(|error| format!("Could not start fastsh ui: {error}"))?;
        let mut ready = false;
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(25));
            if dashboard_ready()? {
                ready = true;
                break;
            }
        }
        if !ready {
            return Err(format!("fastsh did not become ready at {url}"));
        }
    }
    super::helpers::open_path_or_url_detached(&url)
        .map_err(|error| format!("Open {url} manually: {error}"))
}

#[cfg(any(windows, test))]
const PORT: u16 = 43871;

#[cfg(windows)]
fn dashboard_ready() -> Result<bool, String> {
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;
    let addr = SocketAddr::from(([127, 0, 0, 1], PORT));
    let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(75)) else {
        return Ok(false);
    };
    stream.set_read_timeout(Some(Duration::from_millis(200))).map_err(|e| e.to_string())?;
    check_dashboard(stream).map_err(|e| format!("Cannot verify fastsh at {addr}: {e}"))
}

#[cfg(windows)]
fn check_dashboard(mut stream: std::net::TcpStream) -> std::io::Result<bool> {
    use std::io::{Read, Write};
    write!(stream, "GET / HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nConnection: close\r\n\r\n")?;
    let mut prefix = [0; 1024];
    stream.read_exact(&mut prefix)?;
    if is_dashboard(&prefix) {
        Ok(true)
    } else {
        Err(std::io::Error::other("port occupied by another service"))
    }
}

#[cfg(any(windows, test))]
fn dashboard_command(path: &std::path::Path) -> std::process::Command {
    use std::process::{Command, Stdio};
    let mut command = Command::new(path);
    command
        .args(["ui", "--no-open", "--port"])
        .arg(PORT.to_string())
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
fn fastsh_dashboard_identifies_service() {
    assert!(is_dashboard(b"HTTP/1.1 200 OK\r\n\r\n<title>fastsh</title>"));
    assert!(!is_dashboard(b"HTTP/1.1 200 OK\r\n\r\n<title>other</title>"));
}

#[cfg(any(windows, test))]
fn is_dashboard(prefix: &[u8]) -> bool {
    prefix.starts_with(b"HTTP/1.1 200 ") && String::from_utf8_lossy(prefix).contains("<title>fastsh</title>")
}

#[test]
fn fastsh_dashboard_uses_fixed_port_without_auto_open() {
    let path = std::path::Path::new("local bin/fastsh.exe");
    let command = dashboard_command(path);
    assert_eq!(command.get_program(), path.as_os_str());
    assert!(command.get_args().eq(["ui", "--no-open", "--port", "43871"].map(std::ffi::OsStr::new)));
}

#[test]
fn fastsh_dashboard_registered_as_client_command() {
    assert!(super::registered_command_names().any(|name| name == "/fastsh"));
    assert!(super::commands_dispatch::ssh_presentation_command("/fastsh"));
    assert!(!super::commands_dispatch::ssh_presentation_command("/fastshell"));
}
