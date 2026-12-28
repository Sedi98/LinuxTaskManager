//! Measurements from `/proc` and `/sys`. Rates compare against the previous `sample()`.

use crate::{
    admin::{Helper, Io, parse_io},
    apps::{AppIndex, Group, service_of},
    devices::{self, Adapter, DiskUse, Modules, Wifi},
    gpu::{self, Cards, Gpu},
    history::Usage,
    packages,
    power::{self, Trend},
    resources::Held,
    windows::Window,
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read as _,
    os::unix::fs::{MetadataExt, OpenOptionsExt as _},
    path::Path,
    sync::Arc,
    time::Instant,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProcId {
    pub pid: i32,
    /// Start time in ticks; tells a process from a later one that reused its PID.
    pub start: u64,
}

#[derive(Clone)]
pub struct Proc {
    pub id: ProcId,
    pub ppid: i32,
    pub name: Arc<str>,
    pub cmd: Arc<str>,
    pub user: Arc<str>,
    pub state: char,
    pub cpu: f32,
    /// Processor time since it started.
    pub cpu_ms: u64,
    /// Its own part of the memory, without what it shares.
    pub mem: u64,
    /// All of its memory that is loaded, now and at most so far.
    pub working_set: u64,
    pub peak: u64,
    /// How the working set changed since the previous sample.
    pub delta: i64,
    /// Private memory it may write to, loaded or not.
    pub commit: u64,
    pub faults: u64,
    pub threads: u32,
    pub nice: i32,
    /// Runs before every task with a nice value.
    pub realtime: bool,
    /// `None` when the kernel hides it from this user.
    pub disk: Option<f64>,
    /// `None` without administrator rights.
    pub net: Option<f64>,
    /// Received and sent since the previous sample. Also needs those rights.
    pub net_bytes: Option<u64>,
    /// Since it started. `None` when the kernel hides it from this user.
    pub io: Option<Io>,
    pub handles: Option<u64>,
    pub session: Option<u32>,
    pub gpu: f32,
    /// The driver's name for the part of a GPU it uses most, while it uses any.
    pub gpu_engine: Option<Arc<str>>,
    /// The number of the GPU with that part, if there are several.
    pub gpu_card: Option<usize>,
    /// `None` when the kernel hides it from this user.
    pub gpu_mem: Option<u64>,
    /// Estimated watts, now and over the last minutes.
    pub power: f32,
    pub power_trend: f32,
    /// Belongs to the user who runs this program.
    pub own: bool,
    /// Runs with root's rights.
    pub elevated: bool,
    pub kernel: bool,
    pub arch: Option<&'static str>,
    /// Where its program is, if this user can tell.
    pub exe: Option<Arc<Path>>,
    /// The service that runs it, and whether that is one of this user's own.
    pub service: Option<(Arc<str>, bool)>,
    /// The package its program was installed from, once that is known.
    pub package: Option<Arc<str>>,
    /// What that package says it is.
    pub description: Option<Arc<str>>,
    /// The package of the app it belongs to, which may run on another one's program.
    pub app_package: Option<Arc<str>>,
    pub group: Arc<Group>,
}

#[derive(Clone, Default)]
pub struct Mem {
    pub total: u64,
    pub available: u64,
    pub free: u64,
    pub cached: u64,
    pub committed: u64,
    pub commit_limit: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub slab: u64,
    /// Changed, but not yet written to a disk.
    pub dirty: u64,
}

/// All of the memory, split into parts that don't overlap.
#[derive(Debug, PartialEq)]
pub struct Composition {
    pub in_use: u64,
    pub modified: u64,
    pub standby: u64,
    pub free: u64,
}

impl Mem {
    pub fn composition(&self) -> Composition {
        // The kernel keeps a reserve, so it can call less available than is free.
        let available = self.available.min(self.total);
        let free = self.free.min(available);
        let modified = self.dirty.min(available - free);
        Composition {
            in_use: self.total - available,
            modified,
            standby: available - free - modified,
            free,
        }
    }
}

#[derive(Clone, Default)]
pub struct Disk {
    pub name: String,
    pub model: String,
    pub ssd: bool,
    pub size: u64,
    pub active: f32,
    pub read: f64,
    pub write: f64,
    pub latency_ms: f64,
    pub usage: DiskUse,
}

#[derive(Clone, Default)]
pub struct Net {
    pub name: String,
    pub wifi: bool,
    pub up: bool,
    pub rx: f64,
    pub tx: f64,
    pub speed_mbit: Option<i64>,
    pub ipv4: String,
    pub ipv6: String,
    /// What the hardware is called, if that is known.
    pub model: String,
    pub dns: String,
    pub wireless: Option<Wifi>,
    pub totals: Totals,
}

/// What an adapter counted since Linux found it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub received: u64,
    pub sent: u64,
    pub packets_received: u64,
    pub packets_sent: u64,
    /// Meant for several computers. Only counted for what arrives.
    pub multicast: u64,
    pub errors: u64,
    pub dropped: u64,
}

