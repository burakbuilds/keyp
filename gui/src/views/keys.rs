//! The list of keys.

use keyp_core::{Mode, Target};
use rune::{Color, El, Icon, ScrollSpec, col, el, icon, oklch, row, text};
use rune_kit::{ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, TextInput, glyphs};

use crate::app::State;
use crate::worker::Item;

use super::widgets::{KEY, PENCIL, TRASH, badge, button, hairline, muted, title};

/// Column shares of the free width, then the two fixed columns.
const NAME: f32 = 1.8;
const ENV: f32 = 2.3;
const HOST: f32 = 2.5;
const UPDATED: f32 = 72.0;
const ACTIONS: f32 = 124.0;

/// `inset` is the width the window buttons take at the left of the header.
pub fn view(state: &State, k: &Kit, inset: f32) -> El {
    let mut screen = col()
        .w_full()
        .h_full()
        .child(header(state, k, inset))
        .child(hairline(k));
    screen = if state.items.is_empty() {
        screen.child(empty(k))
    } else {
        screen.child(list(state, k))
    };
    screen.child(hairline(k)).child(footer(state, k))
}

fn header(state: &State, k: &Kit, inset: f32) -> El {
    let brand = row()
        .gap(10.0)
        .center_y()
        .child(badge(k, &KEY, 28.0))
        .child(title(k, "keyp", 16.0));
    let mut header = row()
        .w_full()
        .h(60.0)
        .pl((inset + 16.0).max(20.0))
        .pr(20.0)
        .gap(10.0)
        .center_y()
        .fill(k.c.bg_base)
        .child(brand)
        .child(el().grow(1.0));
    if !state.items.is_empty() {
        let mut search = TextInput::new(&state.search)
            .label("Search keys")
            .placeholder("Search")
            .leading_icon(&glyphs::SEARCH)
            .large()
            .width(Some(260.0))
            .on_edit(|state: &mut State| &mut state.search)
            .on_change(|state: &mut State, _| state.revealed = None);
        if !state.search.text.is_empty() {
            search = search
                .clear_button()
                .on_action(|state: &mut State, _| state.search.replace_text(""));
        }
        header = header.child(search.build(k).key("search"));
    }
    if state.mode == Some(Mode::Passphrase) {
        header = header.child(
            IconButton::new(&glyphs::LOCK)
                .variant(IconButtonVariant::Neutral)
                .control_size(ControlSize::Large)
                .label("Lock vault")
                .help("Lock")
                .on_press(State::lock)
                .width(32.0)
                .height(32.0)
                .build(k)
                .key("lock"),
        );
    }
    header.child(add_button(k, "add"))
}

fn list(state: &State, k: &Kit) -> El {
    let heading = |label: &str| {
        text(label.to_owned())
            .font(k.ty.text_xsmall_medium)
            .color(k.c.text_muted)
    };
    let columns = row()
        .w_full()
        .h(32.0)
        .px(20.0)
        .gap(16.0)
        .center_y()
        .child(heading("Name").grow(NAME).min_w(0.0))
        .child(heading("Environment variable").grow(ENV).min_w(0.0))
        .child(heading("Host").grow(HOST).min_w(0.0))
        .child(heading("Updated").w(UPDATED))
        .child(el().w(ACTIONS));
    let mut rows = col()
        .key("rows")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    let mut found = false;
    for item in state.matches() {
        found = true;
        rows = rows.child(entry(state, k, item));
    }
    if !found {
        rows = rows.child(col().w_full().py(48.0).items_center().child(muted(
            k,
            format!("No keys match “{}”", state.search.text.trim()),
        )));
    }
    col()
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .child(columns)
        .child(hairline(k))
        .child(rows)
}

fn entry(state: &State, k: &Kit, item: &Item) -> El {
    let name = &item.name;
    let shown = state
        .revealed
        .as_ref()
        .filter(|(shown, _)| shown == name)
        .map(|(_, value)| value);
    let cell = |content: String, color: Color| {
        text(content)
            .font(k.ty.ui)
            .color(color)
            .truncate()
            .min_w(0.0)
    };
    let cells = row()
        .w_full()
        .h(56.0)
        .px(20.0)
        .gap(16.0)
        .center_y()
        .child(
            row()
                .grow(NAME)
                .min_w(0.0)
                .gap(12.0)
                .center_y()
                .child(avatar(k, name))
                .child(cell(name.clone(), k.c.text_base).font(k.ty.body_medium)),
        )
        .child(
            cell(item.env.clone(), k.c.text_muted)
                .font(k.ty.mono)
                .grow(ENV),
        )
        .child(
            cell(
                item.target
                    .as_ref()
                    .and_then(host)
                    .unwrap_or_else(|| "—".into()),
                k.c.text_muted,
            )
            .grow(HOST),
        )
        .child(cell(ago(item.updated_at), k.c.text_muted).w(UPDATED))
        .child(actions(k, name, shown.is_some()));
    let mut entry = col()
        .key(format!("row-{name}"))
        .w_full()
        .child(cells)
        .hit()
        .hover(k.c.hover);
    if let Some(value) = shown {
        entry = entry.fill(k.c.hover).child(
            row().w_full().pl(64.0).pr(20.0).pb(14.0).child(
                row()
                    .key("revealed")
                    .grow(1.0)
                    .min_w(0.0)
                    .px(12.0)
                    .py(8.0)
                    .radius(k.radius.lg)
                    .fill(k.c.bg_base)
                    .border(1.0, k.c.border_base)
                    .child(
                        text(value.expose().to_owned())
                            .font(k.ty.mono)
                            .color(k.c.text_base)
                            .wrap_anywhere()
                            .shrink(),
                    ),
            ),
        );
    }
    col().w_full().child(entry).child(hairline(k))
}

