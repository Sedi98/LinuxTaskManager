//! Analyze wait chain: what a process waits for, who holds that, and what they wait for in turn.
//!
//! Linux names the kernel function a thread sleeps in, but only root may know with which file or
//! lock. So the other side is named only where it can be found out: file locks, child processes,
//! debuggers, and a pipe or socket that is the process's only one.

use crate::{
    lang::{mark, tf, tr},
    commands, ops,
    resources::{inode_of, pids},
    rows::RowId,
    sampler::{Proc, ProcId, Snapshot},
    table_page::{Reveal, TablePage},
    ui::icon,
};
use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        dialog::DialogButtonProps,
        h_flex,
        notification::Notification,
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{collections::HashMap, fs, os::unix::fs::{MetadataExt as _, PermissionsExt as _}, process::Command, sync::Arc};

/// Processes named for one wait; more would hide the rest.
const MOST: usize = 5;
const DEEPEST: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Reason {
    Running,
    Lock,
    Child,
    PipeData,
    PipeRoom,
    Socket,
    Network,
    Suspended,
    Debugger,
    Ended,
    Device,
    Thread,
    Events,
    Time,
    Signal,
    Other,
    Hidden,
}

/// From a thread's state and the kernel function it sleeps in, whose names differ between versions.
fn reason(state: char, function: &str) -> Reason {
    let has = |parts: &[&str]| parts.iter().any(|p| function.contains(p));
    match state {
        'R' => return Reason::Running,
        'T' => return Reason::Suspended,
        't' => return Reason::Debugger,
        'Z' | 'X' => return Reason::Ended,
        _ => {}
    }
    if has(&["locks_lock", "fcntl_setlk", "posix_lock", "flock_lock", "do_lock_file"]) {
        Reason::Lock
    } else if has(&["do_wait", "kernel_wait4", "vfork", "kernel_clone"]) {
        Reason::Child
    } else if has(&["pipe_read"]) {
        Reason::PipeData
    } else if has(&["pipe_write"]) {
        Reason::PipeRoom
    } else if has(&["unix_stream", "unix_wait", "skb_wait"]) {
        Reason::Socket
    } else if has(&["sk_wait", "sk_stream", "inet_csk", "inet_wait"]) {
        Reason::Network
    } else if state == 'D' {
        Reason::Device
    } else if has(&["futex"]) {
        Reason::Thread
    } else if has(&["poll", "select"]) {
        Reason::Events
    } else if has(&["nanosleep"]) {
        Reason::Time
    } else if has(&["sigsuspend", "sigtimedwait", "do_sigwait"]) || function == "pause" {
        Reason::Signal
    } else if matches!(function, "" | "0") {
        Reason::Hidden
    } else {
        Reason::Other
    }
}

/// A line of `/proc/locks`. Those that wait share the number of the lock they wait for.
#[derive(Clone, Debug, PartialEq)]
struct FileLock {
    number: String,
    waits: bool,
    /// Who asked for it. It can have ended, or be -1.
    pid: i32,
    /// Device and inode.
    file: String,
}

fn parse_locks(text: &str) -> Vec<FileLock> {
    let parse = |line: &str| {
        let (number, rest) = line.split_once(':')?;
        let waits = rest.contains("->");
        let f: Vec<&str> = rest.split_whitespace().filter(|w| *w != "->").collect();
        Some(FileLock { number: number.trim().into(), waits, pid: f.get(3)?.parse().ok()?, file: f.get(4)?.to_string() })
    };
    text.lines().filter_map(parse).collect()
}

/// The two ends of every pair of connected sockets, by inode, from `ss -xHn`.
fn parse_pairs(text: &str) -> HashMap<u64, u64> {
    let pair = |line: &str| {
        let f: Vec<&str> = line.split_whitespace().rev().take(3).collect();
        let (theirs, own): (u64, u64) = (f.first()?.parse().ok()?, f.get(2)?.parse().ok()?);
        (theirs != 0).then_some((own, theirs))
    };
    text.lines().filter_map(pair).collect()
}

/// A process as the dialog names it.
#[derive(Clone, Debug, PartialEq)]
struct Who {
    id: ProcId,
    name: SharedString,
}

/// Something that threads of a process wait for.
#[derive(Clone, Debug, PartialEq)]
struct Wait {
    text: String,
    on: Vec<i32>,
    /// Nothing but those it is `on` can end it.
    certain: bool,
}

