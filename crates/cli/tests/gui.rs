use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;
use predicates::str::contains;
use tempfile::TempDir;

fn keyp(home: &Path) -> Command {
    let mut command = cargo_bin_cmd!("keyp");
    command
        .env("KEYP_HOME", home)
        .env("KEYP_PASSPHRASE", "test-passphrase")
        .timeout(Duration::from_secs(30));
    command
}

fn installed(home: &Path) -> PathBuf {
    home.join("gui")
        .join(format!("keyp-gui{}", std::env::consts::EXE_SUFFIX))
}

#[test]
fn opening_a_missing_app_explains_how_to_install_it() {
    let home = TempDir::new().unwrap();
    keyp(home.path())
        .arg("gui")
        .assert()
        .failure()
        .stderr(contains("not installed").and(contains("keyp gui install")));
}

#[test]
fn download_without_a_repository_points_to_a_local_build() {
    // With a repository set, a plain install would reach the network.
    if !env!("CARGO_PKG_REPOSITORY").is_empty() {
        return;
    }
    let home = TempDir::new().unwrap();
    keyp(home.path())
        .args(["gui", "install"])
        .assert()
        .failure()
        .stderr(
            contains("cargo build --release --manifest-path gui/Cargo.toml")
                .and(contains("keyp gui install --from")),
        );
    assert!(!installed(home.path()).exists());
}

#[test]
fn a_local_build_is_installed_replaced_and_removed() {
    let home = TempDir::new().unwrap();
    let build = TempDir::new().unwrap();
    let source = build.path().join("keyp-gui");
    for contents in ["first", "second"] {
        fs::write(&source, contents).unwrap();
        keyp(home.path())
            .args(["gui", "install", "--from"])
            .arg(&source)
            .assert()
            .success();
        assert_eq!(
            fs::read_to_string(installed(home.path())).unwrap(),
            contents
        );
    }
    keyp(home.path())
        .args(["gui", "install", "--from"])
        .arg(build.path().join("missing"))
        .assert()
        .failure()
        .stderr(contains("cannot read"));
    assert_eq!(
        fs::read_to_string(installed(home.path())).unwrap(),
        "second"
    );
    assert_eq!(fs::read_dir(home.path().join("gui")).unwrap().count(), 1);

    keyp(home.path())
        .args(["gui", "uninstall"])
        .assert()
        .success();
    assert!(!home.path().join("gui").exists());
    keyp(home.path())
        .args(["gui", "uninstall"])
        .assert()
        .success()
        .stderr(contains("not installed"));
}

#[cfg(unix)]
#[test]
fn the_installed_app_is_private_and_starts_without_waiting() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    let root = TempDir::new().unwrap();
    let home = root.path().join("home");
    let source = root.path().join("app.sh");
    fs::write(
        &source,
        r#"#!/bin/sh
tries=0
while [ ! -e "$KEYP_HOME/go" ] && [ "$tries" -lt 200 ]; do sleep 0.05; tries=$((tries + 1)); done
[ -e "$KEYP_HOME/go" ] && : > "$KEYP_HOME/done"
"#,
    )
    .unwrap();
    keyp(&home)
        .args(["gui", "install", "--from"])
        .arg(&source)
        .assert()
        .success();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&home), 0o700);
    assert_eq!(mode(&installed(&home)), 0o700);

    keyp(&home).arg("gui").assert().success();
    assert!(!home.join("done").exists());
    fs::write(home.join("go"), "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !home.join("done").exists() {
        assert!(Instant::now() < deadline, "the app did not run");
        std::thread::sleep(Duration::from_millis(50));
    }
}
