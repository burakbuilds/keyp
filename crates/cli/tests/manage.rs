use std::fs;
use std::path::PathBuf;

use assert_cmd::Command;
use predicates::prelude::PredicateBooleanExt;
use predicates::str::contains;
use serde_json::{Value, json};
use tempfile::TempDir;

struct Home(TempDir);

impl Home {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn path(&self, file: &str) -> PathBuf {
        self.0.path().join(file)
    }

    fn keyp(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_keyp"));
        command
            .env("KEYP_HOME", self.path("vault"))
            .env("KEYP_PASSPHRASE", "test-passphrase")
            .args(args);
        command
    }

    fn list(&self) -> Vec<Value> {
        let assert = self.keyp(&["ls", "--json"]).assert().success();
        let output = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
        assert!(!output.contains("sk-"), "values must not be listed");
        serde_json::from_str(&output).unwrap()
    }
}

#[test]
fn add_show_and_edit() {
    let home = Home::new();
    home.keyp(&["add", "Bad Name"]).assert().failure();
    home.keyp(&["add", "custom", "--header", "x-key"])
        .assert()
        .failure()
        .stderr(contains("--url"));
    home.keyp(&["add", "custom", "--url", "http://example.com"])
        .assert()
        .failure()
        .stderr(contains("https"));
    assert!(!home.path("vault").exists());

    home.keyp(&["add", "anthropic", "--stdin"])
        .write_stdin("sk-one\n")
        .assert()
        .success();
    home.keyp(&["add", "my-service.api", "--base-path", "/v2"])
        .args(["--url", "https://api.example.com:8443"])
        .write_stdin("sk-custom\n")
        .assert()
        .success();

    let keys = home.list();
    assert_eq!(keys[0]["env"], "ANTHROPIC_API_KEY");
    assert_eq!(keys[0]["target"]["auth"], json!({"header": "x-api-key"}));
    assert_eq!(keys[1]["env"], "MY_SERVICE_API_KEY");
    assert_eq!(keys[1]["target"]["auth"], "bearer");
    home.keyp(&["ls"]).assert().success().stdout(
        contains("api.example.com:8443")
            .and(contains("just now"))
            .and(contains("sk-").not()),
    );

    home.keyp(&["show", "anthropic"])
        .assert()
        .success()
        .stdout("sk-one\n");
    home.keyp(&["edit", "anthropic"])
        .write_stdin("sk-two\n")
        .assert()
        .success();
    home.keyp(&["show", "anthropic"])
        .assert()
        .success()
        .stdout("sk-two\n");

    // succeeding with nothing on stdin shows that the value was left alone
    home.keyp(&["edit", "my-service.api", "--header", "x-key"])
        .args(["--env", "SERVICE_TOKEN"])
        .assert()
        .success();
    let custom = &home.list()[1];
    assert_eq!(custom["env"], "SERVICE_TOKEN");
    assert_eq!(
        custom["target"],
        json!({
            "base_url": "https://api.example.com:8443",
            "auth": {"header": "x-key"},
            "base_url_env": null,
            "base_path": "/v2",
        })
    );
}

#[test]
fn add_recognizes_a_key_and_names_it() {
    let home = Home::new();
    home.keyp(&["add", "--stdin"])
        .write_stdin("sk-or-v1-test\n")
        .assert()
        .success()
        .stderr(contains("keyp run curl https://openrouter.ai/"));
    home.keyp(&["add", "--stdin"])
        .write_stdin("something-else\n")
        .assert()
        .failure()
        .stderr(contains("pass a name"));
    home.keyp(&["add", "openrouter", "--stdin"])
        .write_stdin("sk-or-v1-other\n")
        .assert()
        .failure()
        .stderr(contains("keyp edit openrouter"));

    let keys = home.list();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0]["name"], "openrouter");
    assert_eq!(keys[0]["env"], "OPENROUTER_API_KEY");
}

#[test]
fn a_named_key_is_not_tied_to_a_provider_by_its_prefix() {
    let home = Home::new();
    home.keyp(&["add", "work", "--stdin"])
        .write_stdin("sk-proj-test\n")
        .assert()
        .success()
        .stderr(contains("keyp edit work --preset openai"))
        .stderr(contains("api.openai.com").not());

    let keys = home.list();
    assert_eq!(keys[0]["env"], "WORK_API_KEY");
    assert!(keys[0]["target"].is_null());
}