impl Net {
    /// The share of the connection's speed in use, if that is known.
    pub fn utilization(&self) -> Option<f32> {
        let speed = self.speed_mbit.filter(|_| self.up)? as f64 * 1e6 / 8.;
        // A cable carries both directions at once; radio takes turns.
        let used = if self.wifi { self.rx + self.tx } else { self.rx.max(self.tx) };
        Some((used / speed * 100.).min(100.) as f32)
    }
}

#[derive(Clone, Default)]
pub struct CpuInfo {
    pub model: String,
    pub sockets: usize,
    pub cores: usize,
    pub logical: usize,
    /// `None` when neither the kernel nor the firmware tells.
    pub base_ghz: Option<f32>,
    pub max_ghz: f32,
    pub caches: Vec<(String, u64)>,
    pub virt: bool,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub procs: Vec<Proc>,
    pub cpu: f32,
    pub cores: Vec<f32>,
    /// The part of `cpu` and `cores` that Linux itself used.
    pub kernel: f32,
    pub kernel_cores: Vec<f32>,
    pub ghz: f32,
    pub temp: Option<f32>,
    pub threads: u64,
    pub handles: u64,
    pub uptime: u64,
    pub mem: Mem,
    pub disks: Vec<Disk>,
    pub nets: Vec<Net>,
    pub gpus: Vec<Gpu>,
    /// Processors for neural networks.
    pub npus: Vec<Gpu>,
    pub info: Arc<CpuInfo>,
    pub modules: Arc<Modules>,
    /// Whether every process could be read, not just this user's.
    pub complete: bool,
    /// Whether the connection to the internet has a data limit, if the system tells.
    pub metered: Option<bool>,
    /// What every app has used so far.
    pub history: Arc<Usage>,
    /// The power of each group over the last minutes, by its key. Includes processes that ended.
    pub power_trends: Arc<HashMap<Arc<str>, f32>>,
    /// The windows on the desktop, the one in front first. Empty where the desktop doesn't tell.
    pub windows: Arc<Vec<Window>>,
    /// What the root helper last saw other users' processes have open.
    pub held: Arc<Held>,
}

impl Snapshot {
    /// How busy the busiest disk is, in percent.
    pub fn disk_active(&self) -> f32 {
        self.disks.iter().map(|d| d.active).fold(0., f32::max)
    }

    /// Bytes a second that the connected adapters can carry together, if they tell.
    pub fn link_speed(&self) -> Option<f64> {
        let mbit: i64 = self.nets.iter().filter(|n| n.up).filter_map(|n| n.speed_mbit).sum();
        (mbit > 0).then_some(mbit as f64 * 1e6 / 8.)
    }
}

struct Cached {
    comm: String,
    /// Where the program is, if this user can tell.
    exe: Option<Arc<Path>>,
    name: Arc<str>,
    cmd: Arc<str>,
    group: Arc<Group>,
    service: Option<(Arc<str>, bool)>,
    session: Option<u32>,
    arch: Option<&'static str>,
    /// `None` when this user can't see its open files.
    drm_fds: Option<Vec<String>>,
    /// The highest working set known so far.
    peak: u64,
}

/// Processor time so far, in ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct CpuRaw {
    busy: u64,
    kernel: u64,
    total: u64,
}

#[derive(Clone, Copy, Default)]
struct DiskRaw {
    ios: u64,
    ms: u64,
    read: u64,
    write: u64,
    busy: u64,
}

pub struct Sampler {
    /// Reads what this user can't, once the password was given.
    pub helper: Option<Helper>,
    index: AppIndex,
    users: HashMap<u32, Arc<str>>,
    my_uid: u32,
    tick_hz: f64,
    page: u64,
    info: Arc<CpuInfo>,
    modules: Arc<Modules>,
    cards: Cards,
    last: Option<Instant>,
    n: u64,
    cache: HashMap<ProcId, Cached>,
    cpu_prev: Vec<CpuRaw>,
    /// Processor time, bytes on disks and working set.
    proc_prev: HashMap<ProcId, (u64, Option<u64>, u64)>,
    power: HashMap<ProcId, Trend>,
    group_power: HashMap<Arc<str>, Trend>,
    disk_prev: HashMap<String, DiskRaw>,
    net_prev: HashMap<String, (u64, u64)>,
    addrs: HashMap<String, (String, String)>,
    disk_uses: HashMap<String, DiskUse>,
    adapters: HashMap<String, Adapter>,
    metered: Option<bool>,
    held: Arc<Held>,
}

