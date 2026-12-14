use std::io::Write;
use std::process::ExitCode;

use anyhow::Result;
use keyp_core::{Target, Vault, now};
use serde_json::json;
use url::Position;

use crate::session;

#[derive(clap::Args)]
pub struct Args {
    /// Print JSON; values are never included
    #[arg(long)]
    json: bool,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let vault = session::open()?;
    if args.json {
        print_json(&vault)?;
    } else {
        print_table(&vault)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn print_json(vault: &Vault) -> Result<()> {
    let keys: Vec<_> = vault
        .entries()
        .map(|entry| {
            json!({
                "name": entry.name,
                "env": entry.env,
                "target": entry.target,
                "created_at": entry.created_at,
                "updated_at": entry.updated_at,
            })
        })
        .collect();
    writeln!(
        std::io::stdout(),
        "{}",
        serde_json::to_string_pretty(&keys)?
    )?;
    Ok(())
}

fn print_table(vault: &Vault) -> Result<()> {
    let now = now();
    let mut rows = vec![["NAME", "ENV", "HOST", "UPDATED"].map(str::to_owned)];
    rows.extend(vault.entries().map(|entry| {
        [
            entry.name.clone(),
            entry.env.clone(),
            entry
                .target
                .as_ref()
                .and_then(host)
                .unwrap_or_else(|| "-".to_owned()),
            ago(now.saturating_sub(entry.updated_at)),
        ]
    }));
    if rows.len() == 1 {
        eprintln!("No keys yet; add one with `keyp add <name>`");
        return Ok(());
    }
    let [name_width, env_width, host_width] =
        [0, 1, 2].map(|column| rows.iter().map(|row| row[column].len()).max().unwrap_or(0));
    let mut out = std::io::stdout().lock();
    for [name, env, host, updated] in rows {
        writeln!(
            out,
            "{name:name_width$}  {env:env_width$}  {host:host_width$}  {updated}"
        )?;
    }
    Ok(())
}

fn host(target: &Target) -> Option<String> {
    let url = target.url().ok()?;
    Some(url[Position::BeforeHost..Position::AfterPort].to_owned())
}

fn ago(seconds: u64) -> String {
    const DAY: u64 = 24 * 60 * 60;
    [
        (365 * DAY, "y"),
        (30 * DAY, "mo"),
        (DAY, "d"),
        (60 * 60, "h"),
        (60, "m"),
    ]
    .iter()
    .find(|(size, _)| seconds >= *size)
    .map_or_else(
        || "just now".to_owned(),
        |(size, unit)| format!("{}{unit} ago", seconds / size),
    )
}
