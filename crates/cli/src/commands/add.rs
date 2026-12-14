use std::io::IsTerminal;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use keyp_core::presets::{self, PRESETS, Preset};
use keyp_core::{Auth, Entry, Error, Target, env_from_name, validate_env, validate_name};
use url::Url;

use crate::session;

#[derive(clap::Args)]
pub struct Args {
    /// Name of the key; guessed from the key itself when left out
    name: Option<String>,
    /// Read the value from stdin
    #[arg(long)]
    stdin: bool,
    #[command(flatten)]
    settings: Settings,
}

#[derive(clap::Args)]
#[command(next_help_heading = "Advanced")]
pub struct Settings {
    /// Use the settings of a known provider, e.g. openai
    #[arg(long, value_name = "NAME")]
    pub preset: Option<String>,
    /// Environment variable that carries the key
    #[arg(long, value_name = "VAR")]
    pub env: Option<String>,
    /// API address, for `run` and `serve`
    #[arg(long, value_name = "URL")]
    pub url: Option<String>,
    /// Send the key in this header instead of `Authorization: Bearer`
    #[arg(long, value_name = "NAME")]
    pub header: Option<String>,
    /// Environment variable that receives the proxy URL
    #[arg(long, value_name = "VAR")]
    pub base_url_env: Option<String>,
    /// Path appended to the proxy URL, e.g. /v1
    #[arg(long, value_name = "PATH")]
    pub base_path: Option<String>,
}

impl Settings {
    pub fn any(&self) -> bool {
        [
            &self.preset,
            &self.env,
            &self.url,
            &self.header,
            &self.base_url_env,
            &self.base_path,
        ]
        .iter()
        .any(|flag| flag.is_some())
    }

    pub fn preset(&self) -> Result<Option<&'static Preset>> {
        self.preset
            .as_deref()
            .map(|name| {
                presets::find(name).with_context(|| {
                    let known: Vec<_> = PRESETS.iter().map(|preset| preset.name).collect();
                    format!(
                        "unknown preset `{name}`; known presets: {}",
                        known.join(", ")
                    )
                })
            })
            .transpose()
    }

    pub fn target(&self, base: Option<Target>) -> Option<Target> {
        let mut target = base.or_else(|| {
            self.url.as_ref().map(|url| Target {
                base_url: url.clone(),
                auth: Auth::Bearer,
                base_url_env: None,
                base_path: String::new(),
            })
        })?;
        if let Some(url) = &self.url {
            target.base_url.clone_from(url);
        }
        if let Some(header) = &self.header {
            target.auth = Auth::Header(header.clone());
        }
        if let Some(env) = &self.base_url_env {
            target.base_url_env = Some(env.clone());
        }
        if let Some(path) = &self.base_path {
            target.base_path.clone_from(path);
        }
        Some(target)
    }

    pub fn check(&self, target: Option<&Target>) -> Result<()> {
        if let Some(path) = &self.base_path
            && !path.is_empty()
            && !path.starts_with('/')
        {
            bail!("--base-path must start with `/`");
        }
        match target {
            Some(target) => target.validate()?,
            None if self.header.is_some()
                || self.base_url_env.is_some()
                || self.base_path.is_some() =>
            {
                bail!("--header, --base-url-env and --base-path need --url or --preset")
            }
            None => {}
        }
        Ok(())
    }
}

