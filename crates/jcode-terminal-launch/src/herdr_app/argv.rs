use crate::{RUNTIME_ENV_VARS, TerminalCommand};
use std::path::Path;

fn runtime(command: &TerminalCommand) -> impl Iterator<Item = (&str, &str)> {
    command
        .runtime_env
        .iter()
        .filter(|(key, _)| RUNTIME_ENV_VARS.contains(&key.as_str()))
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .chain(command.fresh_spawn.then_some(("JCODE_FRESH_SPAWN", "1")))
}

#[cfg(unix)]
pub(super) fn worker_argv(command: &TerminalCommand, cwd: &Path) -> Vec<String> {
    let mut argv = vec![
        "sh".into(),
        "-c".into(),
        r#"unset CDPATH JCODE_API_SOCKET JCODE_NO_AUTO_UPDATE
cd -- "$1" || exit 1
shift
while [ "$1" != -- ]; do export "$1" || exit 1; shift; done
shift
exec "$@""#
            .into(),
        "herdr-worker".into(),
        cwd.to_string_lossy().into_owned(),
    ];
    argv.extend(runtime(command).map(|(key, value)| format!("{key}={value}")));
    argv.push("--".into());
    argv.push(command.program.to_string_lossy().into_owned());
    argv.extend_from_slice(&command.args);
    argv
}

#[cfg(not(unix))]
pub(super) fn worker_argv(command: &TerminalCommand, cwd: &Path) -> Vec<String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    // PowerShell also treats typographic apostrophes as string delimiters.
    fn literal(value: &str) -> String {
        format!(
            "([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}')))",
            STANDARD.encode(value)
        )
    }
    // Windows PowerShell's native binder drops empty arguments. Build the
    // CRT command line explicitly, doubling backslashes before each quote.
    fn quoted(arg: &str) -> String {
        let mut out = String::from("\"");
        let mut slashes = 0;
        for ch in arg.chars() {
            if ch == '\\' {
                slashes += 1;
                continue;
            }
            if ch == '"' {
                slashes = slashes * 2 + 1;
            }
            out.extend(std::iter::repeat_n('\\', slashes));
            slashes = 0;
            out.push(ch);
        }
        out.extend(std::iter::repeat_n('\\', slashes * 2));
        out.push('"');
        out
    }
    let mut script = format!(
        "$ErrorActionPreference='Stop';Set-Location -LiteralPath {};\
        $env:JCODE_API_SOCKET=$null;$env:JCODE_NO_AUTO_UPDATE=$null;",
        literal(&cwd.to_string_lossy())
    );
    for (key, value) in runtime(command) {
        script.push_str(&format!("$env:{key}={};", literal(value)));
    }
    let args = command
        .args
        .iter()
        .map(|arg| quoted(arg))
        .collect::<Vec<_>>()
        .join(" ");
    // Inherit the console handles directly so the worker keeps its TTY.
    script.push_str(&format!(
        "$s=New-Object System.Diagnostics.ProcessStartInfo;\
        $s.UseShellExecute=$false;$s.WorkingDirectory=$PWD.ProviderPath;\
        $s.FileName={};$s.Arguments={};\
        $p=[System.Diagnostics.Process]::Start($s);$p.WaitForExit();exit $p.ExitCode",
        literal(&command.program.to_string_lossy()),
        literal(&args)
    ));
    let encoded = STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    vec![
        "powershell.exe".into(),
        "-NoProfile".into(),
        "-EncodedCommand".into(),
        encoded,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_runtime_and_preserves_explicit_overrides() {
        let mut command = TerminalCommand::new("jcode", vec![]);
        command.runtime_env = vec![
            ("PATH".into(), "bad".into()),
            ("JCODE_API_SOCKET".into(), "new".into()),
            ("JCODE_NO_AUTO_UPDATE".into(), "1".into()),
        ];
        assert_eq!(
            runtime(&command).collect::<Vec<_>>(),
            [("JCODE_API_SOCKET", "new"), ("JCODE_NO_AUTO_UPDATE", "1")]
        );
    }

    #[test]
    fn launches_in_requested_directory_with_clean_environment() {
        let cwd = std::env::current_dir().unwrap();
        let cwd = cwd.parent().unwrap_or(&cwd);
        #[cfg(unix)]
        let command = TerminalCommand::new("sh", vec!["-c".into(), r#"test "$PWD" = "$1" && test "$2" = "$JCODE_HOME" && test "$JCODE_FRESH_SPAWN" = 1 && test -z "${JCODE_API_SOCKET+x}${JCODE_NO_AUTO_UPDATE+x}" && exit 42"#.into(), "probe".into(), cwd.display().to_string()]);
        #[cfg(not(unix))]
        let command = TerminalCommand::new("powershell.exe", vec!["-NoProfile".into(), "-Command".into(), r#"if ($PWD.Path -eq $env:EXPECTED_DIR -and $env:JCODE_HOME -eq $env:EXPECTED_ARG -and $env:JCODE_FRESH_SPAWN -eq '1' -and !$env:JCODE_API_SOCKET -and !$env:JCODE_NO_AUTO_UPDATE) { exit 42 }"#.into()]);
        let value = "it's ’ $x & [a] 🧪";
        let mut command = command
            .fresh_spawn()
            .runtime_env(vec![("JCODE_HOME".into(), value.into())]);
        if cfg!(unix) {
            command.args.push(value.into());
        }
        let argv = worker_argv(&command, cwd);
        let status = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .env("EXPECTED_DIR", cwd)
            .env("EXPECTED_ARG", value)
            .env("JCODE_API_SOCKET", "old")
            .env("JCODE_NO_AUTO_UPDATE", "old")
            .env_remove("JCODE_FRESH_SPAWN")
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(42));
    }
}