/// What the chain is made from; tests make up their own.
trait World {
    fn who(&self, pid: i32) -> Option<Who>;
    fn waits(&self, pid: i32) -> Vec<Wait>;
}

#[derive(Clone, Debug, PartialEq)]
struct Node {
    depth: usize,
    who: Who,
    lines: Vec<String>,
}

#[derive(Debug, Default, PartialEq)]
struct Chain {
    nodes: Vec<Node>,
    /// The process waits for another one that could be found.
    waits: bool,
    /// Some processes wait for each other, and nothing else can end that.
    deadlock: bool,
}

impl Chain {
    fn new(world: &impl World, pid: i32) -> Self {
        let mut chain = Self::default();
        chain.follow(world, pid, &mut vec![(pid, true)]);
        chain.waits = chain.nodes.len() > 1;
        chain
    }

    /// `path` leads here: each process, and whether the step to it is certain.
    fn follow(&mut self, world: &impl World, pid: i32, path: &mut Vec<(i32, bool)>) {
        let Some(who) = world.who(pid) else { return };
        let depth = path.len() - 1;
        let waits = world.waits(pid);
        let lines = waits.iter().map(|w| w.text.clone()).collect();
        self.nodes.push(Node { depth, who, lines });
        for wait in waits {
            for next in &wait.on {
                if let Some(at) = path.iter().position(|(p, _)| p == next) {
                    let circle = wait.certain && path[at + 1..].iter().all(|(_, certain)| *certain);
                    self.deadlock |= circle;
                    self.mention(world, *next, depth + 1, if circle { tr("Waits for the above: a deadlock") } else { tr("Already listed above") });
                } else if self.nodes.iter().any(|n| n.who.id.pid == *next) {
                    self.mention(world, *next, depth + 1, tr("Already listed above"));
                } else if path.len() < DEEPEST {
                    path.push((*next, wait.certain));
                    self.follow(world, *next, path);
                    path.pop();
                } else {
                    self.mention(world, *next, depth + 1, tr("The chain goes on from here"));
                }
            }
        }
    }

    fn mention(&mut self, world: &impl World, pid: i32, depth: usize, line: &str) {
        if let Some(who) = world.who(pid) {
            self.nodes.push(Node { depth, who, lines: vec![line.into()] });
        }
    }

    fn headline(&self) -> String {
        let Some(first) = self.nodes.first() else { return tr("This process has ended.").into() };
        let name = &first.who.name;
        if self.deadlock {
            tr("Some of these processes wait for each other. They stay stuck until one of them ends.").into()
        } else if self.waits {
            tf!("“{name}” is waiting for another process.", name)
        } else if first.lines.iter().any(|l| l == tr(HIDDEN)) {
            tf!("Linux doesn’t tell you what “{name}” is waiting for.", name)
        } else {
            tf!("“{name}” isn’t known to be waiting for another process.", name)
        }
    }

    fn text(&self) -> String {
        let line = |n: &Node| {
            let space = "  ".repeat(n.depth);
            let lines = n.lines.iter().map(|l| format!("{space}  {l}\n")).collect::<String>();
            format!("{space}{} (PID {})\n{lines}", n.who.name, n.who.id.pid)
        };
        format!("{}\n\n{}", self.headline(), self.nodes.iter().map(line).collect::<String>())
    }
}

const HIDDEN: &str = mark("Waiting, but Linux tells only root for what");

/// Who has which end of a pipe, and which sockets.
#[derive(Default)]
struct Ends {
    /// By inode: process, and whether it can read and write.
    pipes: HashMap<u64, Vec<(i32, bool, bool)>>,
    sockets: HashMap<u64, Vec<i32>>,
}

impl Ends {
    fn read() -> Self {
        let mut ends = Self::default();
        for pid in pids() {
            for (_, target, mode) in open(pid) {
                if let Some(inode) = inode_of(&target, "pipe") {
                    ends.pipes.entry(inode).or_default().push((pid, mode & 0o400 != 0, mode & 0o200 != 0));
                } else if let Some(inode) = inode_of(&target, "socket") {
                    ends.sockets.entry(inode).or_default().push(pid);
                }
            }
        }
        ends
    }

