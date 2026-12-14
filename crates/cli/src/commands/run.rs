use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use keyp_core::{Entry, Target, Vault, new_token, presets};
use keyp_proxy::Proxy;
use tempfile::NamedTempFile;
use tokio::runtime::Runtime;
use url::Url;

use super::child::{exit_code, program, supervise};
use super::serve::route;
use crate::session;

const EXAMPLE: &str = "keyp run curl https://api.openai.com/v1/models";

#[derive(clap::Args)]
#[command(after_help = "Example:\n  keyp run curl https://api.openai.com/v1/models")]
pub struct Args {
    /// Which key to use, when several belong to the same address
    #[arg(long, value_name = "NAME")]
    key: Option<String>,
    /// A curl command line with a full URL; leave the key out, it is added for you
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        required = true,
        value_name = "CURL_COMMAND"
    )]
    args: Vec<OsString>,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let mut args_for_curl = args.args;
    let first = args_for_curl[0].to_string_lossy().into_owned();
    if first == "curl" {
        args_for_curl.remove(0);
    } else if !first.starts_with('-') && !first.contains("://") {
        // `run NAME -- COMMAND` is how other tools start programs; point at the right command.
        let separator = args_for_curl.iter().position(|arg| arg == "--");
        let first = args_for_curl
            .get(separator.map_or(0, |index| index + 1))
            .map_or_else(|| first.clone(), |arg| arg.to_string_lossy().into_owned());
        bail!(
            "`keyp run` makes requests with curl, e.g. `{EXAMPLE}`. To run a program with your keys: `keyp serve -- {first} ...`"
        );
    }
    let position = url_position(&args_for_curl)?;
    let input = args_for_curl[position].to_string_lossy().into_owned();
    let url = Url::parse(&input).with_context(|| format!("`{input}` is not a URL"))?;

    let vault = session::open()?;
    let entry = key_for(&vault, args.key.as_deref(), &url)?;
    let route = route(entry)?;
    let path = below_base(&route.target, &url).context("the URL is outside the key's API")?;

    let token = new_token();
    let auth = &route.target.auth;
    // Arguments show up in `ps`, so curl reads the token from a file only we can open.
    let mut header = NamedTempFile::new().context("could not create a temporary file")?;
    writeln!(header, "{}: {}", auth.header(), auth.value(&token))?;
    let header = header.into_temp_path();
    let mut header_argument = OsString::from("@");
    header_argument.push(&header);
    let name = entry.name.clone();
    let routes = HashMap::from([(name.clone(), route)]);
    let status = Runtime::new()?.block_on(async {
        let proxy = Proxy::bind(0, token, Arc::new(routes))
            .await
            .context("could not start the proxy")?;
        args_for_curl[position] = (proxy.url(&name) + &path).into();
        tokio::spawn(proxy.serve());
        let mut curl = program("curl");
        curl.args(["--noproxy", "127.0.0.1", "-sS", "-H"])
            .arg(header_argument)
            .args(&args_for_curl);
        supervise(curl).await
    })?;
    // `exit_code` may end the process, which would leave the file behind.
    drop(header);
    Ok(exit_code(status))
}

/// Finds the URL among curl's arguments, skipping the values of options such as `-d`.
fn url_position(args: &[OsString]) -> Result<usize> {
    const LONG: &[&str] = &[
        "--cacert",
        "--cert",
        "--config",
        "--connect-timeout",
        "--cookie",
        "--cookie-jar",
        "--data",
        "--data-ascii",
        "--data-binary",
        "--data-raw",
        "--data-urlencode",
        "--dump-header",
        "--form",
        "--form-string",
        "--header",
        "--json",
        "--key",
        "--max-time",
        "--output",
        "--proxy",
        "--proxy-user",
        "--referer",
        "--request",
        "--retry",
        "--upload-file",
        "--user",
        "--user-agent",
        "--write-out",
    ];
    const SHORT: &str = "AbcdDeEFHKmoTuUwxX";

    let mut found = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let argument = args[index].to_string_lossy();
        if argument.starts_with("http://") || argument.starts_with("https://") {
            found.push(index);
        } else if LONG.contains(&argument.as_ref()) {
            index += 1;
        } else if let Some(cluster) = argument.strip_prefix('-')
            && !cluster.is_empty()
            && !cluster.starts_with('-')
            && cluster.find(|c| SHORT.contains(c)) == cluster.len().checked_sub(1)
        {
            index += 1;
        }
        index += 1;
    }
    match found[..] {
        [position] => Ok(position),
        [] => bail!("give the full URL, e.g. `{EXAMPLE}`"),
        _ => bail!("one URL per request"),
    }
}

/// The key whose API the URL belongs to.
fn key_for<'a>(vault: &'a Vault, wanted: Option<&str>, url: &Url) -> Result<&'a Entry> {
    let reaches = |entry: &Entry| {
        entry
            .target
            .as_ref()
            .is_some_and(|target| below_base(target, url).is_some())
    };
    if let Some(name) = wanted {
        let entry = vault.get(name)?;
        if !reaches(entry) {
            let allowed = entry.target.as_ref().map_or("no API", |t| &t.base_url);
            bail!("`{name}` can only be sent to {allowed}");
        }
        return Ok(entry);
    }
    let host = url.host_str().unwrap_or_default();
    let matching: Vec<&Entry> = vault.entries().filter(|entry| reaches(entry)).collect();
    let names = || {
        let names: Vec<&str> = matching.iter().map(|entry| entry.name.as_str()).collect();
        names.join(", ")
    };
    match matching[..] {
        [] => bail!(
            "no saved key for {host}. Ask the user to run `keyp add` and give it the address {}",
            url.origin().ascii_serialization()
        ),
        [entry] => Ok(entry),
        _ => {
            let entry = matching
                .iter()
                .find(|entry| presets::find(&entry.name).is_some())
                .with_context(|| {
                    format!(
                        "several keys belong to {host}: {}; choose with --key NAME",
                        names()
                    )
                })?;
            eprintln!("keyp: using {} (keys for {host}: {})", entry.name, names());
            Ok(entry)
        }
    }
}

/// What `url` adds to the target's base URL; `None` for anything outside it.
fn below_base(target: &Target, url: &Url) -> Option<String> {
    let base = target.url().ok()?;
    if url.origin() != base.origin() {
        return None;
    }
    let rest = url.path().strip_prefix(base.path().trim_end_matches('/'))?;
    (rest.is_empty() || rest.starts_with('/')).then(|| match url.query() {
        Some(query) => format!("{rest}?{query}"),
        None => rest.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(line: &str) -> Option<usize> {
        let args: Vec<OsString> = line.split(' ').map(Into::into).collect();
        url_position(&args).ok()
    }

    #[test]
    fn the_url_is_found_among_curl_options() {
        assert_eq!(position("https://a.dev"), Some(0));
        assert_eq!(position("-X POST https://a.dev -d x"), Some(2));
        assert_eq!(position("-sSX POST https://a.dev"), Some(2));
        assert_eq!(position("-XPOST https://a.dev"), Some(1));
        assert_eq!(position("-d https://callback.dev https://a.dev"), Some(2));
        assert_eq!(position("-H x:y --url https://a.dev"), Some(3));
        assert_eq!(position("-s api.a.dev"), None);
        assert_eq!(position("https://a.dev https://b.dev"), None);
    }
}
