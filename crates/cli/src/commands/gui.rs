use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use keyp_core::Vault;
use sha2::{Digest, Sha256};

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(clap::Args)]
pub struct Args {
    #[command(subcommand)]
    action: Option<Action>,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Download the desktop app, or copy a local build
    Install {
        /// Copy this build instead of downloading the release
        #[arg(long, value_name = "PATH")]
        from: Option<PathBuf>,
    },
    /// Remove the desktop app
    Uninstall,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let installed = Vault::default_dir()?
        .join("gui")
        .join(format!("keyp-gui{}", std::env::consts::EXE_SUFFIX));
    match args.action {
        None => launch(&installed)?,
        Some(Action::Install { from }) => {
            let binary = match from {
                Some(from) => {
                    fs::read(&from).with_context(|| format!("cannot read {}", from.display()))?
                }
                None => download()?,
            };
            install(&binary, &installed)?;
            eprintln!("Installed the desktop app; open it with `keyp gui`");
        }
        Some(Action::Uninstall) => uninstall(&installed)?,
    }
    Ok(ExitCode::SUCCESS)
}

fn launch(binary: &Path) -> Result<()> {
    if !binary.is_file() {
        if REPOSITORY.is_empty() {
            bail!("the desktop app is not installed; {}", build_instructions());
        }
        bail!("the desktop app is not installed; run `keyp gui install`");
    }
    let mut command = Command::new(binary);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    {
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        std::os::windows::process::CommandExt::creation_flags(
            &mut command,
            DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP,
        );
    }
    command
        .spawn()
        .with_context(|| format!("cannot start {}", binary.display()))?;
    Ok(())
}

fn install(binary: &[u8], destination: &Path) -> Result<()> {
    // The vault directory may not exist yet, so it must be created as private as core does.
    let mut directory = fs::DirBuilder::new();
    directory.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut directory, 0o700);
    if let Some(parent) = destination.parent() {
        directory
            .create(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let temporary = destination.with_extension(format!("{}.tmp", std::process::id()));
    let written =
        write_executable(&temporary, binary).and_then(|()| fs::rename(&temporary, destination));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written.with_context(|| {
        format!(
            "cannot write {} (close the desktop app if it is running)",
            destination.display()
        )
    })
}

fn write_executable(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let mut options = fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o700);
    let mut file = options.open(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

fn uninstall(binary: &Path) -> Result<()> {
    match fs::remove_file(binary) {
        Ok(()) => eprintln!("Removed the desktop app"),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            eprintln!("The desktop app is not installed");
        }
        Err(error) => {
            return Err(error).with_context(|| format!("cannot remove {}", binary.display()));
        }
    }
    if let Some(parent) = binary.parent() {
        // Fails on purpose when something else is in there.
        let _ = fs::remove_dir(parent);
    }
    Ok(())
}

fn download() -> Result<Vec<u8>> {
    if REPOSITORY.is_empty() {
        bail!(
            "this build of keyp has no download location; {}",
            build_instructions()
        );
    }
    let Some(target) = release_target() else {
        bail!(
            "there is no prebuilt desktop app for this platform; {}",
            build_instructions()
        );
    };
    let asset = format!("keyp-gui-{target}{}", std::env::consts::EXE_SUFFIX);
    let release = format!(
        "{}/releases/download/v{VERSION}",
        REPOSITORY.trim_end_matches('/')
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let client = reqwest::Client::builder()
            .https_only(true)
            .user_agent(concat!("keyp/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(60))
            .build()?;
        let sums = fetch(&client, &format!("{release}/SHA256SUMS")).await?;
        let binary = fetch(&client, &format!("{release}/{asset}")).await?;
        verify(&binary, &asset, &String::from_utf8_lossy(&sums))?;
        Ok(binary)
    })
}

async fn fetch(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    let response = client.get(url).send().await?.error_for_status()?;
    Ok(response.bytes().await?.into())
}

fn verify(binary: &[u8], asset: &str, sums: &str) -> Result<()> {
    let expected = sums
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, name)| name.trim_start().trim_start_matches('*') == asset)
        .map(|(digest, _)| digest)
        .with_context(|| format!("SHA256SUMS has no entry for {asset}"))?;
    let actual: String = Sha256::digest(binary)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if !expected.eq_ignore_ascii_case(&actual) {
        bail!("checksum mismatch for {asset}; nothing was installed");
    }
    Ok(())
}

fn release_target() -> Option<&'static str> {
    match (std::env::consts::ARCH, std::env::consts::OS) {
        ("aarch64", "macos") => Some("aarch64-apple-darwin"),
        ("x86_64", "macos") => Some("x86_64-apple-darwin"),
        ("x86_64", "linux") => Some("x86_64-unknown-linux-gnu"),
        ("x86_64", "windows") => Some("x86_64-pc-windows-msvc"),
        _ => None,
    }
}

fn build_instructions() -> String {
    let suffix = std::env::consts::EXE_SUFFIX;
    format!(
        "build it from a keyp source checkout and install the result:\n  \
         cargo build --release --manifest-path gui/Cargo.toml\n  \
         keyp gui install --from gui/target/release/keyp-gui{suffix}"
    )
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
