//! What startup apps cost while the computer starts: the Startup impact columns and the BIOS time.
//!
//! Linux doesn't measure this itself, but desktops such as KDE start these apps as systemd units,
//! whose control groups count processor time and disk traffic from their start. Those counters go
//! on for as long as an app runs, so they have to be read early: the "Measure startup apps"
//! setting has this program read them, without a window, during the first minute after signing in.

use crate::{
    lang::{tf, tr},
    apps::parse_desktop,
    desktop,
    ops::{self, Failure, Res, Startup},
    sampler::{Proc, read, read_num},
    settings,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

/// The argument that measures instead of opening the window. How many seconds may follow it.
pub const MEASURE: &str = "--measure-startup";

/// What counts as startup, from the moment an app starts.
const STARTUP: Duration = Duration::from_secs(60);

/// How much older than the measuring itself an app may be. The desktop starts them all at once.
const HEAD_START: Duration = Duration::from_secs(20);

const ENTRY: &str = "task-manager-startup.desktop";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    /// Processor time in microseconds.
    pub cpu: u64,
    /// Bytes read from and written to disks, unless nothing tells.
    pub disk: Option<u64>,
    /// Also holds what the app used later, so at startup it was this much or less.
    pub at_most: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Impact {
    Unknown,
    /// It doesn't start.
    None,
    Low,
    Medium,
    High,
}

impl Impact {
    /// The limits are those of Windows: a second or 3 MB, and 300 ms or 300 KB.
    pub fn new(enabled: bool, usage: Option<Usage>) -> Self {
        let Some(usage) = usage.filter(|_| enabled) else {
            return if enabled { Self::Unknown } else { Self::None };
        };
        let over = |cpu: u64, disk: u64| usage.cpu > cpu || usage.disk.is_some_and(|d| d > disk);
        if !over(300_000, 300 << 10) {
            Self::Low
        } else if usage.at_most {
            Self::Unknown
        } else if over(1_000_000, 3 << 20) {
            Self::High
        } else {
            Self::Medium
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Unknown => tr("Not measured"),
            Self::None => tr("None"),
            Self::Low => tr("Low"),
            Self::Medium => tr("Medium"),
            Self::High => tr("High"),
        }
    }
}

/// The systemd unit that the desktop starts an entry with.
#[derive(Debug, Default, PartialEq)]
struct Unit {
    id: String,
    /// The name of the startup entry's file.
    file: String,
    cgroup: String,
    /// Kept after it has ended, unlike the control group.
    cpu: Option<u64>,
    /// When it last started and ended, in microseconds since the system did. 0 for never.
    started: u64,
    ended: u64,
}

fn parse_units(text: &str) -> Vec<Unit> {
    text.split("\n\n")
        .filter_map(|block| {
            let kv: HashMap<_, _> = block.lines().filter_map(|l| l.split_once('=')).collect();
            let get = |k: &str| kv.get(k).copied().unwrap_or("");
            Some(Unit {
                id: get("Id").into(),
                // The unit may name the system's entry while the user's own copy is in effect.
                file: Path::new(get("SourcePath")).file_name()?.to_string_lossy().into_owned(),
                cgroup: get("ControlGroup").into(),
                cpu: get("CPUUsageNSec").parse::<u64>().ok().map(|ns| ns / 1000),
                started: get("InactiveExitTimestampMonotonic").parse().unwrap_or(0),
                ended: get("InactiveEnterTimestampMonotonic").parse().unwrap_or(0),
            })
        })
        .collect()
}

fn units() -> Vec<Unit> {
    let out = Command::new("systemctl")
        .args(["--user", "show", "app-*@autostart.service", "--all", "--no-pager"])
        .arg("--property=Id,SourcePath,ControlGroup,CPUUsageNSec,InactiveExitTimestampMonotonic,InactiveEnterTimestampMonotonic")
        .output();
    out.map(|o| parse_units(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
}

/// Microseconds on the clock that systemd uses for its units.
fn now() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a valid struct that outlives the call.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1000
}

/// Adds up the traffic on real disks. What goes through zram or a mapped device is either no
/// traffic at all or counted again for the disk under it.
fn parse_io(text: &str, is_disk: impl Fn(&str) -> bool) -> u64 {
    let of = |line: &str| -> Option<u64> {
        let (device, counts) = line.split_once(' ')?;
        let bytes = |c: &str| c.strip_prefix("rbytes=").or(c.strip_prefix("wbytes="))?.parse::<u64>().ok();
        is_disk(device).then(|| counts.split(' ').filter_map(bytes).sum())
    };
    text.lines().filter_map(of).sum()
}

/// What a control group has used so far.
fn usage_of(dir: &Path) -> Option<Usage> {
    let text = read(dir.join("cpu.stat"))?;
    let cpu = text.lines().find_map(|l| l.strip_prefix("usage_usec "))?.trim().parse().ok()?;
    let is_disk = |device: &str| Path::new(&format!("/sys/dev/block/{device}/device")).exists();
    Some(Usage { cpu, disk: read(dir.join("io.stat")).map(|t| parse_io(&t, is_disk)), at_most: false })
}

/// What a unit used by now, for apps that were not measured in time.
fn late_usage(unit: &Unit, now: u64) -> Option<Usage> {
    if unit.started == 0 {
        return None;
    }
    let end = if unit.ended > unit.started { unit.ended } else { now };
    let at_most = end.saturating_sub(unit.started) > STARTUP.as_micros() as u64;
    let live = Some(&unit.cgroup).filter(|g| !g.is_empty());
    let usage = live.and_then(|g| usage_of(Path::new(&format!("/sys/fs/cgroup{g}"))));
    let ended = || Some(Usage { cpu: unit.cpu?, ..Default::default() });
    Some(Usage { at_most, ..usage.or_else(ended)? })
}

fn file() -> PathBuf {
    settings::dir().join("startup-impact.json")
}

fn to_json(apps: &HashMap<String, Usage>) -> String {
    let apps: serde_json::Map<_, _> =
        apps.iter().map(|(file, u)| (file.clone(), json!({ "cpu": u.cpu, "disk": u.disk }))).collect();
    json!({ "apps": apps }).to_string()
}

/// What was measured last, by the name of the entry's file.
fn parse(text: &str) -> HashMap<String, Usage> {
    let v: Value = serde_json::from_str(text).unwrap_or_default();
    let usage = |v: &Value| Some(Usage { cpu: v["cpu"].as_u64()?, disk: v["disk"].as_u64(), at_most: false });
    v["apps"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), usage(v)?))).collect()
}

