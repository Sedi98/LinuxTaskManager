//! Operations that change the system: signals, priority, services, autostart.

use crate::{
    lang::{tf, tr},
    apps::{data_dirs, parse_desktop, unescape},
    packages, startup,
    sampler::{Proc, ProcId, parse_stat},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io::{self, Write as _},
    os::{fd::{AsRawFd, FromRawFd, OwnedFd}, unix::fs::MetadataExt as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// The user dismissed the password prompt.
    Cancelled,
    Message(String),
}

impl From<String> for Failure {
    fn from(s: String) -> Self {
        Self::Message(s)
    }
}

pub type Res = Result<(), Failure>;

pub fn run(cmd: &mut Command) -> Res {
    run_with_input(cmd, "")
}

/// Runs a command that reads `input`.
pub fn run_with_input(cmd: &mut Command, input: &str) -> Res {
    let cmd = cmd.stdin(if input.is_empty() { Stdio::null() } else { Stdio::piped() });
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    if let Some(mut pipe) = child.stdin.take() {
        // One that ends without reading says why in its answer.
        pipe.write_all(input.as_bytes()).ok();
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    if cmd.get_program() == "pkexec" && out.status.code() == Some(126) {
        return Err(Failure::Cancelled);
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(if err.is_empty() { tf!("The command failed ({status}).", status = out.status) } else { err }.into())
}

pub fn same_process(id: ProcId) -> bool {
    fs::read(format!("/proc/{}/stat", id.pid))
        .ok()
        .and_then(|b| parse_stat(&String::from_utf8_lossy(&b)))
        .is_some_and(|s| s.start == id.start)
}

/// Opens the pidfd before checking the start time, so the signal can never reach
/// another process that took over the PID.
fn signal_one(id: ProcId, sig: i32) -> io::Result<()> {
    // SAFETY: raw syscalls; the returned fd goes straight into an OwnedFd.
    unsafe {
        let fd = libc::syscall(libc::SYS_pidfd_open, id.pid, 0);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = OwnedFd::from_raw_fd(fd as i32);
        if !same_process(id) {
            return Err(io::Error::from_raw_os_error(libc::ESRCH));
        }
        let null = std::ptr::null::<libc::siginfo_t>();
        if libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), sig, null, 0) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub fn signal(ids: &[ProcId], sig: i32) -> Res {
    let own = std::process::id() as i32;
    // PID 1 is never a target, and this process goes last so the rest still get theirs.
    let mut ids: Vec<ProcId> = ids.iter().copied().filter(|i| i.pid > 1).collect();
    ids.sort_by_key(|i| i.pid == own);
    let mut denied = Vec::new();
    for id in &ids {
        match signal_one(*id, sig) {
            // A suspended process only sees SIGTERM once it runs again.
            Ok(()) if sig == libc::SIGTERM => {
                signal_one(*id, libc::SIGCONT).ok();
            }
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(libc::ESRCH) => {} // already gone
            Err(e) if e.raw_os_error() == Some(libc::EPERM) => denied.push(*id),
            Err(e) => return Err(format!("PID {}: {e}", id.pid).into()),
        }
    }
    denied.retain(|id| same_process(*id));
    if denied.is_empty() {
        return Ok(());
    }
    let pids = denied.iter().map(|i| i.pid.to_string());
    let mut command = Command::new("pkexec");
    if sig == libc::SIGTERM {
        // One password prompt for both signals.
        let script = "kill -TERM -- \"$@\"; status=$?; kill -CONT -- \"$@\" 2>/dev/null; exit $status";
        command.args(["sh", "-c", script, "sh"]);
    } else {
        command.args(["kill", &format!("-{sig}"), "--"]);
    }
    run(command.args(pids))
}

/// Whether returning these to normal priority takes a password. Some distributions let
/// users raise the priority of their own processes; others' always need one.
pub fn normal_needs_password(ids: &[ProcId]) -> bool {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: a valid struct that outlives the call, and a call without arguments.
    let (read, me) = unsafe { (libc::getrlimit(libc::RLIMIT_NICE, &mut limit), libc::getuid()) };
    // The limit counts from 20 down: 20 allows nice 0.
    let allowed = me == 0 || read == 0 && limit.rlim_cur >= 20;
    !allowed || !ids.iter().all(|id| is_own(*id))
}

/// Whether this user may change the process without a password.
pub fn is_own(id: ProcId) -> bool {
    // SAFETY: a call without arguments.
    let me = unsafe { libc::getuid() };
    me == 0 || fs::metadata(format!("/proc/{}", id.pid)).is_ok_and(|m| m.uid() == me)
}

/// Some systems let users, or a group of them, start realtime tasks of their own.
pub fn realtime_needs_password(ids: &[ProcId]) -> bool {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: a valid struct that outlives the call, and a call without arguments.
    let (read, me) = unsafe { (libc::getrlimit(libc::RLIMIT_RTPRIO, &mut limit), libc::getuid()) };
    let allowed = me == 0 || read == 0 && limit.rlim_cur >= REALTIME_LEVEL as u64;
    !allowed || !ids.iter().all(|id| is_own(*id))
}

/// Lowest of the realtime levels: still before every usual task, but after sound and the like.
const REALTIME_LEVEL: i32 = 1;

pub fn threads(id: ProcId) -> Vec<i32> {
    let tasks = fs::read_dir(format!("/proc/{}/task", id.pid)).into_iter().flatten().flatten();
    tasks.filter_map(|t| t.file_name().to_str()?.parse().ok()).collect()
}

/// How the kernel schedules a thread: the policy, which may carry a flag, and its realtime level.
fn schedule(tid: i32) -> Option<(i32, i32)> {
    // SAFETY: `sched_param` is plain data for which zeros are valid, and it outlives the call.
    unsafe {
        let mut param: libc::sched_param = std::mem::zeroed();
        let policy = libc::sched_getscheduler(tid);
        (policy >= 0 && libc::sched_getparam(tid, &mut param) == 0).then_some((policy, param.sched_priority))
    }
}

fn is_realtime((policy, _): (i32, i32)) -> bool {
    matches!(policy & !libc::SCHED_RESET_ON_FORK, libc::SCHED_FIFO | libc::SCHED_RR)
}

fn set_schedule(tid: i32, policy: i32, level: i32) -> io::Result<()> {
    // SAFETY: `sched_param` is plain data for which zeros are valid, and it outlives the call.
    let result = unsafe {
        let mut param: libc::sched_param = std::mem::zeroed();
        param.sched_priority = level;
        libc::sched_setscheduler(tid, policy, &param)
    };
    if result < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// Whether the change went through or its thread has ended. `false` means it takes a password.
fn allowed(result: io::Result<()>) -> Result<bool, Failure> {
    match result {
        Ok(()) => Ok(true),
        Err(e) if e.raw_os_error() == Some(libc::ESRCH) => Ok(true),
        Err(e) if matches!(e.raw_os_error(), Some(libc::EPERM | libc::EACCES)) => Ok(false),
        Err(e) => Err(e.to_string().into()),
    }
}

/// Runs as root: `$1` is a value for `WORK`, the others are processes as PID:START. It checks
/// them again, as typing a password takes a while. `WORK` runs for each thread `$t` of `$p`.
const FOR_THREADS: &str = r#"export LC_ALL=C
same() { s=$(cat "/proc/$1/stat" 2>/dev/null) || return 1; start=$2; set -- ${s##*) }; [ "${20}" = "$start" ]; }
schedule() { chrt -p "$1" 2>/dev/null | sed 's/.*://'; }
value=$1; shift; failed=0
for id do
  p=${id%:*}; same "$p" "${id#*:}" || continue
  main=$(schedule "$p")
  for t in "/proc/$p/task"/*; do
    t=${t##*/}
    { WORK; } >/dev/null || [ ! -e "/proc/$p/task/$t" ] || failed=1
  done
done
exit $failed"#;

/// New threads and programs it starts don't inherit it, so a mistake stays small.
const ROOT_REALTIME: &str = r#"case $(schedule "$t") in
      *SCHED_FIFO*|*SCHED_RR*) ;;
      *) chrt -R -r -p "$value" "$t";;
    esac"#;
/// Leaves realtime first, as nice values mean nothing there.
const ROOT_NICE: &str = r#"case $main in
      *SCHED_FIFO*|*SCHED_RR*) [ "$(schedule "$t")" != "$main" ] || chrt -o -p 0 "$t";;
    esac && renice -n "$value" -p "$t""#;
const ROOT_AFFINITY: &str = r#"taskset -c -p "$value" "$t""#;

fn thread_script(work: &str, value: &str, ids: &[ProcId]) -> Vec<String> {
    let script = FOR_THREADS.replace("WORK", work);
    let ids = ids.iter().map(|id| format!("{}:{}", id.pid, id.start));
    ["-c".into(), script, "sh".into(), value.into()].into_iter().chain(ids).collect()
}

fn as_root(work: &str, value: &str, ids: &[ProcId]) -> Res {
    if ids.is_empty() {
        return Ok(());
    }
    run(Command::new("pkexec").arg("sh").args(thread_script(work, value, ids)))
}

/// Puts every thread before the usual tasks. Those that already are, such as a program's
/// sound, keep the level it chose for them.
pub fn set_realtime(ids: &[ProcId]) -> Res {
    let mut denied = Vec::new();
    for id in ids.iter().filter(|id| same_process(**id)) {
        let mut done = true;
        for tid in threads(*id) {
            if !schedule(tid).is_some_and(is_realtime) {
                let policy = libc::SCHED_RR | libc::SCHED_RESET_ON_FORK;
                done &= allowed(set_schedule(tid, policy, REALTIME_LEVEL))?;
            }
        }
        if !done {
            denied.push(*id);
        }
    }
    as_root(ROOT_REALTIME, &REALTIME_LEVEL.to_string(), &denied)
}

/// Takes a process out of realtime, if it is there: the threads that run like its main one.
/// Others are the program's own choice. Returns whether that was allowed.
fn leave_realtime(id: ProcId) -> Result<bool, Failure> {
    let Some(main) = schedule(id.pid).filter(|s| is_realtime(*s)) else { return Ok(true) };
    let mut done = true;
    for tid in threads(id).into_iter().filter(|tid| schedule(*tid) == Some(main)) {
        // Only root may drop the flag.
        let policy = libc::SCHED_OTHER | main.0 & libc::SCHED_RESET_ON_FORK;
        done &= allowed(set_schedule(tid, policy, 0))?;
    }
    Ok(done)
}

/// The numbers of a list such as `0-3,8`.
fn parse_cpus(text: &str) -> Vec<usize> {
    text.trim()
        .split(',')
        .filter_map(|part| {
            let (first, last) = part.split_once('-').unwrap_or((part, part));
            Some(first.parse().ok()?..=last.parse().ok()?)
        })
        .flatten()
        .collect()
}

/// The processors that are switched on, and those among them where the process may run.
pub fn affinity(id: ProcId) -> Result<(Vec<usize>, BTreeSet<usize>), Failure> {
    let ended = || Failure::Message(tr("This process has ended.").into());
    if !same_process(id) {
        return Err(ended());
    }
    let online = fs::read_to_string("/sys/devices/system/cpu/online").map_err(|e| e.to_string())?;
    let all: Vec<usize> = parse_cpus(&online).into_iter().filter(|c| *c < libc::CPU_SETSIZE as usize).collect();
    // SAFETY: a CPU set is plain data for which zeros are valid; it outlives the call, and
    // every number tested is below its size.
    let now = unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        if libc::sched_getaffinity(id.pid, size_of::<libc::cpu_set_t>(), &mut set) != 0 {
            return Err(match io::Error::last_os_error() {
                e if e.raw_os_error() == Some(libc::ESRCH) => ended(),
                e => e.to_string().into(),
            });
        }
        all.iter().copied().filter(|cpu| libc::CPU_ISSET(*cpu, &set)).collect()
    };
    Ok((all, now))
}

pub fn set_affinity(id: ProcId, cpus: &BTreeSet<usize>) -> Res {
    if !same_process(id) {
        return Err(tr("This process has ended.").to_string().into());
    }
    // SAFETY: as in `affinity`.
    let set = unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        cpus.iter().filter(|c| **c < libc::CPU_SETSIZE as usize).for_each(|cpu| libc::CPU_SET(*cpu, &mut set));
        set
    };
    let mut done = true;
    for tid in threads(id) {
        // SAFETY: the set is valid and has the size given with it.
        let result = match unsafe { libc::sched_setaffinity(tid, size_of::<libc::cpu_set_t>(), &set) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        };
        if result.as_ref().is_err_and(|e| e.raw_os_error() == Some(libc::EINVAL)) {
            return Err(tr("The system doesn’t let this process run on these processors.").to_string().into());
        }
        done &= allowed(result)?;
    }
    let list: Vec<String> = cpus.iter().map(|c| c.to_string()).collect();
    as_root(ROOT_AFFINITY, &list.join(","), if done { &[] } else { std::slice::from_ref(&id) })
}

