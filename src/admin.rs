//! Figures that only the administrator can read: every process's disk, network and GPU use,
//! and the files and sockets it has open.
//!
//! The window itself never runs as root. This program starts a second copy of itself through
//! `pkexec`, which asks for the password. That copy only answers "what are the figures now?".
//! It takes no other request, so nothing that reaches its pipe can change the system.

use crate::{
    lang::{tf, tr},
    ops::Failure,
    resources::{Held, OpenFile, Scan, pids},
    sampler::{ProcId, parse_stat},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::{fd::{AsRawFd, FromRawFd, OwnedFd}, unix::fs::MetadataExt as _},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
};

/// The argument that turns this program into the helper.
pub const HELPER: &str = "--read-all-processes";

const ANSWER_TIMEOUT_MS: i32 = 3000;

#[derive(Default, Debug, PartialEq)]
pub struct Figures {
    /// What each process has read and written since it started.
    pub io: HashMap<ProcId, Io>,
    /// Bytes received and sent since the previous answer. `None` if they can't be measured.
    pub network: Option<HashMap<i32, u64>>,
    /// The kernel's text about each graphics client.
    pub gpu: HashMap<i32, Vec<String>>,
    /// What other users' processes have open. `None` if it was not looked up again.
    pub held: Option<Held>,
}

impl Figures {
    fn to_json(&self) -> Value {
        json!({
            "io": self
                .io
                .iter()
                .map(|(id, io)| json!([id.pid, id.start, io.disk, io.reads, io.writes, io.read_bytes, io.write_bytes]))
                .collect::<Vec<_>>(),
            "network": self.network.as_ref().map(|m| m.iter().collect::<Vec<_>>()),
            "gpu": self.gpu.iter().collect::<Vec<_>>(),
            "sockets": self.held.as_ref().map(|h| h.sockets.iter().collect::<Vec<_>>()),
            "files": self.held.as_ref().map(|h| {
                h.files.iter().map(|f| json!([f.pid, *f.path, f.read, f.write])).collect::<Vec<_>>()
            }),
        })
    }

    fn parse(line: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(line).ok()?;
        let pid = |v: &Value| v.as_i64().map(|n| n as i32);
        Some(Self {
            io: v["io"]
                .as_array()?
                .iter()
                .filter_map(|e| {
                    let n = |ix: usize| e[ix].as_u64();
                    let io = Io { disk: n(2)?, reads: n(3)?, writes: n(4)?, read_bytes: n(5)?, write_bytes: n(6)? };
                    Some((ProcId { pid: pid(&e[0])?, start: n(1)? }, io))
                })
                .collect(),
            network: v["network"]
                .as_array()
                .map(|a| a.iter().filter_map(|e| Some((pid(&e[0])?, e[1].as_u64()?))).collect()),
            gpu: v["gpu"]
                .as_array()?
                .iter()
                .filter_map(|e| {
                    let texts = e[1].as_array()?.iter().filter_map(|t| t.as_str());
                    Some((pid(&e[0])?, texts.map(String::from).collect()))
                })
                .collect(),
            held: v["sockets"].as_array().zip(v["files"].as_array()).map(|(sockets, files)| Held {
                sockets: sockets
                    .iter()
                    .filter_map(|e| Some((e[0].as_u64()?, e[1].as_array()?.iter().filter_map(pid).collect())))
                    .collect(),
                files: files
                    .iter()
                    .filter_map(|e| {
                        let (read, write) = (e[2].as_bool()?, e[3].as_bool()?);
                        Some(OpenFile { pid: pid(&e[0])?, path: e[1].as_str()?.into(), read, write })
                    })
                    .collect(),
            }),
        })
    }
}

/// The window's end of the helper. The helper exits when this is dropped.
pub struct Helper {
    child: Child,
    ask: Option<ChildStdin>,
    answers: BufReader<ChildStdout>,
}

impl Helper {
    /// Asks for the password and waits for the answer.
    pub fn start() -> Result<Self, Failure> {
        let program = crate::desktop::program().map_err(|e| e.to_string())?;
        let mut child = Command::new("pkexec")
            .arg(program)
            .arg(HELPER)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| tf!("Couldn’t ask for the password: {error}.", error = e))?;
        let ask = child.stdin.take();
        let mut answers = BufReader::new(child.stdout.take().expect("piped"));
        let mut hello = String::new();
        if answers.read_line(&mut hello).is_ok_and(|n| n > 0) {
            // Nothing reads its errors from here on.
            child.stderr = None;
            return Ok(Self { child, ask, answers });
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if out.status.code() == Some(126) {
            return Err(Failure::Cancelled);
        }
        let error = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if error.is_empty() { tr("The password wasn’t accepted.").into() } else { error }.into())
    }

    /// `None` once the helper is gone.
    pub fn read(&mut self) -> Option<Figures> {
        self.ask.as_mut()?.write_all(b"\n").ok()?;
        let mut fd = libc::pollfd {
            fd: self.answers.get_ref().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd that outlives the call.
        if unsafe { libc::poll(&mut fd, 1, ANSWER_TIMEOUT_MS) } <= 0 {
            return None;
        }
        let mut line = String::new();
        self.answers.read_line(&mut line).ok()?;
        Figures::parse(&line)
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        // Closing the pipe is the request to stop.
        self.ask = None;
        self.child.wait().ok();
    }
}

