use std::ffi::OsStr;
use std::process::{ExitCode, ExitStatus};

use anyhow::{Context, Result};
use tokio::process::Command;

use crate::session;

pub fn program(name: impl AsRef<OsStr>) -> Command {
    // Windows only finds `.exe` files by itself; tools such as pnpm are `.cmd` files.
    #[cfg(windows)]
    if let Ok(path) = which::which(name.as_ref()) {
        return Command::new(path);
    }
    Command::new(name)
}

/// Runs the command and returns its status. keyp has to outlive it: a terminal
/// Ctrl-C reaches both processes, and only the command gets to act on it.
pub async fn supervise(mut command: Command) -> Result<ExitStatus> {
    command.env_remove(session::PASSPHRASE_ENV);
    let program = command
        .as_std()
        .get_program()
        .to_string_lossy()
        .into_owned();

    #[cfg(unix)]
    let (_interrupt, mut terminate) = {
        use tokio::signal::unix::{SignalKind, signal};
        (
            signal(SignalKind::interrupt())?,
            signal(SignalKind::terminate())?,
        )
    };
    #[cfg(windows)]
    let _interrupts = (
        tokio::signal::windows::ctrl_c()?,
        tokio::signal::windows::ctrl_break()?,
    );

    let mut child = command
        .spawn()
        .with_context(|| format!("could not run {program}"))?;

    #[cfg(unix)]
    let status = loop {
        tokio::select! {
            status = child.wait() => break status?,
            _ = terminate.recv() => {
                if let Some(pid) = child.id() {
                    // SAFETY: kill touches no memory, and the child is not reaped yet.
                    unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
                }
            }
        }
    };
    #[cfg(not(unix))]
    let status = child.wait().await?;

    Ok(status)
}

pub fn exit_code(status: ExitStatus) -> ExitCode {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return ExitCode::from(128 + signal as u8);
    }
    let code = status.code().unwrap_or(1);
    // Windows exit codes are 32 bits wide, more than `ExitCode` can carry.
    u8::try_from(code).map_or_else(|_| std::process::exit(code), ExitCode::from)
}