/// Fills in each app's unit and what it used while starting.
pub fn describe(apps: &mut [Startup]) {
    let (units, now) = (units(), now());
    let measured = parse(&fs::read_to_string(file()).unwrap_or_default());
    for app in apps {
        let unit = units.iter().find(|u| u.file == app.file);
        app.unit = unit.map(|u| u.id.as_str().into());
        app.usage = measured.get(&app.file).copied().or_else(|| late_usage(unit?, now));
    }
}

/// Runs without a window, from the entry that `set_measuring` writes. Reads the counters often, as
/// they are gone once an app has ended, and keeps the last ones.
pub fn measure(length: Option<&str>) -> io::Result<()> {
    let length = length.and_then(|s| s.parse().ok()).map_or(STARTUP, Duration::from_secs);
    let (begin, clock) = (now(), Instant::now());
    // SAFETY: a call without arguments.
    let me = unsafe { libc::getuid() };
    let slice = format!("/sys/fs/cgroup/user.slice/user-{me}.slice/user@{me}.service/app.slice");
    let mut seen: HashMap<String, Usage> = HashMap::new();
    loop {
        for dir in fs::read_dir(&slice).into_iter().flatten().flatten() {
            let name = dir.file_name().to_string_lossy().into_owned();
            if name.starts_with("app-") && name.ends_with("@autostart.service")
                && let Some(usage) = usage_of(&dir.path())
            {
                seen.insert(name, usage);
            }
        }
        if clock.elapsed() >= length {
            break;
        }
        std::thread::sleep(Duration::from_millis(500).min(length));
    }
    let apps = collect(units(), seen, begin);
    settings::write_private(&file(), &to_json(&apps))
}

fn collect(units: Vec<Unit>, mut seen: HashMap<String, Usage>, begin: u64) -> HashMap<String, Usage> {
    // One that ran long before holds more than its start.
    let in_time = |u: &Unit| u.started > 0 && u.started + HEAD_START.as_micros() as u64 >= begin;
    units
        .into_iter()
        .filter(in_time)
        .filter_map(|u| {
            let last = seen.remove(&u.id);
            // What ended between two readings is still in systemd's count.
            let ended = u.cpu.filter(|_| u.ended > u.started);
            let cpu = ended.max(last.map(|l| l.cpu)).or(u.cpu)?;
            Some((u.file, Usage { cpu, disk: last.and_then(|l| l.disk), at_most: false }))
        })
        .collect()
}

fn entry() -> PathBuf {
    ops::autostart_user_dir().join(ENTRY)
}

/// The line that starts this very program to measure.
fn exec() -> io::Result<String> {
    Ok(format!("{} {MEASURE}", desktop::exec(&desktop::program()?)))
}

