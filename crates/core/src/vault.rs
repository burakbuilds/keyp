use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::SystemTime;

use age::secrecy::{ExposeSecret, SecretString};
use age::{DecryptError, pq, scrypt};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{Entry, Error, Result, keystore, new_token, now, presence};

const VAULT: &str = "vault.age";
const IDENTITY: &str = "identity.age";
const KEY_ID: &str = "key-id";
const LOCK: &str = "lock";
const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Keychain,
    Passphrase,
}

#[derive(Default, Serialize, Deserialize)]
struct Data {
    version: u32,
    #[serde(default)]
    proxy_token: Option<String>,
    /// Part of the encrypted data, so that editing a file cannot turn the prompt off.
    #[serde(default)]
    prompt_off: bool,
    entries: BTreeMap<String, Entry>,
}

/// Changes whenever `vault.age` is replaced: modification time, length and (on Unix) inode.
type Stamp = Option<(SystemTime, u64, u64)>;

#[derive(Deserialize)]
struct Header {
    version: u32,
}

pub struct Vault {
    dir: PathBuf,
    mode: Mode,
    identity: pq::Identity,
    data: Data,
    stamp: Stamp,
}

impl Vault {
    pub fn default_dir() -> Result<PathBuf> {
        if let Some(dir) = std::env::var_os("KEYP_HOME").filter(|dir| !dir.is_empty()) {
            return Ok(dir.into());
        }
        dirs::data_dir()
            .map(|dir| dir.join("keyp"))
            .ok_or_else(|| std::io::Error::other("no data directory; set KEYP_HOME").into())
    }

    pub fn mode_at(dir: &Path) -> Option<Mode> {
        if !present(&dir.join(VAULT)) {
            None
        } else if present(&dir.join(IDENTITY)) {
            Some(Mode::Passphrase)
        } else {
            Some(Mode::Keychain)
        }
    }

    pub fn create_keychain(dir: &Path) -> Result<Self> {
        let identity = pq::Identity::generate();
        let key_id = new_token();
        let mut stored = false;
        let created = Self::create(dir, Mode::Keychain, identity, |identity| {
            keystore::store(&key_id, identity.to_string().expose_secret())?;
            stored = true;
            write_atomic(&dir.join(KEY_ID), key_id.as_bytes())
        });
        if created.is_err() && stored {
            // Do not leave behind a key that no vault uses; the original error matters more.
            let _ = keystore::delete(&key_id);
        }
        created
    }

    pub fn create_passphrase(dir: &Path, passphrase: &str) -> Result<Self> {
        if passphrase.is_empty() {
            return Err(Error::EmptyPassphrase);
        }
        let identity = pq::Identity::generate();
        Self::create(dir, Mode::Passphrase, identity, |identity| {
            let recipient = scrypt::Recipient::new(SecretString::from(passphrase.to_owned()));
            let sealed = age::encrypt(&recipient, identity.to_string().expose_secret().as_bytes())
                .map_err(|error| Error::Corrupt(error.to_string()))?;
            write_atomic(&dir.join(IDENTITY), &sealed)
        })
    }

    fn create(
        dir: &Path,
        mode: Mode,
        identity: pq::Identity,
        save_identity: impl FnOnce(&pq::Identity) -> Result<()>,
    ) -> Result<Self> {
        create_private_dir(dir)?;
        let _lock = lock(dir)?;
        if Self::mode_at(dir).is_some() {
            return Err(Error::VaultExists(dir.to_owned()));
        }
        // What an interrupted creation left behind would decide the mode of the new vault.
        for leftover in [IDENTITY, KEY_ID] {
            remove_if_present(&dir.join(leftover))?;
        }
        save_identity(&identity)?;
        let data = Data {
            version: VERSION,
            ..Data::default()
        };
        let stamp = save(dir, &identity, &data)?;
        Ok(Self {
            dir: dir.to_owned(),
            mode,
            identity,
            data,
            stamp,
        })
    }

