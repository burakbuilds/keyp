use std::process::ExitCode;

use anyhow::{Result, bail};
use keyp_core::presets::Preset;
use keyp_core::{Auth, Target, validate_env};

use super::add::Settings;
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
    let preset = settings.preset()?;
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
