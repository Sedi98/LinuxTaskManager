//! Groups processes into applications from systemd cgroups, desktop entries and icons.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

/// The key of the group of Linux's own threads.
pub const KERNEL: &str = "kernel";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    App,
    Background,
    System,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub kind: Kind,
    pub key: Arc<str>,
    pub title: Arc<str>,
    pub icon: Option<Arc<Path>>,
    /// The desktop entry it was recognized by.
    pub entry: Option<Arc<Path>>,
    /// The control group that holds all of it and nothing else, if there is one.
    pub cgroup: Option<Arc<str>>,
    /// Ending it can break the session or the system.
    pub critical: bool,
}

struct Entry {
    name: Arc<str>,
    icon: Option<Arc<Path>>,
    file: Arc<Path>,
}

#[derive(Default)]
pub struct AppIndex {
    entries: HashMap<String, Entry>,
    icons: HashMap<String, (u8, PathBuf)>,
}

pub fn data_dirs() -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let mut dirs = vec![
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share")),
        home.join(".local/share/flatpak/exports/share"),
    ];
    let system =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.extend(system.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    for extra in ["/usr/share", "/var/lib/flatpak/exports/share"] {
        dirs.push(extra.into());
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    dirs
}

/// Keys of the `[Desktop Entry]` section.
pub fn parse_desktop(text: &str) -> HashMap<&str, &str> {
    text.lines()
        .map(str::trim)
        .skip_while(|l| *l != "[Desktop Entry]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect()
}

fn walk(dir: &Path, depth: usize, f: &mut impl FnMut(&Path)) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 {
                walk(&p, depth - 1, f);
            }
        } else {
            f(&p);
        }
    }
}

/// How well an icon file suits a small row icon; higher is better.
fn icon_score(path: &Path) -> u8 {
    let s = path.to_string_lossy();
    let has = |n: &str| s.contains(&format!("/{n}/")) || s.contains(&format!("/{n}x{n}/"));
    if has("48") {
        6
    } else if has("64") {
        5
    } else if s.contains("/scalable/") {
        4
    } else if has("128") || has("256") {
        3
    } else if has("32") {
        2
    } else {
        1
    }
}

impl AppIndex {
    pub fn load() -> Self {
        let mut ix = Self::default();
        let dirs = data_dirs();
        for base in &dirs {
            for theme in ["hicolor", "breeze", "Adwaita", "Papirus"] {
                walk(&base.join("icons").join(theme), 3, &mut |p| {
                    if p.to_string_lossy().contains("/apps/") {
                        ix.add_icon(p, icon_score(p));
                    }
                });
            }
            walk(&base.join("pixmaps"), 0, &mut |p| ix.add_icon(p, 0));
        }
        for base in &dirs {
            let root = base.join("applications");
            walk(&root, 3, &mut |p| {
                if p.extension().is_none_or(|e| e != "desktop") {
                    return;
                }
                let id = p
                    .strip_prefix(&root)
                    .unwrap_or(p)
                    .with_extension("")
                    .to_string_lossy()
                    .replace('/', "-")
                    .to_lowercase();
                if ix.entries.contains_key(&id) {
                    return;
                }
                let Ok(text) = fs::read_to_string(p) else { return };
                let d = parse_desktop(&text);
                let Some(name) = d.get("Name") else { return };
                let icon = d.get("Icon").and_then(|i| ix.icon(i));
                ix.entries.insert(id, Entry { name: (*name).into(), icon, file: p.into() });
            });
        }
        ix
    }

