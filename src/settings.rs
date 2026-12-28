//! User preferences, kept in `$XDG_CONFIG_HOME/task-manager/settings.json`.

use crate::{lang::Language, shell::Page};
use gpui_kit::{App, Window, component::{Theme, ThemeMode}};
use std::{fs, io::{self, Write as _}, os::unix::fs::OpenOptionsExt as _, path::{Path, PathBuf}, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Appearance {
    System,
    Light,
    Dark,
}

/// Which figures of the process lists are shown as shares instead of amounts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Percent {
    pub memory: bool,
    pub disk: bool,
    pub network: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub appearance: Appearance,
    /// English unless chosen otherwise. `None` is the language of the system.
    pub language: Option<Language>,
    /// `None` pauses updates.
    pub interval: Option<Duration>,
    /// The update speed while the window is minimized. `None` keeps `interval`.
    pub minimized_interval: Option<Duration>,
    pub start_page: Page,
    pub sidebar_collapsed: bool,
    /// Ask for the administrator password when the program starts.
    pub admin: bool,
    /// List the kernel's own threads.
    pub show_kernel: bool,
    /// Ask before ending any task, not just critical ones.
    pub ask_to_end: bool,
    /// Ask before turning on Efficiency mode, not just for critical tasks.
    pub ask_efficiency: bool,
    /// Keep apps, background and system processes apart on Processes.
    pub group_by_type: bool,
    pub percent: Percent,
    /// Show people's full names on Users, not just the names of their accounts.
    pub full_names: bool,
    /// List background and system processes on App history, not just apps.
    pub full_history: bool,
    /// Draw the part of the processor's time that Linux itself used.
    pub kernel_times: bool,
    /// Draw a small chart on each card of Performance.
    pub small_graphs: bool,
    /// Keep the window in front of all others.
    pub always_on_top: bool,
    /// Get out of the way after switching to another window.
    pub minimize_on_use: bool,
    /// Show the processor's load as an icon in the system tray.
    pub tray: bool,
    /// Leave only that icon when the window is minimized.
    pub hide_minimized: bool,
    /// The window's width and height when it isn't maximized. Wayland tells no position.
    pub size: (u32, u32),
    pub maximized: bool,
}

/// The window can't be made smaller than this.
pub const MIN_SIZE: (u32, u32) = (720, 480);

impl Appearance {
    pub const ALL: [(Self, &str); 3] =
        [(Self::System, "Use system setting"), (Self::Light, "Light"), (Self::Dark, "Dark")];
}

pub const INTERVALS: [(Option<Duration>, &str); 4] = [
    (Some(Duration::from_millis(500)), "High (every 0.5 seconds)"),
    (Some(Duration::from_secs(1)), "Normal (every second)"),
    (Some(Duration::from_secs(4)), "Low (every 4 seconds)"),
    (None, "Paused"),
];

pub const MINIMIZED_INTERVALS: [(Option<Duration>, &str); 4] = [
    (None, "Same as when open"),
    (Some(Duration::from_secs(10)), "Every 10 seconds"),
    (Some(Duration::from_secs(30)), "Every 30 seconds"),
    (Some(Duration::from_secs(60)), "Every minute"),
];

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            language: Some(Language::English),
            interval: INTERVALS[1].0,
            minimized_interval: MINIMIZED_INTERVALS[2].0,
            start_page: Page::Processes,
            sidebar_collapsed: false,
            admin: false,
            show_kernel: true,
            ask_to_end: false,
            ask_efficiency: true,
            group_by_type: true,
            percent: Percent::default(),
            full_names: false,
            full_history: false,
            kernel_times: false,
            small_graphs: true,
            always_on_top: false,
            minimize_on_use: false,
            tray: true,
            hide_minimized: false,
            size: (1440, 800),
            maximized: false,
        }
    }
}

/// The folder for everything this program remembers.
pub fn dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        })
        .join("task-manager")
}

/// Writes a file that only this user may read. It is written next to the old one and then moved
/// over it, so losing power can't leave half a file.
pub fn write_private(file: &Path, text: &str) -> io::Result<()> {
    fs::create_dir_all(file.parent().unwrap_or(Path::new(".")))?;
    let new = file.with_extension("new");
    let mut out = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&new)?;
    out.write_all(text.as_bytes())?;
    out.sync_all()?;
    fs::rename(new, file)
}

fn file() -> PathBuf {
    dir().join("settings.json")
}

