//! The windows on the desktop: which there are, whether they respond, and bringing them forward.
//! Wayland tells a program nothing about others, so a small script inside KWin does (`windows.js`).
//! Other desktops offer no such way.

use crate::{lang::{self, tr}, settings};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, atomic::{AtomicBool, Ordering}, mpsc},
    time::{Duration, Instant},
};
use zbus::{blocking::{Connection, fdo::DBusProxy}, fdo, message::Header, names::BusName};

const KWIN: &str = "org.kde.KWin";

/// The script asks for its next order all the time. KWin gives up on an answer after 25 seconds.
const BEAT: Duration = Duration::from_secs(10);
/// Without a question for this long, the script is gone: KWin was started again.
const LOST: Duration = Duration::from_secs(25);
/// How long the script may take to answer at first.
const PATIENCE: Duration = Duration::from_secs(4);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Window {
    pub id: Arc<str>,
    pub pid: i32,
    pub title: Arc<str>,
    pub minimized: bool,
    pub maximized: bool,
    /// It didn't answer when KWin last asked, which happens when someone turns to it.
    pub hung: bool,
    pub can_minimize: bool,
    pub can_maximize: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// In front and focused, also when it was minimized.
    Switch,
    Minimize,
    Maximize,
}

impl Window {
    pub fn is_own(&self) -> bool {
        self.pid == std::process::id() as i32
    }
}

/// Reads what the script sent. The one in front comes first.
fn parse(text: &str) -> Option<Vec<Window>> {
    let list = serde_json::from_str::<Value>(text).ok()?;
    let window = |v: &Value| {
        let is = |key: &str| v[key].as_bool().unwrap_or(false);
        let title = v["title"].as_str().unwrap_or_default();
        // A title can hold line breaks, which a row has no room for.
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        Some(Window {
            id: v["id"].as_str()?.into(),
            pid: v["pid"].as_i64()? as i32,
            title: if title.is_empty() { tr("Untitled window").into() } else { title.into() },
            minimized: is("minimized"),
            maximized: is("maximized"),
            hung: is("hung"),
            can_minimize: is("can_minimize"),
            can_maximize: is("can_maximize"),
        })
    };
    Some(list.as_array()?.iter().filter_map(window).collect())
}

struct State {
    /// `None` until the script has answered.
    windows: Option<Arc<Vec<Window>>>,
    connection: Option<Connection>,
    /// The connection that KWin answers from. Nobody else is listened to.
    kwin: String,
    /// When the script last asked for an order.
    seen: Instant,
}

struct Shared {
    state: Mutex<State>,
    orders: (async_channel::Sender<String>, async_channel::Receiver<String>),
    on_top: AtomicBool,
    hides: AtomicBool,
    /// Whether this program's windows are all minimized, and every change of that.
    away: AtomicBool,
    away_changes: (async_channel::Sender<bool>, async_channel::Receiver<bool>),
    started: Instant,
}

/// What this program knows about the desktop's windows. Copies share it.
#[derive(Clone)]
pub struct Desktop(Arc<Shared>);

/// What the script inside KWin can call.
struct Link(Desktop);

impl Link {
    fn check(&self, header: &Header<'_>) -> fdo::Result<()> {
        let from = header.sender().map(|s| s.as_str()).unwrap_or_default();
        match from == self.0.state().kwin {
            true => Ok(()),
            false => Err(fdo::Error::AccessDenied("Only KWin may call this.".into())),
        }
    }
}

#[zbus::interface(name = "org.taskmanager.Windows")]
impl Link {
    fn report(&self, list: &str, away: bool, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.check(&header)?;
        self.0.set_away(away);
        if let Some(windows) = parse(list)
            && self.0.state().windows.replace(Arc::new(windows)).is_none()
        {
            // The script runs, so KWin has read it.
            remove_file();
        }
        Ok(())
    }

    async fn next(&self, #[zbus(header)] header: Header<'_>) -> fdo::Result<String> {
        self.check(&header)?;
        self.0.state().seen = Instant::now();
        let orders = self.0.0.orders.1.clone();
        Ok(orders.recv().await.unwrap_or_default())
    }
}

/// The script's name in KWin. Several of these programs can run, with settings of their own.
fn name() -> String {
    format!("task-manager-{}", std::process::id())
}

/// Only this user can open that folder.
fn file() -> Option<PathBuf> {
    let run = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty())?;
    Some(PathBuf::from(run).join(format!("{}.js", name())))
}

fn remove_file() {
    if let Some(file) = file() {
        std::fs::remove_file(file).ok();
    }
}

fn unload(connection: &Connection) -> zbus::Result<()> {
    connection.call_method(Some(KWIN), "/Scripting", Some("org.kde.kwin.Scripting"), "unloadScript", &name())?;
    Ok(())
}

impl Desktop {
    /// Knows no windows and never looks for any.
    pub fn unknown() -> Self {
        Self(Arc::new(Shared {
            state: Mutex::new(State { windows: None, connection: None, kwin: String::new(), seen: Instant::now() }),
            orders: async_channel::unbounded(),
            on_top: AtomicBool::new(false),
            hides: AtomicBool::new(false),
            away: AtomicBool::new(false),
            away_changes: async_channel::unbounded(),
            started: Instant::now(),
        }))
    }

