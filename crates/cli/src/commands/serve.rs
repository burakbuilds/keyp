use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, bail};
use keyp_core::{Entry, Vault, Zeroizing, envfile, new_token, presets};
use keyp_proxy::{DEFAULT_PORT, Proxy, Route, Routes};
use tokio::process::Command;
use tokio::runtime::Runtime;

use super::child::{exit_code, program, supervise};
use crate::session;

#[derive(clap::Args)]
#[command(
    after_help = "Examples:\n  keyp serve -- npm run dev    run an app; the proxy stops with it\n  keyp serve                   keep a proxy running and print what apps need"
)]
pub struct Args {
    /// Keys to use, separated by commas [default: all]
    #[arg(value_delimiter = ',')]
    names: Vec<String>,
    /// Port of the proxy when no command is given
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,
    /// Print the variables apps need, then exit
    #[arg(long, conflicts_with = "command")]
    print_env: bool,
    /// Load variables from a .env file, resolving keyp://<name> values
    #[arg(long, value_name = "FILE", requires = "command")]
    env_file: Option<PathBuf>,
    /// Give the command the keys themselves instead of the proxy (asks for Touch ID)
    #[arg(long, requires = "command")]
    real_keys: bool,
    /// Command to run with the keys
    #[arg(last = true, value_name = "COMMAND")]
    command: Vec<OsString>,
}

pub fn run(args: Args) -> Result<ExitCode> {
    if args.command.is_empty() {
        background(args)
    } else {
        Runtime::new()?.block_on(with_command(args))
    }
}

pub fn route(entry: &Entry) -> Result<Route> {
    let target = entry.target.clone().with_context(|| {
        format!(
            "`{0}` has no API address; set one with `keyp edit {0} --url URL`",
            entry.name
        )
    })?;
    Ok(Route {
        target,
        value: entry.value.clone(),
    })
}

/// Runs one command with the keys and takes the proxy down when it exits.
async fn with_command(args: Args) -> Result<ExitCode> {
    let variables = match &args.env_file {
        Some(path) => read_env_file(path)?,
        None => BTreeMap::new(),
    };
    let references: Vec<(&str, &str)> = variables
        .iter()
        .filter_map(|(var, value)| Some((var.as_str(), envfile::reference(value)?)))
        .collect();

    let mut command = program(&args.command[0]);
    command.args(&args.command[1..]).envs(&variables);

    let vault = session::open()?;
    let keys = select(&vault, &args.names, &references)?;
    if args.real_keys {
        let program = args.command[0].to_string_lossy();
        let names: Vec<&str> = keys.values().map(|entry| entry.name.as_str()).collect();
        vault.authorize(&format!("pass {} to {program}", names.join(", ")))?;
        command.envs(keys.iter().map(|(var, entry)| (var, entry.value.expose())));
    } else {
        let asked = |entry: &Entry| {
            args.names.contains(&entry.name)
                || references.iter().any(|(_, name)| *name == entry.name)
        };
        let mut routes = HashMap::new();
        let mut base_urls = BTreeMap::new();
        let token = new_token();
        for (var, &entry) in &keys {
            if entry.target.is_none() && !asked(entry) {
                eprintln!("keyp: skipping {}, it has no API address", entry.name);
                continue;
            }
            routes.insert(entry.name.clone(), route(entry)?);
            command.env(var, &token);
            if let (Some(var), Some(target)) = (entry.base_url_env(), &entry.target) {
                base_urls.insert(var, (entry.name.clone(), target.base_path.clone()));
            }
        }
        let proxy = Proxy::bind(0, token, Arc::new(routes))
            .await
            .context("could not start the proxy")?;
        for (var, (name, base_path)) in base_urls {
            command.env(var, proxy.url(&name) + &base_path);
        }
        bypass_system_proxy(&mut command, &variables);
        tokio::spawn(proxy.serve());
    }
    Ok(exit_code(supervise(command).await?))
}

// An HTTP proxy from the environment must not receive the loopback requests and their token.
fn bypass_system_proxy(command: &mut Command, variables: &BTreeMap<String, String>) {
    const LOOPBACK: &str = "127.0.0.1,localhost";
    let current = ["no_proxy", "NO_PROXY"].iter().find_map(|var| {
        variables
            .get(*var)
            .cloned()
            .or_else(|| std::env::var(var).ok())
            .filter(|value| !value.is_empty())
    });
    let value = current.map_or_else(|| LOOPBACK.to_owned(), |list| format!("{list},{LOOPBACK}"));
    command.env("NO_PROXY", &value).env("no_proxy", &value);
}

