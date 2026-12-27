//! Which package a program was installed from. Linux programs carry no publisher's signature;
//! the package is what tells where one comes from.

use crate::apps::parse_desktop;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    pub name: Arc<str>,
    /// One line about what it is, in its own words.
    pub summary: Option<Arc<str>>,
}

impl Package {
    fn new(name: &str, summary: &str) -> Self {
        let summary = summary.trim();
        Self { name: name.into(), summary: (!summary.is_empty()).then(|| summary.into()) }
    }
}

/// Answers so far, by file. `None` means that no package has it.
pub type Known = HashMap<Arc<Path>, Option<Package>>;

static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);

fn lock() -> MutexGuard<'static, Option<Known>> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads what is known by now, without waiting for a search.
pub fn with_known<T>(read: impl FnOnce(&Known) -> T) -> T {
    read(lock().get_or_insert_default())
}

/// Finds the packages of `files` on a thread of its own, one search at a time.
/// Files that come while one runs can be passed again later.
pub fn find_later(files: Vec<Arc<Path>>) {
    if files.is_empty() || BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        find(&files);
        BUSY.store(false, Ordering::Release);
    });
}

/// Waits until the packages of `files` are known.
pub fn find(files: &[Arc<Path>]) {
    let new: Vec<_> = with_known(|known| {
        files.iter().filter(|f| !known.contains_key(*f)).cloned().collect()
    });
    if new.is_empty() {
        return;
    }
    let real: Vec<Option<PathBuf>> = new.iter().map(|f| real_path(f)).collect();
    let asked: Vec<&Path> = real.iter().flatten().map(|p| p.as_path()).collect();
    let owners = if asked.is_empty() { HashMap::new() } else { ask(&asked) };
    let mut known = lock();
    for (file, real) in new.into_iter().zip(real) {
        let owner = bundle(&file).or_else(|| owners.get(&real?).cloned());
        known.get_or_insert_default().insert(file, owner);
    }
}

/// A Flatpak or Snap, which describe themselves in their desktop entry.
fn bundle(file: &Path) -> Option<Package> {
    let name = bundle_name(file)?;
    let entry = file.extension().filter(|e| *e == "desktop").and_then(|_| std::fs::read_to_string(file).ok());
    let entry = entry.unwrap_or_default();
    Some(Package::new(&name, parse_desktop(&entry).get("Comment").unwrap_or(&"")))
}

/// Flatpak and Snap name the package in the path.
fn bundle_name(file: &Path) -> Option<String> {
    let path = file.to_str()?;
    if let Some((_, name)) = path.split_once("/flatpak/exports/share/applications/") {
        return name.strip_suffix(".desktop").map(String::from);
    }
    if let Some(name) = path.strip_prefix("/var/lib/snapd/desktop/applications/") {
        return name.split_once('_').map(|(snap, _)| snap.into());
    }
    path.strip_prefix("/snap/")?.split_once('/').map(|(snap, _)| snap.into())
}

/// The path as package lists have it, with folders like `/bin` followed to where they lead.
/// `None` where packages install nothing, which spares searches for programs someone just built.
fn real_path(file: &Path) -> Option<PathBuf> {
    let dir = file.parent()?.canonicalize().ok()?;
    let ours = ["/usr", "/opt", "/etc", "/bin", "/sbin", "/lib", "/lib64", "/var/lib"];
    ours.iter().any(|d| dir.starts_with(d)).then(|| dir.join(file.file_name().unwrap_or_default()))
}

