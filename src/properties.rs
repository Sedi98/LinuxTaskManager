//! The Properties dialog: what is known about a program and the file it runs from.

use crate::{
    lang::{tf, tr},
    commands, format,
    ops::{self, Failure, Startup},
    packages,
    sampler::Proc,
};
use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        button::ButtonVariant,
        dialog::DialogButtonProps,
        h_flex,
        notification::Notification,
        scroll::ScrollableElement as _,
        v_flex,
    },
    *,
};
use std::{fs, os::unix::fs::MetadataExt as _, path::Path, sync::Arc};

type Fact = (&'static str, String);

/// Facts about a program's file. `open` is a way to it that works even if `path` is one
/// that only the program itself sees, as in a sandbox; `package` then says where it is from.
fn file_facts(path: &Path, open: &Path, package: Option<Arc<str>>) -> Vec<Fact> {
    let mut facts = vec![(tr("Location"), path.display().to_string())];
    if let Ok(file) = fs::metadata(open).or_else(|_| fs::metadata(path)) {
        let size = tf!("{size} ({n} bytes)", size = format::bytes(file.len() as f64), n = format::count(file.len()));
        facts.push((tr("Size"), size));
        facts.push((tr("Modified"), ops::local_time(file.mtime())));
    }
    let file: Arc<Path> = path.into();
    packages::find(std::slice::from_ref(&file));
    let owner = package.or_else(|| packages::with_known(|known| known.get(&file)?.as_ref().map(|p| p.name.clone())));
    facts.push((tr("Package"), owner.map_or(tr("None").into(), |name| name.to_string())));
    facts
}

/// Whether a process sees other files under the same paths, as far as this user can tell.
fn sandboxed(pid: i32) -> bool {
    let files = |p: &str| fs::read_link(format!("/proc/{p}/ns/mnt")).ok();
    files(&pid.to_string()).is_some_and(|theirs| files("self") != Some(theirs))
}

/// Seconds since the system started, and since 1970.
fn clocks() -> Option<(f64, f64)> {
    let uptime = fs::read_to_string("/proc/uptime").ok()?.split(' ').next()?.parse().ok()?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((uptime, now.as_secs_f64()))
}

fn process_facts(p: &Proc) -> Result<Vec<Fact>, Failure> {
    if !ops::same_process(p.id) {
        return Err(tr("This process has ended.").to_string().into());
    }
    let mut facts = vec![(tr("Name"), p.name.to_string())];
    if *p.group.title != *p.name {
        facts.push((tr("Part of"), p.group.title.to_string()));
    }
    facts.push((tr("Process ID"), p.id.pid.to_string()));
    match &p.exe {
        _ if p.kernel => facts.push((tr("Location"), tr("Inside the Linux kernel").into())),
        Some(exe) => {
            let open = format!("/proc/{}/exe", p.id.pid);
            let app = p.app_package.clone().filter(|_| sandboxed(p.id.pid));
            facts.extend(file_facts(exe, Path::new(&open), app));
        }
        None if p.group.key.starts_with("docker:") => facts.push((tr("Location"), tr("Inside a container").into())),
        None => facts.push((tr("Location"), tr("Linux doesn’t tell you for this process").into())),
    }
    facts.push((tr("User name"), p.user.to_string()));
    if let Some((uptime, now)) = clocks() {
        // SAFETY: a call without side effects.
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
        let age = (uptime - p.id.start as f64 / hz).max(0.);
        let started = ops::local_time((now - age).round() as i64);
        facts.push((tr("Started"), tf!("{started} ({time} ago)", started, time = format::duration(age as u64))));
    }
    if let Some((unit, _)) = &p.service {
        facts.push((tr("Service"), unit.to_string()));
    }
    if let Ok(folder) = fs::read_link(format!("/proc/{}/cwd", p.id.pid)) {
        facts.push((tr("Working folder"), folder.display().to_string()));
    }
    if !p.kernel {
        facts.push((tr("Command line"), p.cmd.to_string()));
    }
    Ok(facts)
}

fn startup_facts(s: &Startup) -> Vec<Fact> {
    let mut facts = vec![
        (tr("Name"), s.name.clone()),
        (tr("Status"), if s.enabled { tr("Enabled") } else { tr("Disabled") }.into()),
    ];
    match ops::program(&s.exec) {
        Some(program) => facts.extend(file_facts(&program, &program, s.package.clone())),
        None => facts.push((tr("Location"), tr("The program was not found").into())),
    }
    // The package is that of the entry, which may start another one's program, such as a shell.
    facts.retain(|f| f.0 != tr("Package"));
    facts.push((tr("Package"), s.package.as_deref().unwrap_or(tr("None")).to_string()));
    facts.push((tr("Source"), if s.system { tr("System") } else { tr("User") }.into()));
    facts.push((tr("Startup entry"), s.path.display().to_string()));
    facts.push((tr("Command"), s.exec.clone()));
    facts
}

pub fn of_process(p: &Proc, window: &mut Window, cx: &mut App) {
    let (title, p) = (p.name.to_string(), p.clone());
    let show = |facts, window: &mut Window, cx: &mut App| show(title, facts, window, cx);
    commands::fetch(move || process_facts(&p), show, window, cx);
}

pub fn of_startup(s: &Startup, window: &mut Window, cx: &mut App) {
    let (title, s) = (s.name.clone(), s.clone());
    let show = |facts, window: &mut Window, cx: &mut App| show(title, facts, window, cx);
    commands::fetch(move || Ok(startup_facts(&s)), show, window, cx);
}

struct Properties {
    facts: Vec<Fact>,
}

impl Render for Properties {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let rows = self.facts.iter().map(|(name, value)| {
            h_flex()
                .id(*name)
                .role(Role::ListItem)
                .aria_label(format!("{name}: {value}"))
                .items_start()
                .gap_3()
                .text_sm()
                .child(div().flex_none().w(rems(7.5)).text_color(muted).child(*name))
                .child(div().flex_1().min_w_0().child(value.clone()))
        });
        // A small window, or a very long command, scrolls and keeps the buttons in view.
        let rem = window.rem_size();
        let room = (window.viewport_size().height - rem * 16.).max(rem * 8.);
        v_flex().max_h(room).child(
            v_flex().id("facts").role(Role::List).min_h_0().overflow_y_scrollbar().child(v_flex().pr_3().gap_2().children(rows)),
        )
    }
}

