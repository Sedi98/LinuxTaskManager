//! What programs have open: connections, listening ports and files (Resource Monitor).
//! Read only while its page is open, as it looks at every open file of every process.

use crate::lang::tr;
use crate::admin::parse_address;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    net::{IpAddr, Ipv6Addr},
    os::unix::fs::PermissionsExt as _,
    sync::Arc,
};

/// A file, folder or device that a process has open.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenFile {
    pub pid: i32,
    pub path: Arc<str>,
    pub read: bool,
    pub write: bool,
}

impl OpenFile {
    pub fn access(&self) -> &'static str {
        match (self.read, self.write) {
            (true, true) => tr("Read and write"),
            (false, true) => tr("Write"),
            (true, false) => tr("Read"),
            (false, false) => tr("Location only"),
        }
    }
}

/// What processes hold, as far as this user, or root, may see.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held {
    /// Sockets by their inode. A program and those it started can share one.
    pub sockets: HashMap<u64, Vec<i32>>,
    pub files: Vec<OpenFile>,
}

/// One pass over everything that processes have open.
#[derive(Default)]
pub struct Scan {
    pub held: Held,
    /// Graphics cards and NPUs, as the process and its number for the file.
    pub gpu: Vec<(i32, String)>,
    /// Processes that could be read.
    seen: HashSet<i32>,
}

/// Leaves out what has no place in the file system, and the device that swallows everything.
fn is_file(target: &str) -> bool {
    target.starts_with('/') && !["/memfd:", "/dmabuf:", "/["].iter().any(|p| target.starts_with(p)) && target != "/dev/null"
}

pub fn inode_of(target: &str, kind: &str) -> Option<u64> {
    target.strip_prefix(kind)?.strip_prefix(":[")?.strip_suffix(']')?.parse().ok()
}

impl Scan {
    pub fn new(pids: &[i32]) -> Self {
        let mut found = Self::default();
        for pid in pids {
            let Ok(entries) = fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
            found.seen.insert(*pid);
            let mut files: BTreeMap<String, (bool, bool)> = BTreeMap::new();
            for e in entries.flatten() {
                let Ok(target) = fs::read_link(e.path()) else { continue };
                let target = target.to_string_lossy();
                if let Some(inode) = inode_of(&target, "socket") {
                    let holders = found.held.sockets.entry(inode).or_default();
                    if !holders.contains(pid) {
                        holders.push(*pid);
                    }
                    continue;
                }
                if crate::gpu::is_counted(&target) {
                    found.gpu.push((*pid, e.file_name().to_string_lossy().into_owned()));
                }
                if is_file(&target) {
                    // The link's own rights are those the file was opened with.
                    let mode = fs::symlink_metadata(e.path()).map_or(0, |m| m.permissions().mode());
                    let file = files.entry(target.into_owned()).or_default();
                    *file = (file.0 || mode & 0o400 != 0, file.1 || mode & 0o200 != 0);
                }
            }
            let open = |(path, (read, write)): (String, _)| OpenFile { pid: *pid, path: path.into(), read, write };
            found.held.files.extend(files.into_iter().map(open));
        }
        found
    }
}

pub fn pids() -> Vec<i32> {
    let entries = fs::read_dir("/proc").into_iter().flatten().flatten();
    entries.filter_map(|e| e.file_name().to_str()?.parse().ok()).collect()
}

/// A TCP or UDP socket of this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Socket {
    pub protocol: &'static str,
    pub local: (IpAddr, u16),
    pub remote: (IpAddr, u16),
    pub state: &'static str,
    pub user: Arc<str>,
    pub inode: u64,
    /// Who has it open. Empty if only root may know.
    pub pids: Vec<i32>,
}

impl Socket {
    /// Waits for others instead of being connected to one.
    pub fn listens(&self) -> bool {
        self.remote.1 == 0
    }

    /// Whether only programs on this computer can reach it.
    pub fn is_private(&self) -> bool {
        self.local.0.is_loopback()
    }
}

fn state(code: &str, udp: bool) -> &'static str {
    match code {
        "01" => tr("Connected"),
        "02" => tr("Connecting"),
        "03" => tr("Being accepted"),
        "04" | "05" | "06" | "09" | "0B" => tr("Closing"),
        // The other side has finished; this program has not closed its end.
        "08" => tr("Closed by the other side"),
        "0A" => tr("Listening"),
        "07" if udp => tr("Open"),
        "07" => tr("Closed"),
        _ => "",
    }
}

/// Reads a table such as `/proc/net/tcp`.
fn parse_sockets(text: &str, protocol: &'static str) -> Vec<(Socket, u32)> {
    let parse = |line: &str| {
        let f: Vec<&str> = line.split_whitespace().collect();
        let address = |text| {
            let (bytes, port) = parse_address(text)?;
            Some((Ipv6Addr::from(bytes).to_canonical(), port))
        };
        let inode = f.get(9)?.parse().ok()?;
        let socket = Socket {
            protocol,
            local: address(f[1])?,
            remote: address(f[2])?,
            state: state(f[3], protocol.starts_with("UDP")),
            user: "".into(),
            inode,
            pids: Vec::new(),
        };
        // Without an inode it is closed, and no process holds it any more.
        (inode != 0).then_some((socket, f[7].parse().ok()?))
    };
    text.lines().skip(1).filter_map(parse).collect()
}

