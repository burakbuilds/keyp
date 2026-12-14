//! The screens before the list: loading, creating the vault and unlocking it.

use rune::{Align, El, Icon, col, el, row, text};
use rune_kit::{ButtonVariant, Kit, Spinner, glyphs};

use crate::app::{MIN_PASSPHRASE, State};

use super::widgets::{KEY, Secret, badge, button, error_line, muted, secret_field, title};

#[cfg(target_os = "macos")]
const KEYCHAIN_HINT: &str = "No passphrase to type. Touch ID or your login password confirms before a key is shown or copied.";
#[cfg(windows)]
const KEYCHAIN_HINT: &str =
    "No passphrase to type. Windows Hello confirms before a key is shown or copied.";
#[cfg(not(any(target_os = "macos", windows)))]
const KEYCHAIN_HINT: &str =
    "No passphrase to type. Your desktop's secret service protects the vault.";

pub fn loading(k: &Kit) -> El {
    col()
        .w_full()
        .h_full()
        .center()
        .gap(12.0)
        .child(Spinner::new().build(k))
        .child(muted(k, "Opening your vault…"))
}

fn card(k: &Kit, mark: &'static Icon, heading: &str, lead: &str) -> El {
    let card = col()
        .w(420.0)
        .padding(32.0)
        .gap(16.0)
        .radius(16.0)
        .fill(k.c.bg_base);
    k.elevate(card, &k.elevation.raised).child(
        col()
            .items_center()
            .gap(10.0)
            .pb(4.0)
            .child(badge(k, mark, 48.0))
            .child(title(k, heading, 20.0).mt(4.0))
            .child(muted(k, lead).align(Align::Center).max_w_full()),
    )
}

fn page(card: El) -> El {
    col().w_full().h_full().center().padding(24.0).child(card)
}

fn submit_button(
    k: &Kit,
    key: &'static str,
    label: &str,
    on_press: fn(&mut State),
    busy: bool,
) -> El {
    button(label, ButtonVariant::Contrast)
        .on_press(on_press)
        .disabled(busy)
        .build(k)
        .key(key)
        .w_full()
}

fn choice(k: &Kit, state: &State, passphrase: bool, heading: &str, detail: &str) -> El {
    let selected = state.use_passphrase == passphrase;
    let dot = el().size(16.0, 16.0).radius(8.0).center();
    let dot = if selected {
        dot.fill(k.c.bg_accent)
            .child(el().size(6.0, 6.0).radius(3.0).fill(k.c.white))
    } else {
        dot.border(1.5, k.c.border_strong)
    };
    row()
        .key(if passphrase {
            "use-passphrase"
        } else {
            "use-keychain"
        })
        .role("radio")
        .label(heading)
        .checked(selected)
        .focusable(true)
        .gap(12.0)
        .padding(12.0)
        .radius(10.0)
        .items_start()
        .border(
            1.0,
            if selected {
                k.c.bg_accent
            } else {
                k.c.border_base
            },
        )
        .hover(k.c.hover)
        .on_press(move |state: &mut State| {
            state.use_passphrase = passphrase;
            state.error = None;
        })
        .child(el().h(20.0).center_y().child(dot))
        .child(
            col()
                .gap(2.0)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(
                    text(heading.to_owned())
                        .font(k.ty.body_medium.lh(20.0))
                        .color(k.c.text_base),
                )
                .child(
                    text(detail.to_owned())
                        .font(k.ty.text_xsmall)
                        .color(k.c.text_muted)
                        .wrap(),
                ),
        )
}

pub fn create(state: &State, k: &Kit) -> El {
    let mut card = card(
        k,
        &KEY,
        "Create your vault",
        "Your API keys are stored encrypted on this computer.",
    )
    .child(
        col()
            .role("radiogroup")
            .gap(8.0)
            .child(choice(k, state, false, "System keychain", KEYCHAIN_HINT))
            .child(choice(
                k,
                state,
                true,
                "Passphrase",
                "You type it to unlock. Use it on machines without a keychain.",
            )),
    );
    if state.use_passphrase {
        card = card.child(
            col()
                .gap(8.0)
                .child(secret_field(
                    k,
                    Secret {
                        key: "passphrase",
                        label: "New passphrase",
                        placeholder: "New passphrase",
                        value: &state.passphrase,
                        access: |state| &mut state.passphrase,
                        submit: State::create,
                        invalid: false,
                    },
                ))
                .child(secret_field(
                    k,
                    Secret {
                        key: "confirm",
                        label: "Repeat passphrase",
                        placeholder: "Repeat passphrase",
                        value: &state.confirm,
                        access: |state| &mut state.confirm,
                        submit: State::create,
                        invalid: false,
                    },
                ))
                .child(
                    text(format!(
                        "At least {MIN_PASSPHRASE} characters. A forgotten passphrase cannot be recovered."
                    ))
                    .font(k.ty.text_xsmall)
                    .color(k.c.text_muted)
                    .wrap(),
                ),
        );
    }
    if let Some(error) = &state.error {
        card = card.child(error_line(k, error));
    }
    let label = if state.busy {
        "Creating…"
    } else {
        "Create vault"
    };
    page(card.child(submit_button(k, "create", label, State::create, state.busy)))
}

pub fn unlock(state: &State, k: &Kit) -> El {
    let mut card = card(
        k,
        &glyphs::LOCK,
        "Unlock keyp",
        "Enter the passphrase for this vault.",
    )
    .child(secret_field(
        k,
        Secret {
            key: "passphrase",
            label: "Passphrase",
            placeholder: "Passphrase",
            value: &state.passphrase,
            access: |state| &mut state.passphrase,
            submit: State::unlock,
            invalid: state.error.is_some(),
        },
    ));
    if let Some(error) = &state.error {
        card = card.child(error_line(k, error));
    }
    let label = if state.busy { "Unlocking…" } else { "Unlock" };
    page(card.child(submit_button(k, "unlock", label, State::unlock, state.busy)))
}

pub fn unavailable(state: &State, k: &Kit) -> El {
    let mut card = card(
        k,
        &glyphs::WARNING,
        "Couldn't open your vault",
        "Nothing was changed. Check that your keychain is unlocked, then try again.",
    );
    if let Some(error) = &state.error {
        card = card.child(error_line(k, error));
    }
    page(card.child(submit_button(
        k,
        "retry",
        "Try again",
        State::retry,
        state.busy,
    )))
}
