//! Graphics cards and neural processors (NPUs): which there are, how busy they are and with whose work.
//! Linux's drivers count for every program that has a device open (`fdinfo`), NVIDIA's own driver
//! answers through its library.

use crate::{
    lang::tf,
    nvidia::{self, Reading, Rest},
    sampler::{dir_names, read, read_num},
};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    sync::Arc,
    time::{Duration, Instant},
};

/// A graphics card or an NPU at one moment.
#[derive(Clone, Default)]
pub struct Gpu {
    pub name: String,
    pub driver: String,
    /// The version of the kernel's driver.
    pub version: String,
    /// Where it is connected: "0000:01:00.0" on PCI. Tells it from the others.
    pub location: String,
    /// `None` for one without a sensor of its own, such as those inside a processor.
    pub temp: Option<f32>,
    /// `None` when nothing tells.
    pub usage: Option<f32>,
    pub engines: Vec<(String, f32)>,
    /// Memory of its own, if it has any.
    pub dedicated: Option<GpuMemory>,
    /// The part of the computer's memory that it uses. NVIDIA's driver doesn't tell.
    pub shared: Option<GpuMemory>,
    pub freq_mhz: Option<u32>,
    /// Switched off by Linux until a program needs it.
    pub asleep: bool,
    /// Whether the figures cover all programs, not only those this user has access to.
    pub everyone: bool,
}

