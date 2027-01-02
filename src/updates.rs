//! The version in the footer, its changes, and whether GitHub has a newer release.

use crate::{commands, install::{self, Way}, lang::{tf, tr}, ops};
use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        dialog::DialogButtonProps,
        h_flex,
        notification::Notification,
        text::TextView,
        v_flex, Sizable as _,
    },
    prelude::FluentBuilder as _,
    *,
};
use serde_json::Value;
use std::process::{Command, Stdio};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const CHANGELOG: &str = include_str!("../CHANGELOG.md");
const RELEASES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");
/// Leaves out drafts and trial versions.
const LATEST: &str = "https://api.github.com/repos/Sedi98/LinuxTaskManager/releases/latest";

/// A release that is newer than this program.
#[derive(Clone, Debug, PartialEq)]
struct Release {
    version: String,
    /// What changed, in Markdown.
    notes: SharedString,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Offered,
    Installing,
    /// It is in place, but the old one still runs.
    Installed,
}

/// The newer release, and how far updating to it has come.
#[derive(Clone)]
struct Update {
    release: Release,
    way: Way,
    /// The SHA-256 of the file that `way` needs.
    sum: String,
    state: State,
}

impl Global for Update {}

/// The numbers of `1.2.3`. Anything else is no version that could be compared.
fn numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = version.split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// What `CHANGELOG.md` says about a version.
fn changes(changelog: &str, version: &str) -> String {
    let title = format!("## [{version}]");
    let lines = changelog.lines().skip_while(|l| !l.starts_with(&title)).skip(1);
    lines.take_while(|l| !l.starts_with("## ")).collect::<Vec<_>>().join("\n").trim().into()
}

/// Reads GitHub's answer. `None` if that release isn't newer than `current`.
fn newer(answer: &Value, current: &str) -> Option<Release> {
    let [a, b, c] = numbers(answer["tag_name"].as_str()?.trim_start_matches('v')).filter(|v| Some(*v) > numbers(current))?;
    // Downloads follow after the changes, see `packaging/notes.sh`.
    let notes = answer["body"].as_str().unwrap_or_default().lines().take_while(|l| !l.starts_with("## Download"));
    Some(Release { version: format!("{a}.{b}.{c}"), notes: notes.collect::<Vec<_>>().join("\n").trim().to_string().into() })
}

/// The SHA-256 of a release's file.
fn sum(answer: &Value, file: &str) -> Option<String> {
    let asset = answer["assets"].as_array()?.iter().find(|a| a["name"] == file)?;
    Some(asset["digest"].as_str()?.strip_prefix("sha256:")?.into())
}

/// Asks GitHub. Without a connection, or without `curl`, there is simply no answer.
fn ask() -> Option<Update> {
    let out = Command::new("curl")
        // `-q` leaves out the user's own settings for it and has to come first.
        .args(["-q", "-fsSL", "--proto", "=https", "--connect-timeout", "10", "--max-time", "30", "--max-filesize", "1000000", LATEST])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let answer = serde_json::from_slice(&out.stdout).ok().filter(|_| out.status.success())?;
    let release = newer(&answer, CURRENT)?;
    let way = Way::find();
    // Nothing is installed that can't be compared.
    let (way, sum) = match way.file().and_then(|f| sum(&answer, &f)) {
        Some(sum) => (way, sum),
        None => (Way::Page, String::new()),
    };
    Some(Update { release, way, sum, state: State::Offered })
}

/// Looks for a newer release in the background and offers it. Only `main.rs` may call it: tests stay off
/// the network.
pub fn check(window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            let Some(update) = cx.background_spawn(async { ask() }).await else { return };
            cx.update(|window, cx| {
                cx.set_global(update);
                cx.refresh_windows();
                // Whoever is busy in another dialog finds it in the footer.
                if !window.has_active_dialog(cx) {
                    open(window, cx);
                }
            })
            .ok();
        })
        .detach();
}

/// The version at the end of the footer, and the newer one if there is any. A click tells what is new.
pub fn version_button(cx: &App) -> Button {
    let theme = cx.theme();
    let update = cx.try_global::<Update>();
    let about = update.map_or_else(|| tf!("What’s new in version {version}", version = CURRENT), title);
    let new = update.map(|u| u.release.version.clone());
    Button::new("version")
        .ghost()
        .xsmall()
        .accessibility_label(about.clone())
        .tooltip(about)
        .child(
            h_flex()
                .gap_1()
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(CURRENT)
                .when_some(new, |this, new| {
                    this.child(crate::ui::icon("arrow-right").xsmall()).child(div().text_color(theme.primary).child(new))
                }),
        )
        .on_click(|_, window, cx| open(window, cx))
}

fn title(update: &Update) -> String {
    let new = &update.release.version;
    match update.state {
        State::Offered => tf!("Version {new} is available, you have {current}", new, current = CURRENT),
        State::Installing => tf!("Installing version {version}…", version = new),
        State::Installed => tf!("Version {version} is installed", version = new),
    }
}

