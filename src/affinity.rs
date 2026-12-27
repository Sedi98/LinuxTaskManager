//! The "Set affinity" dialog: which processors a process may run on.

use crate::{
    lang::{tf, tr},
    commands::{self, Target},
    ops,
};
use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        button::ButtonVariant,
        checkbox::Checkbox,
        dialog::DialogButtonProps,
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::collections::BTreeSet;

struct Affinity {
    /// The processors that are switched on.
    all: Vec<usize>,
    chosen: BTreeSet<usize>,
    /// What else the user should know before applying.
    note: Option<String>,
}

impl Affinity {
    fn choose(&mut self, cpu: usize, on: bool) {
        if on {
            self.chosen.insert(cpu);
        } else {
            self.chosen.remove(&cpu);
        }
    }

    fn choose_all(&mut self, on: bool) {
        self.chosen = if on { self.all.iter().copied().collect() } else { BTreeSet::new() };
    }
}

impl Render for Affinity {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, red) = (theme.muted_foreground, theme.red);
        let (count, total) = (self.chosen.len(), self.all.len());
        let every = Checkbox::new("every-cpu")
            .label(tr("All processors"))
            .checked(count == total)
            .indeterminate(count > 0 && count < total)
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                this.choose_all(*on);
                cx.notify();
            }));
        let boxes = self.all.iter().map(|cpu| {
            let cpu = *cpu;
            let on = self.chosen.contains(&cpu);
            div().w(rems(6.5)).child(Checkbox::new(("cpu", cpu)).label(format!("CPU {cpu}")).checked(on).on_change(
                cx.listener(move |this, on: &bool, _, cx| {
                    this.choose(cpu, *on);
                    cx.notify();
                }),
            ))
        });
        // Large machines and small windows scroll the list and keep the buttons in view.
        let rem = window.rem_size();
        let room = (window.viewport_size().height - rem * 20.).max(rem * 6.);
        v_flex()
            .gap_3()
            .child(tr("Choose the processors this process may run on."))
            .child(every)
            .child(
                v_flex()
                    .max_h(room)
                    .child(v_flex().min_h_0().overflow_y_scrollbar().child(h_flex().flex_wrap().gap_y_3().children(boxes))),
            )
            .when(count == 0, |this| {
                this.child(div().text_sm().text_color(red).child(tr("Choose at least one processor.")))
            })
            .children(self.note.clone().map(|note| div().text_sm().text_color(muted).child(note)))
    }
}

/// Looks up where the process may run now, then opens the dialog.
pub fn open(target: Target, window: &mut Window, cx: &mut App) {
    let Some(id) = target.ids.first().copied() else { return };
    let show = move |(all, now): (Vec<usize>, BTreeSet<usize>), window: &mut Window, cx: &mut App| {
        let mut notes = Vec::new();
        if target.critical {
            notes.push(tr("This is part of the system or your desktop session, which may slow down."));
        }
        if !ops::is_own(id) {
            notes.push(tr("This needs a password."));
        }
        let note = (!notes.is_empty()).then(|| notes.join(" "));
        let form = cx.new(|_| Affinity { all, chosen: now, note });
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let chosen = form.clone();
            dialog.confirm().title(tf!("Processor affinity of “{title}”", title = target.title)).child(form.clone()).button_props(
                DialogButtonProps::default()
                    .show_cancel(true)
                    .ok_text(tr("Apply"))
                    .ok_variant(ButtonVariant::Primary)
                    .cancel_text(tr("Cancel"))
                    .on_ok(move |_, window, cx| {
                        let cpus = chosen.read(cx).chosen.clone();
                        if cpus.is_empty() {
                            return false;
                        }
                        commands::spawn(move || ops::set_affinity(id, &cpus), |_, _| {}, window, cx);
                        true
                    }),
            )
        });
    };
    commands::fetch(move || ops::affinity(id), show, window, cx);
}