impl Settings {
    fn parse(text: &str) -> Self {
        let mut s = Self::default();
        let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return s };
        let ix = |key: &str| v[key].as_u64().map(|n| n as usize);
        if let Some((a, _)) = ix("appearance").and_then(|i| Appearance::ALL.get(i)) {
            s.appearance = *a;
        }
        // A written `null` is "Use system setting"; no key at all leaves the default.
        if let Some(language) = v.get("language") {
            s.language = match language.as_str() {
                Some(code) => Language::from_code(code).or(s.language),
                None => None,
            };
        }
        if let Some((d, _)) = ix("speed").and_then(|i| INTERVALS.get(i)) {
            s.interval = *d;
        }
        if let Some((d, _)) = ix("minimized_speed").and_then(|i| MINIMIZED_INTERVALS.get(i)) {
            s.minimized_interval = *d;
        }
        if let Some(p) =
            Page::ALL.into_iter().find(|p| Some(p.title()) == v["start_page"].as_str())
        {
            s.start_page = p;
        }
        s.sidebar_collapsed = v["sidebar_collapsed"].as_bool().unwrap_or(false);
        s.admin = v["admin"].as_bool().unwrap_or(false);
        s.show_kernel = v["show_kernel"].as_bool().unwrap_or(true);
        s.ask_to_end = v["ask_to_end"].as_bool().unwrap_or(false);
        s.ask_efficiency = v["ask_efficiency"].as_bool().unwrap_or(true);
        s.group_by_type = v["group_by_type"].as_bool().unwrap_or(true);
        let percent = |key: &str| v["percent"][key].as_bool().unwrap_or(false);
        s.percent =
            Percent { memory: percent("memory"), disk: percent("disk"), network: percent("network") };
        s.full_names = v["full_names"].as_bool().unwrap_or(false);
        s.full_history = v["full_history"].as_bool().unwrap_or(false);
        s.kernel_times = v["kernel_times"].as_bool().unwrap_or(false);
        s.small_graphs = v["small_graphs"].as_bool().unwrap_or(true);
        s.always_on_top = v["always_on_top"].as_bool().unwrap_or(false);
        s.minimize_on_use = v["minimize_on_use"].as_bool().unwrap_or(false);
        s.tray = v["tray"].as_bool().unwrap_or(true);
        s.hide_minimized = v["hide_minimized"].as_bool().unwrap_or(false);
        let length = |ix: usize, min: u32| {
            v["size"][ix].as_u64().map(|n| (n.min(16_384) as u32).max(min))
        };
        if let (Some(w), Some(h)) = (length(0, MIN_SIZE.0), length(1, MIN_SIZE.1)) {
            s.size = (w, h);
        }
        s.maximized = v["maximized"].as_bool().unwrap_or(false);
        s
    }

    pub fn load() -> Self {
        Self::parse(&std::fs::read_to_string(file()).unwrap_or_default())
    }

    fn to_json(self) -> String {
        serde_json::json!({
            "appearance": Appearance::ALL.iter().position(|a| a.0 == self.appearance),
            "language": self.language.map(Language::code),
            "speed": INTERVALS.iter().position(|i| i.0 == self.interval),
            "minimized_speed": MINIMIZED_INTERVALS.iter().position(|i| i.0 == self.minimized_interval),
            "start_page": self.start_page.title(),
            "sidebar_collapsed": self.sidebar_collapsed,
            "admin": self.admin,
            "show_kernel": self.show_kernel,
            "ask_to_end": self.ask_to_end,
            "ask_efficiency": self.ask_efficiency,
            "group_by_type": self.group_by_type,
            "percent": {
                "memory": self.percent.memory,
                "disk": self.percent.disk,
                "network": self.percent.network,
            },
            "full_names": self.full_names,
            "full_history": self.full_history,
            "kernel_times": self.kernel_times,
            "small_graphs": self.small_graphs,
            "always_on_top": self.always_on_top,
            "minimize_on_use": self.minimize_on_use,
            "tray": self.tray,
            "hide_minimized": self.hide_minimized,
            "size": [self.size.0, self.size.1],
            "maximized": self.maximized,
        })
        .to_string()
    }

    /// The defaults for everything on the Settings page. The sidebar, the window
    /// and the menus of the pages are changed elsewhere.
    pub fn reset(self) -> Self {
        Self {
            sidebar_collapsed: self.sidebar_collapsed,
            group_by_type: self.group_by_type,
            percent: self.percent,
            full_names: self.full_names,
            full_history: self.full_history,
            kernel_times: self.kernel_times,
            small_graphs: self.small_graphs,
            size: self.size,
            maximized: self.maximized,
            ..Self::default()
        }
    }

    pub fn save(self) -> std::io::Result<()> {
        let file = file();
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(file, self.to_json())
    }

    pub fn apply_appearance(self, window: &mut Window, cx: &mut App) {
        match self.appearance {
            Appearance::System => Theme::sync_system_appearance(Some(window), cx),
            Appearance::Light => Theme::change(ThemeMode::Light, Some(window), cx),
            Appearance::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_garbage() {
        let s = Settings {
            appearance: Appearance::Dark,
            language: Some(Language::Azerbaijani),
            interval: None,
            minimized_interval: None,
            start_page: Page::Services,
            sidebar_collapsed: true,
            admin: true,
            show_kernel: false,
            ask_to_end: true,
            ask_efficiency: false,
            group_by_type: false,
            percent: Percent { memory: true, disk: false, network: true },
            full_names: true,
            full_history: true,
            kernel_times: true,
            small_graphs: false,
            always_on_top: true,
            minimize_on_use: true,
            tray: false,
            hide_minimized: true,
            size: (900, 640),
            maximized: true,
        };
        assert_eq!(Settings::parse(&s.to_json()), s);
        let system = Settings { language: None, ..Settings::default() };
        assert_eq!(Settings::parse(&system.to_json()), system);
        assert_eq!(Settings::parse("{}").language, Some(Language::English));
        assert_eq!(Settings::parse("not json"), Settings::default());
        assert_eq!(Settings::parse(r#"{"speed":99}"#), Settings::default());
        assert_eq!(Settings::parse(r#"{"size":[5,900]}"#).size, (720, 900));
        assert_eq!(Settings::parse(r#"{"language":"xx"}"#), Settings::default());
        assert_eq!(Settings::parse(r#"{"size":[5]}"#), Settings::default());
    }
}
