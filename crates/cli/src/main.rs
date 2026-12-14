mod commands;
mod release;
mod session;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "keyp",
    version,
    about = "Keep your API keys in one place and use them without exposing them",
    after_help = "To make a request with a saved key, put `keyp run` before curl and leave the key out:\n  keyp run curl https://api.openai.com/v1/models\n\nAdvanced: serve (keys for apps), import (.env files), confirm (Touch ID on or off), init, gui, update"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Save a key
    Add(commands::add::Args),
    /// List your keys without revealing them
    #[command(visible_alias = "list")]
    Ls(commands::list::Args),
    /// Reveal a key
    Show(commands::show::Args),
    /// Copy a key to the clipboard
    Copy(commands::copy::Args),
    /// Replace a key
    Edit(commands::edit::Args),
    /// Delete a key
    #[command(visible_alias = "remove")]
    Rm(commands::remove::Args),
    /// Make a curl request with a saved key
    Run(commands::run::Args),
    /// Advanced: give apps your keys through a local proxy
    #[command(hide = true)]
    Serve(commands::serve::Args),
    /// Import keys from a .env file
    #[command(hide = true)]
    Import(commands::import::Args),
    /// Turn the Touch ID or password prompt on or off
    #[command(hide = true)]
    Confirm(commands::confirm::Args),
    /// Create the vault
    #[command(hide = true)]
    Init(commands::init::Args),
    /// Install or open the desktop app
    #[command(hide = true)]
    Gui(commands::gui::Args),
    /// Update keyp to the latest release
    #[command(hide = true, alias = "upgrade")]
    Update(commands::update::Args),
    #[command(name = "__clipboard", hide = true)]
    Clipboard(commands::clipboard::Args),
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Add(args) => commands::add::run(args),
        Command::Ls(args) => commands::list::run(args),
        Command::Show(args) => commands::show::run(args),
        Command::Copy(args) => commands::copy::run(args),
        Command::Edit(args) => commands::edit::run(args),
        Command::Rm(args) => commands::remove::run(args),
        Command::Run(args) => commands::run::run(args),
        Command::Serve(args) => commands::serve::run(args),
        Command::Import(args) => commands::import::run(args),
        Command::Confirm(args) => commands::confirm::run(args),
        Command::Init(args) => commands::init::run(args),
        Command::Gui(args) => commands::gui::run(args),
        Command::Update(args) => commands::update::run(args),
        Command::Clipboard(args) => commands::clipboard::run(args),
    };
    result.unwrap_or_else(|error| {
        eprintln!("keyp: {error:#}");
        ExitCode::FAILURE
    })
}
