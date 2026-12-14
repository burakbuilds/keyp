mod dialogs;
mod gate;
mod keys;
mod widgets;

use rune::{Cx, El, col, icon, row, text};
use rune_kit::{Kit, glyphs};

use crate::app::{Screen, State, Toast};

pub fn view(state: &State, cx: &mut Cx<State>) -> El {
    let k = widgets::kit(cx.system_dark());
    let mut layer = Vec::new();
    let screen = match state.screen {
        Screen::Loading => gate::loading(&k),
        Screen::Create => gate::create(state, &k),
        Screen::Unlock => gate::unlock(state, &k),
        Screen::Unavailable => gate::unavailable(state, &k),
        Screen::Keys => {
            dialogs::mount(state, &k, &mut layer);
            keys::view(state, &k, cx.chrome_insets().leading)
        }
    };
    layer.extend(state.toast.as_ref().map(|shown| toast(&k, shown)));
    rune_kit::root(
        col().fill(k.c.page).child(screen.grow(1.0).min_h(0.0)),
        layer,
    )
}

fn toast(k: &Kit, toast: &Toast) -> El {
    let (mark, tint) = if toast.failed {
        (&glyphs::WARNING, k.c.danger.fg)
    } else {
        (&glyphs::CIRCLE_CHECK, k.c.success.fg)
    };
    let pill = row()
        .key("toast")
        .role("status")
        .gap(8.0)
        .px(14.0)
        .py(9.0)
        .max_w(560.0)
        .center_y()
        .radius(10.0)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_strong);
    let pill = k
        .elevate(pill, &k.elevation.overlay)
        .child(icon(mark, 16.0).color(tint))
        .child(
            text(toast.message.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .wrap()
                .shrink(),
        );
    row()
        .pin(Some(16.0), None, Some(16.0), Some(44.0))
        .justify_center()
        .child(pill)
}