    /// The other side of the pipe `pid` reads from, or writes to. `None` if it has several.
    fn across_pipe(&self, pid: i32, reads: bool) -> Option<Vec<i32>> {
        let has = |end: &(i32, bool, bool), read: bool| if read { end.1 } else { end.2 };
        let mut own = self.pipes.values().filter(|ends| ends.iter().any(|e| e.0 == pid && has(e, reads)));
        let pipe = own.next()?;
        own.next().is_none().then(|| others(pipe.iter().filter(|e| has(e, !reads)).map(|e| e.0), pid))
    }

    fn across_socket(&self, pid: i32, pairs: &HashMap<u64, u64>) -> Option<Vec<i32>> {
        let mut own = self.sockets.iter().filter(|(_, pids)| pids.contains(&pid));
        let (inode, _) = own.next()?;
        if own.next().is_some() {
            return None;
        }
        Some(others(self.sockets.get(pairs.get(inode)?)?.iter().copied(), pid))
    }
}

fn others(pids: impl Iterator<Item = i32>, own: i32) -> Vec<i32> {
    let mut pids: Vec<i32> = pids.filter(|p| *p != own).collect();
    pids.sort();
    pids.dedup();
    pids
}

/// The files a process has open: their numbers, what they lead to and how they were opened.
fn open(pid: i32) -> impl Iterator<Item = (String, String, u32)> {
    let entries = fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten();
    entries.filter_map(|e| {
        let target = fs::read_link(e.path()).ok()?.to_string_lossy().into_owned();
        let mode = fs::symlink_metadata(e.path()).ok()?.permissions().mode();
        Some((e.file_name().to_string_lossy().into_owned(), target, mode))
    })
}

struct Linux {
    snapshot: Arc<Snapshot>,
    locks: Vec<FileLock>,
    ends: Ends,
    pairs: HashMap<u64, u64>,
}

impl Linux {
    fn read(snapshot: Arc<Snapshot>) -> Self {
        // Without the program, sockets have no known other side.
        let pairs = Command::new("ss").arg("-xHn").output().map(|o| parse_pairs(&String::from_utf8_lossy(&o.stdout)));
        Self {
            snapshot,
            locks: parse_locks(&fs::read_to_string("/proc/locks").unwrap_or_default()),
            ends: Ends::read(),
            pairs: pairs.unwrap_or_default(),
        }
    }

    /// Those whose open file carries the lock: the process that asked for it may have ended, or
    /// closed the file, and left it to one that it started.
    fn holders(&self, lock: &FileLock) -> Vec<i32> {
        let carries = |pid: i32| {
            let texts = fs::read_dir(format!("/proc/{pid}/fdinfo")).into_iter().flatten().flatten();
            texts.filter_map(|e| fs::read_to_string(e.path()).ok()).any(|text| {
                let locks = text.lines().filter_map(|l| l.strip_prefix("lock:"));
                locks.flat_map(parse_locks).any(|l| !l.waits && l.file == lock.file)
            })
        };
        pids().into_iter().filter(|pid| carries(*pid)).collect()
    }

    fn lock_waits(&self, pid: i32) -> Vec<Wait> {
        let wait = |own: &FileLock| {
            let lock = self.locks.iter().find(|l| !l.waits && l.number == own.number);
            let on = match lock {
                Some(lock) => match self.holders(lock) {
                    // Other users' files can't be read, but who asked for the lock is known.
                    none if none.is_empty() => Some(lock.pid).filter(|p| self.who(*p).is_some()).into_iter().collect(),
                    found => found,
                },
                None => Vec::new(),
            };
            let inode = own.file.rsplit(':').next().and_then(|n| n.parse::<u64>().ok());
            let path = open(pid).find(|(fd, target, _)| {
                target.starts_with('/') && fs::metadata(format!("/proc/{pid}/fd/{fd}")).ok().map(|m| m.ino()) == inode
            });
            let file = path.map_or(tr("a file").into(), |(_, target, _)| target);
            let text = match on.is_empty() {
                true => tf!("Waiting for the lock on {file}, held by a process that Linux doesn’t name", file),
                false => tf!("Waiting for the lock on {file}", file),
            };
            Wait { text, certain: on.len() == 1, on }
        };
        self.locks.iter().filter(|l| l.waits && l.pid == pid).map(wait).collect()
    }