/// On Linux, nice belongs to each thread, so every thread is changed. Ends realtime priority.
pub fn set_nice(ids: &[ProcId], nice: i32) -> Res {
    let mut denied = Vec::new();
    for id in ids.iter().filter(|id| same_process(**id)) {
        let mut done = leave_realtime(*id)?;
        for tid in threads(*id) {
            // SAFETY: plain libc call.
            done &= allowed(match unsafe { libc::setpriority(libc::PRIO_PROCESS, tid as u32, nice) } {
                0 => Ok(()),
                _ => Err(io::Error::last_os_error()),
            })?;
        }
        if !done {
            denied.push(*id);
        }
    }
    as_root(ROOT_NICE, &nice.to_string(), &denied)
}

/// Opens the folder that holds `file`.
pub fn open_location(file: Option<&Path>) -> Res {
    let file = file.ok_or_else(|| tr("Linux doesn’t tell you where this program is stored.").to_string())?;
    run(Command::new("xdg-open").arg(file.parent().unwrap_or(Path::new("/"))))
}

/// The address of a web search. Only the name goes out, never a path or a command line.
fn search_address(name: &str) -> String {
    let mut out = String::from("https://duckduckgo.com/?q=");
    for b in format!("{name} linux").bytes() {
        match b {
            b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// What to search for a service by. What follows `@` names a disk, a connection or the like of
/// this very computer.
pub fn service_topic(unit: &str) -> String {
    let name = unit.trim_end_matches(".service");
    unescape(name.split('@').next().unwrap_or(name)) + " service"
}

pub fn search_online(name: &str) -> Res {
    run(Command::new("xdg-open").arg(search_address(name)))
}

/// Programs that manage systemd services in a window, by command.
const SERVICE_MANAGERS: [&str; 2] = ["systemdgenie", "sysd-manager"];

pub fn service_manager() -> Option<&'static str> {
    SERVICE_MANAGERS.into_iter().find(|name| program(name).is_some())
}

/// A name that is safe in file and unit names.
pub fn plain_name(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || "._".contains(c) { c } else { '_' }).collect()
}

/// A moment on this computer's clock and calendar.
pub fn local_time(unix: i64) -> String {
    // SAFETY: `tm` is plain data for which zeros are valid, and both pointers outlive the call.
    let t = unsafe {
        let mut t: libc::tm = std::mem::zeroed();
        libc::localtime_r(&unix, &mut t);
        t
    };
    let (year, month) = (t.tm_year + 1900, t.tm_mon + 1);
    format!("{year:04}-{month:02}-{:02} {:02}:{:02}:{:02}", t.tm_mday, t.tm_hour, t.tm_min, t.tm_sec)
}

/// The first word of a shell command, without its quotes.
fn first_word(cmd: &str) -> String {
    let (mut word, mut quote, mut chars) = (String::new(), None, cmd.trim_start().chars());
    while let Some(c) = chars.next() {
        match (c, quote) {
            (c, Some(q)) if c == q => quote = None,
            ('\'' | '"', None) => quote = Some(c),
            ('\\', None | Some('"')) => word.extend(chars.next()),
            (c, None) if c.is_whitespace() => break,
            (c, _) => word.push(c),
        }
    }
    word
}

/// Runs as root: starts the task apart from `pkexec`, which would end it along with
/// itself, and reports one that fails at once. `pkexec` has its own meanings for 126 and 127.
const AS_ROOT: &str = r#"setsid env --default-signal=INT,QUIT sh -c "$1" &
sleep 0.4
kill -0 $! 2>/dev/null && exit 0
wait $!
case $? in 126) exit 3;; 127) exit 4;; esac
exit 0"#;

