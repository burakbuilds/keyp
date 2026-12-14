use std::io::Write;
use std::process::ExitCode;

use anyhow::Result;

use crate::session;

#[derive(clap::Args)]
pub struct Args {
    /// Name of the key
    name: String,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let vault = session::open()?;
    let entry = vault.get(&args.name)?;
    vault.authorize(&format!("reveal {}", entry.name))?;
    writeln!(std::io::stdout(), "{}", entry.value.expose())?;
    Ok(ExitCode::SUCCESS)
}
