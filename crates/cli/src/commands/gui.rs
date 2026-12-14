use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{Context, Result, bail};
use keyp_core::Vault;

use crate::release::{self, REPOSITORY, VERSION};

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
    let installed = installed_path()?;
    match args.action {
        None => launch(&installed)?,
        Some(Action::Install { from }) => {
            let binary = match from {
                Some(from) => {
                    fs::read(&from).with_context(|| format!("cannot read {}", from.display()))?
                }
                None => download(VERSION)?,
            };
            install(&binary, &installed)?;
            eprintln!("Installed the desktop app; open it with `keyp gui`");
        }
        Some(Action::Uninstall) => uninstall(&installed)?,
    }
    Ok(ExitCode::SUCCESS)
}

pub fn installed_path() -> Result<PathBuf> {
    Ok(Vault::default_dir()?
        .join("gui")
        .join(format!("keyp-gui{}", std::env::consts::EXE_SUFFIX)))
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

pub fn install(binary: &[u8], destination: &Path) -> Result<()> {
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

pub fn download(version: &str) -> Result<Vec<u8>> {
    if REPOSITORY.is_empty() {
        bail!(
            "this build of keyp has no download location; {}",
            build_instructions()
        );
    }
    let Some(target) = release::target() else {
        bail!(
            "there is no prebuilt desktop app for this platform; {}",
            build_instructions()
        );
    };
    let suffix = std::env::consts::EXE_SUFFIX;
    release::download(version, &format!("keyp-gui-{target}{suffix}"))
}

fn build_instructions() -> String {
    let suffix = std::env::consts::EXE_SUFFIX;
    format!(
        "build it from a keyp source checkout and install the result:\n  \
         cargo build --release --manifest-path gui/Cargo.toml\n  \
         keyp gui install --from gui/target/release/keyp-gui{suffix}"
    )
}
