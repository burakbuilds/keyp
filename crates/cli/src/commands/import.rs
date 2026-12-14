use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use keyp_core::envfile::{self, REFERENCE_PREFIX, Var};
use keyp_core::presets::{self, Preset};
use keyp_core::{Entry, Error, Secret, Vault, Zeroizing, name_from_env};

use crate::session;

const SECRET_SUFFIXES: [&str; 4] = ["_KEY", "_TOKEN", "_SECRET", "_PASSWORD"];

#[derive(clap::Args)]
pub struct Args {
    /// The .env file to read
    file: PathBuf,
    /// Import every non-empty variable, not only those that look like secrets
    #[arg(long)]
    all: bool,
    /// Replace stored values that differ from the file
    #[arg(long)]
    overwrite: bool,
    /// Replace the imported values in the file with keyp:// references
    #[arg(long)]
    rewrite: bool,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let file = args.file.display();
    let text = Zeroizing::new(
        fs::read_to_string(&args.file).with_context(|| format!("cannot read {file}"))?,
    );
    let vars = envfile::parse(&text);
    let selected = select(&vars, args.all);
    if selected.is_empty() {
        eprintln!("Nothing to import from {file}");
        return Ok(ExitCode::SUCCESS);
    }

    let mut vault = session::open_or_create()?;
    // a name the file already refers to must not go to another variable
    let mut taken: HashSet<String> = vars
        .iter()
        .filter_map(|var| envfile::reference(&var.value))
        .map(str::to_owned)
        .collect();
    let mut imported = HashMap::new();
    for var in selected {
        let name = unique_name(&var.key, &mut taken);
        if store(&mut vault, &name, var, args.overwrite)? {
            imported.insert(var.key.as_str(), (name, var.value.as_str()));
        }
    }

    if args.rewrite {
        let replacements: HashMap<usize, String> = vars
            .iter()
            .filter_map(|var| {
                let (name, value) = imported.get(var.key.as_str())?;
                (var.value == *value).then(|| (var.first_line, format!("{REFERENCE_PREFIX}{name}")))
            })
            .collect();
        if !replacements.is_empty() {
            replace_file(&args.file, &envfile::rewrite(&text, &replacements))
                .with_context(|| format!("cannot rewrite {file}"))?;
            eprintln!("Rewrote {file}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn select(vars: &[Var], all: bool) -> Vec<&Var> {
    let mut selected: Vec<&Var> = Vec::new();
    for var in vars {
        let wanted = all
            || presets::by_env(&var.key).is_some()
            || SECRET_SUFFIXES
                .iter()
                .any(|suffix| var.key.ends_with(suffix));
        if wanted {
            // the last assignment of a variable is the one that counts
            selected.retain(|earlier| earlier.key != var.key);
            if !var.value.is_empty() && envfile::reference(&var.value).is_none() {
                selected.push(var);
            }
        }
    }
    selected
}

fn unique_name(env: &str, taken: &mut HashSet<String>) -> String {
    let base = name_from_env(env);
    let mut name = base.clone();
    let mut number = 1;
    while !taken.insert(name.clone()) {
        number += 1;
        let suffix = format!("-{number}");
        name = format!("{}{suffix}", &base[..base.len().min(64 - suffix.len())]);
    }
    name
}

/// Returns whether the vault now holds the variable's value under `name`.
fn store(vault: &mut Vault, name: &str, var: &Var, overwrite: bool) -> Result<bool> {
    let env = &var.key;
    let value = Secret::new(var.value.as_str());
    let stored = match vault.get(name).map(|entry| entry.value == value) {
        Ok(true) => {
            eprintln!("Already present: {name} ({env})");
            return Ok(true);
        }
        Ok(false) if !overwrite => {
            eprintln!(
                "Skipped {name} ({env}): a different value is stored; pass --overwrite to replace it"
            );
            return Ok(false);
        }
        Ok(false) => vault
            .update(name, |entry| entry.value = value)
            .map(|()| "Updated"),
        Err(_) => Entry::new(
            name,
            value,
            env.as_str(),
            presets::by_env(env).map(Preset::target),
        )
        .and_then(|entry| vault.add(entry))
        .map(|()| "Imported"),
    };
    match stored {
        Ok(done) => {
            eprintln!("{done} {name} ({env})");
            Ok(true)
        }
        Err(error @ (Error::InvalidName(_) | Error::InvalidValue)) => {
            eprintln!("Skipped {env}: {error}");
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

fn replace_file(path: &Path, contents: &str) -> std::io::Result<()> {
    // renaming onto a symlink would replace the link and leave the plaintext file behind
    let path = fs::canonicalize(path)?;
    let permissions = fs::metadata(&path)?.permissions();
    let mut temporary = path.clone().into_os_string();
    temporary.push(".keyp-tmp");
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temporary)?;
    let replaced = file
        .write_all(contents.as_bytes())
        .and_then(|()| file.set_permissions(permissions))
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temporary, &path));
    if replaced.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    replaced
}
