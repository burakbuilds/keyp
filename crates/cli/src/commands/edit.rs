use std::io::IsTerminal;
use std::process::ExitCode;

use anyhow::{Result, bail};
use keyp_core::presets::{self, Preset};
use keyp_core::{Auth, Target, validate_env};

use super::add::{Settings, guard};
use crate::session;

#[derive(clap::Args)]
pub struct Args {
    /// Name of the key
    name: String,
    /// Replace the value as well as the given settings
    #[arg(long)]
    value: bool,
    /// Replace the value with one read from stdin
    #[arg(long)]
    stdin: bool,
    #[command(flatten)]
    settings: Settings,
    /// Send the key as `Authorization: Bearer`
    #[arg(long, conflicts_with = "header")]
    bearer: bool,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let mut vault = session::open()?;
    let current = vault.get(&args.name)?;
    let settings = &args.settings;
    // A new address of a known provider brings that provider's settings with it.
    let preset = settings.preset()?.or_else(|| {
        let found = settings.url.as_deref().and_then(presets::at_root)?;
        let now = current
            .target
            .as_ref()
            .and_then(|t| presets::at(&t.base_url));
        now.is_none_or(|now| now.name != found.name)
            .then_some(found)
    });
    let env = settings
        .env
        .clone()
        .or_else(|| preset.map(|preset| preset.env.to_owned()));
    if let Some(env) = &env {
        validate_env(env)?;
    }
    let retarget = |current: &Option<Target>| {
        let base = preset.map(Preset::target).or_else(|| current.clone());
        let mut target = settings.target(base);
        if args.bearer
            && let Some(target) = &mut target
        {
            target.auth = Auth::Bearer;
        }
        target
    };
    let target = retarget(&current.target);
    settings.check(target.as_ref())?;
    if args.bearer && target.is_none() {
        bail!("--bearer needs --url or --preset");
    }

    let rotate = args.value || args.stdin || !(settings.any() || args.bearer);
    let value = rotate
        .then(|| {
            session::read_secret(
                &format!("Paste the new key for {}: ", args.name),
                args.stdin,
            )
        })
        .transpose()?;
    if rotate || preset.is_some() || settings.url.is_some() {
        let key = value.as_ref().unwrap_or(&current.value);
        let interactive = !args.stdin && std::io::stdin().is_terminal();
        guard(&args.name, key.expose(), target.as_ref(), interactive)?;
    }
    vault.update(&args.name, |entry| {
        if let Some(value) = value {
            entry.value = value;
        }
        if let Some(env) = env {
            entry.env = env;
        }
        entry.target = retarget(&entry.target);
    })?;
    eprintln!("Updated {}", args.name);
    Ok(ExitCode::SUCCESS)
}
