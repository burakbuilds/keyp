use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no vault found; run `keyp init` or `keyp add`")]
    NoVault,
    #[error("a vault already exists at {0}")]
    VaultExists(PathBuf),
    #[error("no key named `{0}`")]
    NotFound(String),
    #[error("a key named `{0}` already exists")]
    AlreadyExists(String),
    #[error(
        "invalid name `{0}`: use up to 64 lowercase letters, digits, `.`, `_` or `-`, \
         starting with a letter or digit"
    )]
    InvalidName(String),
    #[error("invalid environment variable name `{0}`")]
    InvalidEnv(String),
    #[error("invalid base URL `{0}`: {1}")]
    InvalidUrl(String, &'static str),
    #[error("invalid header name `{0}`")]
    InvalidHeader(String),
    #[error("invalid base path `{0}`: start it with `/` and leave out spaces, `?` and `#`")]
    InvalidBasePath(String),
    #[error("the value is empty or contains control characters")]
    InvalidValue,
    #[error("the passphrase is empty")]
    EmptyPassphrase,
    #[error("wrong passphrase")]
    WrongPassphrase,
    #[error("keychain: {0}")]
    Keychain(String),
    #[error("authentication was not confirmed: {0}")]
    Denied(String),
    #[error("clipboard: {0}")]
    Clipboard(String),
    #[error("vault is unreadable: {0}")]
    Corrupt(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
