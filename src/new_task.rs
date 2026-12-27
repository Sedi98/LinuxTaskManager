//! The "Run new task" dialog and the commands it remembers.

use crate::{lang::{tf, tr}, commands, ops, settings};
use gpui_kit::{
    component::{
        Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        checkbox::Checkbox,
        dialog::DialogButtonProps,
        h_flex,
        input::{Input, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        notification::Notification,
        v_flex,
    },
    *,
};
use std::{fs, io::{self, Write as _}, os::unix::fs::OpenOptionsExt as _, path::{Path, PathBuf}};

/// How many commands are remembered.
const REMEMBERED: usize = 15;

struct NewTask {
    command: Entity<InputState>,
    admin: bool,
    /// The newest first.
    history: Vec<String>,
}

fn history_file() -> PathBuf {
    settings::dir().join("history.json")
}

fn load(file: &Path) -> Vec<String> {
    fs::read_to_string(file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn remember(file: &Path, command: &str) -> io::Result<()> {
    let mut history = load(file);
    history.retain(|c| c != command);
    history.insert(0, command.to_string());
    history.truncate(REMEMBERED);
    fs::create_dir_all(file.parent().unwrap())?;
    // Commands can hold private things, so only the user may read them.
    let mut out = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(file)?;
    out.write_all(serde_json::json!(history).to_string().as_bytes())
}

/// One line that fits a menu.
fn short(command: &str) -> String {
    if command.chars().count() <= 60 {
        return command.to_string();
    }
    command.chars().take(59).chain(['…']).collect()
}

/// Writes a path the way a shell reads it back unchanged.
fn quoted(path: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-+,:@%=".contains(c);
    if !path.is_empty() && path.chars().all(plain) {
        return path.to_string();
    }
    format!("'{}'", path.replace('\'', r"'\''"))
}

impl NewTask {
    fn set_command(&mut self, command: String, window: &mut Window, cx: &mut Context<Self>) {
        self.command.update(cx, |input, cx| {
            input.set_value(command, window, cx);
            input.focus(window, cx);
        });
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Select").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            this.update_in(cx, |this, window, cx| match answer {
                Ok(paths) => {
                    if let Some(path) = paths.and_then(|p| p.into_iter().next()) {
                        this.set_command(quoted(&path.to_string_lossy()), window, cx);
                    }
                }
                Err(e) => {
                    let text = tf!("Couldn’t open the file window: {error}. Type the path instead.", error = e);
                    window.push_notification(Notification::error(text), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Returns whether there was something to run.
    fn run(&self, window: &mut Window, cx: &mut App) -> bool {
        let command = self.command.read(cx).value().trim().to_string();
        if command.is_empty() {
            return false;
        }
        let admin = self.admin;
        let work = move || {
            ops::run_task(&command, admin)?;
            // The task runs; a history that can't be saved is no reason to report a failure.
            remember(&history_file(), &command).ok();
            Ok(())
        };
        commands::spawn(work, |_, _| {}, window, cx);
        true
    }
}

impl Render for NewTask {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (history, this) = (self.history.clone(), cx.weak_entity());
        let recent = Button::new("recent")
            .ghost()
            .xsmall()
            .dropdown_caret(true)
            .accessibility_label(tr("Recent commands"))
            .tooltip(tr("Recent commands"))
            .disabled(history.is_empty())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for command in &history {
                    let (this, command) = (this.clone(), command.clone());
                    menu = menu.item(PopupMenuItem::new(short(&command)).on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| this.set_command(command.clone(), window, cx)).ok();
                    }));
                }
                let this = this.clone();
                menu.separator().item(PopupMenuItem::new(tr("Clear recent commands")).on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| {
                        match fs::remove_file(history_file()) {
                            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                                let text = tf!("Couldn’t clear the recent commands: {error}.", error = e);
                                window.push_notification(Notification::error(text), cx);
                            }
                            _ => this.history.clear(),
                        }
                        cx.notify();
                    })
                    .ok();
                }))
            });
        v_flex()
            .gap_3()
            .child(tr("Type the name of a program or a command."))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(
                        Input::new(&self.command).aria_label(tr("Command")).suffix(recent),
                    ))
                    .child(
                        Button::new("browse")
                            .outline()
                            .label(tr("Browse…"))
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
            )
            .child(
                Checkbox::new("run-as-admin")
                    .label(tr("Run with administrator rights"))
                    .checked(self.admin)
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        this.admin = *on;
                        cx.notify();
                    })),
            )
    }
}

pub fn open(window: &mut Window, cx: &mut App) {
    let command = cx.new(|cx| InputState::new(window, cx).placeholder("firefox"));
    let form = cx.new(|_| NewTask {
        command: command.clone(),
        admin: false,
        history: load(&history_file()),
    });
    let focus = std::cell::Cell::new(true);
    window.open_alert_dialog(cx, move |dialog, window, cx| {
        if focus.take() {
            command.update(cx, |input, cx| input.focus(window, cx));
        }
        let run = form.clone();
        dialog.confirm().title(tr("Run new task")).child(form.clone()).button_props(
            DialogButtonProps::default()
                .show_cancel(true)
                .ok_text(tr("Run"))
                .ok_variant(ButtonVariant::Primary)
                .cancel_text(tr("Cancel"))
                .on_ok(move |_, window, cx| run.update(cx, |form, cx| form.run(window, cx))),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::{NewTask, REMEMBERED, load, quoted, remember};
    use gpui_kit::{AppContext as _, TestAppContext, component::input::InputState};
    use std::fs;

    #[test]
    fn remembers_the_newest_commands_once() {
        let file = std::env::temp_dir().join(format!("task-manager-history-{}/h.json", std::process::id()));
        for n in 0..20 {
            remember(&file, &format!("run {n}")).unwrap();
        }
        remember(&file, "run 10").unwrap();
        let history = load(&file);
        assert_eq!(history.len(), REMEMBERED);
        assert_eq!(history[..3], ["run 10", "run 19", "run 18"]);
        assert_eq!(history.iter().filter(|c| *c == "run 10").count(), 1);
        fs::write(&file, "garbage").unwrap();
        assert!(load(&file).is_empty());
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[gpui_kit::test]
    fn browse_fills_in_the_chosen_program(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let mut form = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let command = cx.new(|cx| InputState::new(window, cx));
            let new = cx.new(|_| NewTask { command, admin: false, history: Vec::new() });
            form = Some(new.clone());
            gpui_kit::base::Root::new(new, window, cx)
        });
        let form = form.unwrap();
        for (answer, expected) in [(Some("/opt/my app"), "'/opt/my app'"), (None, "'/opt/my app'")] {
            cx.update(|window, cx| form.update(cx, |form, cx| form.browse(window, cx)));
            cx.run_until_parked();
            cx.simulate_path_prompt_response(|_| answer.map(|p| vec![p.into()]));
            cx.run_until_parked();
            assert_eq!(form.read_with(cx, |f, cx| f.command.read(cx).value().to_string()), expected);
        }
    }

    #[test]
    fn chosen_paths_reach_the_shell_unchanged() {
        assert_eq!(quoted("/usr/bin/firefox"), "/usr/bin/firefox");
        for path in ["/tmp/my app", "/tmp/it's $HOME", "/tmp/a;b"] {
            let out = std::process::Command::new("sh").args(["-c", &format!("printf %s {}", quoted(path))]).output();
            assert_eq!(String::from_utf8(out.unwrap().stdout).unwrap(), path);
        }
    }
}
