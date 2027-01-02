//! Puts a newer release in the place of this program, in the way it was installed.

use crate::{desktop, lang::{tf, tr}, ops::{self, Failure, Res}, packages};
use std::{
    fs, io,
    os::unix::{ffi::OsStrExt as _, fs::{DirBuilderExt as _, PermissionsExt as _}, process::CommandExt as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};

/// What our deb and rpm packages are called.
const PACKAGE: &str = "linux-task-manager";

/// How this copy can be updated.
#[derive(Clone, Debug, PartialEq)]
pub enum Way {
    /// An AppImage, which is replaced.
    Image(PathBuf),
    /// The program from the archive, which is replaced.
    Binary(PathBuf),
    /// Packages, which their own manager installs as root.
    Deb,
    Rpm(&'static str),
    /// Not from here: built from source, from another package, or where this user can't write.
    Page,
}

impl Way {
    /// Asks the package manager, so call it in the background.
    pub fn find() -> Self {
        let Ok(program) = desktop::program().map(PathBuf::from) else { return Self::Page };
        if std::env::var_os("APPIMAGE").is_some_and(|i| program == Path::new(&i)) {
            // A link to it stays a link.
            return program.canonicalize().ok().filter(|p| replaceable(p)).map_or(Self::Page, Self::Image);
        }
        let file: Arc<Path> = program.as_path().into();
        packages::find(std::slice::from_ref(&file));
        match packages::with_known(|known| known.get(&file).cloned().flatten()) {
            Some(package) if &*package.name == PACKAGE => Self::of_package(),
            Some(_) => Self::Page,
            None if replaceable(&program) && !is_build(&program) => Self::Binary(program),
            None => Self::Page,
        }
    }

    fn of_package() -> Self {
        let has = |name: &str| Path::new("/usr/bin").join(name).exists();
        // There the system is an image that package managers can't change while it runs.
        if Path::new("/run/ostree-booted").exists() || !has("pkexec") {
            return Self::Page;
        }
        match () {
            () if Path::new("/var/lib/dpkg/status").exists() && has("apt-get") => Self::Deb,
            () if has("dnf") => Self::Rpm("dnf"),
            () if has("zypper") => Self::Rpm("zypper"),
            () => Self::Page,
        }
    }

    /// The file of a release that fits this copy and this processor.
    pub fn file(&self) -> Option<String> {
        let end = match self {
            Self::Image(_) => "AppImage",
            Self::Binary(_) => "tar.gz",
            Self::Deb => "deb",
            Self::Rpm(_) => "rpm",
            Self::Page => return None,
        };
        let arch = match std::env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            _ => return None,
        };
        Some(format!("LinuxTaskManager-linux-{arch}.{end}"))
    }

    pub fn needs_password(&self) -> bool {
        matches!(self, Self::Deb | Self::Rpm(_))
    }

    /// Downloads the file from `address`, compares it with its SHA-256 `sum` and installs it.
    pub fn install(&self, address: &str, sum: &str) -> Res {
        let failed = |e: io::Error| Failure::Message(tf!("Couldn’t update the program: {error}.", error = e));
        let near = match self {
            // On the same disk, so that the last step is a single one: there is always a whole program.
            Self::Image(program) | Self::Binary(program) => program.parent().unwrap_or(Path::new("/")).to_path_buf(),
            _ => std::env::temp_dir(),
        };
        let folder = Folder::new(&near).map_err(failed)?;
        let file = folder.0.join(self.file().unwrap_or_default());
        let downloaded = Command::new("curl")
            .args(["-q", "-fsSL", "--proto", "=https", "--connect-timeout", "15", "--speed-limit", "1000", "--speed-time", "30", "-o"])
            .arg(&file)
            .arg(address)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !downloaded.is_ok_and(|s| s.success()) {
            return Err(tr("Couldn’t download the new version.").to_string().into());
        }
        if sha256(&file).map_err(failed)? != sum {
            return Err(tr("The downloaded file is damaged, so nothing was changed.").to_string().into());
        }
        match self {
            Self::Image(program) => replace(program, &file).map_err(failed),
            Self::Binary(program) => {
                let inside = "linux-task-manager/task-manager";
                ops::run(Command::new("tar").arg("-xzf").arg(&file).arg("-C").arg(&folder.0).arg(inside))?;
                replace(program, &folder.0.join(inside)).map_err(failed)
            }
            Self::Deb => ops::run(Command::new("pkexec").args(["apt-get", "install", "-y"]).arg(&file)),
            Self::Rpm("zypper") => ops::run(
                Command::new("pkexec").args(["zypper", "--non-interactive", "install", "--allow-unsigned-rpm"]).arg(&file),
            ),
            Self::Rpm(manager) => ops::run(Command::new("pkexec").args([manager, "install", "-y"]).arg(&file)),
            Self::Page => Ok(()),
        }
    }
}

/// A new folder that only this user can open. It goes away with everything in it.
struct Folder(PathBuf);

impl Folder {
    fn new(near: &Path) -> io::Result<Self> {
        let folder = near.join(format!(".task-manager-update-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&folder)?;
        Ok(Self(folder))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

fn sha256(file: &Path) -> io::Result<String> {
    let out = Command::new("sha256sum").stdin(fs::File::open(file)?).output()?;
    Ok(String::from_utf8_lossy(&out.stdout).split(' ').next().unwrap_or_default().into())
}

/// The running program keeps the old file until it ends.
fn replace(program: &Path, new: &Path) -> io::Result<()> {
    fs::set_permissions(new, fs::Permissions::from_mode(0o755))?;
    fs::rename(new, program)
}

/// Whether this user may put another file in its place.
fn replaceable(program: &Path) -> bool {
    let Some(folder) = program.parent().and_then(|p| std::ffi::CString::new(p.as_os_str().as_bytes()).ok()) else {
        return false;
    };
    // SAFETY: plain libc call with a string that outlives it.
    program.is_file() && unsafe { libc::access(folder.as_ptr(), libc::W_OK) } == 0
}

/// Cargo marks its output folder. What somebody built isn't ours to replace.
fn is_build(program: &Path) -> bool {
    program.ancestors().any(|dir| dir.join("CACHEDIR.TAG").exists())
}

/// Starts the program again as soon as this process has ended: before that, it would only bring the old
/// window forward.
pub fn start_after_exit() -> io::Result<()> {
    const WAIT: &str = r#"while kill -0 "$1" 2>/dev/null; do sleep 0.1; done; exec "$2""#;
    Command::new("sh")
        .args(["-c", WAIT, "sh", &std::process::id().to_string(), &desktop::program()?])
        // An AppImage sets its own.
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_replaced_whole() {
        let near = std::env::temp_dir().join(format!("task-manager-install-{}", std::process::id()));
        fs::create_dir_all(&near).unwrap();
        let program = near.join("task-manager");
        fs::write(&program, "old").unwrap();
        assert!(replaceable(&program) && !replaceable(&near.join("missing")) && !is_build(&program));
        {
            let folder = Folder::new(&near).unwrap();
            let new = folder.0.join("new");
            fs::write(&new, "abc").unwrap();
            assert_eq!(sha256(&new).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
            replace(&program, &new).unwrap();
        }
        assert_eq!(fs::read_to_string(&program).unwrap(), "abc");
        assert_eq!(fs::metadata(&program).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(fs::read_dir(&near).unwrap().count(), 1, "nothing is left behind");
        fs::write(near.join("CACHEDIR.TAG"), "").unwrap();
        assert!(is_build(&program));
        fs::remove_dir_all(near).unwrap();
    }

    #[test]
    fn each_way_has_its_file() {
        let end = |way: Way| way.file().map(|f| f.split_once('.').unwrap().1.to_string());
        assert_eq!(end(Way::Binary("/a".into())).as_deref(), Some("tar.gz"));
        assert_eq!(end(Way::Deb).as_deref(), Some("deb"));
        assert_eq!(Way::Page.file(), None);
        // The tests run from Cargo's folder.
        assert_eq!(Way::find(), Way::Page);
    }
}