/// The helper's whole life: one answer per byte received, until the pipe closes.
pub fn run_helper() -> io::Result<()> {
    let network = Traffic::watch();
    if let Err(e) = &network {
        eprintln!("Network use can’t be measured: {e}");
    }
    let mut files = Scan::default();
    let mut sockets = Sockets::default();
    let mut out = io::stdout().lock();
    writeln!(out, "ready")?;
    out.flush()?;
    for (n, byte) in io::stdin().lock().bytes().enumerate() {
        byte?;
        let pids = pids();
        if n % 5 == 0 {
            files = Scan::new(&pids);
        }
        let network = network.as_ref().ok().map(|traffic| {
            let flows = traffic.take();
            sockets.update();
            if flows.keys().any(|f| sockets.inode(f).is_some_and(|i| !files.held.sockets.contains_key(&i))) {
                files = Scan::new(&pids);
            }
            let mut by_pid: HashMap<i32, u64> = HashMap::new();
            for (flow, bytes) in flows {
                if let Some(pid) = sockets.inode(&flow).and_then(|i| files.held.sockets.get(&i)?.first()) {
                    *by_pid.entry(*pid).or_default() += bytes;
                }
            }
            by_pid
        });
        let figures = Figures {
            io: pids.iter().filter_map(|pid| io_of(*pid)).collect(),
            network,
            gpu: gpu_texts(&files.gpu),
            held: (n % 5 == 0).then(|| files.held.without(is_asker)),
        };
        writeln!(out, "{}", figures.to_json())?;
        out.flush()?;
    }
    Ok(())
}

/// Everything a process has read and written since it started.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Io {
    /// Bytes that went to or came from a disk.
    pub disk: u64,
    /// How often it read and wrote, and how much: files, pipes and devices, also from memory.
    pub reads: u64,
    pub writes: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
}

/// Reads the text of `/proc/PID/io`.
pub fn parse_io(text: &str) -> Io {
    let mut io = Io::default();
    for (key, value) in text.lines().filter_map(|l| l.split_once(": ")) {
        let n = value.trim().parse().unwrap_or(0);
        match key {
            "read_bytes" | "write_bytes" => io.disk += n,
            "syscr" => io.reads = n,
            "syscw" => io.writes = n,
            "rchar" => io.read_bytes = n,
            "wchar" => io.write_bytes = n,
            _ => {}
        }
    }
    io
}

fn io_of(pid: i32) -> Option<(ProcId, Io)> {
    let io = fs::read_to_string(format!("/proc/{pid}/io")).ok()?;
    let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
    let start = parse_stat(&String::from_utf8_lossy(&stat))?.start;
    Some((ProcId { pid, start }, parse_io(&io)))
}

fn gpu_texts(gpu: &[(i32, String)]) -> HashMap<i32, Vec<String>> {
    let mut texts: HashMap<i32, Vec<String>> = HashMap::new();
    for (pid, fd) in gpu {
        if let Ok(text) = fs::read_to_string(format!("/proc/{pid}/fdinfo/{fd}")) {
            texts.entry(*pid).or_default().push(text);
        }
    }
    texts
}

/// The processes of the user who gave the password. The window can read those itself.
fn is_asker(pid: i32) -> bool {
    let asker = std::env::var("PKEXEC_UID").ok().and_then(|uid| uid.parse::<u32>().ok());
    asker.is_some_and(|asker| fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| m.uid() == asker))
}

/// One conversation, seen from this computer. IPv4 addresses are written as IPv6 ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Flow {
    protocol: u8,
    local_port: u16,
    remote: [u8; 16],
    remote_port: u16,
}

fn mapped(v4: [u8; 4]) -> [u8; 16] {
    std::net::Ipv4Addr::from(v4).to_ipv6_mapped().octets()
}