/// Whether this program measures at the next sign-in. Startup apps can switch it off too.
pub fn measuring() -> bool {
    let Ok(text) = fs::read_to_string(entry()) else { return false };
    let d = parse_desktop(&text);
    d.get("Hidden") != Some(&"true") && exec().is_ok_and(|e| d.get("Exec") == Some(&e.as_str()))
}

pub fn set_measuring(on: bool) -> Res {
    let failed = |e: io::Error| Failure::Message(tf!("Couldn’t change your startup apps: {error}.", error = e));
    if !on {
        return match fs::remove_file(entry()) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(failed(e)),
            _ => Ok(()),
        };
    }
    let target = ["--user", "is-active", "--quiet", "xdg-desktop-autostart.target"];
    if !Command::new("systemctl").args(target).status().is_ok_and(|s| s.success()) {
        let why = tr("Your desktop doesn’t start apps through systemd, so what they use can’t be measured.");
        return Err(why.to_string().into());
    }
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=Task Manager startup measurement\n\
         Comment=Measures for a minute what startup apps use\nExec={}\nIcon=task-manager\nTerminal=false\n",
        exec().map_err(failed)?
    );
    fs::create_dir_all(ops::autostart_user_dir()).and_then(|()| fs::write(entry(), text)).map_err(failed)
}

/// Whether the app runs at this moment, no matter who started it.
pub fn is_running(app: &Startup, procs: &[Proc]) -> bool {
    let id = Path::new(&app.file).file_stem();
    procs.iter().filter(|p| p.own && !matches!(p.state, 'Z' | 'X')).any(|p| {
        let unit = p.service.as_ref().is_some_and(|(unit, own)| *own && app.unit.as_ref() == Some(unit));
        let entry = p.group.entry.as_ref().is_some_and(|e| e.file_stem() == id);
        // Many scripts share one interpreter, so the arguments have to be the same too.
        let program = p.exe.is_some() && p.exe == app.program && p.cmd.contains(&app.args);
        unit || entry || program
    })
}

/// What follows the program in a command, as a process would list it.
pub fn arguments(exec: &str) -> String {
    let before = |w: &&str| *w == "env" || w.ends_with("/env") || w.contains('=');
    let words = exec.split_whitespace().skip_while(before).skip(1);
    // `%U` and the like stand for files to open, of which there are none at startup.
    let words = words.filter(|w| !(w.len() == 2 && w.starts_with('%')));
    words.collect::<Vec<_>>().join(" ").replace(['"', '\''], "")
}

/// Seconds that the firmware took before it started the boot loader.
pub fn bios_time() -> Option<f32> {
    let acpi = read_num::<f32>("/sys/firmware/acpi/fpdt/boot/bootloader_launch_ns").map(|ns| ns / 1e9);
    let systemd = || {
        let names = "--property=FirmwareTimestampMonotonic,LoaderTimestampMonotonic";
        let out = Command::new("systemctl").args(["show", names]).output().ok()?;
        parse_bios(&String::from_utf8_lossy(&out.stdout))
    };
    acpi.filter(|s| *s > 0.).or_else(systemd)
}

/// Both times count back from the start of Linux.
fn parse_bios(text: &str) -> Option<f32> {
    let get = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')?.parse::<u64>().ok());
    let (firmware, loader) = (get("FirmwareTimestampMonotonic")?, get("LoaderTimestampMonotonic")?);
    (loader > 0 && firmware > loader).then(|| (firmware - loader) as f32 / 1e6)
}

