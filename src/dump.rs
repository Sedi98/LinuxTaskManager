//! Writes a process's memory to a file with `gcore`, which comes with gdb.

use crate::{
    lang::{tf, tr},
    ops::{Failure, local_time, plain_name, same_process},
    sampler::ProcId,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek as _, SeekFrom, Write as _},
    os::unix::fs::{MetadataExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// A fixed path: a program of that name elsewhere must never run as root.
const GCORE: &str = "/usr/bin/gcore";
/// On disk, unlike `/tmp`, and cleaned of old files by the system.
const FOLDER: &str = "/var/tmp";

/// Takes the PID and its start time, and answers with the dump on its output. As root it
/// therefore writes only to a folder of its own, never where another program could have put
/// a link. It checks the process again, because a password can take a while to type.
const SCRIPT: &str = r#"set -f; umask 077
d=$(mktemp -d /var/tmp/task-manager.XXXXXXXX) || exit 1
trap 'rm -rf "$d"' EXIT; trap 'exit 1' HUP INT TERM
cd "$d" || exit 1
s=$(cat "/proc/$1/stat" 2>/dev/null) || exit 3
set -- "$1" "$2" ${s##*) }
[ "${22}" = "$2" ] || exit 3
LC_ALL=C /usr/bin/gcore -o core "$1" >log 2>&1
grep -q '^Saved corefile' log || {
  { grep -m 3 -e '^ptrace:' -e 'No space left' log; tail -n 5 log; } | head -c 4000 >&2; exit 1; }
cat "core.$1" || exit 1"#;

pub struct Dump {
    pub file: PathBuf,
    /// The room it takes on disk.
    pub size: u64,
}

pub fn available() -> bool {
    Path::new(GCORE).exists()
}

/// Most systems let only root look into the memory of a running process.
pub fn needs_password(id: ProcId) -> bool {
    // SAFETY: a call without arguments.
    let me = unsafe { libc::getuid() };
    let own = fs::metadata(format!("/proc/{}", id.pid)).is_ok_and(|m| m.uid() == me);
    let limit = fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope").unwrap_or_default();
    me != 0 && (!own || !matches!(limit.trim(), "" | "0"))
}

pub fn create(id: ProcId, name: &str) -> Result<Dump, Failure> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let time = local_time(now.map_or(0, |d| d.as_secs() as i64)).replace([':', ' '], "-");
    let file = Path::new(FOLDER).join(format!("{}-{}-{time}.core", plain_name(name), id.pid));
    if !needs_password(id) {
        match write(id, Command::new("sh"), &file) {
            // Some programs protect their memory from their own user too.
            Err(Failure::Message(m)) if m.contains("not permitted") => {}
            result => return result,
        }
    }
    let mut command = Command::new("pkexec");
    command.arg("sh");
    write(id, command, &file)
}

/// Runs the script with `shell` and keeps what it answers in `file`.
fn write(id: ProcId, mut shell: Command, file: &Path) -> Result<Dump, Failure> {
    if !same_process(id) {
        return Err(gone());
    }
    let mut child = shell
        .args(["-c", SCRIPT, "sh", &id.pid.to_string(), &id.start.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let saved = save(child.stdout.take().expect("stdout is piped"), file);
    // The answer has ended or nobody reads it any more, so the script ends soon.
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if matches!(saved, Ok(Some(_))) && !out.status.success() {
        fs::remove_file(file).ok(); // incomplete
    }
    let failure = match (saved, out.status.code()) {
        (Ok(Some(size)), Some(0)) => return Ok(Dump { file: file.into(), size }),
        (Err(e), _) => tf!("Couldn’t write the memory dump: {error}.", error = e).into(),
        (_, Some(3)) => gone(),
        (_, Some(126)) if shell.get_program() == "pkexec" => Failure::Cancelled,
        (_, Some(127)) if shell.get_program() == "pkexec" => {
            tr("The memory dump needs administrator rights, which weren’t given.").to_string().into()
        }
        _ => tf!("Couldn’t create the memory dump: {error}", error = reason(&String::from_utf8_lossy(&out.stderr))).into(),
    };
    Err(failure)
}

fn gone() -> Failure {
    tr("This process has ended.").to_string().into()
}

/// The line of gdb's output that tells what went wrong.
fn reason(log: &str) -> &str {
    let lines = || log.lines().map(str::trim).filter(|l| !l.is_empty());
    lines()
        .find(|l| l.starts_with("ptrace:") || l.contains("No space left"))
        .or(lines().next_back())
        .unwrap_or(tr("no reason was given."))
}

/// Copies to a new file that only this user can read, and returns the room it takes.
/// Neither an empty answer nor a failure leaves a file.
fn save(from: impl Read, path: &Path) -> io::Result<Option<u64>> {
    let mut out = None;
    let result = copy(from, path, &mut out);
    if result.is_err() && out.is_some() {
        fs::remove_file(path).ok();
    }
    result
}

/// Leaves runs of zeros out, as a dump can hold gigabytes of them.
fn copy(mut from: impl Read, path: &Path, out: &mut Option<File>) -> io::Result<Option<u64>> {
    let mut block = vec![0; 1 << 16];
    let mut length = 0;
    loop {
        let n = match from.read(&mut block) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let file = match out {
            Some(file) => file,
            None => out.insert(OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?),
        };
        if block[..n].iter().all(|b| *b == 0) {
            file.seek(SeekFrom::Current(n as i64))?;
        } else {
            file.write_all(&block[..n])?;
        }
        length += n as u64;
    }
    let Some(file) = out else { return Ok(None) };
    file.set_len(length)?;
    file.sync_all()?;
    Ok(Some(file.metadata()?.blocks() * 512))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sampler::parse_stat;
    use std::os::unix::process::CommandExt as _;

    #[test]
    fn saves_privately_and_leaves_zeros_out() {
        let path = std::env::temp_dir().join(format!("task-manager-dump-{}", std::process::id()));
        assert_eq!(save(&b""[..], &path).unwrap(), None);
        assert!(!path.exists());
        let mut data = vec![7; 100];
        data.resize(5 << 20, 0);
        let size = save(&data[..], &path).unwrap().unwrap();
        assert!(size < 1 << 20, "{size}");
        assert_eq!(fs::read(&path).unwrap(), data);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert!(save(&b"x"[..], &path).is_err(), "never writes over a file");
        assert!(path.exists(), "nor removes it");
        fs::remove_file(path).unwrap();
    }

    /// The script that runs as root, here without root, on a process that allows it.
    #[test]
    fn dumps_only_the_exact_process() {
        if !available() {
            return;
        }
        let mut sleep = Command::new("sleep");
        // SAFETY: a plain system call; it lets any process of this user read this one's memory.
        unsafe {
            sleep.arg("30").pre_exec(|| {
                libc::prctl(libc::PR_SET_PTRACER, libc::c_ulong::MAX, 0, 0, 0);
                Ok(())
            })
        };
        let mut child = sleep.spawn().unwrap();
        let stat = fs::read_to_string(format!("/proc/{}/stat", child.id())).unwrap();
        let id = ProcId { pid: child.id() as i32, start: parse_stat(&stat).unwrap().start };
        let run = |start: u64| {
            Command::new("sh").args(["-c", SCRIPT, "sh", &id.pid.to_string(), &start.to_string()]).output().unwrap()
        };
        let (other, dump) = (run(id.start + 1), run(id.start));
        let alive = child.try_wait().unwrap().is_none();
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!((other.status.code(), other.stdout.len()), (Some(3), 0), "a reused PID");
        assert_eq!(dump.status.code(), Some(0), "{}", String::from_utf8_lossy(&dump.stderr));
        assert!(dump.stdout.starts_with(b"\x7fELF") && alive);
    }

    #[test]
    fn failures_name_the_reason() {
        let log = "warning: x\nptrace: Operation not permitted.\nThe program is not being run.\ngdb: failed to create core.1\n";
        assert_eq!(reason(log), "ptrace: Operation not permitted.");
        assert_eq!((reason("a\nb\n\n"), reason("")), ("b", "no reason was given."));
    }
}
