use std::process::ExitCode;

use anyhow::Result;

use crate::session;

#[derive(clap::Args)]
pub struct Args {
    /// Protect the vault with a passphrase instead of the system keychain
    #[arg(long)]
    passphrase: bool,
}

pub fn run(args: Args) -> Result<ExitCode> {
    session::create(args.passphrase || session::passphrase_from_env().is_some())?;
    Ok(ExitCode::SUCCESS)
}