pub fn read(p: impl AsRef<Path>) -> Option<String> {
    fs::read(p).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

pub fn read_num<T: std::str::FromStr>(p: impl AsRef<Path>) -> Option<T> {
    read(p)?.trim().parse().ok()
}

pub fn dir_names(p: &str) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(p)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// Entries that stand for hardware: not loop, zram, docker or the like.
fn dir_names_with_device(dir: &str) -> Vec<String> {
    let mut names = dir_names(dir);
    names.retain(|name| Path::new(&format!("{dir}/{name}/device")).exists());
    names
}

pub struct Stat {
    comm: String,
    state: char,
    ppid: i32,
    cpu: u64,
    nice: i32,
    threads: u32,
    pub start: u64,
    faults: u64,
    realtime: bool,
}

/// `comm` may hold spaces and parentheses, so split at the last `)`.
pub fn parse_stat(s: &str) -> Option<Stat> {
    let (head, tail) = s.rsplit_once(')')?;
    let comm = head.split_once('(')?.1.to_string();
    let f: Vec<&str> = tail.split_whitespace().collect();
    let n = |i: usize| f.get(i).and_then(|v| v.parse::<i64>().ok());
    Some(Stat {
        comm,
        state: f.first()?.chars().next()?,
        ppid: n(1)? as i32,
        cpu: (n(11)? + n(12)?) as u64,
        nice: n(16)? as i32,
        threads: n(17)? as u32,
        start: n(19)? as u64,
        faults: (n(7)? + n(9)?) as u64,
        // First in, first out; round robin; deadline.
        realtime: matches!(n(38), Some(1 | 2 | 6)),
    })
}

fn size_kib(s: &str) -> u64 {
    let s = s.trim();
    let (num, mul) = match s.as_bytes().last() {
        Some(b'K') => (&s[..s.len() - 1], 1 << 10),
        Some(b'M') => (&s[..s.len() - 1], 1 << 20),
        _ => (s, 1),
    };
    num.parse::<u64>().unwrap_or(0) * mul
}

/// What processor a program file is made for.
fn architecture(file: &Path) -> Option<&'static str> {
    // Never waits, even if the path leads to something other than a program.
    let mut file = fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(file).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut head = [0; 20];
    file.read_exact(&mut head).ok()?;
    parse_elf(&head)
}

fn parse_elf(head: &[u8; 20]) -> Option<&'static str> {
    if !head.starts_with(b"\x7fELF") {
        return None;
    }
    let machine = [head[18], head[19]];
    let machine = if head[5] == 2 { u16::from_be_bytes(machine) } else { u16::from_le_bytes(machine) };
    Some(match (machine, head[4]) {
        (62, 1) => "x32",
        (62, _) => "x64",
        (3, _) => "x86",
        (183, _) => "ARM64",
        (40, _) => "ARM",
        (243, _) => "RISC-V",
        (21, _) => "POWER",
        (22, _) => "s390",
        (258, _) => "LoongArch",
        _ => return None,
    })
}

/// How many files, sockets and the like a process has open.
fn handles(dir: &str, kernel: bool) -> Option<u64> {
    let path = format!("{dir}/fd");
    // Since Linux 6.2 the folder's size is the count, for every process and without rights.
    match fs::metadata(&path) {
        Ok(m) if m.len() > 0 || kernel => Some(m.len()),
        _ => fs::read_dir(&path).ok().map(|files| files.count() as u64),
    }
}

fn cpu_info() -> CpuInfo {
    let text = read("/proc/cpuinfo").unwrap_or_default();
    let field = |k: &str| {
        text.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_once(':'))
            .map(|(_, v)| v.trim().to_string())
            .unwrap_or_default()
    };
    let flags = field("flags");
    let mut info = CpuInfo {
        model: field("model name"),
        virt: flags.split(' ').any(|f| f == "vmx" || f == "svm"),
        ..Default::default()
    };
    let (mut sockets, mut cores, mut seen) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut caches: HashMap<String, u64> = HashMap::new();
    for cpu in dir_names("/sys/devices/system/cpu") {
        if !cpu.strip_prefix("cpu").is_some_and(|n| n.parse::<u32>().is_ok()) {
            continue;
        }
        let base = format!("/sys/devices/system/cpu/{cpu}");
        let Some(pkg) = read(format!("{base}/topology/physical_package_id")) else { continue };
        info.logical += 1;
        cores.insert((pkg.clone(), read(format!("{base}/topology/core_id"))));
        sockets.insert(pkg);
        let max = read_num::<f32>(format!("{base}/cpufreq/cpuinfo_max_freq")).unwrap_or(0.) / 1e6;
        info.max_ghz = info.max_ghz.max(max);
        // Intel's driver tells it in kHz, the firmware of others in MHz.
        let own = |file: &str, unit: f32| {
            read_num::<f32>(format!("{base}/{file}")).map(|n| n / unit).filter(|n| *n > 0.)
        };
        let speed = own("cpufreq/base_frequency", 1e6).or_else(|| own("acpi_cppc/nominal_freq", 1e3));
        if speed > info.base_ghz {
            info.base_ghz = speed; // some cores are slower
        }
        for ix in dir_names(&format!("{base}/cache")) {
            let c = |f: &str| read(format!("{base}/cache/{ix}/{f}")).map(|s| s.trim().to_string());
            let (Some(level), Some(ty), Some(size), Some(shared)) =
                (c("level"), c("type"), c("size"), c("shared_cpu_list"))
            else {
                continue;
            };
            if seen.insert((level.clone(), ty, shared)) {
                *caches.entry(format!("L{level}")).or_default() += size_kib(&size);
            }
        }
    }
    info.sockets = sockets.len();
    info.cores = cores.len();
    info.caches = caches.into_iter().collect();
    info.caches.sort();
    info
}

