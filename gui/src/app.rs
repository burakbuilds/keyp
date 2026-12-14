//! Window state and what the user can do to it.

use keyp_core::{Mode, Secret, Zeroizing};
use rune::{Key, KeyEvent, SecretInput, TextEdit, Tx, Waker};

use crate::clipboard::CLEAR_AFTER;
use crate::form::{Field, Form};
use crate::worker::{Item, Reply, Request, Worker};

const TOAST_SECONDS: f64 = 5.0;
pub const MIN_PASSPHRASE: usize = 8;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Screen {
    #[default]
    Loading,
    Create,
    Unlock,
    Unavailable,
    Keys,
}

pub enum Modal {
    Form,
    Delete(String),
}

pub struct Toast {
    pub message: String,
    pub failed: bool,
    expires: Option<f64>,
}

#[derive(Default)]
pub struct State {
    worker: Option<Worker>,
    pub screen: Screen,
    pub mode: Option<Mode>,
    /// A request is on its way; further actions wait for its reply.
    pub busy: bool,
    pub error: Option<String>,
    pub use_passphrase: bool,
    pub passphrase: SecretInput,
    pub confirm: SecretInput,
    pub items: Vec<Item>,
    pub search: TextEdit,
    pub revealed: Option<(String, Secret)>,
    pub modal: Option<Modal>,
    pub form: Form,
    pub toast: Option<Toast>,
}

impl State {
    pub fn start(&mut self, wake: Waker) {
        self.worker = Some(Worker::spawn(wake));
    }

    /// The keys matching the search field.
    pub fn matches(&self) -> impl Iterator<Item = &Item> {
        let query = self.search.text.trim().to_lowercase();
        self.items.iter().filter(move |item| {
            let host = item.target.as_ref().map_or("", |target| &target.base_url);
            [&item.name, &item.env, host]
                .iter()
                .any(|text| text.to_lowercase().contains(&query))
        })
    }

    fn send(&mut self, request: Request) {
        if let Some(worker) = &self.worker
            && !self.busy
        {
            self.busy = true;
            self.error = None;
            worker.send(request);
        }
    }

    pub fn create(&mut self) {
        if !self.use_passphrase {
            return self.send(Request::Create(None));
        }
        match self.new_passphrase() {
            Ok(passphrase) => self.send(Request::Create(Some(passphrase))),
            Err(error) => self.error = Some(error),
        }
    }

    fn new_passphrase(&self) -> Result<Zeroizing<String>, String> {
        self.passphrase.expose_secret(|first| {
            if first.chars().count() < MIN_PASSPHRASE {
                return Err(format!("Use at least {MIN_PASSPHRASE} characters"));
            }
            self.confirm.expose_secret(|second| {
                if first == second {
                    Ok(Zeroizing::new(first.to_owned()))
                } else {
                    Err("The passphrases do not match".into())
                }
            })
        })
    }

    pub fn unlock(&mut self) {
        let passphrase = self
            .passphrase
            .expose_secret(|passphrase| Zeroizing::new(passphrase.to_owned()));
        if passphrase.is_empty() {
            self.error = Some("Enter your passphrase".into());
        } else {
            self.send(Request::Unlock(passphrase));
        }
    }

    pub fn retry(&mut self) {
        self.send(Request::Open);
    }

    pub fn lock(&mut self) {
        self.send(Request::Lock);
    }

    pub fn toggle_reveal(&mut self, name: &str) {
        if self
            .revealed
            .as_ref()
            .is_some_and(|(shown, _)| shown == name)
        {
            self.revealed = None;
        } else {
            self.send(Request::Reveal(name.to_owned()));
        }
    }

    pub fn copy(&mut self, name: &str) {
        self.send(Request::Copy(name.to_owned()));
    }

    pub fn open_add(&mut self, tx: &mut Tx) {
        self.form = Form::default();
        self.modal = Some(Modal::Form);
        tx.focus("form-name", false);
    }

