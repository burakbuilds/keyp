#![forbid(unsafe_code)]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod clipboard;
mod form;
mod views;
mod worker;

use std::process::ExitCode;

use rune::{App, AppSpec, Chrome};

fn main() -> ExitCode {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == clipboard::HELPER_ARG)
    {
        return clipboard::helper();
    }
    App::new(AppSpec {
        min_size: Some((760.0, 480.0)),
        setup: Some(app::State::start),
        poll: Some(app::poll),
        on_key: Some(app::on_key),
        ..AppSpec::new("keyp", (960.0, 640.0), app::State::default, views::view)
    })
    // macOS draws its window buttons over the app; this centres them in the 60 point header.
    .chrome(Chrome {
        traffic_lights: Some((20.0, 23.0)),
        ..Chrome::DEFAULT
    })
    .run();
    ExitCode::SUCCESS
}
