use std::io::{BufRead, BufReader, Write};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{Context, Result, bail};

use crate::session;

#[derive(clap::Args)]
pub struct Args {
    /// Name of the key
    name: String,
    /// Seconds until the clipboard is cleared
    #[arg(
        long,
        value_name = "SECONDS",
        default_value_t = 30,
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    clear_after: u64,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let vault = session::open()?;
    let entry = vault.get(&args.name)?;
    vault.authorize(&format!("copy {}", entry.name))?;
    hand_over(entry.value.expose(), args.clear_after)?;
    eprintln!(
        "Copied {}; the clipboard is cleared in {}s",
        entry.name, args.clear_after
    );
    Ok(ExitCode::SUCCESS)
}

/// Gives the value to a detached process that outlives this one and clears the clipboard.
fn hand_over(value: &str, clear_after: u64) -> Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("__clipboard")
        .arg(format!("--clear-after={clear_after}"))
        .env_remove(session::PASSPHRASE_ENV)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    detach(&mut command);
    let mut helper = command
        .spawn()
        .context("could not start the clipboard helper")?;
    // dropping the handle at the end of the statement is the helper's end of input
    helper
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(value.as_bytes())?;
    let mut reply = String::new();
    BufReader::new(helper.stdout.take().expect("stdout is piped")).read_line(&mut reply)?;
    match reply.trim_end() {
        "ok" => Ok(()),
        "" => bail!("the clipboard helper exited unexpectedly"),
        error => bail!("{error}"),
    }
}

#[cfg(unix)]
fn detach(command: &mut Command) {
    std::os::unix::process::CommandExt::process_group(command, 0);
}

#[cfg(windows)]
fn detach(command: &mut Command) {
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    std::os::windows::process::CommandExt::creation_flags(
        command,
        DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP,
    );
}