    pub fn open_edit(&mut self, name: &str, tx: &mut Tx) {
        if let Some(item) = self.items.iter().find(|item| item.name == name) {
            self.form = Form::edit(item);
            self.modal = Some(Modal::Form);
            tx.focus("form-value", false);
        }
    }

    pub fn confirm_delete(&mut self, name: &str) {
        self.modal = Some(Modal::Delete(name.to_owned()));
    }

    pub fn delete(&mut self) {
        if let Some(Modal::Delete(name)) = &self.modal {
            self.send(Request::Remove(name.clone()));
        }
    }

    pub fn submit(&mut self) {
        match self.form.request(&self.items) {
            Ok(request) => self.send(request),
            Err(error) => self.form.error = Some(error),
        }
    }

    pub fn close_modal(&mut self) {
        if !self.busy {
            self.modal = None;
            self.form = Form::default();
        }
    }

    fn receive(&mut self, reply: Reply, tx: &mut Tx) {
        if !matches!(reply, Reply::Changed(_)) {
            self.busy = false;
        }
        match reply {
            Reply::NoVault => self.enter(Screen::Create),
            Reply::Locked(error) => {
                self.enter(Screen::Unlock);
                self.error = error;
                tx.focus("passphrase", false);
            }
            Reply::Unavailable(error) => {
                self.enter(Screen::Unavailable);
                self.error = Some(error);
            }
            Reply::Opened(mode, items) => {
                self.enter(Screen::Keys);
                self.mode = Some(mode);
                self.items = items;
            }
            Reply::Changed(items) => self.set_items(items),
            Reply::Saved(done, items) => {
                self.set_items(items);
                self.close_modal();
                self.notify(done, false);
            }
            Reply::Revealed(name, value) => self.revealed = Some((name, value)),
            Reply::Copied(name) => {
                let seconds = CLEAR_AFTER.as_secs();
                self.notify(
                    format!("Copied {name}. The clipboard clears in {seconds} seconds."),
                    false,
                );
            }
            Reply::Failed(error) => self.fail(error),
        }
    }

    /// Switches screens, dropping everything tied to the previous one, secrets included.
    fn enter(&mut self, screen: Screen) {
        *self = Self {
            worker: self.worker.take(),
            screen,
            use_passphrase: self.use_passphrase,
            ..Self::default()
        };
    }

    fn set_items(&mut self, items: Vec<Item>) {
        if let Some((shown, _)) = &self.revealed {
            let stamp = |items: &[Item]| {
                items
                    .iter()
                    .find(|item| item.name == *shown)
                    .map(|item| item.updated_at)
            };
            if stamp(&self.items) != stamp(&items) {
                self.revealed = None;
            }
        }
        self.items = items;
    }

    fn fail(&mut self, error: String) {
        match (&self.modal, self.screen) {
            (Some(Modal::Form), _) => self.form.error = Some((Field::Form, error)),
            (_, Screen::Keys) => {
                self.modal = None;
                self.notify(error, true);
            }
            _ => self.error = Some(error),
        }
    }

    fn notify(&mut self, message: String, failed: bool) {
        self.toast = Some(Toast {
            message,
            failed,
            expires: None,
        });
    }
}

pub fn poll(state: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    while let Some(reply) = state.worker.as_ref().and_then(Worker::next) {
        state.receive(reply, tx);
        changed = true;
    }
    if let Some(toast) = &mut state.toast {
        let expires = *toast.expires.get_or_insert(now + TOAST_SECONDS);
        if now < expires {
            tx.wake_at(expires);
        } else {
            state.toast = None;
            changed = true;
        }
    }
    changed
}

pub fn on_key(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if state.screen != Screen::Keys || state.modal.is_some() {
        return false;
    }
    match event.key {
        Key::Command('n') => state.open_add(tx),
        Key::Command('f') => tx.focus("search", false),
        Key::Command('l') if state.mode == Some(Mode::Passphrase) => state.lock(),
        _ => return false,
    }
    true
}
