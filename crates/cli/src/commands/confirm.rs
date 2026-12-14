use std::process::ExitCode;

use anyhow::Result;
use keyp_core::Mode;

use crate::session;

#[derive(clap::Args)]
pub struct Args {
    /// Leave out to see the current setting
    state: Option<State>,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum State {
    On,
    Off,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let mut vault = session::open()?;
    if let Some(state) = args.state {
        vault.set_prompt(matches!(state, State::On))?;
    }
    let status = if vault.mode() == Mode::Passphrase {
        "keyp never asks with a passphrase vault."
    } else if !cfg!(any(target_os = "macos", windows)) {
        "keyp cannot ask on this system."
    } else if vault.prompts() {
        "On: keyp asks for Touch ID or your password before a key is revealed."
    } else {
        "Off: keyp does not ask, so any program running as you can reveal your keys."
    };
    println!("{status}");
    Ok(ExitCode::SUCCESS)
}
