//! Downloads from the published releases.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn target() -> Option<&'static str> {
    match (std::env::consts::ARCH, std::env::consts::OS) {
        ("aarch64", "macos") => Some("aarch64-apple-darwin"),
        ("x86_64", "macos") => Some("x86_64-apple-darwin"),
        ("x86_64", "linux") => Some("x86_64-unknown-linux-gnu"),
        ("x86_64", "windows") => Some("x86_64-pc-windows-msvc"),
        _ => None,
    }
}

/// The version of the newest release, read from where its `latest` page redirects to.
pub fn latest() -> Result<String> {
    let url = format!("{}/releases/latest", REPOSITORY.trim_end_matches('/'));
    block_on(async {
        let response = client()?.head(url).send().await?.error_for_status()?;
        let (_, version) = response
            .url()
            .path()
            .rsplit_once("/tag/v")
            .context("no release found")?;
        Ok(version.to_owned())
    })
}

/// Downloads a release asset and checks it against the release's SHA256SUMS.
pub fn download(version: &str, asset: &str) -> Result<Vec<u8>> {
    let release = format!(
        "{}/releases/download/v{version}",
        REPOSITORY.trim_end_matches('/')
    );
    block_on(async {
        let client = client()?;
        let sums = fetch(&client, &format!("{release}/SHA256SUMS")).await?;
        let contents = fetch(&client, &format!("{release}/{asset}")).await?;
        verify(&contents, asset, &String::from_utf8_lossy(&sums))?;
        Ok(contents)
    })
}

fn block_on<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(future)
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .https_only(true)
        .user_agent(concat!("keyp/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()?)
}

async fn fetch(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    let response = client.get(url).send().await?.error_for_status()?;
    Ok(response.bytes().await?.into())
}

fn verify(contents: &[u8], asset: &str, sums: &str) -> Result<()> {
    let expected = sums
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, name)| name.trim_start().trim_start_matches('*') == asset)
        .map(|(digest, _)| digest)
        .with_context(|| format!("SHA256SUMS has no entry for {asset}"))?;
    let actual: String = Sha256::digest(contents)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if !expected.eq_ignore_ascii_case(&actual) {
        bail!("checksum mismatch for {asset}; nothing was installed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_matching_checksum_is_accepted() {
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let sums = format!(
            "{digest}  text-mode\n{} *binary-mode\n",
            digest.to_uppercase()
        );
        assert!(verify(b"abc", "text-mode", &sums).is_ok());
        assert!(verify(b"abc", "binary-mode", &sums).is_ok());
        assert!(verify(b"abd", "text-mode", &sums).is_err());
        assert!(verify(b"abc", "text", &sums).is_err());
    }
}