impl Sampler {
    pub fn new() -> Self {
        let users = read("/etc/passwd")
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let mut f = l.split(':');
                let name = f.next()?;
                Some((f.nth(1)?.parse().ok()?, name.into()))
            })
            .collect();
        // SAFETY: libc calls without arguments to get wrong or side effects.
        let (uid, hz, page) = unsafe {
            (libc::getuid(), libc::sysconf(libc::_SC_CLK_TCK), libc::sysconf(libc::_SC_PAGESIZE))
        };
        Self {
            helper: None,
            index: AppIndex::load(),
            users,
            my_uid: uid,
            tick_hz: hz as f64,
            page: page as u64,
            info: Arc::new(cpu_info()),
            modules: Arc::new(devices::modules()),
            cards: Cards::default(),
            last: None,
            n: 0,
            cache: HashMap::new(),
            cpu_prev: Vec::new(),
            proc_prev: HashMap::new(),
            power: HashMap::new(),
            group_power: HashMap::new(),
            disk_prev: HashMap::new(),
            net_prev: HashMap::new(),
            addrs: HashMap::new(),
            disk_uses: HashMap::new(),
            adapters: HashMap::new(),
            metered: None,
            held: Default::default(),
        }
    }

    pub fn sample(&mut self) -> Snapshot {
        let now = Instant::now();
        // The first sample has nothing to compare with; every rate is 0.
        let dt = self.last.map_or(0., |t| (now - t).as_secs_f64());
        self.last = Some(now);
        let refresh = self.n.is_multiple_of(5);
        if self.n.is_multiple_of(10) {
            self.addrs = addresses();
            self.adapters = devices::adapters(&dir_names_with_device("/sys/class/net"), &self.adapters);
            self.metered = devices::metered();
            self.cards.update();
            self.disk_uses = devices::disks(&dir_names_with_device("/sys/block"));
        }
        self.n += 1;

        let mut s = Snapshot { info: self.info.clone(), modules: self.modules.clone(), metered: self.metered, ..Default::default() };
        self.cpu(&mut s);
        s.mem = memory();
        s.disks = self.disks(dt);
        s.nets = self.nets(dt);
        self.procs(&mut s, dt, refresh);
        s.uptime = read("/proc/uptime")
            .and_then(|t| t.split('.').next()?.parse().ok())
            .unwrap_or(0);
        s.handles = read("/proc/sys/fs/file-nr")
            .and_then(|t| t.split_whitespace().next()?.parse().ok())
            .unwrap_or(0);
        s.threads = s.procs.iter().map(|p| p.threads as u64).sum();
        s
    }

    fn cpu(&mut self, s: &mut Snapshot) {
        let text = read("/proc/stat").unwrap_or_default();
        let cur = parse_cpu(&text);
        let share = |part: fn(&CpuRaw) -> u64| {
            let mut all = cur.iter().enumerate().map(|(i, c)| {
                let Some(p) = self.cpu_prev.get(i) else { return 0. };
                let total = c.total.saturating_sub(p.total);
                if total == 0 { 0. } else { part(c).saturating_sub(part(p)) as f32 / total as f32 * 100. }
            });
            (all.next().unwrap_or(0.), all.collect())
        };
        (s.cpu, s.cores) = share(|c| c.busy);
        (s.kernel, s.kernel_cores) = share(|c| c.kernel);
        self.cpu_prev = cur;

        let freqs: Vec<f32> = (0..s.cores.len())
            .filter_map(|i| {
                read_num(format!("/sys/devices/system/cpu/cpu{i}/cpufreq/scaling_cur_freq"))
            })
            .collect();
        if !freqs.is_empty() {
            s.ghz = freqs.iter().sum::<f32>() / freqs.len() as f32 / 1e6;
        }
        s.temp = dir_names("/sys/class/hwmon").iter().find_map(|h| {
            let base = format!("/sys/class/hwmon/{h}");
            let name = read(format!("{base}/name"))?;
            matches!(name.trim(), "coretemp" | "k10temp" | "zenpower" | "cpu_thermal")
                .then(|| read_num::<f32>(format!("{base}/temp1_input")).map(|t| t / 1000.))?
        });
    }

    fn disks(&mut self, dt: f64) -> Vec<Disk> {
        let stats = read("/proc/diskstats").unwrap_or_default();
        let mut out = Vec::new();
        for l in stats.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            let Some(&name) = f.get(2) else { continue };
            let base = format!("/sys/block/{name}");
            if !Path::new(&base).join("device").exists() {
                continue; // partitions, loop, zram, dm
            }
            let n = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let c = DiskRaw {
                ios: n(3) + n(7),
                ms: n(6) + n(10),
                read: n(5) * 512,
                write: n(9) * 512,
                busy: n(12),
            };
            let p = self.disk_prev.insert(name.into(), c).unwrap_or(c);
            let rate = |a: u64, b: u64| if dt > 0. { a.saturating_sub(b) as f64 / dt } else { 0. };
            let ios = c.ios.saturating_sub(p.ios);
            out.push(Disk {
                name: name.into(),
                model: read(format!("{base}/device/model")).unwrap_or_default().trim().into(),
                ssd: read_num::<u8>(format!("{base}/queue/rotational")) == Some(0),
                size: read_num::<u64>(format!("{base}/size")).unwrap_or(0) * 512,
                active: (rate(c.busy, p.busy) / 10.).min(100.) as f32,
                read: rate(c.read, p.read),
                write: rate(c.write, p.write),
                latency_ms: if ios > 0 { c.ms.saturating_sub(p.ms) as f64 / ios as f64 } else { 0. },
                usage: self.disk_uses.get(name).cloned().unwrap_or_default(),
            });
        }
        out
    }

    fn nets(&mut self, dt: f64) -> Vec<Net> {
        let mut out = Vec::new();
        for name in dir_names("/sys/class/net") {
            let base = format!("/sys/class/net/{name}");
            if !Path::new(&base).join("device").exists() {
                continue; // lo, docker, veth
            }
            let count = |file: &str| read_num(format!("{base}/statistics/{file}")).unwrap_or(0u64);
            let c = (count("rx_bytes"), count("tx_bytes"));
            let p = self.net_prev.insert(name.clone(), c).unwrap_or(c);
            let rate = |a: u64, b: u64| if dt > 0. { a.saturating_sub(b) as f64 / dt } else { 0. };
            let (ipv4, ipv6) = self.addrs.get(&name).cloned().unwrap_or_default();
            let Adapter { model, dns, wifi: wireless } = self.adapters.get(&name).cloned().unwrap_or_default();
            out.push(Net {
                wifi: Path::new(&base).join("wireless").exists(),
                up: read(format!("{base}/operstate")).is_some_and(|s| s.trim() == "up"),
                rx: rate(c.0, p.0),
                tx: rate(c.1, p.1),
                speed_mbit: read_num::<i64>(format!("{base}/speed"))
                    .filter(|s| *s > 0)
                    .or_else(|| wireless.as_ref()?.speed_mbit),
                ipv4,
                ipv6,
                model,
                dns,
                wireless,
                totals: Totals {
                    received: c.0,
                    sent: c.1,
                    packets_received: count("rx_packets"),
                    packets_sent: count("tx_packets"),
                    multicast: count("multicast"),
                    errors: count("rx_errors") + count("tx_errors"),
                    dropped: count("rx_dropped") + count("tx_dropped"),
                },
                name,
            });
        }
        out
    }

    fn describe(&self, pid: i32, uid: u32, kernel: bool, comm: &str) -> Cached {
        let raw = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let raw = String::from_utf8_lossy(&raw);
        let argv0 = raw.split('\0').next().unwrap_or("");
        let base = argv0.rsplit('/').next().unwrap_or("");
        // comm is cut at 15 characters; prefer argv[0] when it is the longer form.
        let name: Arc<str> = if comm.len() >= 15 && base.starts_with(comm) {
            base.split(' ').next().unwrap_or(comm).into()
        } else {
            comm.into()
        };
        let cmd = raw.trim_end_matches('\0').replace('\0', " ");
        let cg = read(format!("/proc/{pid}/cgroup")).unwrap_or_default();
        let cg = cg.lines().find_map(|l| l.strip_prefix("0::")).unwrap_or("");
        let group = self.index.classify(cg, uid, self.my_uid, kernel, &name);
        let drm_fds = match self.cards.are_counted() {
            false => None,
            true if kernel => Some(Vec::new()),
            true => fs::read_dir(format!("/proc/{pid}/fd")).ok().map(|files| {
                files
                    .flatten()
                    .filter(|e| fs::read_link(e.path()).is_ok_and(|t| gpu::is_counted(&t.to_string_lossy())))
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            }),
        };
        // Linux hides where other users' programs are; services are started by their full path.
        // What runs in a container isn't among this system's packages.
        let exe = match fs::read_link(format!("/proc/{pid}/exe")) {
            _ if kernel || group.key.starts_with("docker:") => None,
            Ok(path) => {
                let path = path.to_string_lossy();
                // Set while an updated program still runs from its old file.
                Some(Path::new(path.trim_end_matches(" (deleted)")).into())
            }
            Err(_) => argv0.starts_with('/').then(|| Path::new(argv0).into()),
        };
        Cached {
            comm: comm.into(),
            exe,
            name,
            cmd: if cmd.is_empty() { format!("[{comm}]").into() } else { cmd.into() },
            group: Arc::new(group),
            service: service_of(cg, self.my_uid),
            // The highest number stands for none.
            session: read_num(format!("/proc/{pid}/sessionid")).filter(|n| *n != u32::MAX),
            arch: None,
            drm_fds,
            peak: 0, // read by `procs`
        }
    }

    fn procs(&mut self, s: &mut Snapshot, dt: f64, refresh: bool) {
        let ncpu = s.cores.len().max(1) as f64;
        let mut prev = HashMap::with_capacity(self.proc_prev.len());
        let mut cache = HashMap::with_capacity(self.cache.len());
        let mut all = self.helper.as_mut().and_then(|h| h.read());
        match all.as_mut().map(|all| all.held.take()) {
            Some(Some(held)) => self.held = Arc::new(held),
            Some(None) => {}
            None => self.held = Default::default(),
        }
        s.held = self.held.clone();
        if all.is_none() {
            self.helper = None; // it is gone; go on with what this user can see
        }
        s.complete = all.is_some();
        let mut round = self.cards.start(dt);

        for e in fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else {
                continue;
            };
            let dir = format!("/proc/{pid}");
            // Processes that end while being read are skipped.
            let Some(st) = read(format!("{dir}/stat")).and_then(|t| parse_stat(&t)) else {
                continue;
            };
            let Ok(uid) = fs::metadata(&dir).map(|m| m.uid()) else { continue };
            let id = ProcId { pid, start: st.start };
            let kernel = pid == 2 || st.ppid == 2;
            let mut info = match self.cache.remove(&id) {
                Some(c) if !refresh && c.comm == st.comm => c,
                old => {
                    let mut new = self.describe(pid, uid, kernel, &st.comm);
                    new.arch = match &old {
                        Some(old) if old.exe == new.exe => old.arch,
                        _ if kernel => None,
                        // The link works in a sandbox too, but only for this user's processes.
                        _ => architecture(Path::new(&format!("{dir}/exe")))
                            .or_else(|| architecture(new.exe.as_ref()?)),
                    };
                    if let Some(old) = old
                        && old.group == new.group
                    {
                        new.group = old.group;
                    }
                    // Its file is costly to read, so only as often as the rest of this. It replaces what
                    // was known: a new program in the same process starts counting again.
                    if !kernel {
                        new.peak = read(format!("{dir}/status")).and_then(|t| parse_peak(&t)).unwrap_or(0);
                    }
                    new
                }
            };
            // Total, loaded, shared, code, nothing, data and stack; in pages.
            let sizes: Vec<u64> = read(format!("{dir}/statm"))
                .unwrap_or_default()
                .split_whitespace()
                .map(|v| v.parse::<u64>().unwrap_or(0) * self.page)
                .collect();
            let size = |ix: usize| sizes.get(ix).copied().unwrap_or(0);
            let working_set = size(1);
            // Between readings the working set can pass what was read. The kernel also updates the
            // peak a little later.
            info.peak = info.peak.max(working_set);
            let io = match &all {
                Some(all) => all.io.get(&id).copied(),
                None => read(format!("{dir}/io")).map(|t| parse_io(&t)),
            };
            let network = all.as_ref().and_then(|a| a.network.as_ref());
            let net_bytes = network.map(|network| network.get(&pid).copied().unwrap_or(0));
            let net = net_bytes.map(|bytes| if dt > 0. { bytes as f64 / dt } else { 0. });
            let (mut cpu, mut disk, mut delta) = (0., io.map(|_| 0.), 0);
            if dt > 0.
                && let Some((pc, pdisk, pset)) = self.proc_prev.get(&id)
            {
                cpu = st.cpu.saturating_sub(*pc) as f64 / self.tick_hz / dt / ncpu * 100.;
                if let (Some(a), Some(b)) = (io, pdisk) {
                    disk = Some(a.disk.saturating_sub(*b) as f64 / dt);
                }
                delta = working_set as i64 - *pset as i64;
            }
            prev.insert(id, (st.cpu, io.map(|io| io.disk), working_set));

            let texts: Option<Vec<String>> = match &all {
                Some(all) => Some(all.gpu.get(&pid).cloned().unwrap_or_default()),
                None => info.drm_fds.as_ref().map(|files| {
                    files.iter().filter_map(|fd| read(format!("{dir}/fdinfo/{fd}"))).collect()
                }),
            };
            let gpu = self.cards.add(&mut round, pid, texts.as_deref());
            s.procs.push(Proc {
                id,
                ppid: st.ppid,
                name: info.name.clone(),
                cmd: info.cmd.clone(),
                user: self.users.get(&uid).cloned().unwrap_or_else(|| uid.to_string().into()),
                state: st.state,
                cpu: cpu.min(100.) as f32,
                cpu_ms: (st.cpu as f64 * 1000. / self.tick_hz) as u64,
                mem: working_set.saturating_sub(size(2)),
                working_set,
                peak: info.peak,
                delta,
                commit: size(5),
                faults: st.faults,
                threads: st.threads,
                nice: st.nice,
                realtime: st.realtime,
                disk,
                net,
                net_bytes,
                io,
                handles: handles(&dir, kernel),
                session: info.session,
                gpu: gpu.usage,
                gpu_engine: gpu.engine,
                gpu_card: gpu.card,
                gpu_mem: gpu.memory,
                power: 0.,
                power_trend: 0.,
                own: uid == self.my_uid,
                elevated: uid == 0,
                kernel,
                arch: info.arch,
                exe: info.exe.clone(),
                service: info.service.clone(),
                package: None,
                description: None,
                app_package: None,
                group: info.group.clone(),
            });
            cache.insert(id, info);
        }
        self.proc_prev = prev;
        self.cache = cache;
        self.find_packages(&mut s.procs);
        self.estimate_power(s, dt);
        (s.gpus, s.npus) = self.cards.finish(round, s.complete);
    }
}

