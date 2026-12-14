//! The theme, icons and the few controls the screens share.

use rune::{
    Color, El, Icon, SecretInput, TextStyle, Tx, col, el, icon, oklch, row, secret_input, text,
};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, glyphs};

use crate::app::State;

pub static KEY: Icon = Icon {
    name: "keyp-key",
    view: 16.0,
    body: r#"<circle cx="5.25" cy="10.75" r="3.25" stroke="currentColor" stroke-width="1.4"/><path d="M7.6 8.4L13.5 2.5M11.25 4.75L13.25 6.75M9.25 6.75L10.75 8.25" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static PENCIL: Icon = Icon {
    name: "keyp-pencil",
    view: 16.0,
    body: r#"<path d="M11.1 2.4a1.55 1.55 0 0 1 2.2 2.2L5.4 12.5l-2.9.9.9-2.9zM9.8 3.7l2.2 2.2" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static TRASH: Icon = Icon {
    name: "keyp-trash",
    view: 16.0,
    body: r#"<path d="M2.75 4.25h10.5M6 4V3a.75.75 0 0 1 .75-.75h2.5A.75.75 0 0 1 10 3v1M4 4.5l.55 8.4a.9.9 0 0 0 .9.85h5.1a.9.9 0 0 0 .9-.85L12 4.5M6.5 7v4M9.5 7v4" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub fn kit(dark: bool) -> Kit {
    let mut k = Kit::neutral(dark);
    let accent = oklch(if dark { 0.60 } else { 0.52 }, 0.18, 272.0);
    k.c.bg_accent = accent;
    k.c.bg_contrast = accent;
    k.c.border_focus = accent;
    k.c.text_accent = accent;
    k.c.icon_accent = accent;
    k.c.text_contrast = Color::WHITE;
    k.c.icon_contrast = Color::WHITE;
    k
}

/// The rounded square that stands for the app and its screens.
pub fn badge(k: &Kit, mark: &'static Icon, side: f32) -> El {
    el().size(side, side)
        .radius(side * 0.28)
        .fill(k.c.bg_accent)
        .center()
        .child(icon(mark, side * 0.55).color(Color::WHITE))
}

pub fn title(k: &Kit, content: impl Into<String>, size: f32) -> El {
    text(content.into())
        .font(TextStyle::new(size, 600.0).lh(size * 1.35))
        .color(k.c.text_base)
}

pub fn muted(k: &Kit, content: impl Into<String>) -> El {
    text(content.into())
        .font(k.ty.body.lh(20.0))
        .color(k.c.text_muted)
        .wrap()
}

pub fn hairline(k: &Kit) -> El {
    el().w_full().h(1.0).fill(k.c.border_muted)
}

pub fn button(label: &str, variant: ButtonVariant) -> Button {
    Button::new(label)
        .variant(variant)
        .control_size(ControlSize::Large)
        .skin_with(|skin| skin.sheen(None))
}

/// A labelled control with its hint, replaced by the error when there is one.
pub fn field(k: &Kit, label: &str, hint: Option<&str>, error: Option<&str>, control: El) -> El {
    let mut field = col().gap(6.0).child(
        text(label.to_owned())
            .font(k.ty.ui_medium)
            .color(k.c.text_base),
    );
    field = field.child(control);
    match (error, hint) {
        (Some(error), _) => field.child(error_line(k, error)),
        (None, Some(hint)) => field.child(
            text(hint.to_owned())
                .font(k.ty.text_xsmall)
                .color(k.c.text_muted)
                .wrap(),
        ),
        (None, None) => field,
    }
}

pub fn error_line(k: &Kit, message: &str) -> El {
    row()
        .key("error")
        .role("alert")
        .gap(6.0)
        .items_start()
        .child(
            el().h(18.0)
                .center_y()
                .child(icon(&glyphs::WARNING, 14.0).color(k.c.danger.fg)),
        )
        .child(
            text(message.to_owned())
                .font(k.ty.text_xsmall_medium)
                .color(k.c.danger.fg)
                .wrap()
                .shrink(),
        )
}

pub struct Secret<'a> {
    pub key: &'static str,
    pub label: &'static str,
    pub placeholder: &'static str,
    pub value: &'a SecretInput,
    pub access: fn(&mut State) -> &mut SecretInput,
    pub submit: fn(&mut State),
    pub invalid: bool,
}

/// A masked field with a show button, bound to a buffer that is wiped when dropped.
pub fn secret_field(k: &Kit, spec: Secret) -> El {
    let Secret {
        key,
        label,
        placeholder,
        value,
        access,
        submit,
        invalid,
    } = spec;
    let shown = value.is_revealed();
    let input = secret_input(value, k.ty.ui_compact)
        .key(format!("{key}-input"))
        .label(label)
        .color(k.c.text_base)
        .placeholder(placeholder, k.c.text_faint)
        .caret(k.c.text_base, k.selection())
        .on_secret_edit(access)
        .on_submit(move |state: &mut State, _: &mut Tx| submit(state))
        .grow(1.0)
        .shrink()
        .min_w(0.0);
    let toggle = IconButton::new(if shown {
        &glyphs::EYE_OFF
    } else {
        &glyphs::EYE
    })
    .variant(IconButtonVariant::Ghost)
    .label(if shown { "Hide" } else { "Show" })
    .on_press(move |state: &mut State| {
        access(state).set_revealed(!shown);
    })
    .build(k)
    .key(format!("{key}-show"));
    let shell = row()
        .key(key)
        .h(32.0)
        .pl(10.0)
        .pr(4.0)
        .gap(6.0)
        .center_y()
        .radius(k.radius.md)
        .fill(k.c.bg_base)
        .child(input)
        .child(toggle);
    if invalid {
        shell.outline(1.0, 0.0, k.c.danger.fg)
    } else if value.is_focused() {
        shell.outline(1.0, 0.0, k.c.border_focus)
    } else {
        k.elevate(shell, &k.elevation.button_neutral)
    }
}
