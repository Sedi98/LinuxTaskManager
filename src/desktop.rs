//! The entry in the desktop's application menu, for this user only.

use crate::{lang::{entry_lines, tf}, apps::data_dirs, ops::{Failure, Res}};
use std::{fs, io, path::{Path, PathBuf}};

/// Desktops match a window to its entry by this name, which is also the window's app id.
const NAME: &str = "task-manager";
const ICON: &str = include_str!("../assets/task-manager.svg");

fn entry(data: &Path) -> PathBuf {
    data.join(format!("applications/{NAME}.desktop"))
}

fn image(data: &Path) -> PathBuf {
    data.join(format!("icons/hicolor/scalable/apps/{NAME}.svg"))
}

/// The user's own data folder.
pub fn data() -> PathBuf {
    data_dirs().swap_remove(0)
}

/// This program's path. Linux marks it when the file was replaced since the start.
pub fn program() -> io::Result<String> {
    let path = std::env::current_exe()?.to_string_lossy().into_owned();
    Ok(path.strip_suffix(" (deleted)").unwrap_or(&path).to_string())
}

/// Quotes a path for `Exec`: first the argument, then the string that holds it.
pub fn exec(path: &str) -> String {
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            '%' => out.push_str("%%"),
            '\\' => out.push_str("\\\\\\\\"),
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out + "\""
}

fn text(program: &str) -> String {
    let names = [
        entry_lines("Task Manager", "Name"),
        entry_lines("System Monitor", "GenericName"),
        entry_lines("See what is running and what it uses", "Comment"),
    ];
    format!(
        "[Desktop Entry]\nType=Application\n{}Exec={}\nIcon={NAME}\nTerminal=false\n\
         Categories=System;Monitor;\nKeywords=process;cpu;memory;task;kill;\n\
         StartupNotify=true\nStartupWMClass={NAME}\n",
        names.concat(),
        exec(program)
    )
}

/// Whether the menu has an entry that opens this very program.
pub fn installed() -> bool {
    program().is_ok_and(|p| {
        fs::read_to_string(entry(&data())).is_ok_and(|t| t.lines().any(|l| l == format!("Exec={}", exec(&p))))
    })
}

pub fn set_installed(on: bool) -> Res {
    let change = || if on { add(&data(), &program()?) } else { remove(&data()) };
    change().map_err(|e| Failure::Message(tf!("Couldn’t change the application menu: {error}.", error = e)))
}

fn add(data: &Path, program: &str) -> io::Result<()> {
    for (file, text) in [(image(data), ICON.to_string()), (entry(data), text(program))] {
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, text)?;
    }
    Ok(())
}

fn remove(data: &Path) -> io::Result<()> {
    for file in [entry(data), image(data)] {
        match fs::remove_file(file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_survives_unusual_paths() {
        assert_eq!(exec("/a b/task"), r#""/a b/task""#);
        assert_eq!(exec("/100%/$x"), r#""/100%%/\\$x""#);
    }

    #[test]
    fn adds_and_removes_only_its_own_files() {
        let data = std::env::temp_dir().join(format!("task-manager-menu-{}", std::process::id()));
        add(&data, "/opt/task-manager").unwrap();
        assert!(fs::read_to_string(entry(&data)).unwrap().contains("Exec=\"/opt/task-manager\"\n"));
        assert!(image(&data).exists());
        let other = data.join("applications/other.desktop");
        fs::write(&other, "").unwrap();
        remove(&data).unwrap();
        remove(&data).unwrap(); // already gone is fine
        assert!(!entry(&data).exists() && !image(&data).exists() && other.exists());
        fs::remove_dir_all(data).unwrap();
    }
}