    /// Every thread's reason, with how many share it.
    fn reasons(&self, pid: i32) -> Vec<(Reason, usize)> {
        let mut found: Vec<(Reason, usize)> = Vec::new();
        let Some(who) = self.who(pid) else { return found };
        for tid in ops::threads(who.id) {
            let base = format!("/proc/{pid}/task/{tid}");
            let stat = fs::read(format!("{base}/stat")).unwrap_or_default();
            let stat = String::from_utf8_lossy(&stat);
            let Some(state) = stat.rsplit_once(')').and_then(|(_, rest)| rest.trim_start().chars().next()) else { continue };
            let why = reason(state, fs::read_to_string(format!("{base}/wchan")).unwrap_or_default().trim());
            match found.iter_mut().find(|(r, _)| *r == why) {
                Some((_, n)) => *n += 1,
                None => found.push((why, 1)),
            }
        }
        found
    }

    fn tracer(pid: i32) -> Option<i32> {
        let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        status.lines().find_map(|l| l.strip_prefix("TracerPid:"))?.trim().parse().ok().filter(|pid| *pid > 0)
    }

    fn explain(&self, pid: i32, why: Reason) -> (String, Vec<i32>, bool) {
        let alone = |text: &str| (text.to_string(), Vec::new(), false);
        // The other end, if there is only one it can be.
        let end = |text: &str, found: Option<Vec<i32>>| match found {
            Some(on) if !on.is_empty() => (text.to_string(), on, false),
            Some(_) => (tf!("{text}; no other process you can see has the other end", text), Vec::new(), false),
            None => (tf!("{text}; Linux doesn’t tell whose", text), Vec::new(), false),
        };
        match why {
            Reason::Running => alone(tr("Running")),
            Reason::Lock => alone(tr("Waiting for the lock on a file")),
            Reason::Child => {
                let children: Vec<i32> = self.snapshot.procs.iter().filter(|p| p.ppid == pid).map(|p| p.id.pid).collect();
                let text = if children.len() > 1 { tr("Waiting for a program it started, one of these") } else { tr("Waiting for a program it started") };
                let certain = children.len() == 1;
                (text.into(), children, certain)
            }
            Reason::PipeData => end(tr("Waiting for data from a pipe"), self.ends.across_pipe(pid, true)),
            Reason::PipeRoom => end(tr("Waiting until somebody reads from a full pipe"), self.ends.across_pipe(pid, false)),
            Reason::Socket => end(tr("Waiting for data from another program"), self.ends.across_socket(pid, &self.pairs)),
            Reason::Network => alone(tr("Waiting for the network")),
            Reason::Suspended => alone(tr("Suspended, until it is resumed")),
            Reason::Debugger => (tr("Stopped by a debugger").into(), Self::tracer(pid).into_iter().collect(), false),
            Reason::Ended => {
                let parent = self.snapshot.procs.iter().find(|p| p.id.pid == pid).map(|p| p.ppid);
                (tr("Ended, but the program that started it hasn’t noticed").into(), parent.into_iter().collect(), false)
            }
            Reason::Device => alone(tr("Waiting for a disk or another device")),
            Reason::Thread => alone(tr("Waiting for another thread, or for work from one")),
            Reason::Events => alone(tr("Waiting for something to do")),
            Reason::Time => alone(tr("Sleeping for a set time")),
            Reason::Signal => alone(tr("Waiting for a signal")),
            Reason::Other => alone(tr("Waiting inside Linux")),
            Reason::Hidden => alone(tr(HIDDEN)),
        }
    }
}

impl World for Linux {
    fn who(&self, pid: i32) -> Option<Who> {
        let p = self.snapshot.procs.iter().find(|p| p.id.pid == pid)?;
        Some(Who { id: p.id, name: p.name.to_string().into() })
    }

    fn waits(&self, pid: i32) -> Vec<Wait> {
        let mut waits = self.lock_waits(pid);
        let known_lock = !waits.is_empty();
        let reasons = self.reasons(pid);
        let total: usize = reasons.iter().map(|(_, n)| n).sum();
        // While other threads can go on, they may let go of what somebody waits for.
        waits.iter_mut().for_each(|w| w.certain &= total == 1);
        for (why, count) in reasons {
            // The list of locks says more, and where only root may know the rest too.
            if known_lock && (why == Reason::Lock || why == Reason::Hidden) {
                continue;
            }
            let (mut text, mut on, certain) = self.explain(pid, why);
            if total > 1 {
                text += &tf!(" ({count} of {total} threads)", count, total);
            }
            if on.len() > MOST {
                text += &tf!("; {count} of {total} are listed", count = MOST, total = on.len());
                on.truncate(MOST);
            }
            waits.push(Wait { text, on, certain: certain && total == 1 });
        }
        // Those that lead on come first.
        waits.sort_by_key(|w| w.on.is_empty());
        waits
    }
}