    fn add_icon(&mut self, p: &Path, score: u8) {
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "svg" | "png") {
            return;
        }
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else { return };
        match self.icons.get(stem) {
            Some((old, _)) if *old >= score => {}
            _ => {
                self.icons.insert(stem.into(), (score, p.into()));
            }
        }
    }

    pub fn icon(&self, name: &str) -> Option<Arc<Path>> {
        if name.starts_with('/') {
            let p = Path::new(name);
            return p.exists().then(|| p.into());
        }
        self.icons.get(name).map(|(_, p)| p.as_path().into())
    }

    fn lookup(&self, id: &str) -> Option<&Entry> {
        self.entries.get(&id.to_lowercase())
    }

    pub fn classify(&self, cgroup: &str, uid: u32, my_uid: u32, kernel: bool, name: &str) -> Group {
        let group = |kind, key: String, title: String, icon, critical| Group {
            kind,
            key: key.into(),
            title: title.into(),
            icon,
            entry: None,
            cgroup: None,
            critical,
        };
        // The path of the group that `segment` names.
        let up_to = |segment: &str| {
            let at = cgroup.find(&format!("/{segment}"))?;
            Some(cgroup[..at + 1 + segment.len()].into())
        };
        if kernel {
            return group(Kind::System, KERNEL.into(), "Linux kernel".into(), None, true);
        }
        let own = uid == my_uid;
        let critical = !own
            || cgroup.contains("/session.slice/")
            || cgroup.contains("/session-")
            || cgroup.contains(".service/init.scope");
        let segments = || cgroup.split('/').filter(|s| !s.is_empty());

        if let Some(unit) = segments().find(|s| s.starts_with("app-") && !s.ends_with(".slice")
            || s.starts_with("app-dbus")) {
            let auto = unit.contains("@autostart") || unit.ends_with(".slice");
            let ids = app_ids(unit);
            let entry = ids.iter().find_map(|id| self.lookup(id));
            let title = entry.map(|e| e.name.to_string()).unwrap_or_else(|| ids[0].clone());
            let icon = entry
                .and_then(|e| e.icon.clone())
                .or_else(|| ids.iter().find_map(|id| self.icon(id)));
            let kind = if auto || !own { Kind::Background } else { Kind::App };
            // Each running instance of an application is its own group.
            let file = entry.map(|e| e.file.clone());
            return Group { entry: file, cgroup: up_to(unit), ..group(kind, format!("app:{unit}"), title, icon, !own) };
        }
        let kind = if own { Kind::Background } else { Kind::System };
        if let Some(id) = segments()
            .find_map(|s| s.strip_prefix("docker-").and_then(|s| s.strip_suffix(".scope")))
        {
            let short = id.get(..12).unwrap_or(id);
            let title = format!("Docker container {short}");
            return Group {
                cgroup: up_to(&format!("docker-{id}.scope")),
                ..group(Kind::System, format!("docker:{id}"), title, None, true)
            };
        }
        let unit = segments().rfind(|s| s.ends_with(".service") && !s.starts_with("user@"));
        if let Some(unit) = unit {
            let title = unescape(unit.trim_end_matches(".service"));
            return Group {
                cgroup: up_to(unit),
                ..group(kind, format!("unit:{uid}:{unit}"), title, self.icon(name), critical)
            };
        }
        group(kind, format!("name:{uid}:{name}"), name.into(), self.icon(name), critical)
    }
}

/// The service that runs a process, and whether it belongs to this user's own manager.
/// Services may nest groups of their own, so only the outermost unit counts.
pub fn service_of(cgroup: &str, my_uid: u32) -> Option<(Arc<str>, bool)> {
    let mut units = cgroup.split('/').filter(|s| !s.is_empty() && !s.ends_with(".slice"));
    let first = units.next()?;
    let inner = units.next().filter(|s| *s != "init.scope" && first == format!("user@{my_uid}.service"));
    let unit = inner.unwrap_or(first);
    unit.ends_with(".service").then(|| (unit.into(), inner.is_some()))
}

/// Decodes systemd `\x2d` escapes.
pub fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(b"\\x")
            && let Some(v) = s.get(i + 2..i + 4).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `app-[launcher-]ID[-RANDOM].scope` / `app-[launcher-]ID[@RANDOM].service`
