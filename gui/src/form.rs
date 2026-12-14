//! The add and edit form: preset filling and validation, mirroring `keyp add` and `keyp edit`.

use keyp_core::presets::{self, Preset};
use keyp_core::{Auth, Entry, Secret, Target, env_from_name, validate_env, validate_name};
use rune::{SecretInput, TextEdit};

use crate::worker::{Item, Request, message};

#[derive(Clone, Copy, PartialEq)]
pub enum Field {
    Name,
    Value,
    Env,
    Url,
    Header,
    Form,
}

#[derive(Default)]
pub struct Form {
    /// The name of the key being edited; `None` while adding one.
    pub editing: Option<String>,
    pub preset: Option<&'static Preset>,
    /// A preset was chosen by hand, so the name no longer chooses one.
    preset_picked: bool,
    pub name: TextEdit,
    pub value: SecretInput,
    pub env: TextEdit,
    env_edited: bool,
    pub url: TextEdit,
    pub header: TextEdit,
    target_edited: bool,
    /// Supplies the target settings the form has no field for.
    base: Option<Target>,
    pub error: Option<(Field, String)>,
}

impl Form {
    pub fn edit(item: &Item) -> Self {
        let target = item.target.as_ref();
        let header = match target.map(|target| &target.auth) {
            Some(Auth::Header(header)) => header.as_str(),
            _ => "",
        };
        Self {
            editing: Some(item.name.clone()),
            env: TextEdit::new(item.env.as_str()),
            env_edited: true,
            url: TextEdit::new(target.map_or("", |target| target.base_url.as_str())),
            header: TextEdit::new(header),
            base: item.target.clone(),
            ..Self::default()
        }
    }

    pub fn pick(&mut self, preset: Option<&'static Preset>) {
        let name = self.name.text.trim();
        if name.is_empty() || presets::find(name).is_some() {
            self.name
                .replace_text(preset.map_or("", |preset| preset.name));
        }
        self.preset_picked = true;
        self.env_edited = false;
        self.target_edited = false;
        self.apply(preset);
        self.error = None;
    }

    /// Like `keyp add`, a name that matches a preset selects it.
    pub fn name_changed(&mut self) {
        if !self.preset_picked && !self.target_edited {
            self.apply(presets::find(self.name.text.trim()));
        } else if !self.env_edited && self.preset.is_none() {
            self.env.replace_text(env_from_name(self.name.text.trim()));
        }
        self.error = None;
    }

    pub fn env_changed(&mut self) {
        self.env_edited = true;
        self.error = None;
    }

    pub fn target_changed(&mut self) {
        self.target_edited = true;
        self.error = None;
    }

    fn apply(&mut self, preset: Option<&'static Preset>) {
        self.preset = preset;
        self.base = preset.map(Preset::target);
        self.url
            .replace_text(preset.map_or("", |preset| preset.base_url));
        self.header
            .replace_text(preset.and_then(|preset| preset.header).unwrap_or_default());
        if !self.env_edited {
            let env = preset.map_or_else(
                || env_from_name(self.name.text.trim()),
                |preset| preset.env.to_owned(),
            );
            self.env.replace_text(env);
        }
    }

    pub fn request(&self, items: &[Item]) -> Result<Request, (Field, String)> {
        let name = match &self.editing {
            Some(name) => name.clone(),
            None => self.new_name(items)?,
        };
        let value = self.value.expose_secret(|value| Secret::new(value.trim()));
        if self.editing.is_none() && value.expose().is_empty() {
            return Err((Field::Value, "Paste the API key".into()));
        }
        let target = self.target()?;
        let env = match self.typed_provider() {
            Some(preset) if !self.env_edited => preset.env.to_owned(),
            _ => self.env.text.trim().to_owned(),
        };
        validate_env(&env).map_err(|error| (Field::Env, message(&error)))?;
        if let Some((owner, destination)) = presets::conflict(value.expose(), target.as_ref()) {
            let problem = format!(
                "This looks like a key for {}, not for {}",
                owner.name, destination.base_url
            );
            return Err((Field::Value, problem));
        }
        Ok(match &self.editing {
            Some(_) => Request::Edit {
                name,
                value: (!value.expose().is_empty()).then_some(value),
                env,
                target,
            },
            None => Request::Add(
                Entry::new(name, value, env, target)
                    .map_err(|error| (Field::Value, message(&error)))?,
            ),
        })
    }

    fn new_name(&self, items: &[Item]) -> Result<String, (Field, String)> {
        let name = self.name.text.trim().to_owned();
        if name.is_empty() {
            return Err((Field::Name, "Give the key a name".into()));
        }
        validate_name(&name).map_err(|error| (Field::Name, message(&error)))?;
        if items.iter().any(|item| item.name == name) {
            return Err((Field::Name, format!("A key named {name} already exists")));
        }
        Ok(name)
    }

    /// The provider of an address typed by hand, when no preset supplied the settings.
    fn typed_provider(&self) -> Option<&'static Preset> {
        self.base
            .is_none()
            .then(|| presets::at_root(self.url.text.trim()))
            .flatten()
    }

    fn target(&self) -> Result<Option<Target>, (Field, String)> {
        let url = self.url.text.trim();
        let header = self.header.text.trim();
        if url.is_empty() {
            return if header.is_empty() {
                Ok(None)
            } else {
                Err((Field::Url, "Add a base URL, or clear the header".into()))
            };
        }
        let known = self.typed_provider().map(Preset::target);
        let header_free = known
            .as_ref()
            .map_or(Auth::Bearer, |target| target.auth.clone());
        let mut target = self.base.clone().or(known).unwrap_or_else(|| Target {
            base_url: String::new(),
            auth: Auth::Bearer,
            base_url_env: None,
            base_path: String::new(),
        });
        url.clone_into(&mut target.base_url);
        target.auth = if header.is_empty() {
            header_free
        } else {
            Auth::Header(header.to_owned())
        };
        target
            .url()
            .map_err(|error| (Field::Url, message(&error)))?;
        target
            .validate()
            .map_err(|error| (Field::Header, message(&error)))?;
        Ok(Some(target))
    }
}