impl Gpu {
    /// Whether NVIDIA's own driver runs it.
    pub fn is_nvidia(&self) -> bool {
        self.driver == NVIDIA
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuMemory {
    pub used: u64,
    /// `None` when the driver doesn't tell.
    pub total: Option<u64>,
}

/// What one process uses of all graphics cards.
#[derive(Debug, Default, PartialEq)]
pub struct ProcGpu {
    pub usage: f32,
    /// The part it uses most, by the driver's name for it.
    pub engine: Option<Arc<str>>,
    /// The number of the card with that part, if there are several.
    pub card: Option<usize>,
    /// `None` when its use is hidden from this user.
    pub memory: Option<u64>,
}

const NVIDIA: &str = "nvidia";

/// NPUs that tell how busy they are. Others would be a card without any figure.
const NPUS: [&str; 2] = ["intel_vpu", "amdxdna"];

/// Whether an open file is a graphics card or an NPU, and so has counters.
pub fn is_counted(target: &str) -> bool {
    target.starts_with("/dev/dri/") || target.starts_with("/dev/accel/")
}

/// "0000:03:00.1" in words. The parts are hexadecimal.
pub fn pci_location(slot: &str) -> Option<String> {
    let (rest, function) = slot.rsplit_once('.')?;
    let mut parts = rest.split(':').map(|part| u32::from_str_radix(part, 16));
    let (domain, bus, device) = (parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?);
    let function = u32::from_str_radix(function, 16).ok()?;
    Some(match domain {
        0 => tf!("PCI bus {bus}, device {device}, function {function}", bus, device, function),
        _ => tf!("PCI domain {domain}, bus {bus}, device {device}, function {function}", domain, bus, device, function),
    })
}

/// The first temperature of a device. Its sensors aren't always counted from 1.
fn temperature(device: &str) -> Option<f32> {
    dir_names(&format!("{device}/hwmon")).iter().find_map(|sensors| {
        let base = format!("{device}/hwmon/{sensors}");
        let mut files = dir_names(&base);
        files.retain(|f| f.starts_with("temp") && f.ends_with("_input"));
        files.iter().find_map(|f| read_num::<f32>(format!("{base}/{f}"))).map(|t| t / 1000.)
    })
}

/// Where Linux describes devices. The checks have cards that this computer lacks.
fn sys() -> String {
    #[cfg(feature = "driver")]
    if let Ok(folder) = std::env::var("TASK_MANAGER_SYS") {
        return folder;
    }
    "/sys".into()
}

/// What doesn't change about a card, and what has to be remembered about it.
#[derive(Default)]
struct Card {
    name: String,
    driver: String,
    version: String,
    location: String,
    /// The folder of its device in sysfs, and that of its graphics part.
    device: String,
    drm: String,
    /// Engines seen so far. Some drivers leave out those without work.
    engines: BTreeSet<String>,
    /// Whether it was seen to have memory of its own.
    dedicated: bool,
    /// How much memory an NVIDIA card has, for when it sleeps.
    size: Option<u64>,
    /// Reading how busy an AMD card is keeps it awake too.
    rest: Rest,
    temp: Option<f32>,
    /// The time an Intel NPU has worked, when that was read, and how busy it was before that.
    worked: Option<(u64, Instant, f32)>,
}

impl Card {
    /// `None` for a folder that isn't of a device, or has no driver.
    fn new(sys: &str, drm: &str, device: &str) -> Option<Self> {
        let driver = fs::read_link(format!("{device}/driver")).ok()?.file_name()?.to_str()?.to_string();
        let location = fs::canonicalize(device).ok()?.file_name()?.to_str()?.to_string();
        // Drivers that come with Linux mostly have no version of their own.
        let version = read(format!("{sys}/module/{driver}/version"))
            .or_else(|| Some(format!("Linux {}", read("/proc/sys/kernel/osrelease")?)))
            .unwrap_or_default();
        Some(Self {
            version: version.trim().into(),
            driver,
            location,
            device: device.into(),
            drm: drm.into(),
            ..Default::default()
        })
    }

    /// Asks for the name, which takes longer than the rest.
    fn named(mut self) -> Self {
        let out = std::process::Command::new("lspci").args(["-s", &self.location]).output();
        let text = out.map(|out| String::from_utf8_lossy(&out.stdout).into_owned()).unwrap_or_default();
        self.name = text.split_once(": ").map_or(self.driver.clone(), |(_, name)| name.trim().into());
        self
    }

    fn is_nvidia(&self) -> bool {
        self.driver == NVIDIA
    }

    fn power(&self, file: &str) -> Option<String> {
        Some(read(format!("{}/power/{file}", self.device))?.trim().into())
    }

    /// Reading more of a sleeping card would wake it up.
    fn is_asleep(&self) -> bool {
        self.power("runtime_status").as_deref() == Some("suspended")
    }

    /// Whether Linux switches it off while nothing uses it.
    fn can_sleep(&self) -> bool {
        self.power("control").as_deref() == Some("auto")
    }

    /// How busy the driver says the whole card is. An idle one that may switch off is left alone for a
    /// while, unless its clients' counters, which are free to read, show that it works.
    fn busy(&mut self, clients: Option<f32>, now: Instant) -> Option<f32> {
        let can_sleep = self.can_sleep();
        if can_sleep && !self.rest.is_over(now) && clients.unwrap_or(0.) == 0. {
            return clients;
        }
        self.temp = temperature(&self.device);
        let usage = read_num(format!("{}/gpu_busy_percent", self.device)).or(clients);
        if can_sleep {
            self.rest.saw(usage.unwrap_or(0.) == 0., now);
        }
        usage
    }

    /// How busy an Intel NPU is. Its driver asks not to be read more than once a second.
    fn worked(&mut self, now: Instant) -> Option<f32> {
        let recent = self.worked.filter(|(_, at, _)| now - *at < Duration::from_millis(900));
        if let Some((_, _, usage)) = recent {
            return Some(usage);
        }
        let time = read_num::<u64>(format!("{}/npu_busy_time_us", self.device))?;
        let usage = self.worked.map_or(0., |(before, at, _)| {
            (time.saturating_sub(before) as f64 / (now - at).as_micros().max(1) as f64 * 100.).min(100.) as f32
        });
        self.worked = Some((time, now, usage));
        Some(usage)
    }
}

/// The devices there are, as their graphics part and their folder in sysfs.
fn folders(sys: &str) -> (Vec<[String; 2]>, Vec<[String; 2]>) {
    let numbered = |class: &str, prefix: &str| {
        let names = dir_names(&format!("{sys}/class/{class}")).into_iter();
        let own = names.filter(|n| n.strip_prefix(prefix).is_some_and(|n| n.parse::<u32>().is_ok()));
        own.map(|n| format!("{sys}/class/{class}/{n}")).map(|drm| [drm.clone(), format!("{drm}/device")]).collect::<Vec<_>>()
    };
    let mut gpus = numbered("drm", "card");
    // Outputs that can't draw have none: remote consoles, USB displays, the firmware's screen.
    gpus.retain(|[_, device]| dir_names(&format!("{device}/drm")).iter().any(|n| n.starts_with("renderD")));
    // The part of NVIDIA's driver that tells Linux about the card isn't always loaded.
    let drivers = format!("{sys}/bus/pci/drivers/{NVIDIA}");
    let slots = dir_names(&drivers).into_iter().filter(|n| n.contains(':'));
    gpus.extend(slots.map(|n| [String::new(), format!("{drivers}/{n}")]));
    (gpus, numbered("accel", "accel"))
}

/// Keeps what is known about cards that are still there and finds out about new ones.
fn describe(sys: &str, found: &[[String; 2]], mut known: Vec<Card>, npu: bool) -> Vec<Card> {
    let mut cards: Vec<Card> = Vec::new();
    for [drm, device] in found {
        let Some(card) = Card::new(sys, drm, device) else { continue };
        if cards.iter().any(|c| c.location == card.location) || npu && !NPUS.contains(&card.driver.as_str()) {
            continue;
        }
        let old = known.iter().position(|c| (&c.location, &c.driver) == (&card.location, &card.driver));
        cards.push(old.map_or_else(|| card.named(), |ix| known.swap_remove(ix)));
    }
    // The numbers Linux gives them can differ at every start.
    cards.sort_by(|a, b| a.location.cmp(&b.location));
    cards
}

/// All cards, and what is needed to compare with the previous sample.
#[derive(Default)]
pub struct Cards {
    found: (Vec<[String; 2]>, Vec<[String; 2]>),
    gpus: Vec<Card>,
    npus: Vec<Card>,
    library: nvidia::Library,
    /// By card, client and engine.
    previous: HashMap<(String, String), Engine>,
}

/// What the processes read so far in this sample use of one card.
#[derive(Default)]
struct Sum {
    engines: HashMap<String, f32>,
    /// `None` as long as nothing told of memory on the card.
    dedicated: Option<u64>,
    shared: u64,
}

/// One sample while it is being made.
pub struct Round {
    seconds: f64,
    now: HashMap<(String, String), Engine>,
    clients: HashSet<String>,
    gpus: Vec<Sum>,
    npus: Vec<Sum>,
    /// What NVIDIA's library says, by the number of the card. A sleeping card has nothing to say.
    nvidia: HashMap<usize, Option<Reading>>,
}

impl Cards {
    /// Looks for cards that were connected or removed.
    pub fn update(&mut self) {
        self.update_from(&sys());
    }

    fn update_from(&mut self, sys: &str) {
        let found = folders(sys);
        if found != self.found {
            self.gpus = describe(sys, &found.0, std::mem::take(&mut self.gpus), false);
            self.npus = describe(sys, &found.1, std::mem::take(&mut self.npus), true);
            self.found = found;
        }
    }

    /// Whether any device's counters are among the open files of processes.
    pub fn are_counted(&self) -> bool {
        !self.npus.is_empty() || self.gpus.iter().any(|c| !c.is_nvidia())
    }

    pub fn start(&mut self, seconds: f64) -> Round {
        let mut nvidia = HashMap::new();
        let mut awake = Vec::new();
        for (ix, card) in self.gpus.iter().enumerate().filter(|(_, c)| c.is_nvidia() && !c.is_asleep()) {
            nvidia.insert(ix, self.library.read(&card.location, card.can_sleep()));
            awake.push(card.location.as_str());
        }
        self.library.release(&awake);
        Round {
            seconds,
            now: HashMap::new(),
            clients: HashSet::new(),
            gpus: self.gpus.iter().map(|_| Sum::default()).collect(),
            npus: self.npus.iter().map(|_| Sum::default()).collect(),
            nvidia,
        }
    }

    /// Adds a process, from the texts of its open devices. `None` if those are hidden from this user.
    pub fn add(&self, round: &mut Round, pid: i32, texts: Option<&[String]>) -> ProcGpu {
        let (mut memory, mut engines) = (0, HashMap::new());
        let mut known = texts.is_some() && self.gpus.iter().any(|c| !c.is_nvidia());
        for text in texts.unwrap_or_default() {
            let d = parse_drm(text);
            let of = |cards: &[Card]| cards.iter().position(|c| d.belongs_to(&c.location, &c.driver));
            let (gpu, npu) = (of(&self.gpus), of(&self.npus));
            let (card, sum) = match (gpu, npu) {
                // The library tells about those.
                (Some(ix), _) if self.gpus[ix].is_nvidia() => continue,
                (Some(ix), _) => (&self.gpus[ix], &mut round.gpus[ix]),
                (None, Some(ix)) => (&self.npus[ix], &mut round.npus[ix]),
                (None, None) => continue,
            };
            // One client can show up under several files and processes: count it once.
            let client = format!("{}/{}", card.location, d.client);
            if d.client.is_empty() || !round.clients.insert(client.clone()) {
                continue;
            }
            if let Some(own) = d.dedicated {
                *sum.dedicated.get_or_insert(0) += own;
            }
            sum.shared += d.shared;
            if gpu.is_some() {
                memory += d.dedicated.unwrap_or(0) + d.shared;
            }
            for (name, cur) in d.engines {
                let key = (client.clone(), name.clone());
                let all = sum.engines.entry(name.clone()).or_default();
                if let Some(p) = self.previous.get(&key) {
                    let busy = cur.busy.saturating_sub(p.busy) as f64;
                    let span = match (cur.total, p.total) {
                        (Some(a), Some(b)) => a.saturating_sub(b) as f64,
                        _ => round.seconds * 1e9,
                    };
                    if span > 0. {
                        let percent = (busy / span * 100.) as f32;
                        *all += percent;
                        if let Some(ix) = gpu {
                            *engines.entry((ix, name)).or_default() += percent;
                        }
                    }
                }
                round.now.insert(key, cur);
            }
        }
        for (ix, _) in self.gpus.iter().enumerate().filter(|(_, c)| c.is_nvidia()) {
            match round.nvidia.get(&ix) {
                Some(Some(reading)) => {
                    let own = reading.procs.get(&pid);
                    if let Some(own) = own {
                        memory += own.memory;
                        engines.extend([("sm", own.sm), ("enc", own.enc), ("dec", own.dec)].map(|(n, v)| ((ix, n.into()), v)));
                    }
                    // Without other cards, one that the library doesn't list uses none.
                    known |= own.is_some() || self.gpus.iter().all(Card::is_nvidia);
                }
                Some(None) => {}
                // Asleep, so nobody uses it.
                None => known |= self.gpus.iter().all(Card::is_nvidia),
            }
        }
        let busiest = busiest(&engines);
        ProcGpu {
            usage: busiest.map_or(0., |(_, usage)| usage.min(100.)),
            engine: busiest.map(|((_, name), _)| name.as_str().into()),
            card: busiest.map(|((ix, _), _)| *ix).filter(|_| self.gpus.len() > 1),
            memory: known.then_some(memory),
        }
    }

    /// What the counters of all clients come to.
    fn finish_card(card: &mut Card, sum: Sum, everyone: bool) -> Gpu {
        card.engines.extend(sum.engines.keys().cloned());
        let of = |engine: &String| sum.engines.get(engine).copied().unwrap_or(0.).min(100.);
        let engines: Vec<_> = card.engines.iter().map(|e| (e.clone(), of(e))).collect();
        card.dedicated |= sum.dedicated.is_some();
        Gpu {
            name: card.name.clone(),
            driver: card.driver.clone(),
            version: card.version.clone(),
            location: card.location.clone(),
            usage: Some(engines.iter().map(|e| e.1).fold(0., f32::max)),
            engines,
            dedicated: card.dedicated.then_some(GpuMemory { used: sum.dedicated.unwrap_or(0), total: None }),
            shared: Some(GpuMemory { used: sum.shared, total: None }),
            asleep: card.is_asleep(),
            everyone,
            ..Default::default()
        }
    }

    /// All graphics cards and all NPUs.
    pub fn finish(&mut self, mut round: Round, complete: bool) -> (Vec<Gpu>, Vec<Gpu>) {
        self.previous = round.now;
        let gpus = self.gpus.iter_mut().zip(round.gpus).enumerate().map(|(ix, (card, sum))| {
            let mut gpu = Self::finish_card(card, sum, complete);
            if card.is_nvidia() {
                gpu.everyone = true;
                (gpu.shared, gpu.usage) = (None, gpu.asleep.then_some(0.));
                if let Some(Some(r)) = round.nvidia.remove(&ix) {
                    let engines = [("sm", r.usage), ("enc", r.encoder), ("dec", r.decoder)];
                    gpu.engines = engines.into_iter().filter_map(|(n, v)| Some((n.into(), v?))).collect();
                    gpu.usage = r.usage;
                    gpu.dedicated = r.memory.map(|(used, total)| GpuMemory { used, total: Some(total) });
                    (gpu.temp, gpu.freq_mhz) = (r.temp, r.freq_mhz);
                    card.size = r.memory.map(|(_, total)| total);
                } else if gpu.asleep {
                    gpu.dedicated = card.size.map(|_| GpuMemory { used: 0, total: card.size });
                }
                return gpu;
            }
            // AMD's driver keeps count for all processes; for others, add up those that can be read.
            let own = |kind: &str| {
                let get = |part| read_num::<u64>(format!("{}/mem_info_{kind}_{part}", card.device));
                Some(GpuMemory { used: get("used")?, total: get("total").filter(|n| *n > 0) })
            };
            if !gpu.asleep {
                gpu.dedicated = own("vram").or(gpu.dedicated);
                gpu.shared = own("gtt").or(gpu.shared);
                gpu.usage = card.busy(gpu.usage, Instant::now());
                gpu.temp = card.temp;
                gpu.freq_mhz = read_num(format!("{}/gt_act_freq_mhz", card.drm));
            }
            gpu
        });
        let gpus = gpus.collect();
        let now = Instant::now();
        let npus = self.npus.iter_mut().zip(round.npus).map(|(card, sum)| {
            let mut npu = Self::finish_card(card, sum, complete);
            // Intel's driver counts for all programs, and can be read while the NPU sleeps.
            if let Some(usage) = card.worked(now) {
                (npu.usage, npu.everyone) = (Some(usage), true);
            }
            let number = |file: &str| read_num::<u64>(format!("{}/{file}", card.device));
            if let Some(used) = number("npu_memory_utilization") {
                npu.shared = Some(GpuMemory { used, total: None });
            } else if card.worked.is_some() {
                npu.shared = None; // an older driver, whose clients tell nothing either
            }
            npu.freq_mhz = number("npu_current_frequency_mhz").map(|n| n as u32);
            npu
        });
        (gpus, npus.collect())
    }
}

/// The engine that is used most, by card and name among equals so that it doesn't alternate.
fn busiest(engines: &HashMap<(usize, String), f32>) -> Option<(&(usize, String), f32)> {
    let used = engines.iter().filter(|(_, usage)| **usage > 0.);
    used.map(|(engine, usage)| (engine, *usage)).max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(a.0)))
}

