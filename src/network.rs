//! The Network details dialog: every adapter's figures side by side.

use crate::{
    lang::tr,
    format::{bytes, count, percent, rate},
    monitor::Monitor,
    sampler::Net,
};
use gpui_kit::{
    component::{
        ActiveTheme as _, StyledExt as _, WindowExt as _,
        button::ButtonVariant,
        dialog::DialogButtonProps,
        h_flex,
        notification::Notification,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

/// What an adapter is called at the top of its column.
fn title(net: &Net) -> String {
    format!("{} ({})", if net.wifi { "Wi-Fi" } else { "Ethernet" }, net.name)
}

/// The rows of the table, each with a value for every adapter.
fn figures(nets: &[Net]) -> Vec<(&'static str, Vec<String>)> {
    let row = |name, value: fn(&Net) -> String| (name, nets.iter().map(value).collect::<Vec<_>>());
    // What the system doesn't tell.
    const NONE: &str = "–";
    let mut rows = vec![
        row(tr("State"), |n| if n.up { tr("Connected") } else { tr("Not connected") }.into()),
        row(tr("Utilization"), |n| n.utilization().map_or(NONE.into(), percent)),
        row(tr("Link speed"), |n| n.speed_mbit.map_or(NONE.into(), |m| format!("{m} Mbps"))),
        row(tr("Send throughput"), |n| rate(n.tx)),
        row(tr("Receive throughput"), |n| rate(n.rx)),
        row(tr("Total throughput"), |n| rate(n.tx + n.rx)),
        row(tr("Sent"), |n| bytes(n.totals.sent as f64)),
        row(tr("Received"), |n| bytes(n.totals.received as f64)),
        row(tr("Sent and received"), |n| bytes(n.totals.sent as f64 + n.totals.received as f64)),
        row(tr("Packets sent"), |n| count(n.totals.packets_sent)),
        row(tr("Packets received"), |n| count(n.totals.packets_received)),
        row(tr("Multicast packets received"), |n| count(n.totals.multicast)),
        row(tr("Packets with errors"), |n| count(n.totals.errors)),
        row(tr("Dropped packets"), |n| count(n.totals.dropped)),
    ];
    // A line without a single figure says nothing.
    rows.retain(|(_, values)| values.iter().any(|v| v != NONE));
    rows
}

/// The table as text that a spreadsheet takes apart again.
fn copied(nets: &[Net]) -> String {
    let line = |name: &str, values: &[String]| format!("{name}\t{}\n", values.join("\t"));
    let titles: Vec<_> = nets.iter().map(title).collect();
    let rows = figures(nets).into_iter().map(|(name, values)| line(name, &values));
    std::iter::once(line(tr("Property"), &titles)).chain(rows).collect()
}

struct Details {
    monitor: Entity<Monitor>,
    _subscription: Subscription,
}

impl Render for Details {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.monitor.read(cx).snapshot().clone();
        let nets = &snapshot.nets;
        let theme = cx.theme();
        let (first, each) = (rems(12.), rems(9.));
        let line = |name: Div, values: Vec<Div>| {
            h_flex()
                .py_1p5()
                .gap_3()
                .text_sm()
                .child(name.flex_none().w(first))
                .children(values.into_iter().map(|value| value.flex_1().min_w(each).text_right().truncate()))
        };
        let header = line(div().child(tr("Property")), nets.iter().map(|n| div().child(title(n))).collect())
            .font_semibold()
            .border_b_1()
            .border_color(theme.border);
        let rows = figures(nets).into_iter().enumerate().map(|(ix, (name, values))| {
            let label = format!("{name}: {}", values.join(", "));
            let values = values.into_iter().map(|value| div().font_family(theme.mono_font_family.clone()).child(value));
            line(div().text_color(theme.muted_foreground).child(name), values.collect())
                .when(ix > 0, |row| row.border_t_1().border_color(theme.border.opacity(0.65)))
                .id(name)
                .role(Role::ListItem)
                .aria_label(label)
        });
        // A small window, or a computer with many adapters, scrolls and keeps the buttons in view.
        let rem = window.rem_size();
        let room = (window.viewport_size().height - rem * 16.).max(rem * 8.);
        div().id("network-details").role(Role::List).max_h(room).overflow_scroll().child(
            v_flex()
                .min_w(first + each * nets.len() as f32)
                .pr_3()
                .child(header)
                .children(rows),
        )
    }
}

/// Opens the dialog. Its figures stay current.
pub fn open(monitor: &Entity<Monitor>, window: &mut Window, cx: &mut App) {
    let details = cx.new(|cx| Details {
        monitor: monitor.clone(),
        _subscription: cx.observe(monitor, |_, _, cx| cx.notify()),
    });
    let monitor = monitor.clone();
    window.open_alert_dialog(cx, move |dialog, window, _| {
        let monitor = monitor.clone();
        dialog.confirm().width(window.rem_size() * 40.).title(tr("Network details")).child(details.clone()).button_props(
            DialogButtonProps::default()
                .show_cancel(true)
                .ok_text(tr("Copy"))
                .ok_variant(ButtonVariant::Primary)
                .cancel_text(tr("Close"))
                .on_ok(move |_, window, cx| {
                    let text = copied(&monitor.read(cx).snapshot().nets);
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    window.push_notification(Notification::success(tr("Network details copied.")), cx);
                    false
                }),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::{copied, figures};
    use crate::sampler::{Net, Totals};

    #[test]
    fn adapters_side_by_side() {
        let totals = Totals { sent: 2048, received: 1024, packets_sent: 1234, ..Default::default() };
        let cable = Net { name: "eth0".into(), up: true, tx: 125_000., speed_mbit: Some(100), totals, ..Default::default() };
        let radio = Net { name: "wlan0".into(), wifi: true, ..Default::default() };
        let text = copied(&[cable, radio.clone()]);
        let has = |line: &str| assert!(text.lines().any(|l| l == line), "{line} in {text}");
        has("Property\tEthernet (eth0)\tWi-Fi (wlan0)");
        has("State\tConnected\tNot connected");
        has("Utilization\t1.0%\t–");
        has("Sent and received\t3.0 KB\t0 B");
        has("Packets sent\t1,234\t0");
        assert!(figures(&[radio]).iter().all(|(name, _)| *name != "Link speed"));
    }
}