/// Reads the headers of an IP packet. `None` for anything but TCP and UDP.
fn parse_packet(p: &[u8], outgoing: bool) -> Option<Flow> {
    let (protocol, from, to, ports) = match p.first()? >> 4 {
        4 => {
            // Later fragments carry no ports.
            if u16::from_be_bytes([*p.get(6)?, *p.get(7)?]) & 0x1fff != 0 {
                return None;
            }
            let address = |at: usize| Some(mapped(p.get(at..at + 4)?.try_into().ok()?));
            (*p.get(9)?, address(12)?, address(16)?, (p[0] & 15) as usize * 4)
        }
        6 => {
            let address = |at: usize| p.get(at..at + 16)?.try_into().ok();
            (*p.get(6)?, address(8)?, address(24)?, 40)
        }
        _ => return None,
    };
    if !matches!(protocol as i32, libc::IPPROTO_TCP | libc::IPPROTO_UDP) {
        return None;
    }
    let port = |at: usize| Some(u16::from_be_bytes(p.get(at..at + 2)?.try_into().ok()?));
    let (source, target) = (port(ports)?, port(ports + 2)?);
    Some(if outgoing {
        Flow { protocol, local_port: source, remote: to, remote_port: target }
    } else {
        Flow { protocol, local_port: target, remote: from, remote_port: source }
    })
}

/// Counts bytes per conversation. Only headers are read; contents are never copied.
struct Traffic(Arc<Mutex<HashMap<Flow, u64>>>);

impl Traffic {
    /// A flood of new conversations must not fill the memory while nobody asks.
    const MOST: usize = 1 << 16;

    fn watch() -> io::Result<Self> {
        // SAFETY: plain libc calls; the new fd goes straight into an OwnedFd.
        let socket = unsafe {
            let all = (libc::ETH_P_ALL as u16).to_be() as i32;
            let fd = libc::socket(libc::AF_PACKET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, all);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let size: i32 = 8 << 20;
            let (at, len) = ((&raw const size).cast(), size_of::<i32>() as u32);
            libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_RCVBUFFORCE, at, len);
            OwnedFd::from_raw_fd(fd)
        };
        let flows = Arc::new(Mutex::new(HashMap::new()));
        let shared = flows.clone();
        std::thread::spawn(move || {
            let mut counted: HashMap<i32, bool> = HashMap::new();
            let mut buffer = [0u8; 128];
            loop {
                // SAFETY: both buffers are valid for the lengths given with them.
                let (n, from) = unsafe {
                    let mut from: libc::sockaddr_ll = std::mem::zeroed();
                    let mut len = size_of::<libc::sockaddr_ll>() as u32;
                    let n = libc::recvfrom(
                        socket.as_raw_fd(),
                        buffer.as_mut_ptr().cast(),
                        buffer.len(),
                        // Returns the packet's full length, not just what fits.
                        libc::MSG_TRUNC,
                        (&raw mut from).cast(),
                        &mut len,
                    );
                    (n, from)
                };
                if n <= 0 {
                    // The queue overflowed or an interface went down; the next call goes on.
                    if n < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EBADF) {
                        return;
                    }
                    continue;
                }
                let index = from.sll_ifindex;
                if from.sll_pkttype == libc::PACKET_OTHERHOST
                    || !*counted.entry(index).or_insert_with(|| is_counted(index))
                {
                    continue;
                }
                let seen = &buffer[..buffer.len().min(n as usize)];
                let outgoing = from.sll_pkttype == libc::PACKET_OUTGOING;
                let Some(flow) = parse_packet(seen, outgoing) else { continue };
                let mut flows = shared.lock().unwrap_or_else(|e| e.into_inner());
                if flows.len() < Self::MOST || flows.contains_key(&flow) {
                    *flows.entry(flow).or_default() += n as u64;
                }
            }
        });
        Ok(Self(flows))
    }

    fn take(&self) -> HashMap<Flow, u64> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// Leaves out traffic that stays inside the computer, and ports of a bridge, whose packets
/// the bridge itself shows again.
fn is_counted(index: i32) -> bool {
    let mut name = [0u8; libc::IF_NAMESIZE];
    // SAFETY: the buffer has the size the call requires.
    if unsafe { libc::if_indextoname(index as u32, name.as_mut_ptr().cast()) }.is_null() {
        return false;
    }
    let name: String = name.iter().take_while(|b| **b != 0).map(|b| *b as char).collect();
    name != "lo" && !std::path::Path::new(&format!("/sys/class/net/{name}/master")).exists()
}

/// The kernel's list of sockets. One that closed since the last answer is still known.
#[derive(Default)]
struct Sockets {
    now: Table,
    before: Table,
}

#[derive(Default)]
struct Table {
    connected: HashMap<Flow, u64>,
    /// By protocol and port: listening, or used with any address.
    open: HashMap<(u8, u16), u64>,
}

impl Sockets {
    fn update(&mut self) {
        let mut table = Table::default();
        let (tcp, udp) = (libc::IPPROTO_TCP as u8, libc::IPPROTO_UDP as u8);
        for (file, protocol) in [("tcp", tcp), ("tcp6", tcp), ("udp", udp), ("udp6", udp)] {
            let text = fs::read_to_string(format!("/proc/net/{file}")).unwrap_or_default();
            table.add(&text, protocol);
        }
        self.before = std::mem::replace(&mut self.now, table);
    }