impl Sampler {
    fn estimate_power(&mut self, s: &mut Snapshot, dt: f64) {
        let (processors, mut power) = (s.cores.len().max(1), HashMap::with_capacity(s.procs.len()));
        let mut groups: HashMap<Arc<str>, f32> = HashMap::new();
        for p in &mut s.procs {
            p.power = power::estimate(p.cpu, processors, p.gpu, p.disk.unwrap_or(0.));
            let mut trend = self.power.remove(&p.id).unwrap_or_default();
            trend.add(p.power, dt);
            p.power_trend = trend.value();
            power.insert(p.id, trend);
            *groups.entry(p.group.key.clone()).or_default() += p.power;
        }
        self.power = power;
        // Adding up its processes would forget those that ended, such as the steps of a build.
        self.group_power.retain(|key, _| groups.contains_key(key));
        let mut trends = HashMap::with_capacity(groups.len());
        for (key, watts) in groups {
            let trend = self.group_power.entry(key.clone()).or_default();
            trend.add(watts, dt);
            trends.insert(key, trend.value());
        }
        s.power_trends = trends.into();
    }

    /// Fills in the packages known by now and has the others looked up for a later sample.
    fn find_packages(&self, procs: &mut [Proc]) {
        let mut missing: HashSet<Arc<Path>> = HashSet::new();
        packages::with_known(|known| {
            let mut get = |file: Option<&Arc<Path>>| {
                let file = file?;
                known.get(file).cloned().unwrap_or_else(|| {
                    missing.insert(file.clone());
                    None
                })
            };
            for p in procs {
                let (own, app) = (get(p.exe.as_ref()), get(p.group.entry.as_ref()));
                // A terminal's description says nothing about the programs started in it.
                let app_too = app.as_ref().filter(|_| p.exe.as_deref().is_some_and(is_bundled));
                p.description = own.iter().chain(app_too).find_map(|package| package.summary.clone());
                p.package = own.map(|package| package.name);
                p.app_package = app.map(|package| package.name);
            }
        });
        packages::find_later(missing.into_iter().collect());
    }
}