/// Possible IDs, longest first.
fn app_ids(unit: &str) -> Vec<String> {
    let scope = unit.ends_with(".scope");
    let s = unit.strip_prefix("app-").unwrap_or(unit);
    let s = s.rsplit_once('.').map_or(s, |(a, _)| a);
    let mut s = s.split_once('@').map_or(s, |(a, _)| a);
    // `dbus-:1.26-ID`: the number of the connection that asked for it, another one every time.
    if let Some((_, id)) = s.strip_prefix(r"dbus\x2d:").and_then(|s| s.split_once(r"\x2d")) {
        s = id;
    }
    if scope
        && let Some((a, tail)) = s.rsplit_once('-')
        && !tail.is_empty()
        && tail.bytes().all(|c| c.is_ascii_hexdigit())
    {
        s = a;
    }
    let mut ids = vec![unescape(s)];
    let mut rest = s;
    while let Some((_, r)) = rest.split_once('-') {
        ids.push(unescape(r));
        rest = r;
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_ids_from_units() {
        assert_eq!(app_ids("app-org.kde.konsole-2672.scope")[0], "org.kde.konsole");
        assert_eq!(app_ids("app-org.kde.dolphin@546e109d.service")[0], "org.kde.dolphin");
        assert!(app_ids("app-flatpak-org.mozilla.firefox-99.scope").contains(&"org.mozilla.firefox".into()));
        assert_eq!(app_ids(r"app-dbus\x2d:1.26\x2dorg.kde.kdeconnect.slice"), ["org.kde.kdeconnect"]);
        assert_eq!(app_ids(r"app-arch\x2dupdate\x2dtray@autostart.service")[0], "arch-update-tray");
    }

    #[test]
    fn services_from_cgroups() {
        let of = |cg: &str| service_of(cg, 1000).map(|(unit, user)| (unit.to_string(), user));
        let some = |unit: &str, user| Some((unit.to_string(), user));
        let u = "/user.slice/user-1000.slice/user@1000.service";
        assert_eq!(of("/system.slice/bluetooth.service"), some("bluetooth.service", false));
        assert_eq!(of("/system.slice/system-getty.slice/getty@tty1.service"), some("getty@tty1.service", false));
        assert_eq!(of("/system.slice/a.service/inner.service"), some("a.service", false));
        assert_eq!(of(&format!("{u}/session.slice/plasma.service")), some("plasma.service", true));
        assert_eq!(of(&format!("{u}/init.scope")), some("user@1000.service", false));
        assert_eq!(of("/user.slice/user-7.slice/user@7.service/app.slice/x.service"), some("user@7.service", false));
        for none in [format!("{u}/app.slice/app-x-1.scope"), "/system.slice/docker-1.scope".into(), "/init.scope".into(), "/".into()] {
            assert_eq!(of(&none), None, "{none}");
        }
    }

    #[test]
    fn classification() {
        let ix = AppIndex::default();
        let u = "/user.slice/user-1000.slice/user@1000.service";
        let c = |cg: &str, uid| ix.classify(cg, uid, 1000, false, "x");
        let konsole = c(&format!("{u}/app.slice/app-org.kde.konsole-1.scope/tab(2).scope"), 1000);
        assert_eq!((konsole.kind, konsole.critical), (Kind::App, false));
        assert_eq!(konsole.cgroup.as_deref(), Some(&*format!("{u}/app.slice/app-org.kde.konsole-1.scope")));
        let auto = c(&format!(r"{u}/app.slice/app-foo@autostart.service"), 1000);
        assert_eq!(auto.kind, Kind::Background);
        let kwin = c(&format!("{u}/session.slice/plasma-kwin_wayland.service"), 1000);
        assert_eq!((kwin.kind, kwin.critical), (Kind::Background, true));
        let sys = c("/system.slice/docker.service", 0);
        assert_eq!((sys.kind, sys.critical, &*sys.title), (Kind::System, true, "docker"));
        assert_eq!(sys.cgroup.as_deref(), Some("/system.slice/docker.service"));
        assert_eq!(c("/system.slice/docker-12.scope/init.scope", 0).cgroup.as_deref(), Some("/system.slice/docker-12.scope"));
        assert_eq!(c("/user.slice/user-1000.slice/session-2.scope", 1000).cgroup, None, "it holds other groups too");
        assert_eq!(c("/user.slice/user-1000.slice/session-2.scope", 1000).critical, true);
    }

    #[test]
    fn desktop_only_main_section() {
        let d = parse_desktop("[Desktop Entry]\nName=A\nIcon = b\n[Desktop Action x]\nName=C");
        assert_eq!((d["Name"], d["Icon"]), ("A", "b"));
    }
}
