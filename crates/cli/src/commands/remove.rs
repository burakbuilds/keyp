use std::io::{IsTerminal, stdin};
use std::process::ExitCode;

use anyhow::{Result, bail};

use crate::session;

#[derive(clap::Args)]
pub struct Args {
    /// Names of the keys
    #[arg(required = true)]
    names: Vec<String>,
    /// Delete without asking
    #[arg(short, long)]
    yes: bool,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let Args { mut names, yes } = args;
    if !yes && !stdin().is_terminal() {
        bail!("pass -y to delete without a terminal");
    }
    names.sort();
    names.dedup();
    let mut vault = session::open()?;
    for name in &names {
        vault.get(name)?;
    }
    if !yes {
        eprint!("Delete {}? [y/N] ", names.join(", "));
        let mut answer = String::new();
        stdin().read_line(&mut answer)?;
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            bail!("nothing was deleted");
        }
    }
    for name in &names {
        vault.remove(name)?;
        eprintln!("Deleted {name}");
    }
    Ok(ExitCode::SUCCESS)
}