/// Whether a program is inside a Flatpak or Snap, which only the app's entry describes.
fn is_bundled(exe: &Path) -> bool {
    exe.starts_with("/app") || exe.starts_with("/snap")
}

/// The highest working set so far, from the text of `/proc/PID/status`.
fn parse_peak(text: &str) -> Option<u64> {
    let line = text.lines().find_map(|l| l.strip_prefix("VmHWM:"))?;
    Some(line.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
}

/// The whole processor, then each logical one, from the text of `/proc/stat`.
fn parse_cpu(text: &str) -> Vec<CpuRaw> {
    text.lines()
        .take_while(|l| l.starts_with("cpu"))
        .map(|l| {
            // User, nice, system, idle, waiting, interrupts, soft interrupts, stolen.
            let v: Vec<u64> =
                l.split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect();
            let sum = |parts: &[usize]| parts.iter().filter_map(|ix| v.get(*ix)).sum::<u64>();
            let total: u64 = v.iter().sum();
            CpuRaw { busy: total - sum(&[3, 4]), kernel: sum(&[2, 5, 6]), total }
        })
        .collect()
}

fn memory() -> Mem {
    let text = read("/proc/meminfo").unwrap_or_default();
    let kv: HashMap<&str, u64> = text
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter_map(|(k, v)| Some((k, v.split_whitespace().next()?.parse::<u64>().ok()? * 1024)))
        .collect();
    let g = |k: &str| kv.get(k).copied().unwrap_or(0);
    Mem {
        total: g("MemTotal"),
        available: g("MemAvailable"),
        free: g("MemFree"),
        cached: g("Cached") + g("Buffers") + g("SReclaimable"),
        committed: g("Committed_AS"),
        commit_limit: g("CommitLimit"),
        swap_total: g("SwapTotal"),
        swap_used: g("SwapTotal").saturating_sub(g("SwapFree")),
        slab: g("Slab"),
        dirty: g("Dirty") + g("Writeback"),
    }
}

fn addresses() -> HashMap<String, (String, String)> {
    let parse = || -> Option<serde_json::Value> {
        let out = std::process::Command::new("ip").args(["-j", "addr"]).output().ok()?;
        serde_json::from_slice(&out.stdout).ok()
    };
    let mut map = HashMap::new();
    for l in parse().as_ref().and_then(|v| v.as_array()).into_iter().flatten() {
        let find = |family: &str| {
            l["addr_info"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|a| a["family"] == family)
                .and_then(|a| a["local"].as_str())
                .unwrap_or("")
                .to_string()
        };
        if let Some(name) = l["ifname"].as_str() {
            map.insert(name.to_string(), (find("inet"), find("inet6")));
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_with_parens_in_name() {
        let s = parse_stat("7 (a) (b c) S 1 7 7 0 -1 0 0 0 0 0 30 12 0 0 20 5 3 0 999 1 1").unwrap();
        assert_eq!((s.comm.as_str(), s.state, s.ppid), ("a) (b c", 'S', 1));
        assert_eq!((s.cpu, s.nice, s.threads, s.start), (42, 5, 3, 999));
        assert!(!s.realtime);
        let zeros = |n| "0 ".repeat(n);
        let s = parse_stat(&format!("7 (a) S 1 7 7 0 -1 0 11 0 2 0 30 12 0 0 20 0 1 0 999 {}2", zeros(18)));
        assert!(s.is_some_and(|s| s.realtime && s.faults == 13));
    }

    #[test]
    fn programs_tell_their_processor() {
        let head = |class: u8, order: u8, machine: [u8; 2]| {
            let mut head = [0; 20];
            head[..6].copy_from_slice(&[0x7f, b'E', b'L', b'F', class, order]);
            head[18..].copy_from_slice(&machine);
            parse_elf(&head)
        };
        assert_eq!([head(2, 1, [62, 0]), head(1, 1, [3, 0]), head(2, 2, [0, 22])], [Some("x64"), Some("x86"), Some("s390")]);
        assert_eq!((parse_elf(&[b'#'; 20]), architecture(Path::new("/dev/null"))), (None, None));
    }

    #[test]
    fn only_bundled_programs_take_the_description_of_their_app() {
        let of = |exe: &str| is_bundled(Path::new(exe));
        assert_eq!([of("/app/bin/gimp"), of("/snap/code/1/code"), of("/home/ada/apple"), of("/usr/bin/vim")], [true, true, false, false]);
    }

    #[test]
    fn use_of_a_connection() {
        let mut net = Net { up: true, rx: 5e6, tx: 2.5e6, speed_mbit: Some(100), ..Default::default() };
        assert_eq!(net.utilization(), Some(40.));
        net.wifi = true;
        assert_eq!(net.utilization(), Some(60.));
        net.speed_mbit = None;
        assert_eq!(net.utilization(), None);
    }

    #[test]
    fn kernel_time_is_part_of_the_busy_time() {
        let cpu = parse_cpu("cpu 10 1 20 100 5 3 4 7 9 9\ncpu0 1 0 2 3\nintr 5\n");
        assert_eq!(cpu, [CpuRaw { busy: 45, kernel: 27, total: 150 }, CpuRaw { busy: 3, kernel: 2, total: 6 }]);
    }

    #[test]
    fn memory_parts_add_up() {
        let of = |available, free, dirty| {
            let c = Mem { total: 100, available, free, dirty, ..Default::default() }.composition();
            assert_eq!(c.in_use + c.modified + c.standby + c.free, 100);
            [c.in_use, c.modified, c.standby, c.free]
        };
        assert_eq!(of(70, 40, 10), [30, 10, 20, 40]);
        assert_eq!(of(20, 30, 10), [80, 0, 0, 20]);
        assert_eq!(of(50, 40, 90), [50, 10, 0, 40]);
    }

    /// On the real system: this test burns CPU and must see itself.
    #[test]
    fn live_sample_sees_own_load() {
        let mut s = Sampler::new();
        s.sample();
        let t = Instant::now();
        while t.elapsed().as_millis() < 600 {
            std::hint::black_box(0);
        }
        let t = Instant::now();
        let snap = s.sample();
        eprintln!("sample: {:?}, {} processes", t.elapsed(), snap.procs.len());
        let me = snap.procs.iter().find(|p| p.id.pid == std::process::id() as i32).unwrap();
        let one_core = 100. / snap.cores.len() as f32;
        assert!(me.cpu > one_core * 0.6, "cpu={} core={one_core}", me.cpu);
        assert!(snap.mem.total > snap.mem.available && snap.cpu > 0.);
        assert!(snap.kernel <= snap.cpu && snap.kernel_cores.len() == snap.cores.len());
        assert!(!me.kernel && me.disk.is_some() && me.own);
        assert!(me.power > 3. && me.power_trend > 3. && snap.power_trends[&me.group.key] >= me.power_trend * 0.9);
        assert!(me.peak >= me.working_set && me.working_set >= me.mem && me.commit > 0 && me.faults > 0);
        assert!(me.io.is_some_and(|io| io.reads > 0 && io.read_bytes > 0));
        // Other tests open and close files meanwhile.
        assert!(me.handles.is_some_and(|n| (3..5000).contains(&n)), "{:?}", me.handles);
        assert!(me.arch.is_some() && !me.realtime);
    }
}