struct Report {
    chain: Chain,
    page: Entity<TablePage>,
}

impl Render for Report {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let rows = self.chain.nodes.iter().enumerate().map(|(ix, node)| {
            let title = format!("{} (PID {})", node.who.name, node.who.id.pid);
            let (page, id) = (self.page.clone(), node.who.id);
            h_flex()
                .id(("wait", ix))
                .role(Role::ListItem)
                .aria_label(format!("{title}: {}", node.lines.join(", ")))
                .items_start()
                .gap_2()
                .pl(rems(node.depth as f32 * 1.25))
                .text_sm()
                .child(icon(if node.depth == 0 { "app-window" } else { "corner-down-right" }).small().mt_0p5().text_color(theme.muted_foreground))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_medium().child(title.clone()))
                        .children(node.lines.iter().map(|l| div().text_color(theme.muted_foreground).child(l.clone()))),
                )
                .when(ix > 0, |this| {
                    this.child(
                        Button::new(("go", ix)).ghost().xsmall().label(tr("Go to details")).accessibility_label(tf!("Go to {title}", title)).on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                page.update(cx, |_, cx| cx.emit(Reveal(RowId::Proc(id))));
                            },
                        ),
                    )
                })
        });
        // A small window, or a long chain, scrolls and keeps the buttons in view.
        let rem = window.rem_size();
        let room = (window.viewport_size().height - rem * 19.).max(rem * 7.);
        v_flex()
            .gap_4()
            .child(div().text_color(if self.chain.deadlock { theme.red } else { theme.foreground }).child(self.chain.headline()))
            .child(v_flex().max_h(room).child(
                v_flex().id("chain").role(Role::List).min_h_0().overflow_y_scrollbar().child(v_flex().pr_3().gap_3().children(rows)),
            ))
    }
}

/// Looks up the chain, then opens the dialog.
pub fn open_dialog(p: &Proc, snapshot: Arc<Snapshot>, page: Entity<TablePage>, window: &mut Window, cx: &mut App) {
    let (id, name) = (p.id, p.name.clone());
    let work = move || {
        if !ops::same_process(id) {
            return Err(tr("This process has ended.").to_string().into());
        }
        Ok(Chain::new(&Linux::read(snapshot), id.pid))
    };
    let show = move |chain: Chain, window: &mut Window, cx: &mut App| {
        let text = chain.text();
        let report = cx.new(|_| Report { chain, page });
        window.open_alert_dialog(cx, move |dialog, window, _| {
            let text = text.clone();
            dialog.confirm().width(window.rem_size() * 36.).title(tf!("Wait chain of “{name}”", name)).child(report.clone()).button_props(
                DialogButtonProps::default()
                    .show_cancel(true)
                    .ok_text(tr("Copy"))
                    .ok_variant(ButtonVariant::Primary)
                    .cancel_text(tr("Close"))
                    .on_ok(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        window.push_notification(Notification::success(tr("Wait chain copied.")), cx);
                        false
                    }),
            )
        });
    };
    commands::fetch(work, show, window, cx);
}

#[cfg(test)]
mod tests {
    use super::{Chain, Ends, FileLock, Reason, Wait, Who, World, parse_locks, parse_pairs, reason};
    use crate::sampler::ProcId;

    struct Made(Vec<(i32, Vec<i32>, bool)>);

    impl World for Made {
        fn who(&self, pid: i32) -> Option<Who> {
            self.0.iter().any(|p| p.0 == pid).then(|| Who { id: ProcId { pid, start: 1 }, name: format!("p{pid}").into() })
        }

        fn waits(&self, pid: i32) -> Vec<Wait> {
            let own = self.0.iter().filter(|p| p.0 == pid);
            own.map(|(_, on, certain)| Wait { text: "w".into(), on: on.clone(), certain: *certain }).collect()
        }
    }