    /// Follows the windows in the background. This reaches the real desktop, so tests must not call it.
    pub fn follow(on_top: bool) -> Self {
        let this = Self::unknown();
        this.0.on_top.store(on_top, Ordering::Relaxed);
        let desktop = this.clone();
        std::thread::spawn(move || desktop.keep());
        this
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keeps the script running, also after KWin was started again.
    fn keep(&self) {
        let Ok(connection) = Connection::session() else { return };
        if connection.object_server().at("/Windows", Link(self.clone())).is_err() {
            return;
        }
        self.state().connection = Some(connection.clone());
        loop {
            let loaded = self.load(&connection).is_ok();
            std::thread::sleep(PATIENCE);
            // Usually gone already; here when KWin never answered.
            remove_file();
            while loaded && self.state().seen.elapsed() < LOST {
                std::thread::sleep(BEAT);
                if self.0.orders.0.is_empty() {
                    self.0.orders.0.try_send(String::new()).ok();
                }
            }
            self.state().windows = None;
            // Nobody would tell that the window is back.
            self.set_away(false);
            std::thread::sleep(BEAT);
        }
    }

    fn load(&self, connection: &Connection) -> zbus::Result<()> {
        // Asking for the owner doesn't start KWin where another desktop runs.
        let owner = DBusProxy::new(connection)?.get_name_owner(BusName::try_from(KWIN)?)?;
        {
            let mut state = self.state();
            (state.kwin, state.seen) = (owner.to_string(), Instant::now());
        }
        // Orders for windows of a KWin that is gone mean nothing now.
        while self.0.orders.1.try_recv().is_ok() {}
        let missing = || zbus::Error::Failure("no private folder".into());
        let (file, me) = (file().ok_or_else(missing)?, connection.unique_name().ok_or_else(missing)?);
        let script = include_str!("windows.js")
            .replace("@SERVICE@", me.as_str())
            .replace("@NAME@", &name())
            .replace("@TITLES@", &serde_json::json!(lang::every("Task Manager")).to_string())
            .replace("@PID@", &std::process::id().to_string())
            .replace("@TOP@", &self.0.on_top.load(Ordering::Relaxed).to_string())
            .replace("@HIDE@", &self.0.hides.load(Ordering::Relaxed).to_string());
        settings::write_private(&file, &script).map_err(|e| zbus::Error::InputOutput(Arc::new(e)))?;
        unload(connection)?;
        let scripting = Some("org.kde.kwin.Scripting");
        let path = file.to_string_lossy().into_owned();
        connection.call_method(Some(KWIN), "/Scripting", scripting, "loadScript", &(path, name()))?;
        // Not `run` of the script itself: KWin gives numbers out twice, so that can reach another one.
        // This starts whatever isn't running yet.
        connection.call_method(Some(KWIN), "/Scripting", scripting, "start", &())?;
        Ok(())
    }

    fn set_away(&self, away: bool) {
        if self.0.away.swap(away, Ordering::Relaxed) != away {
            self.0.away_changes.0.try_send(away).ok();
        }
    }

    /// Tells when all windows of this program get minimized, or one comes back. For one listener.
    pub fn away_changes(&self) -> async_channel::Receiver<bool> {
        self.0.away_changes.1.clone()
    }

    pub fn windows(&self) -> Arc<Vec<Window>> {
        self.state().windows.clone().unwrap_or_default()
    }

    /// Whether windows can be arranged here. In the first seconds that is only assumed.
    pub fn is_available(&self) -> bool {
        self.state().windows.is_some() || self.0.started.elapsed() < PATIENCE
    }

    pub fn act(&self, window: &Window, action: Action) {
        let verb = match action {
            Action::Switch => "switch",
            Action::Minimize => "minimize",
            Action::Maximize => "maximize",
        };
        self.order(format!("{verb} {}", window.id));
    }

    /// Keeps this program's windows in front of all others.
    pub fn set_on_top(&self, on: bool) {
        self.0.on_top.store(on, Ordering::Relaxed);
        self.order(format!("top {on}"));
    }

    /// Takes this program's window out of the taskbar while it is minimized. Only for as long as
    /// something else can bring it back.
    pub fn set_hides(&self, on: bool) {
        if self.0.hides.swap(on, Ordering::Relaxed) != on {
            self.order(format!("hide {on}"));
        }
    }

    /// Brings this program's own window forward. Says whether KWin is there to do it.
    pub fn show(&self) -> bool {
        let available = self.state().windows.is_some();
        if available {
            self.order("show".into());
        }
        available
    }

    fn order(&self, order: String) {
        self.0.orders.0.try_send(order).ok();
    }

    /// Takes the script out of KWin. Waits only a moment, as the program is ending.
    pub fn leave(&self) {
        let Some(connection) = self.state().connection.clone() else { return };
        let (done, wait) = mpsc::channel();
        std::thread::spawn(move || {
            unload(&connection).ok();
            done.send(()).ok();
        });
        wait.recv_timeout(Duration::from_millis(500)).ok();
        remove_file();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_script_sends() {
        let list = parse(
            r#"[{"id":"{a}","pid":7,"title":"two\n lines","hung":true,"can_minimize":true},
                {"id":"{b}","pid":8,"title":" ","maximized":true},{"title":"no id"}]"#,
        )
        .unwrap();
        assert_eq!(list, [
            Window { id: "{a}".into(), pid: 7, title: "two lines".into(), hung: true, can_minimize: true, ..Default::default() },
            Window { id: "{b}".into(), pid: 8, title: "Untitled window".into(), maximized: true, ..Default::default() },
        ]);
        assert_eq!((parse("{}"), parse("nonsense")), (None, None));
    }
}