/// Opens the changes of the newer release with what can be done about it, or those of this version.
fn open(window: &mut Window, cx: &mut App) {
    let update = cx.try_global::<Update>().cloned();
    let (title, notes) = match &update {
        Some(update) => (title(update), update.release.notes.clone()),
        None => (tf!("What’s new in version {version}", version = CURRENT), changes(CHANGELOG, CURRENT).into()),
    };
    let hint = update.as_ref().and_then(|u| match u.state {
        State::Offered if u.way.needs_password() => Some(tr("This needs a password.")),
        State::Installed => Some(tr("It is used from the next start of Task Manager.")),
        _ => None,
    });
    window.open_alert_dialog(cx, move |dialog, window, cx| {
        // A small window scrolls and keeps the buttons in view.
        let rem = window.rem_size();
        let room = (window.viewport_size().height - rem * 16.).max(rem * 8.);
        let text = div()
            .id("release-notes")
            .max_h(room)
            .overflow_y_scroll()
            .pr_3()
            .text_sm()
            .child(TextView::markdown("release-notes-text", notes.clone()).selectable(true));
        let muted = cx.theme().muted_foreground;
        let content = v_flex()
            .gap_3()
            .child(text)
            .when_some(hint, |this, hint| this.child(div().text_sm().text_color(muted).child(hint)));
        let dialog = dialog.width(rem * 36.).title(title.clone()).child(content);
        let Some(update) = update.clone().filter(|u| u.state != State::Installing) else {
            return dialog.button_props(DialogButtonProps::default().ok_text(tr("Close")));
        };
        let action = match (update.state, &update.way) {
            (State::Installed, _) => tr("Restart"),
            (_, Way::Page) => tr("Open download page"),
            _ => tr("version|Update"),
        };
        dialog.confirm().button_props(
            DialogButtonProps::default()
                .show_cancel(true)
                .ok_text(action)
                .ok_variant(ButtonVariant::Primary)
                .cancel_text(tr("Later"))
                .on_ok(move |_, window, cx| {
                    match (update.state, &update.way) {
                        (State::Installed, _) => restart(window, cx),
                        (_, Way::Page) => {
                            let page = format!("{RELEASES}/tag/v{}", update.release.version);
                            commands::spawn(move || ops::run(Command::new("xdg-open").arg(page)), |_, _| {}, window, cx);
                        }
                        _ => install(update.clone(), window, cx),
                    }
                    true
                }),
        )
    });
}

fn set_state(state: State, cx: &mut App) {
    cx.global_mut::<Update>().state = state;
    cx.refresh_windows();
}

/// Marks the message that stays while the update is downloaded and installed.
struct Installing;

fn install(update: Update, window: &mut Window, cx: &mut App) {
    // The dialog can have been open since before another one started it.
    if cx.global::<Update>().state != State::Offered {
        return;
    }
    set_state(State::Installing, cx);
    let waiting = Notification::info(title(cx.global::<Update>()));
    window.push_notification(waiting.id::<Installing>().autohide(false).closable(false), cx);
    let work = move || {
        let file = update.way.file().unwrap_or_default();
        update.way.install(&format!("{RELEASES}/download/v{}/{file}", update.release.version), &update.sum)
    };
    let finish = |result, window: &mut Window, cx: &mut App| {
        window.remove_notification::<Installing>(cx);
        match result {
            Ok(()) => {
                set_state(State::Installed, cx);
                match window.has_active_dialog(cx) {
                    true => window.push_notification(Notification::success(title(cx.global::<Update>())), cx),
                    false => open(window, cx),
                }
            }
            Err(e) => {
                set_state(State::Offered, cx);
                commands::report(e, window, cx);
            }
        }
    };
    commands::background(work, finish, window, cx);
}

/// Closes the window, which saves everything and ends the program, and opens the new one.
fn restart(window: &mut Window, cx: &mut App) {
    match install::start_after_exit() {
        Ok(()) => window.remove_window(),
        Err(e) => {
            let text = tf!("Couldn’t restart: {error}.", error = e);
            window.push_notification(Notification::error(text), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    // Not everything: `gpui_kit` has a `test` of its own.
    use super::{CHANGELOG, CURRENT, changes, newer, sum};
    use serde_json::Value;

    #[test]
    fn this_version_has_changes() {
        let text = changes(CHANGELOG, CURRENT);
        assert!(text.contains("- ") && !text.contains("## ["), "{text}");
        assert_eq!(changes("## [0.2.0]\n\nb\n\n## [0.1.0]\na", "0.1.0"), "a");
        assert_eq!(changes("## [0.2.0]\n\nb\n\n## [0.1.0]\na", "0.2.0"), "b");
    }

    #[test]
    fn only_newer_releases_count() {
        let answer = |tag: &str| {
            let body = "\r\n### Added\r\n- One\r\n\r\n## Download\r\n\r\n| Package |\r\n";
            let assets = serde_json::json!([{ "name": "a", "digest": null }, { "name": "b", "digest": "sha256:12" }]);
            serde_json::json!({ "tag_name": tag, "body": body, "assets": assets })
        };
        let found = |tag, current| newer(&answer(tag), current);
        let release = found("v0.10.0", "0.9.1").unwrap();
        assert_eq!((release.version.as_str(), release.notes.as_ref()), ("0.10.0", "### Added\n- One"));
        for (tag, current) in [("v0.2.0", "0.2.0"), ("v0.1.9", "0.2.0"), ("v1.0.0-beta", "0.2.0"), ("v1.0", "0.2.0"), ("", "0.2.0")] {
            assert_eq!(found(tag, current), None, "{tag}");
        }
        assert_eq!(newer(&Value::Null, "0.2.0"), None);
        assert_eq!(["a", "b", "c"].map(|f| sum(&answer("v1.0.0"), f)), [None, Some("12".into()), None]);
    }
}