    fn shape(chain: &Chain) -> Vec<(i32, usize)> {
        chain.nodes.iter().map(|n| (n.who.id.pid, n.depth)).collect()
    }

    #[test]
    fn a_chain_goes_on_to_whoever_waits_for_nobody() {
        let chain = Chain::new(&Made(vec![(1, vec![2, 9], true), (2, vec![3], false), (3, vec![], true)]), 1);
        assert_eq!(shape(&chain), [(1, 0), (2, 1), (3, 2)], "9 is unknown and left out");
        assert!(chain.waits && !chain.deadlock);
        let alone = Chain::new(&Made(vec![(1, vec![], true)]), 1);
        assert!(!alone.waits && alone.headline().contains("isn’t known"));
    }

    #[test]
    fn only_a_certain_circle_is_a_deadlock() {
        let circle = |last| Chain::new(&Made(vec![(1, vec![2], true), (2, vec![3], true), (3, vec![2], last)]), 1);
        assert!(circle(true).deadlock, "also one that the process itself is not part of");
        assert!(!circle(false).deadlock);
        assert_eq!(shape(&circle(true)), [(1, 0), (2, 1), (3, 2), (2, 3)]);
        // The uncertain step leads to the circle, not around it.
        assert!(Chain::new(&Made(vec![(1, vec![2], false), (2, vec![3], true), (3, vec![2], true)]), 1).deadlock);
    }

    #[test]
    fn a_long_chain_stops() {
        let chain = Chain::new(&Made((1..50).map(|n| (n, vec![n + 1], true)).collect()), 1);
        assert_eq!(chain.nodes.len(), super::DEEPEST + 1);
        assert_eq!(chain.nodes.last().unwrap().lines, ["The chain goes on from here"]);
    }

    #[test]
    fn locks_name_who_has_them_and_who_waits() {
        let text = "19: FLOCK  ADVISORY  WRITE 48820 00:38:2923 0 EOF\n19: -> FLOCK  ADVISORY  WRITE 48821 00:38:2923 0 EOF\n10: OFDLCK ADVISORY  WRITE -1 00:38:2953 0 EOF\n";
        let locks = parse_locks(text);
        let lock = |waits, pid| FileLock { number: "19".into(), waits, pid, file: "00:38:2923".into() };
        assert_eq!(locks[..2], [lock(false, 48820), lock(true, 48821)]);
        assert_eq!((locks.len(), locks[2].pid), (3, -1));
        // As `fdinfo` has it, after its `lock:`.
        assert_eq!(parse_locks("\t1: FLOCK  ADVISORY  WRITE 5 00:38:7 0 EOF")[0].file, "00:38:7");
    }

    #[test]
    fn the_other_end_is_named_only_if_there_is_one() {
        let mut ends = Ends { pipes: [(1, vec![(10, true, false), (11, false, true), (10, false, true)])].into(), sockets: [(5, vec![10]), (6, vec![12])].into() };
        assert_eq!((ends.across_pipe(10, true), ends.across_pipe(11, false)), (Some(vec![11]), Some(vec![10])));
        let pairs = parse_pairs("u_str ESTAB 0 0 /run/a b 5 * 6\nu_str LISTEN 0 0 /run/x 8 * 0\n");
        assert_eq!((pairs.len(), ends.across_socket(10, &pairs)), (1, Some(vec![12])));
        ends.pipes.insert(2, vec![(10, true, false)]);
        ends.sockets.insert(7, vec![10]);
        assert_eq!((ends.across_pipe(10, true), ends.across_socket(10, &pairs)), (None, None));
    }

    #[test]
    fn kernel_functions_become_reasons() {
        for (state, function, expected) in [
            ('S', "locks_lock_inode_wait", Reason::Lock),
            ('S', "anon_pipe_read", Reason::PipeData),
            ('S', "__futex_wait", Reason::Thread),
            ('S', "do_sys_poll", Reason::Events),
            ('S', "unix_stream_read_generic", Reason::Socket),
            ('S', "0", Reason::Hidden),
            ('R', "0", Reason::Running),
            ('D', "io_schedule", Reason::Device),
            ('D', "kernel_clone", Reason::Child),
            ('T', "do_signal_stop", Reason::Suspended),
            ('S', "wait_woken", Reason::Other),
        ] {
            assert_eq!(reason(state, function), expected, "{function}");
        }
    }
}
