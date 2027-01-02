//! Every command that changes a process or a service goes through here: it decides
//! whether to ask first, runs off the main thread and reports failures.

use crate::{
    lang::{tf, tr},
    dump, format,
    monitor::Monitor,
    ops::{self, Failure, Res, Service},
    sampler::{Proc, ProcId, Snapshot},
    sessions::Login,
    settings::Settings,
};
use gpui_kit::{
    App, AppContext as _, Entity, SharedString, Window,
    component::{WindowExt as _, button::{Button, ButtonVariant}, notification::Notification},
};
use std::{collections::HashSet, rc::Rc};

/// Processes fixed when the command was chosen. Rows move every second, so a
/// command must never look its target up by position later.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub title: SharedString,
    pub ids: Vec<ProcId>,
    pub critical: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    End,
    Kill,
    EndTree,
    Suspend,
    Resume,
    Nice(i32),
    Realtime,
}

pub const PRIORITIES: [(i32, &str); 5] =
    [(-10, "High"), (-5, "Above normal"), (0, "Normal"), (5, "Below normal"), (15, "Low")];

/// The priority above all of these, which has no nice value.
pub const REALTIME: &str = "Realtime";

/// The nice value of a task in efficiency mode: it runs when nothing else needs the CPU.
pub const EFFICIENT: i32 = 19;

pub fn priority_name(nice: i32) -> &'static str {
    match nice {
        ..=-10 => "High",
        -9..=-1 => "Above normal",
        0 => "Normal",
        1..=10 => "Below normal",
        _ => "Low",
    }
}

pub fn priority(p: &Proc) -> &'static str {
    if p.realtime { REALTIME } else { priority_name(p.nice) }
}

pub fn is_efficient(p: &Proc) -> bool {
    p.nice >= EFFICIENT && !p.realtime
}

fn actionable(p: &Proc) -> bool {
    !p.kernel && p.id.pid > 1
}

impl Target {
    pub fn new<'a>(
        title: impl Into<SharedString>,
        procs: impl IntoIterator<Item = &'a Proc>,
    ) -> Option<Self> {
        let procs: Vec<&Proc> = procs.into_iter().filter(|p| actionable(p)).collect();
        (!procs.is_empty()).then(|| Self {
            title: title.into(),
            ids: procs.iter().map(|p| p.id).collect(),
            critical: procs.iter().any(|p| p.group.critical),
        })
    }

    /// The target together with every descendant.
    fn tree(&self, snapshot: &Snapshot) -> Self {
        let mut pids: HashSet<i32> = self.ids.iter().map(|i| i.pid).collect();
        let mut ids: Vec<&Proc> =
            snapshot.procs.iter().filter(|p| self.ids.contains(&p.id)).collect();
        loop {
            let more: Vec<&Proc> = snapshot
                .procs
                .iter()
                .filter(|p| pids.contains(&p.ppid) && !pids.contains(&p.id.pid))
                .collect();
            if more.is_empty() {
                break;
            }
            pids.extend(more.iter().map(|p| p.id.pid));
            ids.extend(more);
        }
        Self::new(self.title.clone(), ids).unwrap_or_else(|| self.clone())
    }

    fn is_own(&self) -> bool {
        self.ids.iter().any(|i| i.pid == std::process::id() as i32)
    }
}

impl Command {
    fn apply(self, ids: &[ProcId]) -> Res {
        match self {
            Self::End | Self::EndTree => ops::signal(ids, libc::SIGTERM),
            Self::Kill => ops::signal(ids, libc::SIGKILL),
            Self::Suspend => ops::signal(ids, libc::SIGSTOP),
            Self::Resume => ops::signal(ids, libc::SIGCONT),
            Self::Nice(n) => ops::set_nice(ids, n),
            Self::Realtime => ops::set_realtime(ids),
        }
    }

