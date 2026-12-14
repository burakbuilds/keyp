use crate::{Auth, Target};

pub struct Preset {
    pub name: &'static str,
    pub env: &'static str,
    pub base_url: &'static str,
    pub header: Option<&'static str>,
    pub base_url_env: Option<&'static str>,
    pub base_path: &'static str,
}

impl Preset {
    pub fn target(&self) -> Target {
        Target {
            base_url: self.base_url.to_owned(),
            auth: self
                .header
                .map_or(Auth::Bearer, |header| Auth::Header(header.to_owned())),
            base_url_env: self.base_url_env.map(str::to_owned),
            base_path: self.base_path.to_owned(),
        }
    }
}

const fn bearer(
    name: &'static str,
    env: &'static str,
    base_url: &'static str,
    base_url_env: Option<&'static str>,
    base_path: &'static str,
) -> Preset {
    Preset {
        name,
        env,
        base_url,
        header: None,
        base_url_env,
        base_path,
    }
}

pub const PRESETS: &[Preset] = &[
    bearer(
        "openai",
        "OPENAI_API_KEY",
        "https://api.openai.com",
        Some("OPENAI_BASE_URL"),
        "/v1",
    ),
    Preset {
        name: "anthropic",
        env: "ANTHROPIC_API_KEY",
        base_url: "https://api.anthropic.com",
        header: Some("x-api-key"),
        base_url_env: Some("ANTHROPIC_BASE_URL"),
        base_path: "",
    },
    Preset {
        name: "google",
        env: "GEMINI_API_KEY",
        base_url: "https://generativelanguage.googleapis.com",
        header: Some("x-goog-api-key"),
        base_url_env: Some("GOOGLE_GEMINI_BASE_URL"),
        base_path: "",
    },
    bearer(
        "openrouter",
        "OPENROUTER_API_KEY",
        "https://openrouter.ai",
        None,
        "/api/v1",
    ),
    bearer(
        "groq",
        "GROQ_API_KEY",
        "https://api.groq.com",
        Some("GROQ_BASE_URL"),
        "",
    ),
    bearer(
        "mistral",
        "MISTRAL_API_KEY",
        "https://api.mistral.ai",
        None,
        "/v1",
    ),
    bearer(
        "deepseek",
        "DEEPSEEK_API_KEY",
        "https://api.deepseek.com",
        None,
        "",
    ),
    bearer(
        "xai",
        "XAI_API_KEY",
        "https://api.x.ai",
        Some("XAI_BASE_URL"),
        "/v1",
    ),
    bearer(
        "github",
        "GITHUB_TOKEN",
        "https://api.github.com",
        Some("GITHUB_API_URL"),
        "",
    ),
    bearer(
        "stripe",
        "STRIPE_API_KEY",
        "https://api.stripe.com",
        None,
        "",
    ),
];

pub fn find(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|preset| preset.name == name)
}

pub fn by_env(env: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|preset| preset.env == env)
}

/// Recognizes a key by its prefix. A bare `sk-` is used by several providers and is not guessed.
pub fn detect(value: &str) -> Option<&'static Preset> {
    const PREFIXES: &[(&str, &str)] = &[
        ("sk-ant-", "anthropic"),
        ("sk-or-", "openrouter"),
        ("sk-proj-", "openai"),
        ("sk-svcacct-", "openai"),
        ("gsk_", "groq"),
        ("xai-", "xai"),
        ("AIza", "google"),
        ("ghp_", "github"),
        ("gho_", "github"),
        ("github_pat_", "github"),
        ("sk_live_", "stripe"),
        ("sk_test_", "stripe"),
        ("rk_live_", "stripe"),
        ("rk_test_", "stripe"),
    ];
    PREFIXES
        .iter()
        .find(|(prefix, _)| value.starts_with(prefix))
        .and_then(|(_, name)| find(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_recognized_by_prefix() {
        assert_eq!(detect("sk-or-v1-abc").map(|p| p.name), Some("openrouter"));
        assert_eq!(detect("sk-ant-api03-x").map(|p| p.name), Some("anthropic"));
        assert_eq!(detect("sk-proj-x").map(|p| p.name), Some("openai"));
        assert!(detect("sk-ambiguous").is_none());
        assert!(detect("whatever").is_none());
    }

    #[test]
    fn every_preset_is_a_valid_target() {
        for preset in PRESETS {
            preset.target().validate().unwrap();
        }
    }
}