fn show(title: String, facts: Vec<Fact>, window: &mut Window, cx: &mut App) {
    let text = facts.iter().map(|(name, value)| format!("{name}: {value}\n")).collect::<String>();
    let list = cx.new(|_| Properties { facts });
    window.open_alert_dialog(cx, move |dialog, window, _| {
        let text = text.clone();
        dialog.confirm().width(window.rem_size() * 36.).title(tf!("Properties of “{title}”", title)).child(list.clone()).button_props(
            DialogButtonProps::default()
                .show_cancel(true)
                .ok_text(tr("Copy"))
                .ok_variant(ButtonVariant::Primary)
                .cancel_text(tr("Close"))
                .on_ok(move |_, window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    window.push_notification(Notification::success(tr("Properties copied.")), cx);
                    false
                }),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::{clocks, process_facts};
    use crate::{ops, sampler::{ProcId, parse_stat}, testing::proc};
    use std::fs;

    #[test]
    fn facts_about_this_very_process() {
        let pid = std::process::id() as i32;
        let stat = fs::read_to_string("/proc/self/stat").unwrap();
        let mut p = proc(pid, "me", "Tests");
        assert!(process_facts(&p).is_err(), "another start time is another process");
        p.id = ProcId { pid, start: parse_stat(&stat).unwrap().start };
        p.exe = Some(std::env::current_exe().unwrap().into());
        let facts = process_facts(&p).unwrap();
        let get = |name: &str| facts.iter().find(|f| f.0 == name).map(|f| f.1.as_str()).unwrap();
        assert_eq!((get("Part of"), get("Package")), ("Tests", "None"));
        assert!(get("Size").ends_with(" bytes)") && get("Location").starts_with('/'));
        // This process is seconds old: its date is today's, or yesterday's just after midnight.
        let (_, now) = clocks().unwrap();
        let days = [now, now - 3600.].map(|t| ops::local_time(t as i64)[..10].to_string());
        assert!(days.iter().any(|d| get("Started").starts_with(d)), "{}", get("Started"));
    }
}