    fn needs_confirmation(self, target: &Target, settings: &Settings) -> bool {
        match self {
            Self::Kill | Self::EndTree | Self::Realtime => true,
            Self::End => target.critical || settings.ask_to_end,
            Self::Suspend => target.critical,
            Self::Nice(EFFICIENT) => target.critical || settings.ask_efficiency,
            Self::Resume | Self::Nice(_) => false,
        }
    }
}

pub fn run(
    command: Command,
    target: Target,
    snapshot: &Snapshot,
    settings: &Settings,
    window: &mut Window,
    cx: &mut App,
) {
    let target = if command == Command::EndTree { target.tree(snapshot) } else { target };
    if command == Command::Suspend && target.is_own() {
        window.push_notification(
            Notification::warning(tr("Task Manager can’t suspend itself.")),
            cx,
        );
        return;
    }
    if !command.needs_confirmation(&target, settings) {
        return spawn(move || command.apply(&target.ids), |_, _| {}, window, cx);
    }
    let title = &target.title;
    let (question, action) = match command {
        Command::Kill => (tf!("Force “{title}” to end?", title), tr("Force end")),
        Command::EndTree => (tf!("End “{title}” and its child processes?", title), tr("End tree")),
        Command::Suspend => (tf!("Suspend “{title}”?", title), tr("Suspend")),
        Command::Nice(_) => (tf!("Turn on Efficiency mode for “{title}”?", title), tr("Turn on")),
        Command::Realtime => (tf!("Give “{title}” realtime priority?", title), tr("Set realtime")),
        _ => (tf!("End “{title}”?", title), tr("End task")),
    };
    let count = match target.ids.len() {
        1 => tr("1 process").to_string(),
        n => tf!("{n} processes", n),
    };
    let mut body = match command {
        Command::Suspend => tf!("{count} will stop responding until resumed.", count),
        Command::Nice(_) => {
            let mut effect =
                tf!("{count} will run only when nothing else needs the processor, and may become slow.", count);
            if ops::normal_needs_password(&target.ids) {
                also(&mut effect, tr("Turning it off again needs a password."));
            }
            effect
        }
        Command::Realtime => {
            let mut effect = tf!(
                "{count} will run before everything else, even your desktop. If it keeps the processor busy, \
                 the computer may stop responding.",
                count
            );
            if ops::realtime_needs_password(&target.ids) {
                also(&mut effect, tr("This needs a password."));
            }
            effect
        }
        _ => tf!("{count} will close and unsaved data will be lost.", count),
    };
    let gentle = matches!(command, Command::Nice(_));
    if target.critical {
        also(&mut body, match gentle {
            true => tr("This is part of the system or your desktop session, which may slow down."),
            false => tr("This is part of the system or your desktop session, which may stop working."),
        });
    }
    let variant = if gentle { ButtonVariant::Primary } else { ButtonVariant::Danger };
    confirm(question, body, (action, variant), window, cx, move |window, cx| {
        let ids = target.ids.clone();
        spawn(move || command.apply(&ids), |_, _| {}, window, cx);
    });
}

/// Adds a sentence.
fn also(text: &mut String, sentence: &str) {
    text.push(' ');
    text.push_str(sentence);
}

fn confirm(
    title: String,
    body: String,
    (action, variant): (&'static str, ButtonVariant),
    window: &mut Window,
    cx: &mut App,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
) {
    let on_ok = Rc::new(on_ok);
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let on_ok = on_ok.clone();
        dialog
            .confirm()
            .title(title.clone())
            .description(body.clone())
            .ok_text(action)
            .ok_variant(variant)
            .cancel_text(tr("Cancel"))
            .on_ok(move |_, window, cx| {
                on_ok(window, cx);
                true
            })
    });
}

/// Runs `work` in the background, then `done` on success; failures become a notification.
pub fn spawn(
    work: impl FnOnce() -> Res + Send + 'static,
    done: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    fetch(work, |(), window, cx| done(window, cx), window, cx);
}

/// Like `spawn`, for work with an answer that `done` needs.
pub fn fetch<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
    done: impl FnOnce(T, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let finish = |result, window: &mut Window, cx: &mut App| match result {
        Ok(answer) => done(answer, window, cx),
        Err(e) => report(e, window, cx),
    };
    background(work, finish, window, cx);
}