fn actions(k: &Kit, name: &str, shown: bool) -> El {
    let action =
        |mark: &'static Icon, variant, verb: &str, press: fn(&mut State, &str, &mut rune::Tx)| {
            let owned = name.to_owned();
            IconButton::new(mark)
                .variant(variant)
                .control_size(ControlSize::Large)
                .label(format!("{verb} {name}"))
                .help(verb)
                .on_press(move |state: &mut State, tx: &mut rune::Tx| press(state, &owned, tx))
                .build(k)
                .key(format!("{}-{name}", verb.to_lowercase()))
        };
    row()
        .w(ACTIONS)
        .gap(4.0)
        .justify_end()
        .child(action(
            if shown {
                &glyphs::EYE_OFF
            } else {
                &glyphs::EYE
            },
            IconButtonVariant::Ghost,
            if shown { "Hide" } else { "Reveal" },
            |state, name, _| state.toggle_reveal(name),
        ))
        .child(action(
            &glyphs::COPY,
            IconButtonVariant::Ghost,
            "Copy",
            |state, name, _| state.copy(name),
        ))
        .child(action(
            &PENCIL,
            IconButtonVariant::Ghost,
            "Edit",
            State::open_edit,
        ))
        .child(action(
            &TRASH,
            IconButtonVariant::GhostDanger,
            "Delete",
            |state, name, _| state.confirm_delete(name),
        ))
}

/// The key's initial on a tint that stays the same for a name.
fn avatar(k: &Kit, name: &str) -> El {
    let hue = name.bytes().fold(0u32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(byte.into())
    }) % 360;
    let lightness = |dark: f32, light: f32| if k.dark { dark } else { light };
    let initial = name.chars().take(1).collect::<String>().to_uppercase();
    el().size(32.0, 32.0)
        .radius(9.0)
        .center()
        .fill(oklch(lightness(0.32, 0.93), 0.05, hue as f32))
        .child(text(initial).font(k.ty.body_medium).color(oklch(
            lightness(0.85, 0.45),
            0.12,
            hue as f32,
        )))
}

fn empty(k: &Kit) -> El {
    col()
        .w_full()
        .grow(1.0)
        .center()
        .gap(10.0)
        .padding(24.0)
        .child(badge(k, &KEY, 56.0))
        .child(title(k, "No keys yet", 18.0).mt(6.0))
        .child(muted(
            k,
            "Add your first API key, or bring in a .env file with keyp import.",
        ))
        .child(add_button(k, "add-first").mt(8.0))
}

fn add_button(k: &Kit, key: &'static str) -> El {
    button("Add key", ButtonVariant::Contrast)
        .icon(&glyphs::PLUS)
        .on_press(State::open_add)
        .build(k)
        .key(key)
}

fn footer(state: &State, k: &Kit) -> El {
    let total = state.items.len();
    let shown = state.matches().count();
    let count = match (shown == total, total) {
        (true, 1) => "1 key".to_owned(),
        (true, _) => format!("{total} keys"),
        (false, _) => format!("{shown} of {total} keys"),
    };
    let protection = match state.mode {
        Some(Mode::Keychain) => "Protected by the system keychain",
        _ => "Protected by your passphrase",
    };
    let note = |content: String| text(content).font(k.ty.text_xsmall).color(k.c.text_muted);
    row()
        .w_full()
        .h(32.0)
        .px(20.0)
        .center_y()
        .justify_between()
        .fill(k.c.bg_base)
        .child(note(count))
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(icon(&glyphs::LOCK, 12.0).color(k.c.icon_muted))
                .child(note(protection.into())),
        )
}

fn host(target: &Target) -> Option<String> {
    let url = target.url().ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

/// Formatted like `keyp ls`.
fn ago(updated_at: u64) -> String {
    const DAY: u64 = 24 * 60 * 60;
    let seconds = keyp_core::now().saturating_sub(updated_at);
    [
        (365 * DAY, "y"),
        (30 * DAY, "mo"),
        (DAY, "d"),
        (60 * 60, "h"),
        (60, "m"),
    ]
    .iter()
    .find(|(size, _)| seconds >= *size)
    .map_or_else(
        || "just now".to_owned(),
        |(size, unit)| format!("{}{unit} ago", seconds / size),
    )
}