fn read_env_file(path: &Path) -> Result<BTreeMap<String, String>> {
    let text = Zeroizing::new(
        std::fs::read_to_string(path)
            .with_context(|| format!("could not read {}", path.display()))?,
    );
    Ok(envfile::parse(&text)
        .into_iter()
        .map(|var| (var.key, var.value))
        .collect())
}

/// Maps each environment variable to the key it receives. Without names or references that is
/// every key; where two share a variable, the one named after its provider wins.
fn select<'a>(
    vault: &'a Vault,
    names: &[String],
    references: &[(&str, &str)],
) -> Result<BTreeMap<String, &'a Entry>> {
    let mut keys = BTreeMap::new();
    if names.is_empty() && references.is_empty() {
        for entry in vault.entries() {
            let preferred = presets::find(&entry.name).is_some();
            if preferred || !keys.contains_key(&entry.env) {
                keys.insert(entry.env.clone(), entry);
            }
        }
        return Ok(keys);
    }
    for &(var, name) in references {
        keys.insert(var.to_owned(), vault.get(name)?);
    }
    let mut named = BTreeMap::new();
    for name in names {
        let entry = vault.get(name)?;
        if let Some(other) = named.insert(entry.env.clone(), entry)
            && other.name != entry.name
        {
            bail!(
                "`{}` and `{}` both set {}; pass one of them",
                other.name,
                entry.name,
                entry.env
            );
        }
    }
    keys.extend(named);
    Ok(keys)
}

/// Reads the vault again on every lookup, so changes apply without a restart.
struct Live {
    vault: Mutex<Vault>,
    names: Vec<String>,
}

impl Live {
    fn serves(&self, name: &str) -> bool {
        self.names.is_empty() || self.names.iter().any(|served| served == name)
    }
}

impl Routes for Live {
    fn route(&self, name: &str) -> Option<Route> {
        if !self.serves(name) {
            return None;
        }
        let mut vault = self.vault.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = vault.refresh() {
            eprintln!("keyp: {error}");
            return None;
        }
        route(vault.get(name).ok()?).ok()
    }
}

fn background(args: Args) -> Result<ExitCode> {
    let mut vault = session::open()?;
    for name in &args.names {
        route(vault.get(name)?)?;
    }
    if vault.entries().all(|entry| entry.target.is_none()) {
        bail!("no key has an API address; add one with `keyp add`");
    }
    let token = vault.proxy_token()?;

    let live = Live {
        vault: Mutex::new(vault),
        names: args.names,
    };
    if args.print_env {
        print_env(&live, args.port, &token)?;
        return Ok(ExitCode::SUCCESS);
    }
    let live = Arc::new(live);
    Runtime::new()?.block_on(async {
        // Listen for signals before announcing that the proxy is up.
        let stop = stop_signal()?;
        let proxy = Proxy::bind(args.port, token.clone(), live.clone())
            .await
            .with_context(|| format!("could not listen on 127.0.0.1:{}", args.port))?;
        print_env(&live, proxy.addr().port(), &token)?;
        eprintln!("Serving on http://{} (Ctrl-C to stop)", proxy.addr());
        tokio::select! {
            result = proxy.serve() => result?,
            () = stop => {}
        }
        Ok(ExitCode::SUCCESS)
    })
}

fn print_env(live: &Live, port: u16, token: &str) -> std::io::Result<()> {
    let vault = live.vault.lock().unwrap_or_else(PoisonError::into_inner);
    let mut stdout = std::io::stdout().lock();
    for entry in vault.entries().filter(|entry| live.serves(&entry.name)) {
        if let (Some(target), Some(base_url_env)) = (&entry.target, entry.base_url_env()) {
            writeln!(
                stdout,
                "{base_url_env}=http://127.0.0.1:{port}/{}{}",
                entry.name, target.base_path
            )?;
            writeln!(stdout, "{}={token}", entry.env)?;
        }
    }
    stdout.flush()
}

#[cfg(unix)]
fn stop_signal() -> std::io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

#[cfg(windows)]
fn stop_signal() -> std::io::Result<impl Future<Output = ()>> {
    let mut ctrl_c = tokio::signal::windows::ctrl_c()?;
    Ok(async move {
        ctrl_c.recv().await;
    })
}