/// Asks this distribution's package manager. Files without a package make it exit with an
/// error, but it still answers for the others.
fn ask(files: &[&Path]) -> HashMap<PathBuf, Package> {
    let output = |command: &mut Command| {
        let out = command.env("LC_ALL", "C").output().ok();
        out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    };
    let exists = |dir: &str| Path::new(dir).exists();
    if exists("/var/lib/pacman/local") {
        let mut packages: HashMap<String, Package> = HashMap::new();
        let owners = parse_pacman(&output(Command::new("pacman").arg("-Qo").args(files)));
        let describe = |folder: String| {
            let path = format!("/var/lib/pacman/local/{folder}/desc");
            let name = folder.rsplitn(3, '-').nth(2).unwrap_or(&folder);
            Package::new(name, parse_pacman_desc(&std::fs::read_to_string(path).unwrap_or_default()))
        };
        return owners
            .into_iter()
            .map(|(file, folder)| (file, packages.entry(folder.clone()).or_insert_with(|| describe(folder)).clone()))
            .collect();
    }
    if exists("/var/lib/dpkg/status") {
        // Older packages still list files under `/bin` and `/lib`, which now lead into `/usr`.
        let short = files.iter().filter_map(|f| f.strip_prefix("/usr").ok()).map(|f| Path::new("/").join(f));
        let text = output(Command::new("dpkg-query").arg("-S").args(files).args(short));
        let found = parse_dpkg(&text);
        let either = |f: &Path| {
            let short = f.strip_prefix("/usr").ok().map(|f| Path::new("/").join(f));
            found.get(f).or_else(|| found.get(&short?)).cloned()
        };
        let mut names: Vec<&String> = found.values().collect();
        names.sort();
        names.dedup();
        let format = "-f=${Package}\t${binary:Summary}\n";
        let text = match names.is_empty() {
            true => String::new(), // without a name it would list every package
            false => output(Command::new("dpkg-query").args(["-W", format]).args(names)),
        };
        let summaries: HashMap<&str, &str> = text.lines().filter_map(|l| l.split_once('\t')).collect();
        let package = |name: String| Package::new(&name, summaries.get(name.as_str()).unwrap_or(&""));
        return files.iter().filter_map(|f| Some((f.to_path_buf(), package(either(f)?)))).collect();
    }
    if exists("/var/lib/rpm") || exists("/usr/lib/sysimage/rpm") {
        // Its answers don't name the file, so each needs a question of its own.
        let owner = |file: &Path| {
            let out = Command::new("rpm").args(["-qf", "--qf", "%{NAME}\\t%{SUMMARY}\\n"]).arg(file).output().ok()?;
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let (name, summary) = text.lines().next()?.split_once('\t')?;
            out.status.success().then(|| Package::new(name, summary))
        };
        return files.iter().filter_map(|f| Some((f.to_path_buf(), owner(f)?))).collect();
    }
    HashMap::new()
}

/// The folder of the package's own files, from `/usr/bin/ls is owned by coreutils 9.12-3`.
fn parse_pacman(text: &str) -> HashMap<PathBuf, String> {
    text.lines()
        .filter_map(|l| l.rsplit_once(" is owned by "))
        .map(|(file, owner)| (file.into(), owner.trim().replace(' ', "-")))
        .collect()
}

/// The line under `%DESC%`.
fn parse_pacman_desc(text: &str) -> &str {
    text.lines().skip_while(|l| *l != "%DESC%").nth(1).unwrap_or_default()
}

/// `coreutils: /bin/ls` or `libc6:amd64, libc6:i386: /usr/share/doc/libc6`
fn parse_dpkg(text: &str) -> HashMap<PathBuf, String> {
    text.lines()
        .filter(|l| !l.starts_with("diversion "))
        .filter_map(|l| l.split_once(": /"))
        .filter_map(|(owners, file)| {
            Some((format!("/{file}").into(), owners.split([',', ':']).next()?.into()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_managers_answers() {
        let p = parse_pacman("/usr/bin/ls is owned by coreutils 9.12-3.1\n/opt/a is owned by b/c is owned by d 1\n");
        assert_eq!((p[Path::new("/usr/bin/ls")].as_str(), p.len()), ("coreutils-9.12-3.1", 2));
        assert_eq!(parse_pacman_desc("%NAME%\nls\n\n%DESC%\nLists files\n\n%URL%\nx\n"), "Lists files");
        assert_eq!(parse_pacman_desc("%NAME%\nls\n"), "");
        let d = parse_dpkg("diversion by dash from: /bin/sh\ncoreutils: /bin/ls\nlibc6:amd64, libc6:i386: /usr/lib/x\n");
        assert_eq!((d[Path::new("/bin/ls")].as_str(), d[Path::new("/usr/lib/x")].as_str(), d.len()), ("coreutils", "libc6", 2));
    }

    #[test]
    fn bundles_are_named_by_their_path() {
        let name = |p: &str| bundle_name(Path::new(p));
        assert_eq!(name("/var/lib/flatpak/exports/share/applications/org.gimp.GIMP.desktop").as_deref(), Some("org.gimp.GIMP"));
        assert_eq!(name("/snap/firefox/12/usr/lib/firefox/firefox").as_deref(), Some("firefox"));
        assert_eq!(name("/var/lib/snapd/desktop/applications/code_code.desktop").as_deref(), Some("code"));
        assert_eq!(name("/usr/bin/ls"), None);
    }

    /// On the real system. A file no package has is remembered too, so it isn't searched again.
    #[test]
    fn finds_who_owns_a_program() {
        let files: Vec<Arc<Path>> = ["/bin/ls", "/tmp/nothing", "/usr/nothing"].map(|p| Path::new(p).into()).into();
        find(&files);
        with_known(|known| {
            assert!(files.iter().all(|f| known.contains_key(f)));
            assert_eq!((&known[&files[1]], &known[&files[2]]), (&None, &None));
            if Path::new("/var/lib/pacman/local").exists() {
                let package = known[&files[0]].clone().unwrap();
                assert_eq!(&*package.name, "coreutils");
                assert!(package.summary.is_some_and(|s| s.contains("GNU")));
            }
        });
    }
}
