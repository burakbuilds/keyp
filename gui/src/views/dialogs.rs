//! The add, edit and delete dialogs.

use keyp_core::presets::{PRESETS, Preset};
use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{ButtonVariant, Dialog, Kit, TextInput};

use crate::app::{Modal, State};
use crate::form::Field;

use super::widgets::{Secret, button, error_line, field, muted, secret_field};

pub fn mount(state: &State, k: &Kit, layer: &mut Vec<El>) {
    match &state.modal {
        Some(Modal::Form) => form(state, k, layer),
        Some(Modal::Delete(name)) => delete(state, k, name, layer),
        None => {}
    }
}

fn footer(k: &Kit, state: &State, confirm: El) -> El {
    row()
        .gap(8.0)
        .child(
            button("Cancel", ButtonVariant::Neutral)
                .on_press(State::close_modal)
                .disabled(state.busy)
                .build(k)
                .key("cancel"),
        )
        .child(confirm)
}

fn form(state: &State, k: &Kit, layer: &mut Vec<El>) {
    let form = &state.form;
    let error = |at: Field| {
        form.error
            .as_ref()
            .filter(|(field, _)| *field == at)
            .map(|(_, message)| message.as_str())
    };
    let mut body = col().w_full().gap(14.0);
    if form.editing.is_none() {
        body = body.child(presets(k, form.preset));
    }

    let env = field(
        k,
        "Environment variable",
        None,
        error(Field::Env),
        input(
            k,
            &form.env,
            "Environment variable",
            "MY_SERVICE_API_KEY",
            error(Field::Env),
        )
        .text_style(k.ty.mono)
        .on_edit(|state: &mut State| &mut state.form.env)
        .on_change(|state: &mut State, _: &mut Tx| state.form.env_changed())
        .build(k)
        .key("form-env"),
    );
    // A new key is named next to its variable; an existing one keeps its name.
    let mut env = Some(env);
    if form.editing.is_none() {
        let name = field(
            k,
            "Name",
            None,
            error(Field::Name),
            input(k, &form.name, "Name", "my-service", error(Field::Name))
                .on_edit(|state: &mut State| &mut state.form.name)
                .on_change(|state: &mut State, _: &mut Tx| state.form.name_changed())
                .build(k)
                .key("form-name"),
        );
        body = body.children(env.take().map(|env| columns(name, env)));
    }

    let value_label = if form.editing.is_some() {
        "New value"
    } else {
        "API key"
    };
    let value_hint = form
        .editing
        .as_ref()
        .map(|_| "Leave empty to keep the current key.");
    body = body.child(field(
        k,
        value_label,
        value_hint,
        error(Field::Value),
        secret_field(
            k,
            Secret {
                key: "form-value",
                label: value_label,
                placeholder: "Paste the key",
                value: &form.value,
                access: |state| &mut state.form.value,
                submit: State::submit,
                invalid: error(Field::Value).is_some(),
            },
        ),
    ));
    body = body.children(env);

    let url = field(
        k,
        "Base URL",
        Some("Needed to make requests with this key. Optional."),
        error(Field::Url),
        input(
            k,
            &form.url,
            "Base URL",
            "https://api.example.com",
            error(Field::Url),
        )
        .on_edit(|state: &mut State| &mut state.form.url)
        .on_change(|state: &mut State, _: &mut Tx| state.form.target_changed())
        .build(k)
        .key("form-url"),
    );
    let header = field(
        k,
        "Auth header",
        Some("Empty sends a bearer token."),
        error(Field::Header),
        input(
            k,
            &form.header,
            "Auth header",
            "Authorization: Bearer",
            error(Field::Header),
        )
        .on_edit(|state: &mut State| &mut state.form.header)
        .on_change(|state: &mut State, _: &mut Tx| state.form.target_changed())
        .build(k)
        .key("form-header"),
    );
    body = body.child(columns(url, header));
    if let Some(message) = error(Field::Form) {
        body = body.child(error_line(k, message));
    }

    let (title, action) = match &form.editing {
        Some(name) => (format!("Edit {name}"), "Save changes"),
        None => ("Add key".to_owned(), "Add key"),
    };
    let action = if state.busy { "Saving…" } else { action };
    let confirm = button(action, ButtonVariant::Contrast)
        .on_press(State::submit)
        .disabled(state.busy)
        .build(k)
        .key("save");
    Dialog::new("form", title)
        .open(true)
        .fit()
        .width(560.0)
        .body_padded(true)
        .body_scrollable(true)
        .click_outside(false)
        .child(body)
        .footer(footer(k, state, confirm))
        .on_close(State::close_modal)
        .build(k, layer);
}