    pub fn open_keychain(dir: &Path) -> Result<Self> {
        if Self::mode_at(dir).is_none() {
            return Err(Error::NoVault);
        }
        let path = dir.join(KEY_ID);
        let key_id = match fs::read_to_string(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Err(Error::Corrupt(format!(
                    "neither {IDENTITY} nor {KEY_ID} is in {}",
                    dir.display()
                )));
            }
            key_id => key_id.map_err(at(&path))?,
        };
        let identity = keystore::load(key_id.trim())?;
        Self::open(dir, Mode::Keychain, &identity)
    }

    pub fn open_passphrase(dir: &Path, passphrase: &str) -> Result<Self> {
        if Self::mode_at(dir).is_none() {
            return Err(Error::NoVault);
        }
        let path = dir.join(IDENTITY);
        let sealed = fs::read(&path).map_err(at(&path))?;
        let key = scrypt::Identity::new(SecretString::from(passphrase.to_owned()));
        let identity = age::decrypt(&key, &sealed).map_err(|error| match error {
            DecryptError::DecryptionFailed
            | DecryptError::KeyDecryptionFailed
            | DecryptError::NoMatchingKeys => Error::WrongPassphrase,
            error => Error::Corrupt(format!("{IDENTITY}: {error}")),
        })?;
        let identity = Zeroizing::new(identity);
        let identity = std::str::from_utf8(&identity)
            .map_err(|_| Error::Corrupt("identity is not text".into()))?;
        Self::open(dir, Mode::Passphrase, identity)
    }

    fn open(dir: &Path, mode: Mode, identity: &str) -> Result<Self> {
        let identity =
            pq::Identity::from_str(identity).map_err(|error| Error::Corrupt(error.to_owned()))?;
        let (data, stamp) = load(dir, &identity)?;
        Ok(Self {
            dir: dir.to_owned(),
            mode,
            identity,
            data,
            stamp,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.data.entries.values()
    }

    pub fn get(&self, name: &str) -> Result<&Entry> {
        self.data
            .entries
            .get(name)
            .ok_or_else(|| Error::NotFound(name.to_owned()))
    }

    /// Asks the user to confirm, unless the prompt was turned off.
    pub fn authorize(&self, reason: &str) -> Result<()> {
        // Read again, so that a running app notices when the prompt is turned back on.
        let (data, _) = load(&self.dir, &self.identity)?;
        if data.prompt_off {
            return Ok(());
        }
        authorize(self.mode, reason)
    }

    pub fn prompts(&self) -> bool {
        !self.data.prompt_off
    }

    /// Turning the prompt off asks one last time.
    pub fn set_prompt(&mut self, on: bool) -> Result<()> {
        let mode = self.mode;
        self.mutate(|data| {
            if !on && !data.prompt_off {
                authorize(mode, "stop asking before your keys are revealed")?;
            }
            data.prompt_off = !on;
            Ok(())
        })
    }

    pub fn add(&mut self, entry: Entry) -> Result<()> {
        entry.validate()?;
        self.mutate(|data| {
            if data.entries.contains_key(&entry.name) {
                return Err(Error::AlreadyExists(entry.name));
            }
            data.entries.insert(entry.name.clone(), entry);
            Ok(())
        })
    }

    pub fn update(&mut self, name: &str, change: impl FnOnce(&mut Entry)) -> Result<()> {
        let mode = self.mode;
        self.mutate(|data| {
            let current = data
                .entries
                .get_mut(name)
                .ok_or_else(|| Error::NotFound(name.to_owned()))?;
            let mut next = current.clone();
            change(&mut next);
            next.name = current.name.clone();
            next.created_at = current.created_at;
            next.updated_at = now();
            next.validate()?;
            if redirects(current, &next) && !data.prompt_off {
                authorize(mode, &format!("change where {name} is sent"))?;
            }
            *current = next;
            Ok(())
        })
    }

    pub fn remove(&mut self, name: &str) -> Result<()> {
        self.mutate(|data| {
            data.entries
                .remove(name)
                .map(drop)
                .ok_or_else(|| Error::NotFound(name.to_owned()))
        })
    }

    pub fn proxy_token(&mut self) -> Result<String> {
        if let Some(token) = &self.data.proxy_token {
            return Ok(token.clone());
        }
        self.mutate(|data| Ok(data.proxy_token.get_or_insert_with(new_token).clone()))
    }

    pub fn refresh(&mut self) -> Result<bool> {
        if stamp(&self.dir) == self.stamp {
            return Ok(false);
        }
        (self.data, self.stamp) = load(&self.dir, &self.identity)?;
        Ok(true)
    }

    fn mutate<T>(&mut self, change: impl FnOnce(&mut Data) -> Result<T>) -> Result<T> {
        let _lock = lock(&self.dir)?;
        // Change a fresh copy, so that a failure leaves this handle as it was.
        let (mut data, _) = load(&self.dir, &self.identity)?;
        let output = change(&mut data)?;
        self.stamp = save(&self.dir, &self.identity, &data)?;
        self.data = data;
        Ok(output)
    }
}

fn authorize(mode: Mode, reason: &str) -> Result<()> {
    match mode {
        Mode::Keychain => presence::confirm(reason),
        Mode::Passphrase => Ok(()),
    }
}

// A new destination would receive the key on the next proxied request.
fn redirects(current: &Entry, next: &Entry) -> bool {
    next.target.as_ref().is_some_and(|next| {
        current
            .target
            .as_ref()
            .is_none_or(|current| current.base_url != next.base_url || current.auth != next.auth)
    })
}

fn save(dir: &Path, identity: &pq::Identity, data: &Data) -> Result<Stamp> {
    let plain = Zeroizing::new(
        serde_json::to_vec(data).map_err(|error| Error::Corrupt(error.to_string()))?,
    );
    let sealed = age::encrypt(&identity.to_public(), &plain)
        .map_err(|error| Error::Corrupt(error.to_string()))?;
    write_atomic(&dir.join(VAULT), &sealed)?;
    Ok(stamp(dir))
}

fn load(dir: &Path, identity: &pq::Identity) -> Result<(Data, Stamp)> {
    let stamp = stamp(dir);
    let path = dir.join(VAULT);
    let sealed = fs::read(&path).map_err(at(&path))?;
    let plain = age::decrypt(identity, &sealed).map_err(|error| match error {
        DecryptError::NoMatchingKeys => Error::Corrupt(format!("the key does not open {VAULT}")),
        error => Error::Corrupt(format!("{VAULT}: {error}")),
    })?;
    Ok((parse(&Zeroizing::new(plain))?, stamp))
}

fn parse(plain: &[u8]) -> Result<Data> {
    // serde's messages can quote values, so only the position is reported.
    let invalid = |error: serde_json::Error| {
        Error::Corrupt(format!(
            "invalid data at line {} column {}",
            error.line(),
            error.column()
        ))
    };
    // Checked first: a newer layout should ask for an update, not look damaged.
    let Header { version } = serde_json::from_slice(plain).map_err(invalid)?;
    if version != VERSION {
        return Err(Error::Corrupt(format!(
            "unsupported vault version {version}; update keyp"
        )));
    }
    serde_json::from_slice(plain).map_err(invalid)
}

fn stamp(dir: &Path) -> Stamp {
    let metadata = fs::metadata(dir.join(VAULT)).ok()?;
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&metadata);
    #[cfg(not(unix))]
    let inode = 0;
    Some((metadata.modified().ok()?, metadata.len(), inode))
}