/// A path without links, as Linux gives it for a running program.
pub fn real_program(exec: &str) -> Option<Arc<Path>> {
    Some(ops::program(exec)?.canonicalize().ok()?.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::proc;

    fn usage(ms: u64, kb: Option<u64>, at_most: bool) -> Option<Usage> {
        Some(Usage { cpu: ms * 1000, disk: kb.map(|n| n << 10), at_most })
    }

    #[test]
    fn impact_follows_time_and_disk() {
        let of = |ms, kb, at_most| Impact::new(true, usage(ms, kb, at_most));
        assert_eq!([of(20, Some(10), false), of(20, None, false), of(300, Some(300), false)], [Impact::Low; 3]);
        assert_eq!([of(301, Some(0), false), of(20, Some(1300), false)], [Impact::Medium; 2]);
        assert_eq!([of(1001, None, false), of(20, Some(4000), false)], [Impact::High; 2]);
        // A total from much later proves only that there was little.
        assert_eq!([of(200, Some(10), true), of(2000, Some(10), true)], [Impact::Low, Impact::Unknown]);
        assert_eq!([Impact::new(true, None), Impact::new(false, usage(9000, None, false))], [Impact::Unknown, Impact::None]);
    }

    const UNITS: &str = "Id=app-arch\\x2dtray@autostart.service\nSourcePath=/etc/xdg/autostart/arch-tray.desktop\nInactiveEnterTimestampMonotonic=0\n\
        InactiveExitTimestampMonotonic=22000000\nControlGroup=/none/x\nCPUUsageNSec=1238847000\n\n\
        Id=app-short@autostart.service\nSourcePath=/etc/xdg/autostart/short.desktop\nInactiveEnterTimestampMonotonic=22500000\n\
        InactiveExitTimestampMonotonic=22000000\nControlGroup=\nCPUUsageNSec=20207000\n\n\
        Id=app-never@autostart.service\nSourcePath=/etc/xdg/autostart/never.desktop\nInactiveEnterTimestampMonotonic=0\n\
        InactiveExitTimestampMonotonic=0\nControlGroup=\nCPUUsageNSec=[not set]\n\nId=app-gone@autostart.service\nSourcePath=\n";

    #[test]
    fn late_readings_say_so() {
        let units = parse_units(UNITS);
        assert_eq!(units.iter().map(|u| u.file.as_str()).collect::<Vec<_>>(), ["arch-tray.desktop", "short.desktop", "never.desktop"]);
        let late = |ix: usize, now| late_usage(&units[ix], now);
        assert_eq!(late(0, 30_000_000), Some(Usage { cpu: 1_238_847, disk: None, at_most: false }));
        assert!(late(0, 900_000_000).unwrap().at_most);
        assert_eq!(late(1, 900_000_000), Some(Usage { cpu: 20_207, disk: None, at_most: false }), "it ended early");
        assert_eq!(late(2, 900_000_000), None);
    }

    #[test]
    fn measuring_keeps_the_last_reading_of_each_app() {
        let seen = || HashMap::from([
            ("app-arch\\x2dtray@autostart.service".to_string(), Usage { cpu: 700_000, disk: Some(4096), at_most: false }),
            ("app-short@autostart.service".to_string(), Usage { cpu: 9_000, disk: Some(512), at_most: false }),
        ]);
        let apps = collect(parse_units(UNITS), seen(), 22_100_000);
        assert_eq!(apps["arch-tray.desktop"], Usage { cpu: 700_000, disk: Some(4096), at_most: false });
        assert_eq!(apps["short.desktop"], Usage { cpu: 20_207, disk: Some(512), at_most: false });
        assert_eq!((apps.len(), parse(&to_json(&apps))), (2, apps));
        assert!(collect(parse_units(UNITS), seen(), 900_000_000).is_empty(), "they ran long before");
        for text in ["", "[]", r#"{"apps":{"a":3,"b":{"disk":1}}}"#] {
            assert!(parse(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn only_real_disks_count() {
        let text = "259:0 rbytes=1286144 wbytes=856 rios=21 wios=0 dbytes=5 dios=0\n253:0 rbytes=4067328 wbytes=20836352 rios=993\n";
        assert_eq!(parse_io(text, |d| d == "259:0"), 1_287_000);
        assert_eq!(parse_io("259:0\n", |_| true), 0);
    }

    #[test]
    fn an_app_runs_whoever_started_it() {
        let app = Startup {
            file: "tea.desktop".into(),
            unit: Some("app-tea@autostart.service".into()),
            program: Some(Path::new("/usr/bin/python3").into()),
            args: arguments("env A=1 python3 '/opt/tea' --tray %U"),
            ..Default::default()
        };
        assert_eq!(app.args, "/opt/tea --tray");
        let with = |change: &dyn Fn(&mut Proc)| {
            let mut p = proc(10, "x", "x");
            change(&mut p);
            is_running(&app, &[p])
        };
        assert!(!with(&|_| {}));
        assert!(with(&|p| p.service = Some(("app-tea@autostart.service".into(), true))));
        assert!(!with(&|p| p.service = Some(("app-tea@autostart.service".into(), false))), "another user's");
        let program = |cmd: &str, own: bool| with(&|p| {
            (p.exe, p.cmd, p.own) = (Some(Path::new("/usr/bin/python3").into()), cmd.into(), own);
        });
        assert!(program("python3 /opt/tea --tray", true) && !program("python3 /opt/coffee", true));
        assert!(!program("python3 /opt/tea --tray", false));
        assert!(with(&|p| {
            let mut group = (*p.group).clone();
            group.entry = Some(Path::new("/usr/share/applications/tea.desktop").into());
            p.group = group.into();
        }));
    }

    #[test]
    fn firmware_time() {
        let of = |firmware, loader| parse_bios(&format!("FirmwareTimestampMonotonic={firmware}\nLoaderTimestampMonotonic={loader}\n"));
        assert_eq!(of(6_634_479, 3_093_035), Some(3.541444));
        assert_eq!([of(0, 0), of(5, 0), parse_bios("")], [None; 3]);
    }
}
