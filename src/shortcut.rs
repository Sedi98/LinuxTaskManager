//! Ctrl+Shift+Esc opens this program, also while it isn't running. KDE keeps such shortcuts and
//! starts the desktop entry they belong to. It is one of its own, as the user can switch the one
//! in the application menu off.

use crate::{lang::{tf, tr}, desktop, ops::{Failure, Res}};
use std::{fs, io, path::PathBuf, time::Duration};
use zbus::{
    blocking::{Connection, connection, fdo::DBusProxy},
    names::BusName,
    zvariant::DynamicType,
};

const NAME: &str = "task-manager-shortcut.desktop";
const SERVICE: &str = "org.kde.kglobalaccel";
/// Ctrl, Shift and Esc in Qt's numbers.
const KEYS: i32 = 0x0400_0000 + 0x0200_0000 + 0x0100_0000;

/// Up to four keys, one after another.
type Sequence = (Vec<i32>,);

fn sequence() -> Sequence {
    (vec![KEYS, 0, 0, 0],)
}

/// The component, its action, and what the settings of KDE call them.
fn action() -> Vec<&'static str> {
    vec![NAME, "_launch", "Task Manager", "Task Manager"]
}

fn file() -> PathBuf {
    desktop::data().join("applications").join(NAME)
}

fn text(program: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Task Manager\nComment=Opened with a shortcut\n\
         Exec={}\nIcon=utilities-system-monitor\nTerminal=false\nNoDisplay=true\nStartupNotify=true\n",
        desktop::exec(program)
    )
}

/// `None` where KDE's shortcuts don't run. Asking doesn't start them on another desktop.
fn connect() -> Option<Connection> {
    let connection = connection::Builder::session().ok()?.method_timeout(Duration::from_secs(5)).build().ok()?;
    DBusProxy::new(&connection).ok()?.get_name_owner(BusName::try_from(SERVICE).ok()?).ok()?;
    Some(connection)
}

fn call(
    connection: &Connection,
    method: &str,
    body: &(impl serde::Serialize + DynamicType),
) -> zbus::Result<zbus::Message> {
    connection.call_method(Some(SERVICE), "/kglobalaccel", Some("org.kde.KGlobalAccel"), method, body)
}

fn is_ours(connection: &Connection) -> zbus::Result<bool> {
    let keys: Vec<Sequence> = call(connection, "shortcutKeys", &(action(),))?.body().deserialize()?;
    Ok(keys.iter().any(|keys| keys.0.first() == Some(&KEYS)))
}

/// Who else has these keys.
fn other(connection: &Connection) -> zbus::Result<Option<String>> {
    type Info = (String, String, String, String, String, String, Vec<i32>, Vec<i32>);
    let equal = (0,);
    let found: Vec<Info> = call(connection, "globalShortcutsByKey", &(sequence(), equal))?.body().deserialize()?;
    Ok(found.into_iter().find(|info| info.2 != NAME).map(|info| info.3))
}

/// Whether the keys open this very program. `None` if this desktop can't do it.
pub fn state() -> Option<bool> {
    let connection = connect()?;
    let program = desktop::program().ok()?;
    let ours = fs::read_to_string(file()).is_ok_and(|t| t == text(&program));
    Some(ours && is_ours(&connection).unwrap_or(false))
}

pub fn set(on: bool) -> Res {
    let failed = |e: &dyn std::fmt::Display| Failure::Message(tf!("Couldn’t change the shortcut: {error}.", error = e));
    let connection = connect().ok_or_else(|| failed(&tr("KDE’s shortcuts don’t answer")))?;
    if !on {
        return remove(&connection).map_err(|e| failed(&e));
    }
    if let Some(name) = other(&connection).map_err(|e| failed(&e))? {
        return Err(Failure::Message(tf!(
            "Ctrl+Shift+Esc already belongs to “{name}”. Change that in System Settings first.",
            name
        )));
    }
    let added = add(&connection);
    if !matches!(added, Ok(true)) {
        remove(&connection).ok();
    }
    match added {
        Ok(true) => Ok(()),
        Ok(false) => Err(failed(&tr("KDE didn’t accept it"))),
        Err(e) => Err(failed(&e)),
    }
}

/// Says whether KDE took the keys.
fn add(connection: &Connection) -> zbus::Result<bool> {
    let write = || -> io::Result<()> {
        let file = file();
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, text(&desktop::program()?))
    };
    write().map_err(|e| zbus::Error::InputOutput(e.into()))?;
    // KDE reads the entry when it hears of it for the first time.
    call(connection, "doRegister", &(action(),))?;
    call(connection, "setForeignShortcutKeys", &(action(), vec![sequence()]))?;
    is_ours(connection)
}

fn remove(connection: &Connection) -> zbus::Result<()> {
    call(connection, "unregister", &(NAME, "_launch"))?;
    match fs::remove_file(file()) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(zbus::Error::InputOutput(e.into())),
        _ => Ok(()),
    }
}