pub fn report(failure: Failure, window: &mut Window, cx: &mut App) {
    if let Failure::Message(m) = failure {
        window.push_notification(Notification::error(m), cx);
    }
}

/// Like `fetch`, for work whose failure `finish` has to know about.
pub fn background<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
    finish: impl FnOnce(Result<T, Failure>, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    window
        .spawn(cx, async move |cx| {
            let result = cx.background_spawn(async move { work() }).await;
            cx.update(|window, cx| finish(result, window, cx)).ok();
        })
        .detach();
}

/// Marks the messages about memory dumps, one for each process.
struct DumpMessage;

/// Writes a process's memory to a file, after asking.
pub fn dump(p: &Proc, window: &mut Window, cx: &mut App) {
    let (id, name) = (p.id, p.name.clone());
    if id.pid == std::process::id() as i32 {
        let text = tr("Task Manager can’t write its own memory: it has to pause for that.");
        return window.push_notification(Notification::warning(text), cx);
    }
    let mut body = tf!(
        "“{name}” (PID {pid}) pauses while its memory is written to a file. The file can hold \
         passwords and other private data; only you can read it.",
        name,
        pid = id.pid
    );
    if p.group.critical {
        also(&mut body, tr("This is part of the system or your desktop session, which may freeze for that time."));
    }
    if dump::needs_password(id) {
        also(&mut body, tr("This needs a password."));
    }
    let title = tf!("Create a memory dump of “{name}”?", name);
    confirm(title, body, (tr("Create"), ButtonVariant::Primary), window, cx, move |window, cx| {
        let key = id.pid as usize;
        let waiting = Notification::info(tf!("Creating a memory dump of “{name}”…", name));
        window.push_notification(waiting.id1::<DumpMessage>(key).autohide(false).closable(false), cx);
        let file_name = name.clone();
        let finish = move |result: Result<dump::Dump, Failure>, window: &mut Window, cx: &mut App| {
            window.remove_notification1::<DumpMessage>(key, cx);
            let dump = match result {
                Ok(dump) => dump,
                Err(e) => return report(e, window, cx),
            };
            let size = format::bytes(dump.size as f64);
            let done = Notification::success(format!("{} ({size})", dump.file.display()))
                .title(tr("Memory dump created"))
                .action(move |_, _, cx| {
                    let file = dump.file.clone();
                    Button::new("open-dump").label(tr("Open folder")).on_click(cx.listener(
                        move |note, _, window, cx| {
                            let file = file.clone();
                            spawn(move || ops::open_location(Some(&file)), |_, _| {}, window, cx);
                            note.dismiss(window, cx);
                        },
                    ))
                });
            window.push_notification(done, cx);
        };
        background(move || dump::create(id, &file_name), finish, window, cx);
    });
}

/// Deletes the app history, after asking.
pub fn delete_history(monitor: Entity<Monitor>, window: &mut Window, cx: &mut App) {
    let body = tr("The processor time and network use of all apps will start again from zero.").into();
    let action = (tr("Delete"), ButtonVariant::Danger);
    confirm(tr("Delete usage history?").into(), body, action, window, cx, move |window, cx| {
        let (usage, monitor) = (monitor.read(cx).usage(), monitor.clone());
        let work = move || usage.clear().map_err(|e| tf!("Couldn’t delete the usage history: {error}.", error = e).into());
        spawn(work, move |_, cx| monitor.update(cx, |m, cx| m.show_usage(cx)), window, cx);
    });
}

/// Starts the desktop's panel again, after asking.
pub fn restart_panel(window: &mut Window, cx: &mut App) {
    let body = tr("The panel, the desktop and its widgets disappear for a moment and come back. Open windows stay.");
    let action = (tr("Restart"), ButtonVariant::Primary);
    confirm(tr("Restart the Plasma panel?").into(), body.into(), action, window, cx, |window, cx| {
        spawn(ops::restart_panel, |_, _| {}, window, cx);
    });
}

