use std::io::{Read, Write};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Result;
use keyp_core::{Zeroizing, clipboard};

#[derive(clap::Args)]
pub struct Args {
    #[arg(long)]
    clear_after: u64,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let mut value = Zeroizing::new(String::new());
    std::io::stdin().read_to_string(&mut value)?;
    let ttl = Duration::from_secs(args.clear_after);
    Ok(match clipboard::hold(&value, ttl, || reply("ok")) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // stderr is null here; `keyp copy` reports what it reads from stdout
            reply(&error.to_string());
            ExitCode::FAILURE
        }
    })
}

fn reply(line: &str) {
    let mut out = std::io::stdout();
    // `keyp copy` exits after the first line, so a later write may fail
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}
