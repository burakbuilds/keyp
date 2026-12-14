use zeroize::Zeroizing;

use crate::{Error, Result};

const SERVICE: &str = "keyp";

fn failed(error: &keyring::Error) -> Error {
    if matches!(error, keyring::Error::NoEntry) {
        return Error::Keychain(
            "the vault key is not in the system keychain (deleted, or the vault was copied from \
             another machine or user)"
                .into(),
        );
    }
    #[cfg(target_os = "macos")]
    let hint = if crate::presence::has_gui() {
        ""
    } else {
        " (SSH and background sessions usually cannot use the login keychain; for headless use, \
         create a passphrase vault with `keyp init --passphrase`)"
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let hint = " (keychain vaults need a running Secret Service such as GNOME Keyring or KWallet)";
    #[cfg(not(unix))]
    let hint = "";
    Error::Keychain(format!("{error}{hint}"))
}

fn entry(account: &str) -> Result<keyring::Entry> {
    // `Entry::new` only says that there is no store, not why it could not be set up.
    if let Err(error) = keyring::Entry::store_status() {
        return Err(failed(error));
    }
    keyring::Entry::new(SERVICE, account).map_err(|error| failed(&error))
}

pub(crate) fn store(account: &str, secret: &str) -> Result<()> {
    entry(account)?
        .set_password(secret)
        .map_err(|error| failed(&error))
}

pub(crate) fn load(account: &str) -> Result<Zeroizing<String>> {
    entry(account)?
        .get_password()
        .map(Zeroizing::new)
        .map_err(|error| failed(&error))
}

pub(crate) fn delete(account: &str) -> Result<()> {
    entry(account)?
        .delete_credential()
        .map_err(|error| failed(&error))
}