    fn inode(&self, flow: &Flow) -> Option<u64> {
        let port = (flow.protocol, flow.local_port);
        let find = |t: &Table| t.connected.get(flow).or_else(|| t.open.get(&port)).copied();
        find(&self.now).or_else(|| find(&self.before))
    }
}

impl Table {
    fn add(&mut self, text: &str, protocol: u8) {
        for line in text.lines().skip(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (Some(local), Some(remote), Some(inode)) = (f.get(1), f.get(2), f.get(9)) else {
                continue;
            };
            let (Some((_, local_port)), Some((remote, remote_port)), Ok(inode)) =
                (parse_address(local), parse_address(remote), inode.parse::<u64>())
            else {
                continue;
            };
            if inode == 0 {
                continue; // closed; no process holds it any more
            }
            if remote_port == 0 {
                self.open.entry((protocol, local_port)).or_insert(inode);
            } else {
                self.connected.insert(Flow { protocol, local_port, remote, remote_port }, inode);
            }
        }
    }
}

/// `0100007F:1F90` is 127.0.0.1:8080: each 32-bit part is in the processor's byte order.
pub fn parse_address(text: &str) -> Option<([u8; 16], u16)> {
    let (address, port) = text.split_once(':')?;
    let mut bytes = Vec::with_capacity(16);
    for at in (0..address.len()).step_by(8) {
        bytes.extend(u32::from_str_radix(address.get(at..at + 8)?, 16).ok()?.to_ne_bytes());
    }
    let address = match bytes.len() {
        4 => mapped(bytes.try_into().ok()?),
        _ => bytes.try_into().ok()?,
    };
    Some((address, u16::from_str_radix(port, 16).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn figures_survive_the_pipe() {
        let io = parse_io("rchar: 5\nwchar: 6\nsyscr: 3\nsyscw: 4\nread_bytes: 1\nwrite_bytes: 1\ncancelled_write_bytes: 9\n");
        assert_eq!(io, Io { disk: 2, reads: 3, writes: 4, read_bytes: 5, write_bytes: 6 });
        let figures = Figures {
            io: [(ProcId { pid: 7, start: 99 }, io)].into(),
            network: Some([(7, 1500)].into()),
            gpu: [(7, vec!["drm-client-id:\t1\n".to_string()])].into(),
            held: Some(Held {
                sockets: [(555, vec![7, 8])].into(),
                files: vec![OpenFile { pid: 7, path: "/a \"b\"".into(), read: true, write: false }],
            }),
        };
        assert_eq!(Figures::parse(&figures.to_json().to_string()), Some(figures));
        let blind = Figures::default();
        assert_eq!(Figures::parse(&blind.to_json().to_string()), Some(blind));
        assert_eq!(Figures::parse(""), None);
    }

    #[test]
    fn packets_match_their_socket_in_both_directions() {
        // 10.0.0.2:40000 → 1.2.3.4:443, TCP.
        let mut out = vec![0x45, 0, 0, 40, 0, 0, 0x40, 0, 64, 6, 0, 0, 10, 0, 0, 2, 1, 2, 3, 4];
        out.extend([0x9c, 0x40, 0x01, 0xbb]);
        let mut back = out.clone();
        back[12..20].copy_from_slice(&[1, 2, 3, 4, 10, 0, 0, 2]);
        back[20..24].copy_from_slice(&[0x01, 0xbb, 0x9c, 0x40]);
        let flow = parse_packet(&out, true).unwrap();
        assert_eq!(parse_packet(&back, false), Some(flow));

        let mut sockets = Sockets::default();
        let line = "\n 0: 0200000A:9C40 04030201:01BB 01 0:0 0:0 0 1000 0 555 1";
        sockets.now.add(line, 6);
        assert_eq!(sockets.inode(&flow), Some(555));
        assert_eq!(sockets.inode(&Flow { remote_port: 80, ..flow }), None);
        // Closed since: the previous table still knows it.
        sockets.before = std::mem::take(&mut sockets.now);
        assert_eq!(sockets.inode(&flow), Some(555));

        out[6] = 0;
        out[7] = 9; // a later fragment
        assert_eq!(parse_packet(&out, true), None);
        assert_eq!(parse_packet(&[0x45, 0], true), None);
    }

    #[test]
    fn unconnected_sockets_match_by_port() {
        let mut sockets = Sockets::default();
        let any = "00000000000000000000000000000000:0000";
        sockets.now.add(&format!("\n 0: {}:14E9 {any} 07 0:0 0:0 0 0 0 77 2", &any[..32]), 17);
        let flow = Flow { protocol: 17, local_port: 5353, remote: mapped([224, 0, 0, 251]), remote_port: 5353 };
        assert_eq!(sockets.inode(&flow), Some(77));
    }
}
