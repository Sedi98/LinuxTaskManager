//! Who is signed in and where, from `loginctl`, and what can be done about it.

use crate::lang::{tf, tr};
use crate::ops::{self, Failure, Res};
use std::{
    collections::HashMap,
    fs,
    process::Command,
    time::{Duration, Instant},
};

/// One login, on this computer's screen, in a terminal or from another computer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub id: String,
    pub uid: u32,
    pub user: String,
    /// The screen and keyboard it belongs to. Empty for remote ones.
    pub seat: String,
    pub tty: String,
    /// It has a desktop, not just a terminal.
    pub graphical: bool,
    pub remote: bool,
    /// The computer it comes from.
    pub host: String,
    /// In front on its seat. Remote sessions always are.
    pub active: bool,
}

impl Session {
    pub fn place(&self) -> String {
        let kind = match (self.remote, self.graphical) {
            (true, _) => tr("Remote"),
            (_, true) => tr("Desktop"),
            _ => tr("Terminal"),
        };
        if self.tty.is_empty() { kind.into() } else { format!("{kind} ({})", self.tty) }
    }
}

/// Reads the blocks that `loginctl show-session` writes. Leaves out what isn't a person's
/// login, such as systemd's own part of one and the login screen, and what is ending.
fn parse(text: &str) -> Vec<Session> {
    let block = |block: &str| {
        let get = |key: &str| {
            block.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).unwrap_or_default().to_string()
        };
        let person = get("Class").starts_with("user") && get("State") != "closing";
        Some(Session {
            id: Some(get("Id")).filter(|id| person && !id.is_empty())?,
            uid: get("User").parse().ok()?,
            user: get("Name"),
            seat: get("Seat"),
            tty: get("TTY"),
            graphical: matches!(get("Type").as_str(), "wayland" | "x11" | "mir"),
            remote: get("Remote") == "yes",
            host: get("RemoteHost"),
            active: get("Active") == "yes",
        })
    };
    text.split("\n\n").filter_map(block).collect()
}

/// The accounts in `/etc/passwd`: user ID, name and full name, which can be empty.
fn parse_accounts(text: &str) -> Vec<(u32, String, String)> {
    let account = |line: &str| {
        let f: Vec<&str> = line.split(':').collect();
        // An office and phone numbers may follow the name.
        let full = f.get(4)?.split(',').next()?.trim();
        Some((f[2].parse().ok()?, f[0].to_string(), full.to_string()))
    };
    text.lines().filter_map(account).collect()
}

pub fn accounts() -> Vec<(u32, String, String)> {
    parse_accounts(&fs::read_to_string("/etc/passwd").unwrap_or_default())
}

/// Programs that manage accounts, with what opens the right page of them.
const ACCOUNT_MANAGERS: [(&str, &str); 2] = [
    ("systemsettings", "systemsettings kcm_users"),
    ("gnome-control-center", "gnome-control-center users"),
];

/// What the Users page knows beyond the processes.
#[derive(Clone, Debug, Default)]
pub struct Logins {
    pub sessions: Vec<Session>,
    /// Full names by account name.
    pub full_names: HashMap<String, String>,
    pub my_uid: u32,
    /// The login screen can appear while somebody stays signed in.
    pub can_switch: bool,
    /// The command that opens the settings for accounts, if there is one.
    pub account_manager: Option<&'static str>,
}