#[derive(Debug, Default)]
pub struct Resources {
    pub sockets: Vec<Socket>,
    pub files: Vec<OpenFile>,
}

impl Resources {
    /// Reads what this user can see and adds what the root helper found, if it runs.
    pub fn read(helper: &Held) -> Self {
        let Scan { mut held, seen, .. } = Scan::new(&pids());
        held.add(helper, &seen);
        let names: HashMap<u32, Arc<str>> = crate::sessions::accounts().into_iter().map(|(id, name, _)| (id, name.into())).collect();
        let mut sockets = Vec::new();
        for (file, protocol) in [("tcp", "TCP"), ("tcp6", "TCPv6"), ("udp", "UDP"), ("udp6", "UDPv6")] {
            let text = fs::read_to_string(format!("/proc/net/{file}")).unwrap_or_default();
            sockets.extend(parse_sockets(&text, protocol).into_iter().map(|(mut socket, uid)| {
                socket.user = names.get(&uid).cloned().unwrap_or_else(|| uid.to_string().into());
                socket.pids = held.sockets.get(&socket.inode).cloned().unwrap_or_default();
                socket
            }));
        }
        Self { sockets, files: held.files }
    }
}

impl Held {
    /// Adds what `other` knows about processes that aren't in `seen`.
    fn add(&mut self, other: &Self, seen: &HashSet<i32>) {
        self.files.extend(other.files.iter().filter(|f| !seen.contains(&f.pid)).cloned());
        for (inode, pids) in &other.sockets {
            let more: Vec<i32> = pids.iter().copied().filter(|pid| !seen.contains(pid)).collect();
            if !more.is_empty() {
                self.sockets.entry(*inode).or_default().extend(more);
            }
        }
    }

    /// Leaves out processes that `skip` names.
    pub fn without(&self, skip: impl Fn(i32) -> bool) -> Self {
        let mut rest = Self::default();
        let pids: HashSet<i32> = self.files.iter().map(|f| f.pid).chain(self.sockets.values().flatten().copied()).collect();
        rest.add(self, &pids.into_iter().filter(|pid| skip(*pid)).collect());
        rest
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn socket_tables_become_addresses_and_states() {
        let line = "h\n 0: 0200000A:9C40 04030201:01BB 08 0:0 0:0 0 1000 0 555 1\n 1: 0100007F:0035 00000000:0000 0A 0:0 0:0 0 0 0 0 1\n";
        let found = parse_sockets(line, "TCP");
        assert_eq!(found.len(), 1, "one without an inode is gone");
        let (s, uid) = &found[0];
        assert_eq!((s.local.0.to_string(), s.local.1), ("10.0.0.2".into(), 40000));
        assert_eq!((s.remote.0.to_string(), s.remote.1, *uid), ("1.2.3.4".into(), 443, 1000));
        assert_eq!((s.state, s.listens(), s.is_private()), ("Closed by the other side", false, false));
        assert_eq!(state("07", true), "Open");
    }

    #[test]
    fn finds_what_this_process_has_open() {
        let pid = std::process::id() as i32;
        let path = std::env::temp_dir().join(format!("task-manager-open-{pid}"));
        let _file = fs::File::create(&path).unwrap();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let _client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let found = Resources::read(&Held::default());
        fs::remove_file(&path).unwrap();
        let file = found.files.iter().find(|f| *f.path == *path.to_string_lossy()).unwrap();
        assert_eq!((file.pid, file.access()), (pid, "Write"));
        let mine: Vec<_> = found.sockets.iter().filter(|s| s.pids == [pid]).collect();
        assert!(mine.iter().any(|s| s.listens() && s.local.1 == port && s.state == "Listening" && s.is_private()));
        assert!(mine.iter().any(|s| s.remote.1 == port && s.state == "Connected"));
    }

    #[test]
    fn the_helper_only_adds_processes_that_were_hidden() {
        let file = |pid| OpenFile { pid, path: "/a".into(), read: true, write: false };
        let root = Held { sockets: [(5, vec![1, 7]), (6, vec![7])].into(), files: vec![file(1), file(7)] };
        let mut own = Held { sockets: [(5, vec![7]), (6, vec![7])].into(), files: vec![file(7)] };
        own.add(&root, &[7].into());
        assert_eq!(own.files, [file(7), file(1)]);
        assert_eq!((&own.sockets[&5][..], &own.sockets[&6][..]), (&[7, 1][..], &[7][..]));
        assert_eq!(root.without(|pid| pid == 7), Held { sockets: [(5, vec![1])].into(), files: vec![file(1)] });
        assert!(is_file("/home/a") && !is_file("/memfd:x (deleted)") && !is_file("pipe:[3]") && !is_file("/dev/null"));
    }
}
