use std::io::{IsTerminal, Read};

use anyhow::{Context, Result, bail};
use keyp_core::{Error, Mode, Secret, Vault, Zeroizing};

pub const PASSPHRASE_ENV: &str = "KEYP_PASSPHRASE";

pub fn open() -> Result<Vault> {
    let dir = Vault::default_dir()?;
    Ok(match Vault::mode_at(&dir) {
        None => return Err(Error::NoVault.into()),
        Some(Mode::Keychain) => Vault::open_keychain(&dir)?,
        Some(Mode::Passphrase) => {
            let passphrase = match passphrase_from_env() {
                Some(passphrase) => passphrase,
                None => prompt_hidden("Passphrase: ")?,
            };
            Vault::open_passphrase(&dir, &passphrase)?
        }
    })
}

pub fn open_or_create() -> Result<Vault> {
    if Vault::mode_at(&Vault::default_dir()?).is_some() {
        open()
    } else {
        create(passphrase_from_env().is_some())
    }
}

pub fn create(use_passphrase: bool) -> Result<Vault> {
    let dir = Vault::default_dir()?;
    let vault = if use_passphrase {
        let passphrase = match passphrase_from_env() {
            Some(passphrase) => passphrase,
            None => new_passphrase()?,
        };
        Vault::create_passphrase(&dir, &passphrase)?
    } else {
        Vault::create_keychain(&dir).context(
            "could not create a keychain vault; use `keyp init --passphrase` on machines without a keychain",
        )?
    };
    eprintln!("Created a vault in {}", dir.display());
    Ok(vault)
}

pub fn passphrase_from_env() -> Option<Zeroizing<String>> {
    std::env::var(PASSPHRASE_ENV)
        .ok()
        .filter(|passphrase| !passphrase.is_empty())
        .map(Zeroizing::new)
}

pub fn read_secret(prompt: &str, from_stdin: bool) -> Result<Secret> {
    let value = if from_stdin || !std::io::stdin().is_terminal() {
        let mut input = Zeroizing::new(String::new());
        std::io::stdin().read_to_string(&mut input)?;
        Zeroizing::new(input.trim_end_matches(['\r', '\n']).to_owned())
    } else {
        prompt_hidden(prompt)?
    };
    if value.is_empty() {
        bail!("the value is empty");
    }
    Ok(Secret::new(value.as_str()))
}

fn prompt_hidden(prompt: &str) -> Result<Zeroizing<String>> {
    rpassword::prompt_password(prompt)
        .map(Zeroizing::new)
        .with_context(|| format!("no terminal to prompt on; set {PASSPHRASE_ENV}"))
}

fn new_passphrase() -> Result<Zeroizing<String>> {
    let first = prompt_hidden("New passphrase: ")?;
    if first.len() < 8 {
        bail!("use at least 8 characters");
    }
    if *first != *prompt_hidden("Repeat passphrase: ")? {
        bail!("the passphrases do not match");
    }
    Ok(first)
}