/// What lets a program that runs as root draw on this user's screen.
fn screen() -> Vec<String> {
    let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let mut vars: Vec<String> =
        ["DISPLAY", "XAUTHORITY"].iter().filter_map(|k| Some(format!("{k}={}", get(k)?))).collect();
    if let Some(name) = get("WAYLAND_DISPLAY") {
        // Root has another runtime folder, so the path has to be complete.
        let path = Path::new(&get("XDG_RUNTIME_DIR").unwrap_or_default()).join(name);
        vars.push(format!("WAYLAND_DISPLAY={}", path.display()));
    }
    vars
}

/// Starts the task in its own systemd scope so it is listed as a separate app.
/// As administrator, it returns once the password has been given or refused.
pub fn run_task(cmd: &str, admin: bool) -> Res {
    let word = first_word(cmd);
    if word.is_empty() {
        return Err(tr("Enter a command.").to_string().into());
    }
    let base = plain_name(word.rsplit('/').next().unwrap_or("task"));
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let home = std::env::var_os("HOME").unwrap_or("/".into());
    let mut line: Vec<String> = Vec::new();
    if admin {
        line.extend(["pkexec".into(), "env".into()]);
        line.extend(screen());
        line.extend(["sh", "-c", AS_ROOT, "sh", cmd].map(String::from));
    } else {
        line.extend(["sh", "-c", cmd].map(String::from));
    }
    let spawn = |c: &mut Command| {
        c.current_dir(&home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    let child = spawn(
        Command::new("systemd-run")
            .args(["--user", "--scope", "--quiet", "--collect", "--slice=app.slice"])
            .arg(format!("--unit=app-{base}-{stamp}.scope"))
            .arg("--")
            .args(&line),
    )
    .or_else(|_| spawn(Command::new("setsid").args(&line)));
    let mut child = child.map_err(|e| e.to_string())?;
    let not_found = || Err(tf!("“{word}” was not found.", word).into());
    let not_a_program = || Err(tf!("“{word}” isn’t a program that can run.", word).into());
    if admin {
        return match child.wait().map_err(|e| e.to_string())?.code() {
            Some(0) => Ok(()),
            Some(3) => not_a_program(),
            Some(4) => not_found(),
            Some(126) => Err(Failure::Cancelled),
            _ => Err(tf!("“{word}” didn’t get administrator rights.", word).into()),
        };
    }
    std::thread::sleep(std::time::Duration::from_millis(400));
    match child.try_wait().ok().flatten().and_then(|s| s.code()) {
        Some(126) => return not_a_program(),
        Some(127) => return not_found(),
        _ => {}
    }
    std::thread::spawn(move || child.wait()); // reap it
    Ok(())
}

#[derive(Clone, Debug, Default)]
pub struct Service {
    pub unit: String,
    pub desc: String,
    pub active: String,
    pub sub: String,
    pub startup: String,
    pub pid: u32,
    /// Empty while systemd hasn't loaded the unit.
    pub slice: String,
    pub user: bool,
}

fn parse_services(text: &str, user: bool) -> Vec<Service> {
    text.split("\n\n")
        .filter_map(|block| {
            let kv: BTreeMap<_, _> = block.lines().filter_map(|l| l.split_once('=')).collect();
            let g = |k: &str| kv.get(k).unwrap_or(&"").to_string();
            (kv.get("LoadState") != Some(&"not-found") && kv.contains_key("Id")).then(|| Service {
                unit: g("Id"),
                desc: g("Description"),
                active: g("ActiveState"),
                sub: g("SubState"),
                startup: g("UnitFileState"),
                pid: g("MainPID").parse().unwrap_or(0),
                slice: g("Slice"),
                user,
            })
        })
        .collect()
}

pub fn services() -> Vec<Service> {
    let mut all = Vec::new();
    for user in [false, true] {
        let mut c = Command::new("systemctl");
        if user {
            c.arg("--user");
        }
        c.args(["show", "*.service", "--all", "--no-pager"]);
        c.arg("--property=Id,Description,LoadState,ActiveState,SubState,UnitFileState,MainPID,Slice");
        if let Ok(out) = c.output() {
            all.extend(parse_services(&String::from_utf8_lossy(&out.stdout), user));
        }
        // `show` only knows units already in memory; add the installed rest.
        let mut c = Command::new("systemctl");
        if user {
            c.arg("--user");
        }
        c.args(["list-unit-files", "--type=service", "--no-legend", "--no-pager"]);
        if let Ok(out) = c.output() {
            merge_unit_files(&mut all, &String::from_utf8_lossy(&out.stdout), user);
        }
    }
    all
}

fn merge_unit_files(all: &mut Vec<Service>, text: &str, user: bool) {
    let known: std::collections::HashSet<String> =
        all.iter().filter(|s| s.user == user).map(|s| s.unit.clone()).collect();
    for l in text.lines() {
        let mut f = l.split_whitespace();
        let (Some(unit), Some(state)) = (f.next(), f.next()) else { continue };
        // Templates can't run by themselves; aliases already appear as their target.
        if unit.contains("@.") || state == "alias" || known.contains(unit) {
            continue;
        }
        all.push(Service {
            unit: unit.into(),
            active: "inactive".into(),
            sub: "dead".into(),
            startup: state.into(),
            user,
            ..Default::default()
        });
    }
}

pub fn service_action(verb: &str, unit: &str, user: bool) -> Res {
    let mut c = Command::new("systemctl");
    if user {
        c.arg("--user");
    }
    run(c.args([verb, "--", unit]))
}

/// The service that draws Plasma's panel and desktop.
const PANEL: &str = "plasma-plasmashell.service";

/// Whether a process is the desktop's panel, which can start again without closing anything else.
pub fn is_panel(p: &Proc) -> bool {
    *p.name == *"plasmashell" && p.service.as_ref().is_some_and(|(unit, own)| *own && **unit == *PANEL)
}

pub fn restart_panel() -> Res {
    // systemd gives up on a service that starts too often, which would leave no panel at all.
    service_action("reset-failed", PANEL, true).ok();
    service_action("restart", PANEL, true)
}

#[derive(Clone, Debug, Default)]
pub struct Startup {
    pub file: String,
    pub name: String,
    pub exec: String,
    pub icon: String,
    /// The file of its icon.
    pub image: Option<Arc<Path>>,
    pub enabled: bool,
    pub system: bool,
    /// The package it comes from.
    pub package: Option<Arc<str>>,
    /// The entry itself.
    pub path: PathBuf,
    /// The program it starts, without links, and what follows it in the command.
    pub program: Option<Arc<Path>>,
    pub args: String,
    /// The systemd unit that the desktop runs it in, if it does that.
    pub unit: Option<Arc<str>>,
    /// What it took while the computer started.
    pub usage: Option<startup::Usage>,
}

pub fn autostart_user_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"))
        .join("autostart")
}

pub fn startup_apps() -> Vec<Startup> {
    let mut found: BTreeMap<String, Startup> = BTreeMap::new();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let listed = |v: &str| v.split(';').any(|d| !d.is_empty() && desktop.split(':').any(|c| c == d));
    // A user file overrides the system file of the same name.
    for (dir, system) in [(PathBuf::from("/etc/xdg/autostart"), true), (autostart_user_dir(), false)] {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let file = e.file_name().to_string_lossy().into_owned();
            if !file.ends_with(".desktop") {
                continue;
            }
            let Ok(text) = fs::read_to_string(e.path()) else { continue };
            let d = parse_desktop(&text);
            if d.get("OnlyShowIn").is_some_and(|v| !listed(v))
                || d.get("NotShowIn").is_some_and(|v| listed(v))
                // Session plumbing that systemd starts by other means.
                || d.get("X-systemd-skip") == Some(&"true")
            {
                continue;
            }
            let known = found.get(&file);
            let get = |k: &str| d.get(k).map(|s| s.to_string());
            let s = Startup {
                name: get("Name")
                    .or(known.map(|k| k.name.clone()))
                    .unwrap_or_else(|| file.clone()),
                exec: get("Exec").or(known.map(|k| k.exec.clone())).unwrap_or_default(),
                icon: get("Icon").or(known.map(|k| k.icon.clone())).unwrap_or_default(),
                enabled: d.get("Hidden") != Some(&"true")
                    && d.get("X-GNOME-Autostart-enabled") != Some(&"false"),
                system: system || known.is_some(),
                path: e.path(),
                file: file.clone(),
                ..Default::default()
            };
            found.insert(file, s);
        }
    }
    let mut found: Vec<Startup> = found.into_values().collect();
    let origins: Vec<Vec<Arc<Path>>> = found.iter().map(origins).collect();
    packages::find(&origins.concat());
    packages::with_known(|known| {
        for (s, files) in found.iter_mut().zip(&origins) {
            s.package = files.iter().find_map(|f| known.get(f)?.as_ref().map(|p| p.name.clone()));
        }
    });
    for s in &mut found {
        s.image = startup_icon(&s.icon).map(Into::into);
        (s.program, s.args) = (startup::real_program(&s.exec), startup::arguments(&s.exec));
    }
    startup::describe(&mut found);
    found
}