fn output(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// Where the login screen of this seat takes orders. Not all login screens do.
fn login_screen() -> [String; 3] {
    let seat = std::env::var("XDG_SEAT_PATH").ok().filter(|p| p.starts_with('/'));
    [
        "org.freedesktop.DisplayManager".into(),
        seat.unwrap_or("/org/freedesktop/DisplayManager/Seat0".into()),
        "org.freedesktop.DisplayManager.Seat".into(),
    ]
}

impl Logins {
    pub fn read() -> Self {
        let list = output("loginctl", &["list-sessions", "--no-legend", "--no-pager"]);
        let mut args = vec!["show-session"];
        args.extend(list.lines().filter_map(|l| l.split_whitespace().next()));
        // Without an ID it would describe something else.
        let sessions = if args.len() > 1 { parse(&output("loginctl", &args)) } else { Vec::new() };
        let accounts = accounts();
        let [service, path, seat] = login_screen();
        Self {
            sessions,
            full_names: accounts.into_iter().map(|(_, name, full)| (name, full)).collect(),
            // SAFETY: has no arguments and can't fail.
            my_uid: unsafe { libc::getuid() },
            can_switch: output("busctl", &["get-property", &service, &path, &seat, "CanSwitch"]).trim() == "b true",
            account_manager: ACCOUNT_MANAGERS
                .into_iter()
                .find(|(program, _)| ops::program(program).is_some())
                .map(|(_, command)| command),
        }
    }

    /// The sessions of a user, who is named by number when the system has no name for them.
    pub fn of<'a>(&'a self, user: &'a str) -> impl Iterator<Item = &'a Session> {
        self.sessions.iter().filter(move |s| s.user == user || s.uid.to_string() == user)
    }

    /// What to call a user. The account name stays in view, as two people can share a full name.
    pub fn title(&self, user: &str, full: bool) -> String {
        match self.full_names.get(user).filter(|name| full && !name.is_empty() && *name != user) {
            Some(name) => format!("{name} ({user})"),
            // Containers have users this system has no names for.
            None if user.parse::<u32>().is_ok() => tf!("User ID {user}", user),
            None => user.into(),
        }
    }

    /// The desktop this program's user sits at.
    fn desktop(&self) -> Option<&Session> {
        let mine = |s: &&Session| s.uid == self.my_uid && s.graphical && !s.seat.is_empty();
        self.sessions.iter().filter(mine).max_by_key(|s| s.active)
    }

    /// Everything about one user that commands need. `None` when they aren't signed in.
    pub fn login(&self, user: &str) -> Option<Login> {
        let sessions: Vec<Session> = self.of(user).cloned().collect();
        let first = sessions.first()?;
        let mine = self.sessions.iter().find(|s| s.uid == self.my_uid).map(|s| s.user.as_str());
        Some(Login {
            title: self.title(user, true),
            uid: first.uid,
            own: first.uid == self.my_uid,
            sender: mine.map_or(tr("another user").into(), |name| self.title(name, true)),
            desktop: self.desktop().cloned(),
            sessions,
        })
    }
}

/// A signed-in user, fixed when a command was chosen.
#[derive(Clone, Debug, PartialEq)]
pub struct Login {
    pub title: String,
    uid: u32,
    /// The user who runs this program.
    pub own: bool,
    pub sessions: Vec<Session>,
    /// How this program's user is called in messages.
    sender: String,
    /// The desktop of this program's user.
    desktop: Option<Session>,
}

impl Login {
    /// The session of somebody else that waits behind this desktop.
    pub fn waiting(&self) -> Option<&Session> {
        let seat = &self.desktop.as_ref()?.seat;
        self.sessions.iter().find(|s| !self.own && !s.active && s.seat == *seat)
    }

    pub fn can_disconnect(&self) -> bool {
        self.own && self.desktop.as_ref().is_some_and(|s| s.active)
    }

    /// Whether a message has somewhere to appear.
    pub fn can_read(&self) -> bool {
        self.sessions.iter().any(|s| s.graphical || !s.tty.is_empty())
    }

    /// Locks this desktop. Leaving it open would let the next person at the screen use it.
    fn lock(&self) -> Res {
        let id = &self.desktop.as_ref().ok_or_else(|| tr("Your desktop session was not found.").to_string())?.id;
        ops::run(Command::new("loginctl").args(["lock-session", id]))?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(4) {
            if output("loginctl", &["show-session", id, "-p", "LockedHint"]).lines().any(|l| l == "LockedHint=yes") {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(tr("The screen didn’t report that it is locked, so your session stays in front.").to_string().into())
    }

    /// Locks this desktop and shows the login screen. Everything keeps running.
    pub fn disconnect(&self) -> Res {
        self.lock()?;
        ops::run(Command::new("busctl").arg("call").args(login_screen()).arg("SwitchToGreeter"))
    }

    /// Locks this desktop and brings the other user's to the front.
    pub fn switch(&self) -> Res {
        let waiting = self.waiting().ok_or_else(|| tr("This session is no longer there.").to_string())?;
        self.lock()?;
        ops::run(Command::new("loginctl").args(["activate", &waiting.id]))
    }

    fn sign_off_command(&self, kde: bool) -> Vec<String> {
        let line: Vec<&str> = match (&self.desktop, self.own) {
            // Asks programs to close, so they can offer to save.
            (Some(_), true) if kde => {
                vec!["busctl", "--user", "call", "org.kde.Shutdown", "/Shutdown", "org.kde.Shutdown", "logout"]
            }
            (Some(desktop), true) => vec!["loginctl", "terminate-session", &desktop.id],
            _ => return vec!["loginctl".into(), "terminate-user".into(), self.uid.to_string()],
        };
        line.into_iter().map(String::from).collect()
    }

    pub fn closes_gently(&self) -> bool {
        self.own && self.desktop.is_some() && is_kde()
    }

    pub fn sign_off(&self) -> Res {
        let line = self.sign_off_command(is_kde());
        ops::run(Command::new(&line[0]).args(&line[1..]))
    }

    /// Commands that show `text`, each with what it reads. One notification reaches every
    /// desktop of a user; without a desktop it goes to each terminal.
    fn message_commands(&self, text: &str) -> Vec<(Vec<String>, String)> {
        let title = tf!("Message from {name}", name = self.sender);
        let root = if self.own { vec![] } else { vec!["pkexec".to_string()] };
        let line = |args: &[&str]| root.iter().cloned().chain(args.iter().map(|a| a.to_string())).collect::<Vec<_>>();
        if let Some(desktop) = self.sessions.iter().find(|s| s.graphical) {
            // Notifications read a little HTML.
            let body = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            let folder = format!("/run/user/{}", self.uid);
            let (home, bus) = (format!("XDG_RUNTIME_DIR={folder}"), format!("DBUS_SESSION_BUS_ADDRESS=unix:path={folder}/bus"));
            let become_user = ["runuser", "-u", &desktop.user, "--", "env", &home, &bus];
            // The last figures: no buttons, no hints, and no time after which it goes away.
            let notify = [
                "busctl", "--user", "--", "call", "org.freedesktop.Notifications", "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications", "Notify", "susssasa{sv}i", tr("Task Manager"), "0", "", &title, &body,
                "0", "0", "0",
            ];
            let args: Vec<&str> = if self.own { notify.to_vec() } else { [&become_user[..], &notify[..]].concat() };
            return vec![(line(&args), String::new())];
        }
        let terminals = self.sessions.iter().filter(|s| !s.tty.is_empty());
        terminals.map(|s| (line(&["write", &s.user, &s.tty]), format!("{title}:\n{text}\n"))).collect()
    }

    pub fn send(&self, text: &str) -> Res {
        let commands = self.message_commands(text);
        if commands.is_empty() {
            return Err(Failure::Message(tr("This user has no screen or terminal to show a message on.").into()));
        }
        commands.iter().try_for_each(|(line, input)| ops::run_with_input(Command::new(&line[0]).args(&line[1..]), input))
    }
}

fn is_kde() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| d == "KDE"))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const SESSIONS: &str = "Id=2\nUser=1000\nName=ada\nSeat=seat0\nTTY=tty2\nRemote=no\nType=wayland\nClass=user\nActive=yes\nState=active\n\n\
        Id=3\nUser=1000\nName=ada\nRemote=no\nType=unspecified\nClass=manager\nActive=yes\nState=active\n\n\
        Id=7\nUser=1001\nName=bob\nSeat=seat0\nTTY=tty3\nRemote=no\nType=x11\nClass=user\nActive=no\nState=online\n\n\
        Id=c9\nUser=1002\nName=eve\nTTY=pts/4\nRemote=yes\nRemoteHost=192.0.2.7\nType=tty\nClass=user\nActive=yes\nState=active\n\n\
        Id=11\nUser=1002\nName=eve\nRemote=yes\nType=tty\nClass=user\nActive=no\nState=closing\n";

    pub fn logins() -> Logins {
        let accounts = parse_accounts("ada:x:1000:1000:Ada Lovelace,Room 1,,:/home/ada:/bin/sh\nbob:x:1001:1001::/:/bin/sh\nbroken\n");
        Logins {
            sessions: parse(SESSIONS),
            full_names: accounts.into_iter().map(|(_, name, full)| (name, full)).collect(),
            my_uid: 1000,
            can_switch: true,
            account_manager: None,
        }
    }

    #[test]
    fn only_logins_of_people_count() {
        let l = logins();
        assert_eq!(l.sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["2", "7", "c9"]);
        let places: Vec<_> = l.sessions.iter().map(Session::place).collect();
        assert_eq!(places, ["Desktop (tty2)", "Desktop (tty3)", "Remote (pts/4)"]);
        assert_eq!(l.of("1002").count(), 1, "a user without a name is found by number");
        assert!(parse("").is_empty());
    }

    #[test]
    fn full_names_keep_the_account_name() {
        let l = logins();
        assert_eq!([l.title("ada", true), l.title("ada", false), l.title("bob", true)], ["Ada Lovelace (ada)", "ada", "bob"]);
        assert_eq!(l.title("100999", true), "User ID 100999");
    }

    #[test]
    fn commands_fit_the_kind_of_login() {
        let l = logins();
        let [ada, bob, eve] = ["ada", "bob", "eve"].map(|u| l.login(u).unwrap());
        assert_eq!(l.login("root"), None);
        assert_eq!([&ada, &bob, &eve].map(|u| u.can_disconnect()), [true, false, false]);
        assert_eq!([&ada, &bob, &eve].map(|u| u.waiting().map(|s| s.id.as_str())), [None, Some("7"), None]);
        assert_eq!(ada.sign_off_command(true)[..4], ["busctl", "--user", "call", "org.kde.Shutdown"]);
        assert_eq!(ada.sign_off_command(false), ["loginctl", "terminate-session", "2"]);
        assert_eq!(bob.sign_off_command(true), ["loginctl", "terminate-user", "1001"]);
    }

    #[test]
    fn messages_go_where_the_user_is() {
        let l = logins();
        let of = |user: &str| l.login(user).unwrap().message_commands("a < b\n-x");
        let ada = &of("ada")[0].0;
        assert_eq!((ada[0].as_str(), ada[12].as_str()), ("busctl", "Message from Ada Lovelace (ada)"));
        assert_eq!(ada[13], "a &lt; b\n-x");
        assert_eq!(of("bob")[0].0[..5], ["pkexec", "runuser", "-u", "bob", "--"]);
        let (line, input) = &of("eve")[0];
        assert_eq!(line[..], ["pkexec", "write", "eve", "pts/4"]);
        assert_eq!(input, "Message from Ada Lovelace (ada):\na < b\n-x\n");
    }
}
