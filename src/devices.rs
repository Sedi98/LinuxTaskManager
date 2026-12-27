//! What the disks and network adapters are and how they are set up. This changes rarely,
//! so the sampler asks only now and then.

use crate::lang::{tf, tr};
use crate::sampler::{dir_names, read, read_num};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiskUse {
    /// The size of its file systems. `None` when the system doesn't tell.
    pub formatted: Option<u64>,
    /// Whether Linux itself is on it. `None` when that can't be found out.
    pub system: Option<bool>,
    pub swap: bool,
}

/// A wireless connection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wifi {
    pub ssid: String,
    /// The access point it goes through.
    bssid: String,
    pub signal_dbm: Option<i32>,
    /// The Wi-Fi generation: 0 for the oldest, otherwise as in "Wi-Fi 5".
    generation: u8,
    pub speed_mbit: Option<i64>,
    freq_mhz: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Adapter {
    /// What the hardware is called. Empty when that is unknown.
    pub model: String,
    /// The domain that the connection adds to short names.
    pub dns: String,
    pub wifi: Option<Wifi>,
}

/// Whether NetworkManager calls the connection metered: it has a data limit or costs money.
/// Without NetworkManager nobody can tell.
pub fn metered() -> Option<bool> {
    let name = "org.freedesktop.NetworkManager";
    let args = ["--auto-start=no", "get-property", name, "/org/freedesktop/NetworkManager", name, "Metered"];
    let out = Command::new("busctl").args(args).output().ok()?;
    parse_metered(&String::from_utf8_lossy(&out.stdout))
}

/// Yes, no, and what it guesses from the kind of connection. 0 stands for unknown.
fn parse_metered(text: &str) -> Option<bool> {
    match text.trim() {
        "u 1" | "u 3" => Some(true),
        "u 2" | "u 4" => Some(false),
        _ => None,
    }
}

/// The memory chips, as the firmware describes them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Modules {
    /// The size of all of them. 0 when the firmware or udev doesn't tell.
    pub installed: u64,
    /// How many places there are for a module, and how many hold one.
    pub slots: usize,
    pub used: usize,
    /// Such as "DDR5". Empty when unknown, like the form.
    pub kind: String,
    pub form: String,
    /// The speed they run at, in million transfers a second.
    pub speed: Option<u64>,
}

/// udev reads the firmware's tables as root when the system starts, and leaves this for everyone.
pub fn modules() -> Modules {
    Modules::from(&udev("+dmi:id"))
}

impl Modules {
    fn from(facts: &HashMap<String, String>) -> Self {
        let slots = facts.get("MEMORY_ARRAY_NUM_DEVICES").and_then(|n| n.parse().ok()).unwrap_or(0);
        let mut all = Self { slots, ..Self::default() };
        for slot in 0..slots.min(1024) {
            let get = |key: &str| facts.get(&format!("MEMORY_DEVICE_{slot}_{key}"));
            let number = |key: &str| get(key).and_then(|n| n.parse::<u64>().ok()).filter(|n| *n > 0);
            // An empty slot has no size.
            let Some(size) = number("SIZE") else { continue };
            all.installed += size;
            all.used += 1;
            let known = |key: &str| {
                let value = get(key).filter(|v| !matches!(v.as_str(), "Unknown" | "Other") && !v.starts_with('<'));
                value.cloned().unwrap_or_default()
            };
            if all.kind.is_empty() {
                all.kind = known("TYPE");
            }
            if all.form.is_empty() {
                all.form = known("FORM_FACTOR").replace(" Of Chips", " of chips");
            }
            // Together they run at the speed of the slowest.
            let speed = number("CONFIGURED_SPEED_MTS").or_else(|| number("SPEED_MTS"));
            all.speed = [all.speed, speed].into_iter().flatten().min();
        }
        all
    }

    /// Whether the chips are part of the main board, where slots are only places in a list.
    fn soldered(&self) -> bool {
        matches!(self.form.as_str(), "Row of chips" | "Chip" | "Die")
    }

    /// The shape of a module: a name such as SODIMM, or one of three that are words.
    pub fn form(&self) -> &str {
        match self.form.as_str() {
            "Row of chips" => tr("Row of chips"),
            "Chip" => tr("Chip"),
            "Die" => tr("Die"),
            form => form,
        }
    }

