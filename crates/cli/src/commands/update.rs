use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, bail};

use super::gui;
use crate::release;

#[derive(clap::Args)]
pub struct Args {
    #[arg(hide = true)]
    key: Option<String>,
}

pub fn run(args: Args) -> Result<ExitCode> {
    if let Some(key) = args.key {
        bail!("`update` updates keyp itself; to replace a key: keyp edit {key}");
    }
    let latest = release::latest().context("cannot check for a new version")?;
    if !newer(&latest, release::VERSION) {
        eprintln!("keyp {} is up to date", release::VERSION);
        return Ok(ExitCode::SUCCESS);
    }
    let Some(target) = release::target() else {
        bail!("there is no prebuilt keyp for this platform; build it from source");
    };
    let format = if cfg!(windows) { "zip" } else { "tar.gz" };
    let archive = format!("keyp-{target}.{format}");
    let binary = unpack(&release::download(&latest, &archive)?, &archive)?;
    // Everything is downloaded before anything is replaced.
    let app = gui::installed_path()?;
    let app_binary = app.is_file().then(|| gui::download(&latest)).transpose()?;

    let executable = std::env::current_exe()
        .and_then(fs::canonicalize)
        .context("cannot find the running keyp")?;
    replace(&executable, &binary)?;
    eprintln!("Updated keyp {} -> {latest}", release::VERSION);
    if let Some(binary) = app_binary {
        gui::install(&binary, &app)?;
        eprintln!("Updated the desktop app");
    }
    if cfg!(target_os = "macos") {
        eprintln!("macOS may ask for your keychain password once; choose Always Allow");
    }
    Ok(ExitCode::SUCCESS)
}

fn newer(candidate: &str, current: &str) -> bool {
    let numbers = |version: &str| {
        version
            .split('.')
            .map(|part| part.parse::<u64>().ok())
            .collect::<Option<Vec<_>>>()
    };
    matches!((numbers(candidate), numbers(current)), (Some(a), Some(b)) if a > b)
}

/// Takes `keyp` out of a release archive with the system's tar, which reads zip on Windows.
fn unpack(archive: &[u8], name: &str) -> Result<Vec<u8>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join(name);
    fs::write(&path, archive)?;
    let member = format!("keyp{}", std::env::consts::EXE_SUFFIX);
    let status = Command::new(tar())
        .arg("-xf")
        .arg(&path)
        .arg("-C")
        .arg(directory.path())
        .arg(&member)
        .status()
        .context("cannot run tar")?;
    if !status.success() {
        bail!("cannot unpack {name}");
    }
    Ok(fs::read(directory.path().join(member))?)
}

fn tar() -> PathBuf {
    // Not the first `tar` on the PATH: the one from Git for Windows cannot read zip.
    match std::env::var_os("SystemRoot").filter(|_| cfg!(windows)) {
        Some(root) => Path::new(&root).join("System32").join("tar.exe"),
        None => "tar".into(),
    }
}

/// Swaps the executable by renaming: macOS kills a binary that was overwritten in place.
fn replace(executable: &Path, contents: &[u8]) -> Result<()> {
    let directory = executable.parent().context("keyp is not in a directory")?;
    let cannot = || format!("cannot write to {}", directory.display());
    let mut new = tempfile::NamedTempFile::new_in(directory).with_context(cannot)?;
    new.write_all(contents)?;
    new.as_file()
        .set_permissions(fs::metadata(executable)?.permissions())?;
    let new = new.into_temp_path();
    if cfg!(windows) {
        // Windows lets a running program be renamed, but not replaced.
        let old = executable.with_extension("old");
        let _ = fs::remove_file(&old);
        fs::rename(executable, &old).with_context(cannot)?;
        if let Err(error) = new.persist(executable) {
            fs::rename(&old, executable)?;
            return Err(error).with_context(cannot);
        }
    } else {
        new.persist(executable).with_context(cannot)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_higher_version_is_newer() {
        assert!(newer("0.1.10", "0.1.9"));
        assert!(newer("1.0.0", "0.9.9"));
        assert!(!newer("0.1.1", "0.1.1"));
        assert!(!newer("0.1.0", "0.1.1"));
        assert!(!newer("nonsense", "0.1.1"));
    }

    #[test]
    fn replacing_swaps_the_contents() {
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("keyp.exe");
        fs::write(&executable, "old").unwrap();
        replace(&executable, b"new").unwrap();
        assert_eq!(fs::read(&executable).unwrap(), b"new");
    }
}
