//! The thread that owns the vault. Keychain, presence and passphrase work block for as long
//! as the system takes, so the UI only sends requests and reads replies.

use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use keyp_core::{Entry, Error, Mode, Secret, Target, Vault, Zeroizing};
use rune::Waker;

use crate::clipboard;

/// How often changes made by the CLI are picked up.
const REFRESH: Duration = Duration::from_secs(2);

/// A key as the window shows it: everything but the value.
pub struct Item {
    pub name: String,
    pub env: String,
    pub target: Option<Target>,
    pub updated_at: u64,
}

pub enum Request {
    Create(Option<Zeroizing<String>>),
    Unlock(Zeroizing<String>),
    Open,
    Lock,
    Add(Entry),
    Edit {
        name: String,
        value: Option<Secret>,
        env: String,
        target: Option<Target>,
    },
    Remove(String),
    Reveal(String),
    Copy(String),
}

pub enum Reply {
    NoVault,
    Locked(Option<String>),
    Unavailable(String),
    Opened(Mode, Vec<Item>),
    Changed(Vec<Item>),
    Saved(String, Vec<Item>),
    Revealed(String, Secret),
    Copied(String),
    Failed(String),
}

pub struct Worker {
    requests: Sender<Request>,
    replies: Receiver<Reply>,
}

impl Worker {
    pub fn spawn(wake: Waker) -> Self {
        let (requests, incoming) = mpsc::channel();
        let (outgoing, replies) = mpsc::channel();
        std::thread::spawn(move || run(&incoming, &outgoing, &wake));
        Self { requests, replies }
    }

    pub fn send(&self, request: Request) {
        // The thread only ends when this sender is gone.
        let _ = self.requests.send(request);
    }

    pub fn next(&self) -> Option<Reply> {
        self.replies.try_recv().ok()
    }
}

fn run(requests: &Receiver<Request>, replies: &Sender<Reply>, wake: &Waker) {
    let send = |reply| {
        if replies.send(reply).is_ok() {
            wake();
        }
    };
    let dir = match Vault::default_dir() {
        Ok(dir) => dir,
        Err(error) => return send(Reply::Unavailable(message(&error))),
    };
    let mut session = Session {
        dir: &dir,
        vault: None,
        missing: false,
    };
    send(session.open());
    loop {
        match requests.recv_timeout(REFRESH) {
            Ok(request) => send(session.handle(request).unwrap_or_else(Reply::Failed)),
            Err(RecvTimeoutError::Timeout) => {
                if let Some(reply) = session.idle() {
                    send(reply);
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

struct Session<'a> {
    dir: &'a Path,
    vault: Option<Vault>,
    /// No vault existed when last looked, so one the CLI creates should be opened.
    missing: bool,
}

impl Session<'_> {
    fn open(&mut self) -> Reply {
        self.vault = None;
        let mode = Vault::mode_at(self.dir);
        self.missing = mode.is_none();
        match mode {
            None => Reply::NoVault,
            Some(Mode::Keychain) => match Vault::open_keychain(self.dir) {
                Ok(vault) => self.opened(vault),
                Err(error) => Reply::Unavailable(message(&error)),
            },
            Some(Mode::Passphrase) => match std::env::var("KEYP_PASSPHRASE") {
                Ok(passphrase) if !passphrase.is_empty() => {
                    self.unlock(&Zeroizing::new(passphrase))
                }
                _ => Reply::Locked(None),
            },
        }
    }

    fn unlock(&mut self, passphrase: &str) -> Reply {
        match Vault::open_passphrase(self.dir, passphrase) {
            Ok(vault) => self.opened(vault),
            Err(error) => Reply::Locked(Some(message(&error))),
        }
    }

    fn opened(&mut self, vault: Vault) -> Reply {
        let reply = Reply::Opened(vault.mode(), items(&vault));
        self.vault = Some(vault);
        self.missing = false;
        reply
    }

    fn idle(&mut self) -> Option<Reply> {
        match &mut self.vault {
            Some(vault) => match vault.refresh() {
                Ok(changed) => changed.then(|| Reply::Changed(items(vault))),
                Err(_) => Some(self.open()),
            },
            // A vault appeared or disappeared while none was open.
            None => (Vault::mode_at(self.dir).is_some() == self.missing).then(|| self.open()),
        }
    }

    fn handle(&mut self, request: Request) -> Result<Reply, String> {
        Ok(match request {
            Request::Create(passphrase) => {
                let created = match &passphrase {
                    Some(passphrase) => Vault::create_passphrase(self.dir, passphrase),
                    None => Vault::create_keychain(self.dir),
                };
                match created {
                    Ok(vault) => self.opened(vault),
                    Err(Error::VaultExists(_)) => self.open(),
                    Err(error) => return Err(message(&error)),
                }
            }
            Request::Unlock(passphrase) => self.unlock(&passphrase),
            Request::Open => self.open(),
            Request::Lock => {
                self.vault = None;
                Reply::Locked(None)
            }
            Request::Add(entry) => {
                let done = format!("Added {}", entry.name);
                self.change(done, |vault| vault.add(entry))?
            }
            Request::Edit {
                name,
                value,
                env,
                target,
            } => self.change(format!("Saved {name}"), |vault| {
                vault.update(&name, |entry| {
                    if let Some(value) = value {
                        entry.value = value;
                    }
                    entry.env = env;
                    entry.target = target;
                })
            })?,
            Request::Remove(name) => {
                self.change(format!("Deleted {name}"), |vault| vault.remove(&name))?
            }
            Request::Reveal(name) => {
                let value = self.secret(&name, "reveal")?;
                Reply::Revealed(name, value)
            }
            Request::Copy(name) => {
                clipboard::copy(&self.secret(&name, "copy")?)?;
                Reply::Copied(name)
            }
        })
    }

    fn vault(&mut self) -> Result<&mut Vault, String> {
        self.vault
            .as_mut()
            .ok_or_else(|| "The vault is locked".to_owned())
    }

    fn change(
        &mut self,
        done: String,
        apply: impl FnOnce(&mut Vault) -> keyp_core::Result<()>,
    ) -> Result<Reply, String> {
        let vault = self.vault()?;
        apply(vault).map_err(|error| message(&error))?;
        Ok(Reply::Saved(done, items(vault)))
    }

    fn secret(&mut self, name: &str, action: &str) -> Result<Secret, String> {
        let vault = self.vault()?;
        vault
            .authorize(&format!("{action} {name}"))
            .and_then(|()| vault.refresh())
            .and_then(|_| vault.get(name))
            .map(|entry| entry.value.clone())
            .map_err(|error| message(&error))
    }
}

fn items(vault: &Vault) -> Vec<Item> {
    vault
        .entries()
        .map(|entry| Item {
            name: entry.name.clone(),
            env: entry.env.clone(),
            target: entry.target.clone(),
            updated_at: entry.updated_at,
        })
        .collect()
}

/// Core errors are lowercase for the CLI; the window shows them as sentences.
pub fn message(error: &Error) -> String {
    let text = error.to_string();
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}