#[test]
fn a_known_address_brings_its_providers_settings() {
    let home = Home::new();
    home.keyp(&["add", "openai", "--stdin"])
        .write_stdin("sk-proj-test\n")
        .assert()
        .success();
    home.keyp(&[
        "add",
        "11labs",
        "--url",
        "https://api.elevenlabs.io",
        "--stdin",
    ])
    .write_stdin("sk_test-value\n")
    .assert()
    .success();
    home.keyp(&["edit", "openai", "--url", "https://api.elevenlabs.io"])
        .assert()
        .failure()
        .stderr(contains("looks like a key for openai"));
    home.keyp(&["edit", "openai", "--stdin"])
        .write_stdin("sk-ant-test\n")
        .assert()
        .failure()
        .stderr(contains("nothing was changed"));
    home.keyp(&["show", "openai"])
        .assert()
        .success()
        .stdout("sk-proj-test\n");
    home.keyp(&["add", "elevenlabs", "--stdin"])
        .write_stdin("sk-proj-test\n")
        .assert()
        .failure()
        .stderr(contains("looks like a key for openai"));
    home.keyp(&[
        "edit",
        "openai",
        "--url",
        "https://api.elevenlabs.io",
        "--stdin",
    ])
    .write_stdin("sk_other-value\n")
    .assert()
    .success();

    let keys = home.list();
    assert_eq!(keys.len(), 2);
    for key in keys {
        assert_eq!(key["env"], "ELEVENLABS_API_KEY");
        assert_eq!(
            key["target"],
            json!({
                "base_url": "https://api.elevenlabs.io",
                "auth": {"header": "xi-api-key"},
                "base_url_env": null,
                "base_path": "",
            })
        );
    }
}

#[test]
fn rm_needs_confirmation_and_removes_all_or_nothing() {
    let home = Home::new();
    home.keyp(&["add", "1password"])
        .write_stdin("sk-value")
        .assert()
        .success();
    home.keyp(&["rm", "1password"])
        .assert()
        .failure()
        .stderr(contains("-y"));
    home.keyp(&["rm", "1password", "missing", "-y"])
        .assert()
        .failure()
        .stderr(contains("missing"));
    let keys = home.list();
    assert_eq!(keys[0]["env"], "_1PASSWORD_API_KEY");
    assert_eq!(keys[0]["target"], Value::Null);

    home.keyp(&["rm", "1password", "1password", "-y"])
        .assert()
        .success();
    assert!(home.list().is_empty());
}

#[test]
fn import_rewrites_values_as_references() {
    let home = Home::new();
    let file = home.path(".env");
    let path = file.to_str().unwrap();
    fs::write(
        &file,
        "# keys\nexport OPENAI_API_KEY=sk-openai\nOPENAI_KEY=\"sk-other\"\n\
         DB_PASSWORD='sk-db'\nPORT=3000\nEMPTY_TOKEN=\nOLD_TOKEN=keyp://old\n",
    )
    .unwrap();
    #[cfg(unix)]
    fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o640)).unwrap();

    home.keyp(&["import", path, "--rewrite"])
        .assert()
        .success()
        .stderr(contains("openai-2").and(contains("sk-").not()));
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "# keys\nexport OPENAI_API_KEY=keyp://openai\nOPENAI_KEY=keyp://openai-2\n\
         DB_PASSWORD=keyp://db-password\nPORT=3000\nEMPTY_TOKEN=\nOLD_TOKEN=keyp://old\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    let changed = "OPENAI_API_KEY=sk-changed\nPORT=3000\n";
    fs::write(&file, changed).unwrap();
    home.keyp(&["import", path, "--rewrite"])
        .assert()
        .success()
        .stderr(contains("--overwrite").and(contains("sk-").not()));
    assert_eq!(fs::read_to_string(&file).unwrap(), changed);

    #[cfg(unix)]
    let path = {
        let link = home.path("link.env");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        link
    };
    home.keyp(&["import"])
        .arg(path)
        .args(["--overwrite", "--all", "--rewrite"])
        .assert()
        .success()
        .stderr(contains("Updated openai").and(contains("Imported port")));
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "OPENAI_API_KEY=keyp://openai\nPORT=keyp://port\n"
    );
    #[cfg(unix)]
    assert!(
        fs::symlink_metadata(home.path("link.env"))
            .unwrap()
            .is_symlink()
    );
    home.keyp(&["show", "openai"])
        .assert()
        .success()
        .stdout("sk-changed\n");
}