/// Files whose package tells where a startup entry comes from, best first. The entry itself
/// may be this user's copy, which belongs to no package.
fn origins(s: &Startup) -> Vec<Arc<Path>> {
    let entry = Path::new("/etc/xdg/autostart").join(&s.file);
    let copied = data_dirs().into_iter().map(|d| d.join("applications").join(&s.file));
    [entry].into_iter().chain(copied).filter(|p| p.exists()).chain(program(&s.exec)).map(Arc::from).collect()
}

/// The program that a command starts, looked up as a shell would. Skips `env A=b` before it.
pub fn program(cmd: &str) -> Option<PathBuf> {
    let mut rest = cmd;
    loop {
        let word = first_word(rest);
        let name = word.rsplit('/').next()?;
        if name != "env" && !name.contains('=') {
            break match word.contains('/') {
                true => Some(word.into()),
                false if word.is_empty() => None,
                false => std::env::split_paths(&std::env::var_os("PATH")?)
                    .map(|d| d.join(&word))
                    .find(|p| p.is_file()),
            };
        }
        rest = rest.trim_start().split_once(char::is_whitespace)?.1;
    }
}

fn with_hidden(text: &str, hidden: bool) -> String {
    let mut out = String::new();
    let mut main = false;
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            main = t == "[Desktop Entry]";
        }
        let key = t.split('=').next().unwrap_or("").trim();
        if main && matches!(key, "Hidden" | "X-GNOME-Autostart-enabled") {
            continue;
        }
        out.push_str(l);
        out.push('\n');
        if t == "[Desktop Entry]" {
            out.push_str(&format!("Hidden={hidden}\n"));
        }
    }
    out
}