#[derive(Clone, Copy)]
struct Engine {
    busy: u64,
    /// The xe driver reports cycles instead of time; this is the total cycles.
    total: Option<u64>,
}

/// What a driver tells about one client, that is a program that opened the card.
struct Drm {
    client: String,
    /// Where the card is, which only those on PCI tell.
    location: Option<String>,
    driver: Option<String>,
    engines: Vec<(String, Engine)>,
    /// Memory on the card. `None` when the driver lists none.
    dedicated: Option<u64>,
    shared: u64,
}

impl Drm {
    fn belongs_to(&self, location: &str, driver: &str) -> bool {
        match &self.location {
            Some(own) => own == location,
            None => self.driver.as_deref() == Some(driver),
        }
    }
}

/// Whether a driver's name for a kind of memory means the card's own.
fn is_dedicated(region: &str) -> bool {
    ["vram", "local", "stolen-local"].iter().any(|own| region.starts_with(own))
}

fn parse_drm(text: &str) -> Drm {
    let kv: HashMap<&str, &str> =
        text.lines().filter_map(|l| l.split_once(':')).map(|(k, v)| (k, v.trim())).collect();
    let num = |v: &str| v.split(' ').next().and_then(|n| n.parse::<u64>().ok());
    let bytes = |v: &str| {
        num(v).unwrap_or(0)
            * match v.split(' ').nth(1) {
                Some("KiB") => 1 << 10,
                Some("MiB") => 1 << 20,
                _ => 1,
            }
    };
    let mut engines = Vec::new();
    for (k, v) in &kv {
        if let Some(e) = k.strip_prefix("drm-engine-").filter(|e| !e.starts_with("capacity-")) {
            engines.extend(num(v).map(|busy| (e.to_string(), Engine { busy, total: None })));
        } else if let Some(e) = k.strip_prefix("drm-cycles-") {
            let total = kv.get(format!("drm-total-cycles-{e}").as_str()).and_then(|v| num(v));
            if total.is_some() {
                engines.extend(num(v).map(|busy| (e.to_string(), Engine { busy, total })));
            }
        }
    }
    // Memory on the card and elsewhere.
    let sum = |prefix: &str| {
        let (mut dedicated, mut shared) = (None, 0);
        for (region, v) in kv.iter().filter_map(|(k, v)| Some((k.strip_prefix(prefix)?, v))) {
            if is_dedicated(region) {
                *dedicated.get_or_insert(0) += bytes(v);
            } else {
                shared += bytes(v);
            }
        }
        (dedicated, shared)
    };
    // The same memory under its newer and its older name.
    let (dedicated, shared) = match sum("drm-resident-") {
        (dedicated @ (None | Some(0)), 0) => {
            let (older, shared) = sum("drm-memory-");
            (older.or(dedicated), shared)
        }
        resident => resident,
    };
    Drm {
        client: kv.get("drm-client-id").map_or(String::new(), |c| c.to_string()),
        location: kv.get("drm-pdev").map(|v| v.to_string()),
        driver: kv.get("drm-driver").map(|v| v.to_string()),
        engines,
        dedicated,
        shared,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Devices that this computer lacks: two graphics cards, an output that can't draw and an NPU.
    fn made_up(name: &str) -> std::path::PathBuf {
        use std::os::unix::fs::symlink;
        let sys = std::env::temp_dir().join(format!("task-manager-{name}-{}", std::process::id()));
        fs::remove_dir_all(&sys).ok();
        let devices = [
            ("drm/card0", "0000:9a:00.0", "amdgpu", "drm/renderD129"),
            ("drm/card1", "0000:98:02.0", "i915", "drm/renderD128"),
            ("drm/card2", "0000:9b:00.0", "ast", "drm/card2"),
            ("accel/accel0", "0000:98:0b.0", "intel_vpu", "accel/accel0"),
            ("accel/accel1", "0000:9c:00.0", "qaic", "accel/accel1"),
        ];
        for (class, slot, driver, inside) in devices {
            let device = sys.join("devices").join(slot);
            fs::create_dir_all(device.join(inside)).unwrap();
            fs::create_dir_all(sys.join("class").join(class)).unwrap();
            symlink(format!("/drivers/{driver}"), device.join("driver")).unwrap();
            symlink(&device, sys.join("class").join(class).join("device")).unwrap();
        }
        sys
    }

    #[test]
    fn cards_are_found_and_told_apart() {
        let sys = made_up("cards");
        let write = |slot: &str, file: &str, text: &str| {
            let file = sys.join("devices").join(slot).join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        };
        let mut cards = Cards::default();
        cards.update_from(sys.to_str().unwrap());
        let of = |cards: &[Card]| cards.iter().map(|c| c.driver.clone()).collect::<Vec<_>>();
        assert_eq!((of(&cards.gpus), of(&cards.npus)), (vec!["i915".into(), "amdgpu".into()], vec!["intel_vpu".to_string()]));

        write("0000:9a:00.0", "mem_info_vram_used", "100");
        write("0000:9a:00.0", "mem_info_vram_total", "400");
        write("0000:9a:00.0", "gpu_busy_percent", "80");
        write("0000:98:0b.0", "npu_busy_time_us", "5000");
        write("0000:98:0b.0", "npu_memory_utilization", "4096");
        let text = |slot: &str, engine: &str, ms: u64| {
            format!("drm-client-id: 1\ndrm-pdev: {slot}\ndrm-engine-{engine}: {} ns\ndrm-resident-system: 2 KiB\n", ms * 1_000_000)
        };
        // The same client number on both cards and the NPU are three clients.
        let sample = |cards: &mut Cards, ms: u64| {
            let mut round = cards.start(1.);
            let texts = [text("0000:98:02.0", "render", ms), text("0000:9a:00.0", "gfx", 3 * ms), text("0000:98:0b.0", "npu", 9 * ms)];
            let mine = cards.add(&mut round, 1, Some(&texts));
            let again = cards.add(&mut round, 2, Some(&texts[..1]));
            let hidden = cards.add(&mut round, 3, None);
            assert_eq!((again.usage, again.memory, hidden.memory), (0., Some(0), None));
            (mine, cards.finish(round, false))
        };
        sample(&mut cards, 0);
        let (mine, (gpus, npus)) = sample(&mut cards, 100);
        assert_eq!(mine, ProcGpu { usage: 30., engine: Some("gfx".into()), card: Some(1), memory: Some(4096) });
        assert_eq!((gpus[0].usage, gpus[0].engines.clone(), gpus[0].dedicated), (Some(10.), vec![("render".into(), 10.)], None));
        assert_eq!((gpus[1].usage, gpus[1].dedicated), (Some(80.), Some(GpuMemory { used: 100, total: Some(400) })));
        assert_eq!((npus[0].shared, npus[0].everyone, gpus[0].everyone), (Some(GpuMemory { used: 4096, total: None }), true, false));

        // A sleeping card isn't read, as that would wake it up.
        write("0000:9a:00.0", "power/runtime_status", "suspended\n");
        let (_, (gpus, _)) = sample(&mut cards, 100);
        assert!(gpus[1].asleep && gpus[1].usage == Some(0.) && !gpus[0].asleep);

        fs::remove_dir_all(sys.join("class/drm/card0")).unwrap();
        cards.update_from(sys.to_str().unwrap());
        let (mine, (gpus, _)) = sample(&mut cards, 200);
        assert_eq!((gpus.len(), mine.card, mine.usage), (1, None, 10.));
        fs::remove_dir_all(sys).unwrap();
    }

    #[test]
    fn an_idle_card_that_can_switch_off_is_left_alone() {
        let device = std::env::temp_dir().join(format!("task-manager-rest-{}", std::process::id()));
        fs::create_dir_all(device.join("power")).unwrap();
        let write = |file: &str, text: &str| fs::write(device.join(file), text).unwrap();
        write("power/control", "auto\n");
        write("gpu_busy_percent", "0\n");
        let mut card = Card { device: device.to_str().unwrap().into(), ..Default::default() };
        let now = Instant::now();
        for _ in 0..Rest::AFTER {
            assert_eq!(card.busy(Some(0.), now), Some(0.));
        }
        write("gpu_busy_percent", "70\n");
        assert_eq!(card.busy(Some(0.), now), Some(0.), "not read");
        assert_eq!(card.busy(Some(5.), now), Some(70.), "its clients work");
        for _ in 0..2 {
            assert_eq!(card.busy(Some(0.), now + Rest::LENGTH), Some(70.));
        }
        // One that never switches off is always read.
        write("power/control", "on\n");
        write("gpu_busy_percent", "0\n");
        for _ in 0..=Rest::AFTER {
            card.busy(Some(0.), now);
        }
        write("gpu_busy_percent", "30\n");
        assert_eq!(card.busy(Some(0.), now), Some(30.));
        fs::remove_dir_all(device).unwrap();
    }

    #[test]
    fn an_intel_npu_tells_how_long_it_has_worked() {
        let device = std::env::temp_dir().join(format!("task-manager-npu-{}", std::process::id()));
        fs::create_dir_all(&device).unwrap();
        let mut card = Card { device: device.to_str().unwrap().into(), ..Default::default() };
        let start = Instant::now();
        let mut at = |ms, time: &str| {
            fs::write(device.join("npu_busy_time_us"), time).unwrap();
            card.worked(start + Duration::from_millis(ms))
        };
        assert_eq!([at(0, "7000000"), at(1000, "7250000")], [Some(0.), Some(25.)]);
        // Too soon to ask again.
        assert_eq!([at(1500, "7750000"), at(2000, "7750000")], [Some(25.), Some(50.)]);
        fs::remove_dir_all(device).unwrap();
    }

    #[test]
    fn clients_without_a_place_belong_to_their_driver() {
        let d = parse_drm("drm-driver: panfrost\ndrm-client-id: 4\n");
        assert_eq!([d.belongs_to("1c00000.gpu", "panfrost"), d.belongs_to("", "i915")], [true, false]);
        let d = parse_drm("drm-driver: i915\ndrm-pdev: 0000:00:02.0\n");
        assert_eq!([d.belongs_to("0000:00:02.0", "i915"), d.belongs_to("0000:03:00.0", "i915")], [true, false]);
    }

    #[test]
    fn drm_i915_and_xe() {
        let d = parse_drm("drm-client-id:\t27\ndrm-pdev:\tx\ndrm-engine-render:\t48 ns\ndrm-engine-capacity-video:\t2\ndrm-resident-system0:\t2 KiB\n");
        assert_eq!((d.client.as_str(), d.location.as_deref(), d.engines.len(), d.dedicated, d.shared), ("27", Some("x"), 1, None, 2048));
        let x = parse_drm("drm-client-id: 1\ndrm-cycles-rcs: 5\ndrm-total-cycles-rcs: 10\n");
        assert_eq!((x.engines[0].1.busy, x.engines[0].1.total), (5, Some(10)));
    }

    #[test]
    fn drm_memory_of_the_card_and_of_the_computer() {
        let of = |text: &str| {
            let d = parse_drm(text);
            (d.dedicated, d.shared)
        };
        let amd = "drm-memory-vram:\t4 KiB\ndrm-memory-gtt: \t2 KiB\ndrm-memory-cpu: \t1 KiB\n";
        assert_eq!(of(amd), (Some(4096), 3072));
        // Both names at once are the same memory.
        assert_eq!(of(&format!("{amd}drm-resident-vram:\t4 KiB\ndrm-resident-gtt:\t2 KiB\n")), (Some(4096), 2048));
        assert_eq!(of("drm-resident-local0:\t1 MiB\ndrm-resident-stolen-local0:\t0\ndrm-resident-system0:\t0\n"), (Some(1 << 20), 0));
        assert_eq!(of("drm-resident-local0:\t0\ndrm-resident-system0:\t0\n"), (Some(0), 0));
        assert_eq!(of("drm-resident-stolen-system0:\t1 KiB\n"), (None, 1024));
    }

    #[test]
    fn where_a_card_is() {
        assert_eq!(pci_location("0000:0a:1f.1").as_deref(), Some("PCI bus 10, device 31, function 1"));
        assert_eq!(pci_location("0001:01:00.0").as_deref(), Some("PCI domain 1, bus 1, device 0, function 0"));
        assert_eq!(pci_location("1c00000.gpu"), None); // not on PCI
    }

    #[test]
    fn a_card_tells_its_first_temperature() {
        let device = std::env::temp_dir().join(format!("task-manager-gpu-{}", std::process::id()));
        let sensors = device.join("hwmon/hwmon3");
        fs::create_dir_all(&sensors).unwrap();
        let path = device.to_str().unwrap();
        assert_eq!(temperature(path), None);
        for (file, text) in [("temp2_input", "61000\n"), ("temp3_input", "70000\n"), ("temp1_label", "x")] {
            fs::write(sensors.join(file), text).unwrap();
        }
        assert_eq!(temperature(path), Some(61.));
        fs::remove_dir_all(device).unwrap();
    }
}