    /// "2 of 4".
    pub fn slots_used(&self) -> String {
        match self.used {
            0 => String::new(),
            _ if self.soldered() => tr("None (soldered)").into(),
            used => tf!("{used} of {total}", used, total = self.slots),
        }
    }

    /// What Linux can't use of what is installed: the firmware, graphics and Linux itself hold it.
    pub fn reserved(&self, usable: u64) -> Option<u64> {
        self.installed.checked_sub(usable).filter(|_| usable > 0)
    }
}

/// The properties udev found out about a device, such as "b259:1" or "n2".
fn udev(id: &str) -> HashMap<String, String> {
    read(format!("/run/udev/data/{id}")).map_or_else(HashMap::new, |text| parse_udev(&text))
}

fn parse_udev(text: &str) -> HashMap<String, String> {
    let properties = text.lines().filter_map(|l| l.strip_prefix("E:")?.split_once('='));
    properties.map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// The kernel writes spaces and the like in paths as `\040`.
fn unescape_octal(text: &str) -> String {
    unescape(text, "\\", 3, 8)
}

/// Replaces `digits` digits after each `mark` with the byte they stand for.
fn unescape(text: &str, mark: &str, digits: usize, radix: u32) -> String {
    let (mut out, mut rest) = (Vec::new(), text);
    while let Some((before, after)) = rest.split_once(mark) {
        out.extend(before.bytes());
        match after.get(..digits).and_then(|d| u8::from_str_radix(d, radix).ok()) {
            Some(byte) => {
                out.push(byte);
                rest = &after[digits..];
            }
            None => {
                out.extend(mark.bytes());
                rest = after;
            }
        }
    }
    out.extend(rest.bytes());
    String::from_utf8_lossy(&out).into_owned()
}

/// Mount points and what is mounted there, from the text of `/proc/self/mountinfo`.
fn parse_mounts(text: &str) -> Vec<(PathBuf, String)> {
    text.lines()
        .filter_map(|l| {
            let (mount, source) = l.split_once(" - ")?;
            let point = unescape_octal(mount.split(' ').nth(4)?);
            Some((point.into(), unescape_octal(source.split(' ').nth(1)?)))
        })
        .collect()
}

/// What holds the file at `path`. Of mounts at the same place, the last one counts.
fn source_of<'a>(path: &Path, mounts: &'a [(PathBuf, String)]) -> Option<&'a str> {
    let around = mounts.iter().filter(|(point, _)| path.starts_with(point));
    around.max_by_key(|(point, _)| point.components().count()).map(|(_, source)| source.as_str())
}

/// The kernel's name of a block device: "dm-0" for "/dev/mapper/root".
fn block_name(device: &str) -> Option<String> {
    let path = fs::canonicalize(device).ok().filter(|p| p.starts_with("/dev"))?;
    Some(path.file_name()?.to_string_lossy().into_owned())
}

/// Adds the disks that `block` is on, through partitions, encryption and volumes.
fn add_disks(block: &str, disks: &mut Vec<String>) {
    let base = format!("/sys/class/block/{block}");
    if Path::new(&base).join("partition").exists() {
        let path = fs::canonicalize(&base).ok();
        if let Some(disk) = path.as_deref().and_then(|p| p.parent()?.file_name()) {
            add_disks(&disk.to_string_lossy(), disks);
        }
        return;
    }
    let parts = dir_names(&format!("{base}/slaves"));
    if parts.is_empty() {
        disks.push(block.to_string());
    }
    for part in parts {
        add_disks(&part, disks);
    }
}

/// The disks that hold a mounted file system. Btrfs may span several and names only one.
fn disks_under(source: &str) -> Option<Vec<String>> {
    let block = block_name(source)?;
    let spanned = dir_names("/sys/fs/btrfs")
        .iter()
        .map(|id| dir_names(&format!("/sys/fs/btrfs/{id}/devices")))
        .find(|devices| devices.contains(&block));
    let mut disks = Vec::new();
    for block in spanned.unwrap_or_else(|| vec![block]) {
        add_disks(&block, &mut disks);
    }
    Some(disks)
}

