//! Copying through a detached copy of this program, so the clipboard is still cleared on time
//! when the window is closed right after copying.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use keyp_core::{Secret, Zeroizing};

pub const HELPER_ARG: &str = "--hold-clipboard";
pub const CLEAR_AFTER: Duration = Duration::from_secs(30);

pub fn copy(value: &Secret) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("Could not copy: {error}");
    let mut command = Command::new(std::env::current_exe().map_err(failed)?);
    command
        .arg(HELPER_ARG)
        .env_remove("KEYP_PASSPHRASE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    {
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        std::os::windows::process::CommandExt::creation_flags(
            &mut command,
            DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP,
        );
    }
    let mut child = command.spawn().map_err(failed)?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("Could not copy: the clipboard helper has no pipes".into());
    };
    stdin.write_all(value.expose().as_bytes()).map_err(failed)?;
    drop(stdin);
    let mut answer = String::new();
    BufReader::new(stdout)
        .read_line(&mut answer)
        .map_err(failed)?;
    std::thread::spawn(move || child.wait());
    match answer.trim_end() {
        "ok" => Ok(()),
        "" => Err("Could not copy: the clipboard helper stopped".into()),
        reason => Err(format!("Could not copy: {reason}")),
    }
}

pub fn helper() -> ExitCode {
    let mut value = Zeroizing::new(String::new());
    if std::io::stdin().read_to_string(&mut value).is_err() {
        return ExitCode::FAILURE;
    }
    let answer = |line: &str| {
        // The window stops listening after the first line.
        let mut stdout = std::io::stdout();
        let _ = writeln!(stdout, "{line}").and_then(|()| stdout.flush());
    };
    match keyp_core::clipboard::hold(&value, CLEAR_AFTER, || answer("ok")) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            answer(&error.to_string());
            ExitCode::FAILURE
        }
    }
}
