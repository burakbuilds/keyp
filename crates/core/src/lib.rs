pub mod clipboard;
pub mod envfile;
mod error;
mod keystore;
mod model;
pub mod presence;
pub mod presets;
mod vault;

pub use error::{Error, Result};
pub use model::{
    Auth, Entry, Secret, Target, env_from_name, name_from_env, new_token, now, validate_env,
    validate_name,
};
pub use vault::{Mode, Vault};
pub use zeroize::Zeroizing;