/// Anything but a clear "not found" counts, so that an unreadable vault or a dangling link is
/// never overwritten.
fn present(path: &Path) -> bool {
    !matches!(path.symlink_metadata(), Err(error) if error.kind() == ErrorKind::NotFound)
}

fn at(path: &Path) -> impl FnOnce(std::io::Error) -> Error {
    move |error| std::io::Error::new(error.kind(), format!("{}: {error}", path.display())).into()
}

fn lock(dir: &Path) -> Result<File> {
    let path = dir.join(LOCK);
    private_file()
        .create(true)
        .truncate(false)
        .open(&path)
        .and_then(|file| file.lock().map(|()| file))
        .map_err(at(&path))
}

fn private_file() -> fs::OpenOptions {
    let mut options = File::options();
    options.write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

fn create_private_dir(dir: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(at(dir))
}

fn remove_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(at(path)(error)),
        _ => Ok(()),
    }
}

/// Callers hold the vault lock, so the temporary name is never shared.
fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let temporary = path.with_extension("tmp");
    // A leftover may have other permissions or be a link; always start from a new file.
    remove_if_present(&temporary)?;
    let written = private_file()
        .create_new(true)
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(contents)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temporary, path));
    if let Err(error) = written {
        let _ = fs::remove_file(&temporary);
        return Err(at(path)(error));
    }
    // Makes the rename durable; not every filesystem can, and the data is already in place.
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        let _ = File::open(dir).and_then(|dir| dir.sync_all());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Secret;

    fn entry(name: &str, value: &str) -> Entry {
        Entry::new(name, Secret::new(value), "KEY", None).unwrap()
    }

    #[test]
    fn passphrase_vault_round_trips_and_stays_encrypted() {
        let home = tempfile::tempdir().unwrap();
        let mut vault = Vault::create_passphrase(home.path(), "correct horse").unwrap();
        let mut other = Vault::open_passphrase(home.path(), "correct horse").unwrap();
        vault.add(entry("one", "sk-one-secret")).unwrap();
        other.add(entry("two", "sk-two-secret")).unwrap();

        assert!(vault.refresh().unwrap());
        assert_eq!(vault.entries().count(), 2);
        assert!(matches!(
            vault.add(entry("one", "x")),
            Err(Error::AlreadyExists(_))
        ));
        vault
            .update("one", |entry| entry.value = Secret::new("sk-rotated"))
            .unwrap();
        vault.remove("two").unwrap();

        let reopened = Vault::open_passphrase(home.path(), "correct horse").unwrap();
        assert_eq!(reopened.get("one").unwrap().value.expose(), "sk-rotated");
        assert!(reopened.get("two").is_err());
        let sealed = fs::read(home.path().join(VAULT)).unwrap();
        assert!(!sealed.windows(3).any(|window| window == b"sk-"));
        assert!(matches!(
            Vault::open_passphrase(home.path(), "wrong"),
            Err(Error::WrongPassphrase)
        ));
        assert!(matches!(
            Vault::create_passphrase(home.path(), "again"),
            Err(Error::VaultExists(_))
        ));
    }

    fn create(dir: &Path) -> Vault {
        Vault::create_passphrase(dir, "correct horse").unwrap()
    }

    /// Another handle on the same vault, without paying for the passphrase again.
    fn reopen(vault: &Vault) -> Vault {
        let identity = vault.identity.to_string();
        Vault::open(&vault.dir, vault.mode, identity.expose_secret()).unwrap()
    }

    #[test]
    fn a_half_created_vault_can_be_created_again() {
        let home = tempfile::tempdir().unwrap();
        fs::write(home.path().join(IDENTITY), "half").unwrap();
        fs::write(home.path().join("vault.tmp"), "half").unwrap();
        assert_eq!(Vault::mode_at(home.path()), None);
        assert!(matches!(
            Vault::open_passphrase(home.path(), "correct horse"),
            Err(Error::NoVault)
        ));
        create(home.path());
        Vault::open_passphrase(home.path(), "correct horse").unwrap();
        assert!(!home.path().join("vault.tmp").exists());
    }

    #[test]
    fn the_prompt_is_on_until_it_is_turned_off() {
        let home = tempfile::tempdir().unwrap();
        let mut vault = create(home.path());
        let other = reopen(&vault);
        assert!(vault.prompts());

        vault.set_prompt(false).unwrap();
        assert!(!reopen(&vault).prompts());
        other.authorize("reveal one").unwrap();

        vault.set_prompt(true).unwrap();
        assert!(reopen(&vault).prompts());
        assert!(!parse(br#"{"version":1,"entries":{}}"#).unwrap().prompt_off);
    }

    #[test]
    fn empty_passphrases_are_refused() {
        let home = tempfile::tempdir().unwrap();
        assert!(matches!(
            Vault::create_passphrase(home.path(), ""),
            Err(Error::EmptyPassphrase)
        ));
        assert_eq!(Vault::mode_at(home.path()), None);
    }

    #[test]
    fn damaged_files_are_not_reported_as_a_wrong_passphrase() {
        let home = tempfile::tempdir().unwrap();
        let vault = create(home.path());
        fs::write(home.path().join(VAULT), "not an age file").unwrap();
        assert!(matches!(
            load(home.path(), &vault.identity),
            Err(Error::Corrupt(_))
        ));
        fs::write(home.path().join(IDENTITY), "not an age file").unwrap();
        assert!(matches!(
            Vault::open_passphrase(home.path(), "correct horse"),
            Err(Error::Corrupt(_))
        ));
        fs::remove_file(home.path().join(IDENTITY)).unwrap();
        assert!(matches!(
            Vault::open_keychain(home.path()),
            Err(Error::Corrupt(_))
        ));
    }

    #[test]
    fn unreadable_data_is_explained_without_quoting_it() {
        let newer = parse(br#"{"version":2,"entries":[]}"#).err().unwrap();
        assert!(newer.to_string().contains("update keyp"), "{newer}");
        let damaged = parse(br#"{"version":1,"entries":"sk-secret"}"#)
            .err()
            .unwrap();
        assert!(!damaged.to_string().contains("sk-secret"), "{damaged}");
    }

    #[test]
    fn refresh_sees_a_rotation_of_the_same_length() {
        let home = tempfile::tempdir().unwrap();
        let mut vault = create(home.path());
        vault.add(entry("one", "sk-aaaa")).unwrap();
        let mut reader = reopen(&vault);
        assert!(!reader.refresh().unwrap());
        vault
            .update("one", |entry| entry.value = Secret::new("sk-bbbb"))
            .unwrap();
        assert!(reader.refresh().unwrap());
        assert_eq!(reader.get("one").unwrap().value.expose(), "sk-bbbb");
    }

    #[test]
    fn concurrent_writers_lose_nothing() {
        let home = tempfile::tempdir().unwrap();
        let vault = create(home.path());
        std::thread::scope(|scope| {
            for writer in 0..4 {
                let mut handle = reopen(&vault);
                scope.spawn(move || {
                    for index in 0..10 {
                        handle
                            .add(entry(&format!("k{writer}-{index}"), "v"))
                            .unwrap();
                    }
                });
            }
        });
        assert_eq!(reopen(&vault).entries().count(), 40);
    }

    #[cfg(unix)]
    #[test]
    fn files_are_private() {
        use std::os::unix::fs::PermissionsExt;

        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("vault");
        create(&dir).add(entry("one", "v")).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        for name in [VAULT, IDENTITY, LOCK] {
            assert_eq!(mode(&dir.join(name)), 0o600, "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_vault_link_is_not_overwritten() {
        let home = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(home.path().join("gone"), home.path().join(VAULT)).unwrap();
        fs::write(home.path().join(IDENTITY), "the only key").unwrap();
        assert!(matches!(
            Vault::create_passphrase(home.path(), "correct horse"),
            Err(Error::VaultExists(_))
        ));
        assert_eq!(
            fs::read(home.path().join(IDENTITY)).unwrap(),
            b"the only key"
        );
    }

    #[test]
    fn only_a_new_destination_counts_as_redirecting() {
        let plain = entry("openai", "sk-1");
        let mut aimed = plain.clone();
        aimed.target = crate::presets::find("openai").map(|preset| preset.target());
        let mut moved = aimed.clone();
        moved.target.as_mut().unwrap().base_url = "https://example.com".into();
        let mut renamed = aimed.clone();
        renamed.env = "OTHER".into();
        renamed.value = Secret::new("sk-2");

        assert!(redirects(&plain, &aimed));
        assert!(redirects(&aimed, &moved));
        assert!(!redirects(&aimed, &renamed));
        assert!(!redirects(&aimed, &plain));
    }
}