/// Signs a user off, after asking.
pub fn sign_off(login: Login, done: impl Fn(&mut Window, &mut App) + 'static, window: &mut Window, cx: &mut App) {
    let body = if login.closes_gently() {
        tr("All your programs will close, this one too. Those with unsaved work may ask you to save it first.")
    } else if login.own {
        tr("All your programs will close at once, this one too, and unsaved work will be lost.")
    } else {
        tr("All their programs will close at once and unsaved work will be lost. This needs a password.")
    };
    let (title, done) = (tf!("Sign off “{name}”?", name = login.title), Rc::new(done));
    confirm(title, body.into(), (tr("Sign off"), ButtonVariant::Danger), window, cx, move |window, cx| {
        let (login, done) = (login.clone(), done.clone());
        spawn(move || login.sign_off(), move |window, cx| done(window, cx), window, cx);
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ServiceCommand {
    Start,
    Stop,
    Restart,
    Enable,
    Disable,
}

pub fn run_service(
    command: ServiceCommand,
    service: &Service,
    done: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let verb = match command {
        ServiceCommand::Start => "start",
        ServiceCommand::Stop => "stop",
        ServiceCommand::Restart => "restart",
        ServiceCommand::Enable => "enable",
        ServiceCommand::Disable => "disable",
    };
    let (unit, user) = (service.unit.clone(), service.user);
    let done = Rc::new(done);
    let go = move |window: &mut Window, cx: &mut App| {
        let (unit, done) = (unit.clone(), done.clone());
        let work = move || ops::service_action(verb, &unit, user);
        spawn(work, move |w, cx| done(w, cx), window, cx);
    };
    let (question, action) = match command {
        ServiceCommand::Stop => (tf!("Stop “{unit}”?", unit = service.unit), tr("Stop")),
        ServiceCommand::Restart => (tf!("Restart “{unit}”?", unit = service.unit), tr("Restart")),
        _ => return go(window, cx),
    };
    let body = if user {
        tr("Apps in your session that depend on it may stop working.")
    } else {
        tr("Parts of the system that depend on it may stop working.")
    };
    confirm(question, body.into(), (action, ButtonVariant::Danger), window, cx, go);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::proc;

    #[test]
    fn kernel_and_init_are_never_targets() {
        let mut kernel = proc(9, "kworker", "kernel");
        kernel.kernel = true;
        let init = proc(1, "systemd", "init");
        assert_eq!(Target::new("x", [&kernel, &init]), None);
    }

    #[test]
    fn tree_collects_all_descendants_once() {
        let mut procs = vec![proc(10, "a", "g"), proc(11, "b", "g"), proc(12, "c", "h"), proc(13, "d", "h")];
        procs[1].ppid = 10;
        procs[2].ppid = 11;
        let snapshot = Snapshot { procs, ..Default::default() };
        let t = Target::new("a", [&snapshot.procs[0]]).unwrap().tree(&snapshot);
        assert_eq!(t.ids.iter().map(|i| i.pid).collect::<Vec<_>>(), [10, 11, 12]);
    }

    #[test]
    fn critical_targets_ask_before_ending_or_suspending() {
        let mut t = Target::new("a", [&proc(10, "a", "g")]).unwrap();
        let mut s = Settings::default();
        let asks = |c: Command, t: &Target, s: &Settings| c.needs_confirmation(t, s);
        assert!(!asks(Command::End, &t, &s) && asks(Command::Kill, &t, &s));
        assert!(asks(Command::Realtime, &t, &s));
        assert!(asks(Command::Nice(EFFICIENT), &t, &s) && !asks(Command::Nice(0), &t, &s));
        (s.ask_to_end, s.ask_efficiency) = (true, false);
        assert!(asks(Command::End, &t, &s) && !asks(Command::Nice(EFFICIENT), &t, &s));
        (t.critical, s.ask_to_end) = (true, false);
        assert!([Command::End, Command::Suspend, Command::Nice(EFFICIENT)].iter().all(|c| asks(*c, &t, &s)));
    }
}