/// The size of the file systems on a device, its partitions and what is built on them.
fn formatted(block: &str) -> u64 {
    let base = format!("/sys/class/block/{block}");
    let size = read_num::<u64>(format!("{base}/size")).unwrap_or(0) * 512;
    let facts = udev(&format!("b{}", read(format!("{base}/dev")).unwrap_or_default().trim()));
    if facts.get("ID_FS_USAGE").is_some_and(|usage| usage == "filesystem") {
        let own = facts.get("ID_FS_SIZE").and_then(|n| n.parse().ok()).unwrap_or(size);
        return own.min(size);
    }
    let partitions = dir_names(&base)
        .into_iter()
        .filter(|name| Path::new(&format!("{base}/{name}/partition")).exists());
    let inside = partitions.chain(dir_names(&format!("{base}/holders")));
    inside.map(|block| formatted(&block)).sum::<u64>().min(size)
}

/// How each of the named disks is used.
pub fn disks(names: &[String]) -> HashMap<String, DiskUse> {
    let mounts = parse_mounts(&read("/proc/self/mountinfo").unwrap_or_default());
    let system = source_of(Path::new("/"), &mounts).and_then(disks_under);
    let swaps = read("/proc/swaps").unwrap_or_default();
    let swap: Vec<String> = swaps
        .lines()
        .skip(1)
        .filter_map(|l| {
            let mut fields = l.split_whitespace();
            let (path, kind) = (unescape_octal(fields.next()?), fields.next()?);
            let source = if kind == "file" { source_of(Path::new(&path), &mounts)? } else { &path };
            disks_under(source)
        })
        .flatten()
        .collect();
    let known = Path::new("/run/udev/data").exists();
    let describe = |name: &String| DiskUse {
        formatted: known.then(|| formatted(name)),
        system: system.as_ref().map(|disks| disks.contains(name)),
        swap: swap.contains(name),
    };
    names.iter().map(|name| (name.clone(), describe(name))).collect()
}

/// What is known about each of the named adapters. `old` is the previous answer.
pub fn adapters(names: &[String], old: &HashMap<String, Adapter>) -> HashMap<String, Adapter> {
    let dns = dns_domains();
    let describe = |name: &String| {
        let base = format!("/sys/class/net/{name}");
        let known = old.get(name).and_then(|a| a.wifi.as_ref());
        let index = read(format!("{base}/ifindex")).unwrap_or_default();
        let wireless = Path::new(&base).join("wireless").exists();
        Adapter {
            model: model(&udev(&format!("n{}", index.trim()))),
            dns: dns.get(name).cloned().unwrap_or_default(),
            wifi: wireless.then(|| wifi(name)).flatten().map(|new| new.after(known)),
        }
    };
    names.iter().map(|name| (name.clone(), describe(name))).collect()
}

/// "Intel Corporation" and "Wi-Fi 6 AX201" as one name.
fn model(facts: &HashMap<String, String>) -> String {
    let get = |key: &str| facts.get(key).map(|v| v.replace('_', " ")).unwrap_or_default();
    let either = |a: &str, b: &str| Some(get(a)).filter(|v| !v.is_empty()).unwrap_or_else(|| get(b));
    let vendor = either("ID_VENDOR_FROM_DATABASE", "ID_VENDOR");
    let model = either("ID_MODEL_FROM_DATABASE", "ID_MODEL");
    // Without a database entry these can be bare numbers, which say nothing.
    if model.is_empty() || model.starts_with("0x") {
        return String::new();
    }
    let endings = [" Corporation", " Corp.", " Co., Ltd.", ", Inc.", " Inc."];
    let vendor = endings.iter().find_map(|e| vendor.strip_suffix(e)).unwrap_or(&vendor);
    if model.starts_with(vendor) { model } else { format!("{vendor} {model}") }
}

/// The domain of each connection, as systemd-resolved has it. Without that service the
/// system keeps one list for all connections, which can't be told apart.
fn dns_domains() -> HashMap<String, String> {
    // Asking would start the service where it is only installed.
    if !Path::new("/run/systemd/resolve").exists() {
        return HashMap::new();
    }
    let out = Command::new("resolvectl").arg("domain").output();
    out.map_or_else(|_| HashMap::new(), |out| parse_domains(&String::from_utf8_lossy(&out.stdout)))
}

fn parse_domains(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|l| {
            let (link, domains) = l.trim().strip_prefix("Link ")?.split_once("):")?;
            // One with `~` only chooses the server to ask.
            let domain = domains.split_whitespace().find(|d| !d.starts_with('~'))?;
            Some((link.split_once('(')?.1.to_string(), domain.to_string()))
        })
        .collect()
}