/// Leaves the system file alone: the change goes to a copy in ~/.config/autostart.
pub fn set_startup(s: &Startup, enabled: bool) -> Res {
    let err = |e: io::Error| Failure::Message(e.to_string());
    let text = fs::read_to_string(&s.path).map_err(err)?;
    let dir = autostart_user_dir();
    fs::create_dir_all(&dir).map_err(err)?;
    let tmp = dir.join(format!(".{}.tmp", s.file));
    fs::write(&tmp, with_hidden(&text, !enabled)).map_err(err)?;
    fs::rename(&tmp, dir.join(&s.file)).map_err(err)
}

fn startup_icon(name: &str) -> Option<PathBuf> {
    if name.starts_with('/') {
        return Some(PathBuf::from(name)).filter(|p| p.exists());
    }
    if name.is_empty() {
        return None;
    }
    data_dirs().iter().find_map(|d| {
        [
            format!("icons/hicolor/48x48/apps/{name}.png"),
            format!("icons/hicolor/scalable/apps/{name}.svg"),
            format!("icons/breeze/apps/48/{name}.svg"),
            format!("pixmaps/{name}.png"),
            format!("pixmaps/{name}.svg"),
        ]
        .iter()
        .map(|p| d.join(p))
        .find(|p| p.exists())
    })
}