pub fn run(args: Args) -> Result<ExitCode> {
    let Args {
        name,
        stdin,
        mut settings,
    } = args;
    if let Some(name) = &name {
        validate_name(name)?;
    }
    let chosen = settings.preset()?;
    if let Some(env) = &settings.env {
        validate_env(env)?;
    }
    // Flags are checked before anything is created or typed.
    let chosen = match (chosen, &settings.url) {
        (None, None) => name.as_deref().and_then(presets::find),
        (None, Some(url)) => presets::at_root(url),
        (chosen, _) => chosen,
    };
    settings.check(settings.target(chosen.map(Preset::target)).as_ref())?;

    let mut vault = session::open_or_create()?;
    let interactive = !stdin && std::io::stdin().is_terminal();
    let value = session::read_secret("Paste the key: ", stdin)?;
    let detected = (chosen.is_none() && settings.url.is_none())
        .then(|| presets::detect(value.expose()))
        .flatten();
    let unnamed = name.is_none();
    let name = match name.or_else(|| chosen.or(detected).map(|preset| preset.name.to_owned())) {
        Some(name) => name,
        None if interactive => {
            let name = ask("Name for this key (e.g. acme): ")?;
            validate_name(&name)?;
            name
        }
        None => bail!("pass a name: keyp add <name>"),
    };

    if let Ok(current) = vault.get(&name).map(|entry| entry.target.clone()) {
        if settings.any() {
            bail!("`{name}` already exists; change it with `keyp edit {name}`");
        }
        if !interactive {
            let hint = format!("replace it with `keyp edit {name}`");
            return Err(Error::AlreadyExists(name)).context(hint);
        }
        if !agrees(&format!("`{name}` already exists. Replace its key?"))? {
            bail!("nothing was changed");
        }
        guard(&name, value.expose(), current.as_ref(), interactive)?;
        vault.update(&name, |entry| entry.value = value)?;
        eprintln!("Replaced the key of {name}");
        return Ok(ExitCode::SUCCESS);
    }

    // The key alone picks the provider only when no name was given.
    let mut preset = match detected {
        Some(found) if unnamed => Some(found),
        Some(found) if interactive => agrees(&format!(
            "This looks like a key for {}. Use it with {}?",
            found.name, found.base_url
        ))?
        .then_some(found),
        _ => chosen,
    };
    if preset.is_none() && settings.url.is_none() && interactive {
        let address = ask("API address, e.g. https://api.acme.com (Enter to skip): ")?;
        if !address.is_empty() {
            let address = origin(&address)?;
            preset = presets::at(&address);
            settings.url = Some(address);
        }
    }
    let target = settings.target(preset.map(Preset::target));
    let env = settings
        .env
        .or_else(|| preset.map(|preset| preset.env.to_owned()))
        .unwrap_or_else(|| env_from_name(&name));
    let address = target.as_ref().map(|target| target.base_url.clone());

    guard(&name, value.expose(), target.as_ref(), interactive)?;
    vault.add(Entry::new(name.as_str(), value, env.as_str(), target)?)?;
    eprintln!("Saved {name} ({env})");
    match address {
        Some(address) => eprintln!("Use it: keyp run curl {address}/..."),
        None => eprintln!("Without an API address it can only be shown and copied"),
    }
    if let Some(found) = detected.filter(|_| preset.is_none() && !interactive) {
        let provider = found.name;
        eprintln!(
            "This looks like a key for {provider}; if it is: keyp edit {name} --preset {provider}"
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn ask(question: &str) -> Result<String> {
    eprint!("{question}");
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(answer.trim().to_owned())
}

/// Stops a key that is clearly one provider's from being sent to another.
pub fn guard(name: &str, value: &str, target: Option<&Target>, interactive: bool) -> Result<()> {
    let Some((owner, destination)) = presets::conflict(value, target) else {
        return Ok(());
    };
    let problem = format!(
        "this looks like a key for {}, but `{name}` sends it to {}",
        owner.name, destination.base_url
    );
    if interactive && agrees(&format!("Careful: {problem}. Save it anyway?"))? {
        return Ok(());
    }
    bail!("nothing was changed: {problem}")
}

fn agrees(question: &str) -> Result<bool> {
    let answer = ask(&format!("{question} [y/N] "))?;
    Ok(matches!(answer.as_str(), "y" | "Y" | "yes"))
}

/// Reduces whatever was pasted, often a full endpoint from the docs, to the API's origin.
fn origin(address: &str) -> Result<String> {
    let address = if address.contains("://") {
        address.to_owned()
    } else {
        format!("https://{address}")
    };
    let url = Url::parse(&address).with_context(|| format!("`{address}` is not an address"))?;
    Ok(url.origin().ascii_serialization())
}