/// The kernel tells the speed of cables only; for Wi-Fi, `iw` asks the driver.
fn wifi(name: &str) -> Option<Wifi> {
    // Debian keeps it where only root's PATH looks.
    let out = ["iw", "/usr/sbin/iw"]
        .iter()
        .find_map(|iw| Command::new(iw).args(["dev", name, "link"]).output().ok())?;
    parse_iw_link(&String::from_utf8_lossy(&out.stdout))
}

fn parse_iw_link(text: &str) -> Option<Wifi> {
    let bssid = text.strip_prefix("Connected to ")?.split_whitespace().next()?;
    let mut wifi = Wifi { bssid: bssid.into(), ..Default::default() };
    let mut speed: f64 = 0.;
    for (key, value) in text.lines().skip(1).filter_map(|l| l.trim_start().split_once(": ")) {
        let number = || value.split(' ').next().and_then(|n| n.parse::<f64>().ok());
        match key {
            "SSID" => wifi.ssid = unescape(value, "\\x", 2, 16),
            "freq" => wifi.freq_mhz = number().unwrap_or(0.),
            "signal" => wifi.signal_dbm = number().map(|n| n as i32),
            // The faster direction: the other one drops to a crawl while it has nothing to do.
            "rx bitrate" | "tx bitrate" => {
                speed = speed.max(number().unwrap_or(0.));
                for word in value.split(' ') {
                    let generation = match word {
                        "EHT-MCS" => 7,
                        "HE-MCS" => 6,
                        "VHT-MCS" => 5,
                        "MCS" => 4,
                        _ => 0,
                    };
                    wifi.generation = wifi.generation.max(generation);
                }
            }
            _ => {}
        }
    }
    wifi.speed_mbit = Some(speed.round() as i64).filter(|n| *n > 0);
    Some(wifi)
}

impl Wifi {
    /// An idle connection falls back to old, slow ways of sending. It is still the same one.
    fn after(mut self, old: Option<&Self>) -> Self {
        if let Some(old) = old.filter(|old| old.bssid == self.bssid && old.freq_mhz == self.freq_mhz) {
            self.generation = self.generation.max(old.generation);
        }
        self
    }

    /// The kind of connection: "Wi-Fi 5 (802.11ac), 5 GHz".
    pub fn kind(&self) -> String {
        let band = match self.freq_mhz {
            2400.0..2500. => ", 2.4 GHz",
            4900.0..5925. => ", 5 GHz",
            5925.0..7200. => ", 6 GHz",
            _ => "",
        };
        let standard = match self.generation {
            7 => "Wi-Fi 7 (802.11be)",
            6 => "Wi-Fi 6 (802.11ax)",
            5 => "Wi-Fi 5 (802.11ac)",
            4 => "Wi-Fi 4 (802.11n)",
            // The connection was idle so far, or is that old.
            _ => return band.trim_start_matches(", ").to_string(),
        };
        format!("{standard}{band}")
    }