/// The distribution's name and the kernel release.
pub fn system_name() -> (String, String) {
    let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let name = release
        .lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map_or("Linux", |v| v.trim_matches('"'));
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    (name.to_string(), format!("Linux {}", kernel.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id_of(pid: u32) -> ProcId {
        let t = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        ProcId { pid: pid as i32, start: parse_stat(&t).unwrap().start }
    }

    #[test]
    fn signals_only_the_exact_process() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let id = id_of(child.id());
        // A stale identity (reused PID) must be left alone.
        signal(&[ProcId { start: id.start + 1, ..id }], libc::SIGKILL).unwrap();
        assert!(child.try_wait().unwrap().is_none());
        set_nice(&[id], 7).unwrap();
        // SAFETY: plain libc call; it changes only the child started here.
        let refused = unsafe { libc::setpriority(libc::PRIO_PROCESS, id.pid as u32, 0) } != 0;
        assert_eq!(normal_needs_password(&[id]), refused);
        set_nice(&[id], 7).unwrap();
        let t = fs::read_to_string(format!("/proc/{}/stat", id.pid)).unwrap();
        assert_eq!(t.rsplit_once(')').unwrap().1.split_whitespace().nth(16), Some("7"));
        signal(&[id], libc::SIGTERM).unwrap();
        assert!(!child.wait().unwrap().success());
    }

    /// Where each thread may run, its policy and its nice value, from `/proc`.
    fn state(id: ProcId) -> (String, String, String) {
        let status = fs::read_to_string(format!("/proc/{}/status", id.pid)).unwrap();
        let cpus = status.lines().find_map(|l| l.strip_prefix("Cpus_allowed_list:")).unwrap().trim().to_string();
        let stat = fs::read_to_string(format!("/proc/{}/stat", id.pid)).unwrap();
        let f: Vec<&str> = stat.rsplit_once(')').unwrap().1.split_whitespace().collect();
        (cpus, f[38].into(), f[16].into())
    }

    #[test]
    fn affinity_changes_and_reads_back() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let id = id_of(child.id());
        let (all, before) = affinity(id).unwrap();
        assert!(!before.is_empty() && before.iter().all(|c| all.contains(c)));
        let one: BTreeSet<usize> = before.iter().copied().take(1).collect();
        set_affinity(id, &one).unwrap();
        assert_eq!((affinity(id).unwrap().1, state(id).0), (one.clone(), one.first().unwrap().to_string()));
        assert!(affinity(ProcId { start: id.start + 1, ..id }).is_err(), "a reused PID");
        assert!(set_affinity(id, &BTreeSet::new()).is_err());
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(parse_cpus("0-2,8,10-11\n"), [0, 1, 2, 8, 10, 11]);
        assert_eq!(parse_cpus(""), [0; 0]);
    }

    /// The scripts that run as root, here without root, and the same changes made directly.
    #[test]
    fn realtime_and_back() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let id = id_of(child.id());
        let script = |work, value: &str, id: ProcId| {
            let out = Command::new("sh").args(thread_script(work, value, &[id])).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        script(ROOT_AFFINITY, "0", ProcId { start: id.start + 1, ..id });
        assert_eq!(state(id).0, state(id_of(std::process::id())).0, "another process is left alone");
        script(ROOT_AFFINITY, "0", id);
        assert_eq!(state(id).0, "0");
        script(ROOT_NICE, "3", id);
        assert_eq!((state(id).1, state(id).2), ("0".into(), "3".into()));
        // Few systems let users do this; the scripts are the same for root.
        if !realtime_needs_password(&[id]) {
            set_realtime(&[id]).unwrap();
            assert_eq!(state(id).1, "2");
            set_nice(&[id], 4).unwrap();
            assert_eq!((state(id).1, state(id).2), ("0".into(), "4".into()));
            script(ROOT_REALTIME, "1", id);
            assert_eq!(schedule(id.pid), Some((libc::SCHED_RR | libc::SCHED_RESET_ON_FORK, 1)));
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn ends_a_suspended_process() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let id = id_of(child.id());
        signal(&[id], libc::SIGSTOP).unwrap();
        signal(&[id], libc::SIGTERM).unwrap();
        for _ in 0..50 {
            if child.try_wait().unwrap().is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        child.kill().unwrap();
        panic!("still suspended");
    }

    #[test]
    fn first_word_understands_quotes() {
        assert_eq!(first_word("  sleep 5"), "sleep");
        assert_eq!(first_word("'/opt/my app/run' --x"), "/opt/my app/run");
        assert_eq!(first_word(r#"/opt/my\ app"/it's" y"#), "/opt/my app/it's");
        assert_eq!(first_word(" "), "");
    }

    #[test]
    fn a_search_sends_the_name_safely() {
        assert_eq!(search_address("a&b c/ə"), "https://duckduckgo.com/?q=a%26b%20c%2F%C9%99%20linux");
        assert_eq!(service_topic(r"systemd-fsck@dev-disk-by\x2duuid-1.service"), "systemd-fsck service");
        assert_eq!(service_topic(r"a\x2db.service"), "a-b service");
    }

    #[test]
    fn program_of_a_startup_command() {
        assert_eq!(program("env A=1 /opt/x/run --y"), Some("/opt/x/run".into()));
        assert!(program("sh -c 'a b'").is_some_and(|p| p.ends_with("sh") && p.is_absolute()));
        assert_eq!([program(""), program("nosuchprogram123"), program("env")], [None, None, None]);
    }

    /// The script that runs as root, here without root.
    #[test]
    fn root_script_reports_tasks_that_cannot_start() {
        let run = |cmd| Command::new("sh").args(["-c", AS_ROOT, "sh", cmd]).stderr(Stdio::null()).status().unwrap().code();
        assert_eq!(run("true"), Some(0));
        assert_eq!(run("false"), Some(0));
        assert_eq!(run("/etc/hostname"), Some(3));
        assert_eq!(run("nosuchprogram123"), Some(4));
    }

    #[test]
    fn hidden_flag_roundtrip() {
        let src = "[Desktop Entry]\nName=A\nX-GNOME-Autostart-enabled=false\n[Desktop Action q]\nHidden=x\n";
        let off = with_hidden(src, true);
        assert_eq!(parse_desktop(&off)["Hidden"], "true");
        let on = with_hidden(&off, false);
        assert_eq!(on.matches("Hidden=").count(), 2);
        assert_eq!(parse_desktop(&on)["Hidden"], "false");
        assert!(on.contains("[Desktop Action q]\nHidden=x"));
    }

    #[test]
    fn unit_files_add_only_unknown_startable_units() {
        let mut all = parse_services("Id=a.service\nLoadState=loaded\n", false);
        merge_unit_files(&mut all, "a.service enabled enabled\nb.service disabled -\nc@.service static -\nd.service alias -\n", false);
        assert_eq!(all.iter().map(|s| s.unit.as_str()).collect::<Vec<_>>(), ["a.service", "b.service"]);
    }

    #[test]
    fn services_parse() {
        let s = parse_services("Id=a.service\nLoadState=loaded\nMainPID=5\nDescription=x=y\n\nId=b.service\nLoadState=not-found\n", false);
        assert_eq!((s.len(), s[0].pid, s[0].desc.as_str()), (1, 5, "x=y"));
    }
}