/// Two fields side by side.
fn columns(left: El, right: El) -> El {
    row()
        .w_full()
        .gap(12.0)
        .items_start()
        .child(left.grow(1.0).min_w(0.0))
        .child(right.grow(1.0).min_w(0.0))
}

fn input(
    k: &Kit,
    edit: &TextEdit,
    label: &str,
    placeholder: &str,
    error: Option<&str>,
) -> TextInput {
    TextInput::new(edit)
        .label(label)
        .placeholder(placeholder)
        .large()
        .width(None)
        .invalid(error.is_some())
        .text_style(k.ty.ui_compact)
        .on_submit(|state: &mut State, _: &mut Tx| state.submit())
}

fn presets(k: &Kit, selected: Option<&'static Preset>) -> El {
    let chip = |key: String, label: &str, preset: Option<&'static Preset>| {
        let active = selected.map(|preset| preset.name) == preset.map(|preset| preset.name);
        let (fill, ink, edge) = if active {
            (k.c.bg_accent, k.c.text_contrast, k.c.bg_accent)
        } else {
            (k.c.bg_base, k.c.text_base, k.c.border_base)
        };
        let chip = row()
            .key(key)
            .role("radio")
            .label(label)
            .checked(active)
            .focusable(true)
            .h(28.0)
            .px(12.0)
            .center()
            .radius(14.0)
            .fill(fill)
            .border(1.0, edge)
            .on_press(move |state: &mut State| state.form.pick(preset))
            .child(
                text(label.to_owned())
                    .font(k.ty.text_xsmall_medium)
                    .color(ink),
            );
        if active {
            chip
        } else {
            chip.hover(k.c.layer_02)
        }
    };
    let mut chips = row()
        .role("radiogroup")
        .label("Provider")
        .w_full()
        .flex_wrap()
        .gap(6.0)
        .child(chip("preset-custom".into(), "Custom", None));
    for preset in PRESETS {
        chips = chips.child(chip(
            format!("preset-{}", preset.name),
            provider(preset.name),
            Some(preset),
        ));
    }
    chips
}

fn provider(preset: &'static str) -> &'static str {
    match preset {
        "openai" => "OpenAI",
        "anthropic" => "Anthropic",
        "google" => "Google",
        "openrouter" => "OpenRouter",
        "groq" => "Groq",
        "mistral" => "Mistral",
        "deepseek" => "DeepSeek",
        "xai" => "xAI",
        "github" => "GitHub",
        "stripe" => "Stripe",
        "elevenlabs" => "ElevenLabs",
        other => other,
    }
}

fn delete(state: &State, k: &Kit, name: &str, layer: &mut Vec<El>) {
    let label = if state.busy {
        "Deleting…"
    } else {
        "Delete key"
    };
    let confirm = button(label, ButtonVariant::Danger)
        .on_press(State::delete)
        .disabled(state.busy)
        .build(k)
        .key("confirm-delete");
    Dialog::new("delete", format!("Delete {name}?"))
        .open(true)
        .fit()
        .width(420.0)
        .body_padded(true)
        .child(muted(
            k,
            "The key is removed from your vault and cannot be recovered. Apps that use it stop \
             working until you add it again.",
        ))
        .footer(footer(k, state, confirm))
        .on_close(State::close_modal)
        .build(k, layer);
}
