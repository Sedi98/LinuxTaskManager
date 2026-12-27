//! The "Send message" dialog.

use crate::{lang::{tf, tr}, commands, sessions::Login};
use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        button::ButtonVariant,
        dialog::DialogButtonProps,
        input::{Textarea, TextareaState},
        notification::Notification,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

pub fn open(login: Login, window: &mut Window, cx: &mut App) {
    let text = cx.new(|cx| TextareaState::new(window, cx));
    let focus = std::cell::Cell::new(true);
    window.open_alert_dialog(cx, move |dialog, window, cx| {
        if focus.take() {
            text.update(cx, |text, cx| text.focus(window, cx));
        }
        let (written, login) = (text.clone(), login.clone());
        let form = v_flex()
            .gap_3()
            .child(tr("The message appears on their screen, with your name."))
            .child(Textarea::new(&text).aria_label(tr("Message")).h(rems(7.)))
            .when(!login.own, |this| {
                let muted = cx.theme().muted_foreground;
                this.child(div().text_sm().text_color(muted).child(tr("This needs a password.")))
            });
        dialog.confirm().title(tf!("Send a message to “{name}”", name = login.title)).child(form).button_props(
            DialogButtonProps::default()
                .show_cancel(true)
                .ok_text(tr("Send"))
                .ok_variant(ButtonVariant::Primary)
                .cancel_text(tr("Cancel"))
                .on_ok(move |_, window, cx| {
                    let text = written.read(cx).value().trim().to_string();
                    if text.is_empty() {
                        return false;
                    }
                    let login = login.clone();
                    let sent = tf!("Message sent to “{name}”.", name = login.title);
                    let done = move |window: &mut Window, cx: &mut App| {
                        window.push_notification(Notification::success(sent), cx);
                    };
                    commands::spawn(move || login.send(&text), done, window, cx);
                    true
                }),
        )
    });
}