    /// "Good (−60 dBm)".
    pub fn signal(&self) -> Option<String> {
        let dbm = self.signal_dbm.filter(|n| *n < 0)?;
        let word = match dbm {
            -55.. => tr("Excellent"),
            -67.. => tr("Good"),
            -75.. => tr("Fair"),
            _ => tr("Weak"),
        };
        Some(format!("{word} (−{} dBm)", dbm.unsigned_abs()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "Connected to 02:00:00:00:00:01 (on wlan0)\n\tSSID: Caf\\xc9\\x99 rx bitrate: 9\n\tfreq: 5180.0\n\tsignal: -60 dBm\n\trx bitrate: 6.0 MBit/s\n\ttx bitrate: 585.1 MBit/s VHT-MCS 6 80MHz\n";

    #[test]
    fn wifi_connection() {
        let wifi = parse_iw_link(LINK).unwrap();
        assert_eq!((wifi.ssid.as_str(), wifi.speed_mbit), ("Cafə rx bitrate: 9", Some(585)));
        assert_eq!(wifi.signal().as_deref(), Some("Good (−60 dBm)"));
        assert_eq!(wifi.kind(), "Wi-Fi 5 (802.11ac), 5 GHz");
        assert_eq!(parse_iw_link("Not connected.\n"), None);
        assert_eq!(parse_iw_link("Connected to x (on y)\n").unwrap().speed_mbit, None);
    }

    #[test]
    fn an_idle_connection_keeps_its_generation() {
        let busy = parse_iw_link(LINK).unwrap();
        let idle = Wifi { generation: 0, ..busy.clone() };
        assert_eq!(idle.kind(), "5 GHz");
        assert_eq!(idle.clone().after(Some(&busy)).kind(), busy.kind());
        let other = Wifi { bssid: "other".into(), ..idle };
        assert_eq!(other.after(Some(&busy)).generation, 0);
    }

    #[test]
    fn memory_modules() {
        let of = |text: &str| Modules::from(&parse_udev(text));
        let two = of(
            "E:MEMORY_ARRAY_NUM_DEVICES=3\n\
             E:MEMORY_DEVICE_0_SIZE=8589934592\nE:MEMORY_DEVICE_0_TYPE=DDR5\nE:MEMORY_DEVICE_0_FORM_FACTOR=SODIMM\n\
             E:MEMORY_DEVICE_0_SPEED_MTS=5600\nE:MEMORY_DEVICE_0_CONFIGURED_SPEED_MTS=5200\n\
             E:MEMORY_DEVICE_1_PRESENT=0\nE:MEMORY_DEVICE_1_TYPE=Unknown\n\
             E:MEMORY_DEVICE_2_SIZE=8589934592\nE:MEMORY_DEVICE_2_SPEED_MTS=4800\n",
        );
        assert_eq!((two.installed, two.slots_used().as_str()), (16 << 30, "2 of 3"));
        assert_eq!((two.kind.as_str(), two.form.as_str(), two.speed), ("DDR5", "SODIMM", Some(4800)));
        assert_eq!((two.reserved(15 << 30), two.reserved(17 << 30)), (Some(1 << 30), None));
        let chips = of(
            "E:MEMORY_ARRAY_NUM_DEVICES=1\nE:MEMORY_DEVICE_0_SIZE=1024\nE:MEMORY_DEVICE_0_FORM_FACTOR=Row Of Chips\n",
        );
        assert_eq!((chips.form.as_str(), chips.slots_used().as_str()), ("Row of chips", "None (soldered)"));
        // Virtual machines and systems without udev tell nothing.
        let none = of("");
        assert_eq!((none.slots_used().as_str(), none.reserved(1 << 30)), ("", None));
        assert_eq!(none, Modules::default());
    }

    #[test]
    fn domains_of_connections() {
        let text = "Global: x.org\nLink 2 (wlan0): ~. home.arpa lan\nLink 3 (eth0):\nLink 4 (vpn): ~corp\n";
        assert_eq!(parse_domains(text), HashMap::from([("wlan0".into(), "home.arpa".into())]));
    }

    #[test]
    fn adapter_names() {
        let of = |text: &str| model(&parse_udev(text));
        let vendor = "E:ID_VENDOR_FROM_DATABASE=Intel Corporation\n";
        assert_eq!(of(&format!("I:5\n{vendor}E:ID_MODEL_FROM_DATABASE=Wi-Fi 6 AX201\n")), "Intel Wi-Fi 6 AX201");
        assert_eq!(of("E:ID_VENDOR=TP-Link\nE:ID_MODEL=802.11ac_NIC\n"), "TP-Link 802.11ac NIC");
        assert_eq!(of(&format!("{vendor}E:ID_MODEL_ID=0x51f0\n")), "");
    }

    #[test]
    fn files_belong_to_the_nearest_mount() {
        let mounts = parse_mounts(
            "43 1 0:37 /@ / rw shared:1 - btrfs /dev/sda2 rw\n\
             44 43 8:3 / /my\\040swap rw - ext4 /dev/sdb1 rw\nbroken\n",
        );
        let of = |path: &str| source_of(Path::new(path), &mounts);
        assert_eq!([of("/swapfile"), of("/my swap/file"), of("/my")], [Some("/dev/sda2"), Some("/dev/sdb1"), Some("/dev/sda2")]);
        assert_eq!(unescape_octal("a\\04"), "a\\04");
    }

    /// On the real system: whatever it runs on, the answers must fit together.
    #[test]
    fn live_disks() {
        let names = dir_names("/sys/block");
        for (name, disk) in disks(&names) {
            let size = read_num::<u64>(format!("/sys/block/{name}/size")).unwrap_or(0) * 512;
            assert!(disk.formatted.is_none_or(|n| n <= size), "{name}: {disk:?}");
        }
    }
}
