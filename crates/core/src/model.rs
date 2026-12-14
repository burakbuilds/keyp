use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use url::{Host, Url};
use zeroize::Zeroizing;

use crate::{Error, Result};

#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.expose())
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::new)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    Bearer,
    Header(String),
}

impl Auth {
    pub fn header(&self) -> &str {
        match self {
            Self::Bearer => "authorization",
            Self::Header(name) => name,
        }
    }

    pub fn value(&self, key: &str) -> String {
        match self {
            Self::Bearer => format!("Bearer {key}"),
            Self::Header(_) => key.to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub base_url: String,
    pub auth: Auth,
    #[serde(default)]
    pub base_url_env: Option<String>,
    #[serde(default)]
    pub base_path: String,
}

impl Target {
    pub fn url(&self) -> Result<Url> {
        let invalid = |reason| Error::InvalidUrl(self.base_url.clone(), reason);
        let url = Url::parse(&self.base_url).map_err(|_| invalid("not a URL"))?;
        let loopback = match url.host() {
            Some(Host::Domain(domain)) => domain == "localhost",
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            None => return Err(invalid("missing host")),
        };
        if !(url.scheme() == "https" || (url.scheme() == "http" && loopback)) {
            return Err(invalid(
                "must use https (http is allowed for localhost only)",
            ));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(invalid("must not contain credentials"));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(invalid("must not contain a query or fragment"));
        }
        Ok(url)
    }

    pub fn validate(&self) -> Result<()> {
        self.url()?;
        if let Auth::Header(name) = &self.auth {
            let token = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
            // Headers the proxy drops or that change how a request is framed.
            let reserved = [
                "connection",
                "content-length",
                "expect",
                "host",
                "keep-alive",
                "proxy-authorization",
                "te",
                "trailer",
                "transfer-encoding",
                "upgrade",
            ];
            if name.is_empty()
                || !name.chars().all(token)
                || reserved.contains(&name.to_ascii_lowercase().as_str())
            {
                return Err(Error::InvalidHeader(name.clone()));
            }
        }
        if let Some(env) = &self.base_url_env {
            validate_env(env)?;
        }
        // It ends up in URLs and in the dotenv lines of `serve`.
        let path_char = |c: char| c.is_ascii_graphic() && !"?#\\".contains(c);
        let path = &self.base_path;
        if !path.is_empty() && !(path.starts_with('/') && path.chars().all(path_char)) {
            return Err(Error::InvalidBasePath(path.clone()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub value: Secret,
    pub env: String,
    #[serde(default)]
    pub target: Option<Target>,
    pub created_at: u64,
    pub updated_at: u64,
}

impl Entry {
    pub fn new(
        name: impl Into<String>,
        value: Secret,
        env: impl Into<String>,
        target: Option<Target>,
    ) -> Result<Self> {
        let now = now();
        let entry = Self {
            name: name.into(),
            value,
            env: env.into(),
            target,
            created_at: now,
            updated_at: now,
        };
        entry.validate()?;
        Ok(entry)
    }

    pub fn validate(&self) -> Result<()> {
        validate_name(&self.name)?;
        validate_env(&self.env)?;
        let value = self.value.expose();
        // Multi-line values work as environment variables, but no HTTP header can carry them.
        let newline_allowed = self.target.is_none();
        if value.is_empty()
            || value
                .chars()
                .any(|c| c.is_control() && !(c == '\n' && newline_allowed))
        {
            return Err(Error::InvalidValue);
        }
        if let Some(target) = &self.target {
            target.validate()?;
        }
        Ok(())
    }

    pub fn base_url_env(&self) -> Option<String> {
        let target = self.target.as_ref()?;
        Some(
            target
                .base_url_env
                .clone()
                .unwrap_or_else(|| format!("{}_BASE_URL", env_stem(&self.env))),
        )
    }
}

fn env_stem(env: &str) -> &str {
    [
        "_SECRET_KEY",
        "_API_KEY",
        "_API_TOKEN",
        "_TOKEN",
        "_SECRET",
        "_KEY",
    ]
    .iter()
    .find_map(|suffix| env.strip_suffix(suffix))
    .filter(|stem| !stem.is_empty())
    .unwrap_or(env)
}

pub fn name_from_env(env: &str) -> String {
    if let Some(preset) = crate::presets::by_env(env) {
        return preset.name.to_owned();
    }
    let name = env_stem(env).to_ascii_lowercase().replace('_', "-");
    match name.trim_matches('-') {
        "" => "key".to_owned(),
        name => name.chars().take(64).collect(),
    }
}

pub fn env_from_name(name: &str) -> String {
    if name.is_empty() {
        return String::new();
    }
    let mut env = name
        .to_ascii_uppercase()
        .replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    if env.starts_with(|c: char| c.is_ascii_digit()) {
        env.insert(0, '_');
    }
    if ["_KEY", "_TOKEN", "_SECRET"]
        .iter()
        .any(|suffix| env.ends_with(suffix))
    {
        env
    } else if env.ends_with("_API") {
        env + "_KEY"
    } else {
        env + "_API_KEY"
    }
}

pub fn validate_name(name: &str) -> Result<()> {
    let first = name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit());
    let rest = name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c));
    if first && rest && name.len() <= 64 {
        Ok(())
    } else {
        Err(Error::InvalidName(name.to_owned()))
    }
}

pub fn validate_env(env: &str) -> Result<()> {
    let first = env.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
    if first && env.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        Ok(())
    } else {
        Err(Error::InvalidEnv(env.to_owned()))
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

pub fn new_token() -> String {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).expect("system random number generator is unavailable");
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("keyp-{hex}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(base_url: &str) -> Target {
        Target {
            base_url: base_url.into(),
            auth: Auth::Bearer,
            base_url_env: None,
            base_path: String::new(),
        }
    }

    #[test]
    fn base_urls_must_be_https_or_loopback() {
        assert!(target("https://api.openai.com").url().is_ok());
        assert!(target("http://localhost:11434").url().is_ok());
        assert!(target("http://127.0.0.1:8080").url().is_ok());
        for url in [
            "http://api.openai.com",
            "http://127.0.0.1.example.com",
            "https://user:pass@api.openai.com",
            "https://api.openai.com/?key=1",
            "file:///etc/passwd",
        ] {
            assert!(target(url).url().is_err(), "{url}");
        }
    }

    #[test]
    fn names_and_env_vars_are_validated() {
        assert!(validate_name("openai-work.2").is_ok());
        for name in ["", "-x", "Open", "a/b", "a b", ".."] {
            assert!(validate_name(name).is_err(), "{name}");
        }
        assert!(validate_env("OPENAI_API_KEY").is_ok());
        assert!(validate_env("1KEY").is_err());
        assert!(validate_env("A=B").is_err());
    }

    #[test]
    fn env_vars_derive_from_names() {
        for (name, env) in [
            ("my-service", "MY_SERVICE_API_KEY"),
            ("acme.api", "ACME_API_KEY"),
            ("npm-token", "NPM_TOKEN"),
            ("2fa", "_2FA_API_KEY"),
            ("", ""),
        ] {
            assert_eq!(env_from_name(name), env);
        }
    }

    #[test]
    fn names_derive_from_env_vars() {
        assert_eq!(name_from_env("OPENAI_API_KEY"), "openai");
        assert_eq!(name_from_env("MY_SERVICE_TOKEN"), "my-service");
        assert_eq!(name_from_env("__"), "key");
    }

    #[test]
    fn base_paths_must_be_plain_paths() {
        let with_path = |base_path: &str| Target {
            base_path: base_path.into(),
            ..target("https://api.openai.com")
        };
        for path in ["", "/", "/api/v1"] {
            assert!(with_path(path).validate().is_ok(), "{path}");
        }
        for path in [
            "v1",
            "/v1\nPATH=x",
            "/a b",
            "/v1?x=1",
            "/v1#x",
            "@example.com",
        ] {
            assert!(with_path(path).validate().is_err(), "{path}");
        }
    }

    #[test]
    fn only_keys_without_a_target_may_span_lines() {
        let entry = |target| Entry::new("pem", Secret::new("a\nb"), "PEM", target);
        assert!(entry(None).is_ok());
        assert!(entry(Some(target("https://api.openai.com"))).is_err());
        assert!(Entry::new("cr", Secret::new("a\r"), "CR", None).is_err());
    }
}
