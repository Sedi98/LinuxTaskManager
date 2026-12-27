//! Turns snapshots, services and startup entries into sorted, filtered table rows.
//! Knows nothing about rendering.

use crate::{
    lang::{fold, mark, tf, tr},
    apps::{KERNEL, Kind},
    commands::{Target, is_efficient, priority},
    format, history,
    ops::{Service, Startup},
    power,
    resources::{OpenFile, Resources, Socket},
    sessions::{Logins, Session},
    settings::Percent,
    startup::{self, Impact},
    sampler::{Proc, ProcId, Snapshot},
    shell::Page,
    windows::Window,
};
use gpui_kit::SharedString;
use std::{cmp::Ordering, collections::HashMap, collections::HashSet, path::Path, sync::Arc};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RowId {
    Section(Kind),
    Group(Arc<str>),
    User(Arc<str>),
    Proc(ProcId),
    /// A window of an app, by the desktop's name for it.
    Window(Arc<str>),
    Service { unit: Arc<str>, user: bool },
    Startup(Arc<str>),
    /// An app in the history, by its key there. It may not be running.
    Past(Arc<str>),
    /// A connection or listening port, and the process it is listed for, if that is known.
    Socket { inode: u64, holder: Option<ProcId> },
    File { holder: ProcId, path: Arc<str> },
}

#[derive(Clone, Debug, Default)]
pub struct Cell {
    pub text: SharedString,
    /// The English name of a value from a fixed set, such as a status: it is the same in every language.
    pub key: &'static str,
    /// Sorts numerically when present, by text otherwise.
    pub number: Option<f64>,
    /// 0..=1, how much of the machine this value takes.
    pub heat: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    Moderate,
    High,
}

impl Cell {
    /// Marks values worth noticing: a twentieth of the machine, or a quarter of it.
    pub fn load(&self) -> Option<Load> {
        match self.heat? {
            0.25.. => Some(Load::High),
            0.05.. => Some(Load::Moderate),
            _ => None,
        }
    }

    /// Whether the value reads as zero or unknown, even if a trace is there.
    pub fn is_nothing(&self) -> bool {
        self.number.is_some() && (self.key == "Very low" || matches!(self.text.as_ref(), "0" | "0%" | "0 B" | "0 B/s" | "–" | "0:00:00"))
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub id: RowId,
    pub depth: u8,
    /// `Some(open)` when the row has children.
    pub open: Option<bool>,
    /// How many processes or rows it stands for, when that is more than one thing.
    pub count: Option<usize>,
    pub icon: Option<Arc<Path>>,
    pub cells: Vec<Cell>,
}

#[derive(Clone, Copy)]
pub struct ColumnSpec {
    /// Also names the column in `columns.json`, so it can't change later.
    pub key: &'static str,
    pub name: &'static str,
    /// In rems, so columns follow the interface zoom.
    pub width: f32,
    pub numeric: bool,
    /// Left out until the user asks for it.
    pub hidden: bool,
}

impl ColumnSpec {
    const fn hidden(self) -> Self {
        Self { hidden: true, ..self }
    }
}

const fn col(key: &'static str, name: &'static str, width: f32) -> ColumnSpec {
    ColumnSpec { key, name, width, numeric: false, hidden: false }
}

const fn num(key: &'static str, name: &'static str, width: f32) -> ColumnSpec {
    ColumnSpec { key, name, width, numeric: true, hidden: false }
}

const PROCESSES: &[ColumnSpec] = &[
    col("name", "Name", 22.),
    num("pid", "PID", 5.5),
    col("status", "Status", 9.75),
    num("cpu", "CPU", 5.75),
    num("memory", "Memory", 7.5),
    num("disk", "Disk", 7.),
    num("network", "Network", 7.5),
    num("gpu", "GPU", 5.5),
    // From here on only Processes has them; Users has its own instead.
    col("type", "Type", 10.5).hidden(),
    col("publisher", "Publisher", 10.).hidden(),
    col("process", "Process name", 10.).hidden(),
    col("command", "Command line", 24.).hidden(),
    col("gpu_engine", "GPU engine", 7.5).hidden(),
    num("power", "Power usage", 8.).hidden(),
    num("power_trend", "Power usage trend", 10.).hidden(),
];
/// The columns that Processes and Users share.
const SHARED: usize = 8;
const USERS: &[ColumnSpec] = &{
    let mut all = [PROCESSES[0]; SHARED + 3];
    let mut ix = 0;
    while ix < SHARED {
        all[ix] = PROCESSES[ix];
        ix += 1;
    }
    all[SHARED] = col("session_id", "ID", 5.).hidden();
    all[SHARED + 1] = col("session", "Session", 9.5).hidden();
    all[SHARED + 2] = col("client", "Client name", 10.).hidden();
    all
};
const DETAILS: &[ColumnSpec] = &[
    col("name", "Name", 13.),
    num("pid", "PID", 5.5),
    col("status", "Status", 6.5),
    col("user", "User name", 7.),
    num("cpu", "CPU", 5.),
    num("time", "CPU time", 6.5),
    num("memory", "Memory", 6.5),
    num("threads", "Threads", 5.5),
    col("priority", "Priority", 7.5),
    num("working_set", "Working set", 7.).hidden(),
    num("peak", "Peak working set", 9.).hidden(),
    num("delta", "Working set delta", 9.).hidden(),
    num("commit", "Commit size", 7.5).hidden(),
    num("faults", "Page faults", 7.5).hidden(),
    num("io_reads", "I/O reads", 7.).hidden(),
    num("io_writes", "I/O writes", 7.).hidden(),
    num("io_read_bytes", "I/O read bytes", 8.).hidden(),
    num("io_write_bytes", "I/O write bytes", 8.).hidden(),
    num("handles", "Handles", 5.5).hidden(),
    num("session", "Session ID", 6.5).hidden(),
    col("arch", "Architecture", 7.).hidden(),
    col("elevated", "Elevated", 5.5).hidden(),
    col("description", "Description", 18.).hidden(),
    num("gpu", "GPU", 5.5).hidden(),
    col("gpu_engine", "GPU engine", 7.5).hidden(),
    num("gpu_memory", "GPU memory", 7.5).hidden(),
    col("command", "Command line", 40.),
];
const HISTORY: &[ColumnSpec] = &[
    col("name", "Name", 22.),
    num("cpu_time", "CPU time", 9.),
    num("network", "Network", 9.),
    num("metered", "Metered network", 10.),
];
const STARTUP: &[ColumnSpec] = &[
    col("name", "Name", 15.),
    col("status", "Status", 6.5),
    col("impact", "Startup impact", 8.),
    col("running", "Running now", 7.5),
    col("publisher", "Publisher", 10.),
    col("source", "Source", 5.5),
    num("startup_disk", "Disk I/O at startup", 10.).hidden(),
    num("startup_cpu", "CPU at startup", 8.5).hidden(),
    col("command", "Command", 32.),
];
const SERVICES: &[ColumnSpec] = &[
    col("name", "Name", 14.5),
    num("pid", "PID", 5.5),
    col("status", "Status", 8.),
    col("startup", "Startup type", 7.),
    col("scope", "Scope", 5.5),
    // systemd calls it a slice: services that share limits and are listed together.
    col("group", "Group", 6.5),
    col("description", "Description", 30.),
];

const CONNECTIONS: &[ColumnSpec] = &[
    col("name", "Name", 15.),
    num("pid", "PID", 5.5),
    col("protocol", "Protocol", 5.5),
    col("local", "Local address", 10.),
    num("local_port", "Local port", 6.),
    col("remote", "Remote address", 10.),
    num("remote_port", "Remote port", 6.75),
    col("state", "State", 9.),
    col("user", "User name", 7.).hidden(),
];
const PORTS: &[ColumnSpec] = &[
    col("name", "Name", 15.),
    num("pid", "PID", 5.5),
    num("port", "Port", 5.),
    col("protocol", "Protocol", 5.5),
    col("local", "Address", 11.),
    col("open_to", "Open to", 9.),
    col("user", "User name", 7.),
];
const FILES: &[ColumnSpec] = &[
    col("name", "Name", 15.),
    num("pid", "PID", 5.5),
    col("access", "Access", 9.),
    col("user", "User name", 7.).hidden(),
    col("path", "File", 30.),
];

pub fn columns(page: Page) -> &'static [ColumnSpec] {
    match page {
        Page::Details => DETAILS,
        Page::Startup => STARTUP,
        Page::History => HISTORY,
        Page::Services => SERVICES,
        Page::Users => USERS,
        Page::Connections => CONNECTIONS,
        Page::Ports => PORTS,
        Page::Files => FILES,
        _ => PROCESSES,
    }
}

/// The column that usually takes whatever width is left, and its minimum in rems.
pub fn flexible_column(page: Page) -> (usize, f32) {
    match page {
        Page::Details | Page::Services | Page::Files => (columns(page).len() - 1, 16.),
        Page::Startup => (columns(page).len() - 1, 12.),
        Page::Connections => (0, 12.),
        _ => (0, 15.),
    }
}

#[derive(Default)]
pub struct Source {
    pub snapshot: Arc<Snapshot>,
    pub services: Vec<Service>,
    pub startup: Vec<Startup>,
    pub logins: Logins,
    /// What programs have open, once it was read.
    pub resources: Option<Arc<Resources>>,
}

pub struct View {
    pub page: Page,
    /// Column and whether it descends.
    pub sort: (usize, bool),
    pub query: String,
    /// Rows switched from their usual state: sections start open, everything else closed.
    pub toggled: HashSet<RowId>,
    /// Leave out the kernel's own threads.
    pub hide_kernel: bool,
    /// Put apps, background and system processes under headings of their own.
    pub grouped: bool,
    /// Which figures are shares instead of amounts.
    pub percent: Percent,
    /// Call users by their full names.
    pub full_names: bool,
    /// List background and system processes in the history too.
    pub full_history: bool,
    /// On Resource Monitor, the process or app that everything listed belongs to.
    pub only: Option<RowId>,
}

impl View {
    fn lists(&self, p: &Proc) -> bool {
        !(self.hide_kernel && p.kernel)
    }
}

fn text(s: impl Into<SharedString>) -> Cell {
    Cell { text: s.into(), ..Default::default() }
}

fn number(s: impl Into<SharedString>, n: f64) -> Cell {
    Cell { text: s.into(), number: Some(n), ..Default::default() }
}

/// A value from a fixed set, by its English name.
fn word(english: &'static str) -> Cell {
    Cell { key: english, ..text(tr(english)) }
}

/// Sorts below every value that is known.
fn unknown() -> Cell {
    number("–", f64::NEG_INFINITY)
}

/// `show` writes a value that may be unknown.
fn known(value: Option<u64>, show: impl Fn(u64) -> String) -> Cell {
    value.map_or_else(unknown, |n| number(show(n), n as f64))
}

fn heated(s: impl Into<SharedString>, n: f64, share: f64) -> Cell {
    Cell { text: s.into(), number: Some(n), heat: Some(share.clamp(0., 1.) as f32), ..Default::default() }
}

fn compare(a: &Cell, b: &Cell) -> Ordering {
    match (a.number, b.number) {
        (Some(x), Some(y)) => x.total_cmp(&y),
        _ => a.text.to_lowercase().cmp(&b.text.to_lowercase()),
    }
}

fn sort_rows<T>(rows: &mut [T], cells: impl Fn(&T) -> &[Cell], (col, desc): (usize, bool)) {
    rows.sort_by(|a, b| {
        let (a, b) = (cells(a), cells(b));
        let order = compare(&a[col], &b[col]);
        // Ties fall back to the name so equal rows don't trade places.
        (if desc { order.reverse() } else { order }).then_with(|| compare(&a[0], &b[0]))
    });
}

pub fn state_name(state: char) -> &'static str {
    match state {
        'R' => mark("Running"),
        'T' | 't' => mark("Suspended"),
        'Z' => mark("Zombie"),
        'D' => mark("Waiting"),
        'X' => mark("Ended"),
        _ => mark("Sleeping"),
    }
}

/// The status of an app with a window that doesn't answer.
pub const NOT_RESPONDING: &str = mark("Not responding");

/// The process the others in a group come from.
fn main_process<'a>(procs: &[&'a Proc]) -> Option<&'a Proc> {
    let inside = |pid| procs.iter().any(|p| p.id.pid == pid);
    procs.iter().copied().filter(|p| !inside(p.ppid)).min_by_key(|p| (p.id.start, p.id.pid))
}

/// A rate that is unknown when no process in the group reveals it.
/// `percent` turns bytes a second into a share, for those who prefer it.
fn rate_cell(rates: impl Iterator<Item = Option<f64>>, busy: f64, percent: Option<f64>) -> Cell {
    match rates.flatten().reduce(|a, b| a + b) {
        Some(n) => {
            let text = match percent {
                Some(each) => format::percent((n * each).min(100.) as f32),
                None => format::rate(n),
            };
            heated(text, n, n / busy)
        }
        None => number("–", -1.),
    }
}

/// What it takes to show amounts as shares.
struct Shares {
    mem_total: f64,
    memory: bool,
    /// Percent for each byte a second. `None` shows the amount.
    disk: Option<f64>,
    network: Option<f64>,
}

impl Shares {
    fn new(s: &Snapshot, percent: Percent) -> Self {
        // Linux tells how long a disk is busy, but not for whom. Each process gets the part of
        // that time that it has of the traffic, so the column adds up to the total above it.
        let on_disks: f64 = s.disks.iter().map(|d| d.read + d.write).sum();
        let of_procs: f64 = s.procs.iter().filter_map(|p| p.disk).sum();
        let traffic = on_disks.max(of_procs).max(1.);
        Self {
            mem_total: s.mem.total.max(1) as f64,
            memory: percent.memory,
            disk: percent.disk.then(|| s.disk_active() as f64 / traffic),
            network: s.link_speed().filter(|_| percent.network).map(|speed| 100. / speed),
        }
    }
}

/// `main` is the process that the row is named after, if there is one.
/// `hung` says that one of its windows doesn't respond.
fn usage_cells(title: SharedString, main: Option<&Proc>, procs: &[&Proc], hung: bool, shares: &Shares) -> Vec<Cell> {
    let cpu: f64 = procs.iter().map(|p| p.cpu as f64).sum();
    let mem = procs.iter().map(|p| p.mem).sum::<u64>() as f64;
    let mem_share = mem / shares.mem_total;
    let mem_text =
        if shares.memory { format::percent(mem_share as f32 * 100.) } else { format::bytes(mem) };
    let gpu = procs.iter().map(|p| p.gpu as f64).sum::<f64>().min(100.);
    let status = if procs.iter().all(|p| matches!(p.state, 'T' | 't')) {
        mark("Suspended")
    } else if procs.iter().all(|p| p.state == 'Z') {
        mark("Zombie")
    } else if hung {
        NOT_RESPONDING
    } else if procs.iter().all(|p| is_efficient(p)) {
        mark("Efficiency mode")
    } else {
        mark("Running")
    };
    vec![
        text(title),
        main.map_or(Cell::default(), |p| number(p.id.pid.to_string(), p.id.pid as f64)),
        word(status),
        heated(format::percent(cpu as f32), cpu, cpu / 100.),
        heated(mem_text, mem, mem_share),
        rate_cell(procs.iter().map(|p| p.disk), 100e6, shares.disk),
        rate_cell(procs.iter().map(|p| p.net), 25e6, shares.network),
        heated(format::percent(gpu as f32), gpu, gpu / 100.),
    ]
}

/// An open window, listed under its app. It has no figures of its own.
fn window(w: &Window) -> Row {
    let mut cells = vec![Cell::default(); PROCESSES.len()];
    cells[0] = text(w.title.to_string());
    cells[2] = if w.hung { word(NOT_RESPONDING) } else if w.minimized { word("Minimized") } else { Cell::default() };
    Row { id: RowId::Window(w.id.clone()), depth: 1, open: None, count: None, icon: None, cells }
}

/// The windows of these processes, the one in front first.
pub fn windows_of<'a>(snapshot: &'a Snapshot, procs: &[&Proc]) -> Vec<&'a Window> {
    snapshot.windows.iter().filter(|w| procs.iter().any(|p| p.id.pid == w.pid)).collect()
}

/// The name of an app or service. Those that this program made up are kept in English, also in the history.
fn app_title(key: &str, title: &str) -> String {
    match title.strip_prefix("Docker container ") {
        Some(id) if key.starts_with("docker:") => tf!("Docker container {id}", id),
        _ if *key == *KERNEL => tr("Linux kernel").into(),
        _ => title.into(),
    }
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::App => tr("App"),
        Kind::Background => tr("Background process"),
        Kind::System => tr("System process"),
    }
}

/// The cells that only Processes has, after those of `usage_cells`.
/// `trend` is the power they took over the last minutes.
fn origin_cells(main: Option<&Proc>, package: Option<&Arc<str>>, procs: &[&Proc], trend: f32) -> [Cell; 7] {
    let engine = text(gpu_engine(procs));
    let level = |watts: f32| Cell {
        key: power::level(watts),
        ..heated(tr(power::level(watts)), watts as f64, power::share(watts))
    };
    let (now, trend) = (level(procs.iter().map(|p| p.power).sum()), level(trend));
    let Some(p) = main else {
        return [Cell::default(), Cell::default(), Cell::default(), Cell::default(), engine, now, trend];
    };
    [
        text(kind_name(p.group.kind)),
        text(package.map_or(String::new(), |name| name.to_string())),
        text(p.name.to_string()),
        text(p.cmd.to_string()),
        engine,
        now,
        trend,
    ]
}

/// The cells that only Users has: where somebody is signed in. The user's processes leave them empty.
fn session_cells(sessions: &[&Session]) -> [Cell; 3] {
    let list = |value: fn(&Session) -> String| {
        let values: Vec<_> = sessions.iter().map(|s| value(s)).filter(|v| !v.is_empty()).collect();
        text(values.join(", "))
    };
    [list(|s| s.id.clone()), list(Session::place), list(|s| s.host.clone())]
}

/// What the busiest of these processes uses the GPU for. Drivers name the engines differently.
fn gpu_engine(procs: &[&Proc]) -> String {
    let busiest = procs.iter().max_by(|a, b| a.gpu.total_cmp(&b.gpu).then(b.id.pid.cmp(&a.id.pid)));
    let Some((p, engine)) = busiest.and_then(|p| Some((p, engine_name(p.gpu_engine.as_deref()?)))) else {
        return String::new();
    };
    match p.gpu_card {
        Some(number) => tf!("GPU {number} · {engine}", number, engine),
        None => engine,
    }
}

/// What an engine of the GPU is for, from the driver's name for it.
pub fn engine_name(engine: &str) -> String {
    match engine {
        "render" | "gfx" | "rcs" => "3D",
        // NVIDIA's driver doesn't tell the two apart.
        "sm" => tr("3D and compute"),
        "copy" | "dma" | "bcs" => tr("engine|Copy"),
        "video" | "vcs" => tr("Video"),
        "dec" => tr("Video decode"),
        "enc" | "enc_1" => tr("Video encode"),
        "video-enhance" | "vecs" | "vpe" => tr("Video processing"),
        "compute" | "ccs" => tr("Compute"),
        other => return capitalized(other),
    }
    .into()
}

fn proc_matches(p: &Proc, query: &str) -> bool {
    fold(&p.name).contains(query)
        || fold(&p.cmd).contains(query)
        || p.id.pid.to_string() == query
}

/// Processes grouped by application or by user.
fn tree(source: &Source, view: &View) -> Vec<Row> {
    let snapshot = &source.snapshot;
    let by_user = view.page == Page::Users;
    let shares = Shares::new(snapshot, view.percent);
    let mut groups: HashMap<Arc<str>, Vec<&Proc>> = HashMap::new();
    for p in snapshot.procs.iter().filter(|p| view.lists(p)) {
        let key = if by_user { &p.user } else { &p.group.key };
        groups.entry(key.clone()).or_default().push(p);
    }

    struct Node<'a> {
        row: Row,
        kind: Kind,
        /// Child rows to show.
        windows: Vec<&'a Window>,
        children: Vec<&'a Proc>,
    }
    let mut nodes: Vec<Node> = Vec::new();
    for (key, procs) in groups {
        let group = &procs[0].group;
        let title: SharedString = match by_user {
            true => source.logins.title(&key, view.full_names).into(),
            false => app_title(&key, &group.title).into(),
        };
        // A command on the group's row affects all of it, so the row always shows the whole
        // group. Processes found by the search are listed under it and can't be collapsed.
        let named = fold(&title).contains(&view.query)
            || (by_user && fold(&key).contains(&view.query));
        let filtered = !view.query.is_empty() && !named;
        let mut windows = if by_user { Vec::new() } else { windows_of(snapshot, &procs) };
        let hung = windows.iter().any(|w| w.hung);
        let has_children = by_user || procs.len() > 1 || !windows.is_empty();
        let mut children = procs.clone();
        if filtered {
            children.retain(|p| proc_matches(p, &view.query));
            windows.retain(|w| fold(&w.title).contains(&view.query));
            if children.is_empty() && windows.is_empty() {
                continue;
            }
        }
        // By name, or rows would trade places whenever another window comes to the front.
        windows.sort_by_key(|w| (w.title.to_lowercase(), w.id.clone()));
        let sessions: Vec<&Session> = if by_user { source.logins.of(&key).collect() } else { Vec::new() };
        let id = if by_user { RowId::User(key.clone()) } else { RowId::Group(key.clone()) };
        let open = (has_children && !filtered).then(|| view.toggled.contains(&id));
        if open == Some(false) {
            (windows, children) = (Vec::new(), Vec::new());
        }
        // The only process of an app is the row itself.
        if !by_user && procs.len() == 1 {
            children.clear();
        }
        let main = if by_user { None } else { main_process(&procs) };
        let mut cells = usage_cells(title, main, &procs, hung, &shares);
        if by_user {
            if !sessions.is_empty() && sessions.iter().all(|s| !s.active) {
                cells[2] = word("Disconnected");
            }
            cells.extend(session_cells(&sessions));
        } else {
            let package = main.and_then(|p| p.app_package.as_ref().or(p.package.as_ref()));
            let trend = snapshot.power_trends.get(&key).copied().unwrap_or(0.);
            cells.extend(origin_cells(main, package, &procs, trend));
        }
        nodes.push(Node {
            kind: if by_user { Kind::App } else { procs[0].group.kind },
            row: Row {
                open,
                count: (procs.len() > 1).then_some(procs.len()),
                id,
                depth: 0,
                icon: if by_user { None } else { procs[0].group.icon.clone() },
                cells,
            },
            windows,
            children,
        });
    }
    sort_rows(&mut nodes, |n| &n.row.cells, view.sort);

    let mut rows = Vec::new();
    let sections: &[_] = if by_user || !view.grouped {
        &[None]
    } else {
        &[
            Some((Kind::App, mark("Apps"))),
            Some((Kind::Background, mark("Background processes"))),
            Some((Kind::System, mark("System processes"))),
        ]
    };
    for section in sections {
        let inside = |n: &&Node| section.is_none_or(|(kind, _)| n.kind == kind);
        let count = nodes.iter().filter(inside).count();
        if count == 0 {
            continue;
        }
        if let Some((kind, title)) = *section {
            let mut cells = vec![Cell::default(); columns(view.page).len()];
            cells[0] = text(tr(title));
            let id = RowId::Section(kind);
            // A search shows everything it finds.
            let open = view.query.is_empty().then(|| !view.toggled.contains(&id));
            rows.push(Row { id, depth: 0, open, count: Some(count), icon: None, cells });
            if open == Some(false) {
                continue;
            }
        }
        for node in nodes.iter().filter(inside) {
            rows.push(node.row.clone());
            rows.extend(node.windows.iter().map(|w| window(w)));
            let mut children: Vec<Row> = node
                .children
                .iter()
                .map(|p| {
                    let hung = snapshot.windows.iter().any(|w| w.hung && w.pid == p.id.pid);
                    let mut cells = usage_cells(p.name.to_string().into(), Some(p), &[p], hung, &shares);
                    if by_user {
                        cells.extend(session_cells(&[]));
                    } else {
                        cells.extend(origin_cells(Some(p), p.package.as_ref(), &[p], p.power_trend));
                    }
                    Row { id: RowId::Proc(p.id), depth: 1, open: None, count: None, icon: None, cells }
                })
                .collect();
            sort_rows(&mut children, |r| &r.cells, view.sort);
            rows.extend(children);
        }
    }
    rows
}

fn details(p: &Proc, mem_total: u64) -> Row {
    let size = |n: u64| format::bytes(n as f64);
    let memory = |n: u64| number(size(n), n as f64);
    Row {
        id: RowId::Proc(p.id),
        depth: 0,
        open: None,
        count: None,
        icon: p.group.icon.clone(),
        cells: vec![
            text(p.name.to_string()),
            number(p.id.pid.to_string(), p.id.pid as f64),
            word(state_name(p.state)),
            text(p.user.to_string()),
            heated(format::percent(p.cpu), p.cpu as f64, p.cpu as f64 / 100.),
            number(format::duration(p.cpu_ms / 1000), p.cpu_ms as f64),
            heated(format::bytes(p.mem as f64), p.mem as f64, p.mem as f64 / mem_total.max(1) as f64),
            number(p.threads.to_string(), p.threads as f64),
            // The highest priority has the lowest nice value.
            match p.realtime {
                true => number(tr(priority(p)), -100.),
                false => number(format!("{} ({})", tr(priority(p)), p.nice), p.nice as f64),
            },
            memory(p.working_set),
            memory(p.peak),
            number(format::change(p.delta), p.delta as f64),
            memory(p.commit),
            number(format::count(p.faults), p.faults as f64),
            known(p.io.map(|io| io.reads), format::count),
            known(p.io.map(|io| io.writes), format::count),
            known(p.io.map(|io| io.read_bytes), size),
            known(p.io.map(|io| io.write_bytes), size),
            known(p.handles, format::count),
            known(p.session.map(u64::from), |n| n.to_string()),
            text(p.arch.unwrap_or_default()),
            text(if p.elevated { tr("Yes") } else { tr("No") }),
            text(p.description.as_deref().unwrap_or_default().to_string()),
            // Where its memory is hidden, so is its use of the engines.
            match p.gpu_mem {
                Some(_) => heated(format::percent(p.gpu), p.gpu as f64, p.gpu as f64 / 100.),
                None => unknown(),
            },
            text(gpu_engine(&[p])),
            known(p.gpu_mem, size),
            text(p.cmd.to_string()),
        ],
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// When a service starts, from systemd's word for it.
fn startup_type(state: &str) -> Cell {
    match state {
        "enabled" => word("Enabled"),
        "disabled" => word("Disabled"),
        "static" => word("Static"),
        "masked" => word("Masked"),
        "indirect" => word("Indirect"),
        "generated" => word("Generated"),
        "transient" => word("Transient"),
        other => text(capitalized(other)),
    }
}

fn service(s: &Service) -> Row {
    let status = match (s.active.as_str(), s.sub.as_str()) {
        ("active", "running") => word("Running"),
        ("active", "exited") => text(tr("Active (exited)")),
        ("active", "waiting") => text(tr("Active (waiting)")),
        ("active", "listening") => text(tr("Active (listening)")),
        ("active", sub) => text(tf!("Active ({sub})", sub)),
        ("inactive", _) => word("Stopped"),
        ("failed", _) => word("Failed"),
        ("activating", _) => word("Activating"),
        ("deactivating", _) => word("Deactivating"),
        ("reloading", _) => word("Reloading"),
        (other, _) => text(capitalized(other)),
    };
    Row {
        id: RowId::Service { unit: s.unit.as_str().into(), user: s.user },
        depth: 0,
        open: None,
        count: None,
        icon: None,
        cells: vec![
            text(crate::apps::unescape(s.unit.trim_end_matches(".service"))),
            match s.pid {
                0 => Cell { number: Some(0.), ..Default::default() },
                pid => number(pid.to_string(), pid as f64),
            },
            status,
            startup_type(&s.startup),
            text(if s.user { tr("User") } else { tr("System") }),
            text(crate::apps::unescape(s.slice.trim_end_matches(".slice"))),
            text(s.desc.clone()),
        ],
    }
}

fn past(app: &history::App) -> Row {
    let size = |n: u64| format::bytes(n as f64);
    Row {
        id: RowId::Past(app.key.clone()),
        depth: 0,
        open: None,
        count: None,
        icon: app.icon.clone(),
        cells: vec![
            text(app_title(&app.key, &app.title)),
            number(format::duration(app.cpu / 1_000_000), app.cpu as f64),
            known(app.network, size),
            known(app.metered, size),
        ],
    }
}

fn startup(s: &Startup, procs: &[Proc]) -> Row {
    let impact = Impact::new(s.enabled, s.usage);
    let usage = s.usage.filter(|_| s.enabled);
    // What was read late also counts what came after the start.
    let limit = |n: u64| if n > 0 && usage.is_some_and(|u| u.at_most) { "≤ " } else { "" };
    Row {
        id: RowId::Startup(s.file.as_str().into()),
        depth: 0,
        open: None,
        count: None,
        icon: s.image.clone(),
        cells: vec![
            text(s.name.clone()),
            word(if s.enabled { "Enabled" } else { "Disabled" }),
            number(impact.name(), impact as i32 as f64),
            if startup::is_running(s, procs) { word("Running") } else { Cell::default() },
            text(s.package.as_deref().unwrap_or_default().to_string()),
            text(if s.system { tr("System") } else { tr("User") }),
            known(usage.and_then(|u| u.disk), |n| format!("{}{}", limit(n), format::bytes(n as f64))),
            known(usage.map(|u| u.cpu), |n| tf!("{limit}{n} ms", limit = limit(n), n = format::count(n.div_ceil(1000)))),
            text(s.exec.clone()),
        ],
    }
}

/// What programs have open, each with the process it is listed for.
fn resources(source: &Source, view: &View) -> Vec<Row> {
    let Some(resources) = &source.resources else { return Vec::new() };
    let only: Option<HashSet<ProcId>> =
        view.only.as_ref().map(|id| target(&source.snapshot, id).map_or(HashSet::new(), |t| t.ids.into_iter().collect()));
    let procs: HashMap<i32, &Proc> = source.snapshot.procs.iter().map(|p| (p.id.pid, p)).collect();
    let listed = |pid: i32| procs.get(&pid).copied().filter(|p| only.as_ref().is_none_or(|only| only.contains(&p.id)));
    if view.page == Page::Files {
        return resources.files.iter().filter_map(|f| Some(open_file(f, listed(f.pid)?))).collect();
    }
    let sockets = resources.sockets.iter().filter(|s| s.listens() == (view.page == Page::Ports));
    let row = |s: &Socket| {
        // systemd opens some ports for services and keeps them open itself.
        let holder = s.pids.iter().filter_map(|pid| listed(*pid)).min_by_key(|p| (p.id.pid == 1, p.id.pid));
        (only.is_none() || holder.is_some()).then(|| socket(s, holder, view.page))
    };
    sockets.filter_map(row).collect()
}

/// Whether what `only` has open can't all be seen, as some of it is another user's.
pub fn is_hidden(snapshot: &Snapshot, only: &RowId) -> bool {
    let ids = target(snapshot, only).map_or(Vec::new(), |t| t.ids);
    !snapshot.complete && snapshot.procs.iter().any(|p| !p.own && ids.contains(&p.id))
}

fn holder_cells(p: Option<&Proc>) -> [Cell; 2] {
    match p {
        Some(p) => [text(p.name.to_string()), number(p.id.pid.to_string(), p.id.pid as f64)],
        None => [text("–"), unknown()],
    }
}

fn open_file(f: &OpenFile, p: &Proc) -> Row {
    let [name, pid] = holder_cells(Some(p));
    Row {
        id: RowId::File { holder: p.id, path: f.path.clone() },
        depth: 0,
        open: None,
        count: None,
        icon: p.group.icon.clone(),
        cells: vec![name, pid, text(f.access()), text(p.user.to_string()), text(f.path.to_string())],
    }
}

fn socket(s: &Socket, holder: Option<&Proc>, page: Page) -> Row {
    let [name, pid] = holder_cells(holder);
    let port = |n: u16| number(n.to_string(), n as f64);
    let user = text(s.user.to_string());
    let local = |any: &str| if s.local.0.is_unspecified() { text(any.to_string()) } else { text(s.local.0.to_string()) };
    let cells = if page == Page::Ports {
        let open_to = if s.is_private() { tr("This computer") } else { tr("reach|Network") };
        vec![name, pid, port(s.local.1), text(s.protocol), local(tr("Any")), text(open_to), user]
    } else {
        let remote = text(s.remote.0.to_string());
        vec![name, pid, text(s.protocol), local(tr("Any")), port(s.local.1), remote, port(s.remote.1), text(s.state), user]
    };
    Row {
        id: RowId::Socket { inode: s.inode, holder: holder.map(|p| p.id) },
        depth: 0,
        open: None,
        count: None,
        icon: holder.and_then(|p| p.group.icon.clone()),
        cells,
    }
}

pub fn build(source: &Source, view: &View) -> Vec<Row> {
    let snapshot = &source.snapshot;
    let mut rows: Vec<Row> = match view.page {
        Page::Details => snapshot
            .procs
            .iter()
            .filter(|p| view.lists(p))
            .filter(|p| view.query.is_empty() || proc_matches(p, &view.query))
            .map(|p| details(p, snapshot.mem.total))
            .collect(),
        Page::Services => source.services.iter().map(service).collect(),
        Page::History => snapshot
            .history
            .apps
            .iter()
            .filter(|a| a.app || view.full_history)
            .filter(|a| !(view.hide_kernel && *a.key == *KERNEL))
            .filter(|a| fold(&app_title(&a.key, &a.title)).contains(&view.query))
            .map(past)
            .collect(),
        Page::Startup => source.startup.iter().map(|s| startup(s, &snapshot.procs)).collect(),
        Page::Connections | Page::Ports | Page::Files => resources(source, view),
        _ => return tree(source, view),
    };
    if !matches!(view.page, Page::Details | Page::History) && !view.query.is_empty() {
        rows.retain(|r| r.cells.iter().any(|c| fold(&c.text).contains(&view.query)));
    }
    sort_rows(&mut rows, |r| &r.cells, view.sort);
    rows
}

/// Opens everything that can be opened, also what a search leaves out now.
pub fn expand_all(source: &Source, view: &mut View) {
    view.toggled.retain(|id| !matches!(id, RowId::Section(_)));
    let query = std::mem::take(&mut view.query);
    let closed = build(source, view).into_iter().filter(|r| r.open == Some(false)).map(|r| r.id);
    view.toggled.extend(closed);
    view.query = query;
}

/// Closes every app or user. The headings above them stay as they are.
pub fn collapse_all(view: &mut View) {
    view.toggled.retain(|id| matches!(id, RowId::Section(_)));
}

/// The one process that describes a row: its own, or the main one of an app.
pub fn subject<'a>(snapshot: &'a Snapshot, id: &RowId) -> Option<&'a Proc> {
    match id {
        RowId::Group(key) => {
            main_process(&snapshot.procs.iter().filter(|p| p.group.key == *key).collect::<Vec<_>>())
        }
        RowId::Past(key) => main_process(
            &snapshot.procs.iter().filter(|p| history::key(&p.group) == **key).collect::<Vec<_>>(),
        ),
        RowId::Proc(id) | RowId::Socket { holder: Some(id), .. } | RowId::File { holder: id, .. } => {
            snapshot.procs.iter().find(|p| p.id == *id)
        }
        _ => None,
    }
}

/// The processes a row stands for, fixed at this moment.
pub fn target(snapshot: &Snapshot, id: &RowId) -> Option<Target> {
    match id {
        RowId::Group(key) => {
            let procs: Vec<&Proc> =
                snapshot.procs.iter().filter(|p| p.group.key == *key).collect();
            Target::new(app_title(key, &procs.first()?.group.title), procs)
        }
        RowId::Proc(id) | RowId::Socket { holder: Some(id), .. } | RowId::File { holder: id, .. } => {
            let p = snapshot.procs.iter().find(|p| p.id == *id)?;
            Target::new(p.name.to_string(), [p])
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sampler::{Disk, Net}, testing::{proc, snapshot}};

    fn view(page: Page) -> View {
        View { page, sort: (0, false), query: String::new(), toggled: HashSet::new(), hide_kernel: false, grouped: true, percent: Percent::default(), full_names: false, full_history: false, only: None }
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| r.cells[0].text.to_string()).collect()
    }

    fn source(procs: Vec<Proc>) -> Source {
        Source { snapshot: Arc::new(snapshot(procs)), ..Default::default() }
    }

    #[test]
    fn groups_sum_and_expand() {
        let mut procs = vec![proc(10, "web", "Browser"), proc(11, "gpu", "Browser"), proc(12, "vim", "Editor")];
        procs[0].cpu = 30.;
        procs[1].cpu = 20.;
        let source = source(procs);
        let mut v = view(Page::Processes);
        let rows = build(&source, &v);
        assert_eq!(names(&rows), ["Apps", "Browser", "Editor"]);
        assert_eq!((rows[1].cells[3].text.as_ref(), rows[1].open, rows[2].open), ("50%", Some(false), None));
        v.toggled.insert(rows[1].id.clone());
        v.sort = (3, true);
        assert_eq!(names(&build(&source, &v)), ["Apps", "Browser", "web", "gpu", "Editor"]);
    }

    #[test]
    fn query_keeps_only_matching_children() {
        let mut procs = vec![proc(10, "web", "Browser"), proc(11, "gpu", "Browser"), proc(12, "vim", "Editor")];
        procs[0].cpu = 30.;
        procs[1].cpu = 20.;
        let source = source(procs);
        let mut v = view(Page::Processes);
        v.query = "gpu".into();
        let rows = build(&source, &v);
        assert_eq!(names(&rows), ["Apps", "Browser", "gpu"]);
        let cpu: Vec<_> = rows[1..].iter().map(|r| r.cells[3].text.as_ref()).collect();
        assert_eq!(cpu, ["50%", "20%"], "the group row covers everything its commands affect");
        v.page = Page::Details;
        assert_eq!(names(&build(&source, &v)), ["gpu"]);
    }

    #[test]
    fn target_of_a_filtered_group_is_still_the_whole_group() {
        let source = source(vec![proc(10, "web", "Browser"), proc(11, "gpu", "Browser")]);
        let t = target(&source.snapshot, &RowId::Group("Browser".into())).unwrap();
        assert_eq!(t.ids.len(), 2);
        assert_eq!(target(&source.snapshot, &RowId::Section(Kind::App)), None);
    }

    #[test]
    fn the_subject_of_a_group_is_the_process_its_row_shows() {
        let mut procs = vec![proc(11, "gpu", "Browser"), proc(12, "web", "Browser")];
        procs[0].ppid = 12;
        let source = source(procs);
        let pid = |id: &RowId| subject(&source.snapshot, id).map(|p| p.id.pid);
        assert_eq!(pid(&RowId::Group("Browser".into())), Some(12));
        assert_eq!(pid(&RowId::Proc(source.snapshot.procs[0].id)), Some(11));
        assert_eq!(pid(&RowId::Section(Kind::App)), None);
    }

    #[test]
    fn startup_apps_sort_by_impact() {
        let app = |name: &str, enabled, cpu: Option<u64>, at_most| Startup {
            name: name.into(),
            enabled,
            usage: cpu.map(|ms| startup::Usage { cpu: ms * 1000, disk: None, at_most }),
            ..Default::default()
        };
        let startup = vec![app("a", true, Some(20), true), app("b", true, None, false), app("c", true, Some(1500), false), app("d", false, Some(500), false), app("e", true, Some(500), false)];
        let mut v = view(Page::Startup);
        let at = |key: &str| STARTUP.iter().position(|c| c.key == key).unwrap();
        v.sort = (at("impact"), true);
        let rows = build(&Source { startup, ..Default::default() }, &v);
        let line = |r: &Row| [0, at("impact"), at("startup_cpu"), at("startup_disk")].map(|c| r.cells[c].text.to_string());
        assert_eq!(rows.iter().map(line).collect::<Vec<_>>(), [
            ["c", "High", "1,500 ms", "–"],
            ["e", "Medium", "500 ms", "–"],
            ["a", "Low", "≤ 20 ms", "–"],
            ["d", "None", "–", "–"],
            ["b", "Not measured", "–", "–"],
        ]);
    }

    #[test]
    fn resources_belong_to_a_process_or_to_nobody_known() {
        let socket = |inode, remote: u16, pids: &[i32]| Socket {
            protocol: "TCP",
            local: ("127.0.0.1".parse().unwrap(), 80),
            remote: ("10.0.0.1".parse().unwrap(), remote),
            state: "Connected",
            user: "ada".into(),
            inode,
            pids: pids.into(),
        };
        let file = |pid| OpenFile { pid, path: "/a/b".into(), read: true, write: true };
        let resources = Resources {
            sockets: vec![socket(1, 443, &[10]), socket(2, 443, &[]), socket(3, 0, &[1, 12]), socket(4, 0, &[1])],
            files: vec![file(10), file(99)],
        };
        let mut source = source(vec![proc(1, "init", "init"), proc(10, "web", "Browser"), proc(12, "vim", "Editor")]);
        source.resources = Some(Arc::new(resources));
        let list = |page, only: Option<RowId>| names(&build(&source, &View { only, ..view(page) }));
        assert_eq!(list(Page::Connections, None), ["web", "–"]);
        assert_eq!(list(Page::Ports, None), ["init", "vim"], "systemd only where nobody else has it");
        assert_eq!(list(Page::Files, None), ["web"], "ended processes are left out");
        let browser = Some(RowId::Group("Browser".into()));
        assert_eq!((list(Page::Connections, browser.clone()), list(Page::Ports, browser).len()), (vec!["web".into()], 0));
        assert!(list(Page::Files, Some(RowId::Group("Gone".into()))).is_empty());
        for page in [Page::Connections, Page::Ports, Page::Files] {
            let rows = build(&source, &View { query: "vim".into(), ..view(page) });
            assert!(rows.iter().all(|r| r.cells.len() == columns(page).len()));
            assert_eq!(rows.len(), (page == Page::Ports) as usize);
            let all = build(&source, &view(page));
            assert_eq!(all[0].cells.len(), columns(page).len());
            assert_eq!(target(&source.snapshot, &all[0].id).map(|t| t.ids.len()), (page != Page::Ports).then_some(1));
        }
    }

    #[test]
    fn what_other_users_have_open_is_hidden_without_admin_rights() {
        let mut s = snapshot(vec![proc(10, "web", "Browser"), proc(12, "sshd", "Remote")]);
        s.procs[1].own = false;
        let hidden = |s: &Snapshot, key: &str| is_hidden(s, &RowId::Group(key.into()));
        assert_eq!((hidden(&s, "Browser"), hidden(&s, "Remote"), hidden(&s, "Gone")), (false, true, false));
        s.complete = true;
        assert!(!hidden(&s, "Remote"));
    }

    #[test]
    fn services_name_their_group() {
        let slice = r"system-systemd\x2dfsck.slice".into();
        let row = service(&Service { unit: "a.service".into(), slice, ..Default::default() });
        let ix = SERVICES.iter().position(|c| c.key == "group").unwrap();
        assert_eq!(row.cells[ix].text, "system-systemd-fsck");
    }

    fn usage() -> Arc<history::Usage> {
        let app = |key: &str, title: &str, app, cpu, network| history::App {
            key: key.into(),
            title: title.into(),
            icon: None,
            app,
            cpu,
            network,
            metered: network.map(|_| 0),
        };
        let apps = vec![
            app("app:Browser", "Browser", true, 3_661_500_000, Some(2048)),
            app(KERNEL, "Linux kernel", false, 9_000_000, None),
            app("unit:0:cron.service", "cron", false, 0, None),
        ];
        Arc::new(history::Usage { since: 1, apps })
    }

    #[test]
    fn the_history_lists_apps_or_everything() {
        // The browser runs; its row describes the main process.
        let mut s = source(vec![proc(10, "web", "app:app-1.scope")]);
        let snapshot = Arc::get_mut(&mut s.snapshot).unwrap();
        snapshot.history = usage();
        let mut group = (*snapshot.procs[0].group).clone();
        group.title = "Browser".into();
        snapshot.procs[0].group = group.into();
        let mut v = view(Page::History);
        let rows = build(&s, &v);
        assert_eq!(rows[0].cells.iter().map(|c| c.text.as_ref()).collect::<Vec<_>>(), ["Browser", "1:01:01", "2.0 KB", "0 B"]);
        assert_eq!((rows.len(), subject(&s.snapshot, &rows[0].id).map(|p| p.id.pid)), (1, Some(10)));
        v.full_history = true;
        v.sort = (1, true);
        assert_eq!(names(&build(&s, &v)), ["Browser", "Linux kernel", "cron"]);
        assert!(subject(&s.snapshot, &RowId::Past("unit:0:cron.service".into())).is_none());
        v.hide_kernel = true;
        assert_eq!(names(&build(&s, &v)), ["Browser", "cron"]);
        v.query = "0".into();
        assert_eq!(names(&build(&s, &v)), [""; 0], "a search looks at names, not at figures");
    }

    #[test]
    fn every_page_fills_every_column() {
        let mut s = source(vec![proc(10, "web", "Browser")]);
        s.services = vec![Service { unit: "a.service".into(), ..Default::default() }];
        s.startup = vec![Startup::default()];
        Arc::get_mut(&mut s.snapshot).unwrap().history = usage();
        for page in [Page::Processes, Page::History, Page::Users, Page::Details, Page::Services, Page::Startup] {
            let rows = build(&s, &view(page));
            assert!(!rows.is_empty());
            assert!(rows.iter().all(|r| r.cells.len() == columns(page).len()), "{page:?}");
        }
    }

    fn at(key: &str) -> usize {
        DETAILS.iter().position(|c| c.key == key).unwrap()
    }

    #[test]
    fn hidden_figures_sort_below_known_ones() {
        let mut procs = vec![proc(10, "a", "A"), proc(11, "b", "B"), proc(12, "c", "C")];
        (procs[0].io, procs[0].gpu_mem) = (None, None);
        procs[2].io = Some(crate::admin::Io { reads: 1234, ..Default::default() });
        (procs[0].delta, procs[1].delta, procs[2].delta) = (-4096, 2048, 0);
        procs[1].realtime = true;
        procs[2].nice = -20;
        let source = source(procs);
        let list = |key: &str| {
            let mut v = view(Page::Details);
            v.sort = (at(key), false);
            build(&source, &v).iter().map(|r| (r.cells[0].text.to_string(), r.cells[at(key)].text.to_string())).collect::<Vec<_>>()
        };
        let pairs = |list: [(&str, &str); 3]| list.map(|(a, b)| (a.to_string(), b.to_string())).to_vec();
        assert_eq!(list("io_reads"), pairs([("a", "–"), ("b", "0"), ("c", "1,234")]));
        assert_eq!(list("delta"), pairs([("a", "−4.0 KB"), ("c", "0 B"), ("b", "+2.0 KB")]));
        assert_eq!(list("gpu"), pairs([("a", "–"), ("b", "0%"), ("c", "0%")]));
        assert_eq!(list("priority"), pairs([("b", "Realtime"), ("c", "High (-20)"), ("a", "Normal (0)")]));
    }

    #[test]
    fn sections_collapse_but_not_during_a_search() {
        let source = source(vec![proc(1, "editor", "Editor")]);
        let mut v = view(Page::Processes);
        v.toggled.insert(RowId::Section(Kind::App));
        assert_eq!(names(&build(&source, &v)), ["Apps"]);
        v.query = "editor".into();
        assert_eq!(names(&build(&source, &v)), ["Apps", "Editor"]);
    }

    #[test]
    fn users_show_where_they_are_signed_in() {
        let mut procs = vec![proc(10, "web", "A"), proc(11, "vim", "B"), proc(12, "sshd", "C"), proc(13, "cron", "D")];
        for (p, user) in procs.iter_mut().zip(["ada", "bob", "eve", "root"]) {
            p.user = user.into();
        }
        let source = Source { logins: crate::sessions::tests::logins(), ..source(procs) };
        let mut v = view(Page::Users);
        v.toggled.insert(RowId::User("ada".into()));
        let line = |row: &Row| [0, 2, 8, 9, 10].map(|col| row.cells[col].text.to_string());
        let lines: Vec<_> = build(&source, &v).iter().map(line).collect();
        assert_eq!(lines, [
            ["ada", "Running", "2", "Desktop (tty2)", ""],
            ["web", "Running", "", "", ""],
            ["bob", "Disconnected", "7", "Desktop (tty3)", ""],
            ["eve", "Running", "c9", "Remote (pts/4)", "192.0.2.7"],
            ["root", "Running", "", "", ""],
        ]);
        v.full_names = true;
        assert_eq!(names(&build(&source, &v))[..2], ["Ada Lovelace (ada)", "web"], "the row stays open");
        (v.full_names, v.query) = (false, "ada".into());
        assert_eq!(names(&build(&source, &v))[0], "ada");
    }

    #[test]
    fn windows_are_listed_under_their_app() {
        let mut procs = vec![proc(10, "web", "Browser"), proc(11, "gpu", "Browser"), proc(12, "vim", "Editor"), proc(13, "cat", "Cat")];
        procs[1].ppid = 10;
        let mut s = source(procs);
        let window = |id: &str, pid, title: &str| Window { id: id.into(), pid, title: title.into(), ..Default::default() };
        let mut list = vec![window("1", 10, "News"), window("2", 12, "notes.txt"), window("3", 10, "Mail"), window("4", 99, "gone")];
        (list[1].minimized, list[2].hung) = (true, true);
        Arc::get_mut(&mut s.snapshot).unwrap().windows = Arc::new(list);
        let mut v = view(Page::Processes);
        let rows = build(&s, &v);
        assert_eq!(names(&rows), ["Apps", "Browser", "Cat", "Editor"]);
        assert_eq!(rows[1..].iter().map(|r| (r.open.is_some(), r.count)).collect::<Vec<_>>(), [(true, Some(2)), (false, None), (true, None)]);
        assert_eq!((rows[1].cells[2].text.as_ref(), rows[3].cells[2].text.as_ref()), (NOT_RESPONDING, "Running"));
        expand_all(&s, &mut v);
        let rows = build(&s, &v);
        assert_eq!(names(&rows), ["Apps", "Browser", "Mail", "News", "gpu", "web", "Cat", "Editor", "notes.txt"]);
        let status: Vec<_> = rows[2..].iter().map(|r| r.cells[2].text.as_ref()).collect();
        assert_eq!(status, [NOT_RESPONDING, "", "Running", NOT_RESPONDING, "Running", "Running", "Minimized"]);
        assert!(rows.iter().all(|r| r.cells.len() == PROCESSES.len()));
        assert_eq!(target(&s.snapshot, &rows[2].id), None, "ending the process would close its other windows too");
        v.query = "notes".into();
        assert_eq!(names(&build(&s, &v)), ["Apps", "Editor", "notes.txt"]);
        v.page = Page::Users;
        assert!(build(&s, &v).is_empty());
        v.query.clear();
        assert_eq!(names(&build(&s, &v)), ["ada"]);
        assert_eq!(build(&s, &v)[0].cells[2].text, "Running", "a user isn't one program");
    }

    #[test]
    fn what_the_user_suspended_is_not_called_hung() {
        let mut procs = vec![proc(10, "web", "Browser")];
        procs[0].state = 'T';
        let mut s = source(procs);
        Arc::get_mut(&mut s.snapshot).unwrap().windows = Arc::new(vec![Window { pid: 10, hung: true, ..Default::default() }]);
        assert_eq!(build(&s, &view(Page::Processes))[1].cells[2].text, "Suspended");
    }

    #[test]
    fn everything_expands_and_collapses() {
        let mut procs = vec![proc(10, "web", "Browser"), proc(11, "gpu", "Browser"), proc(12, "vim", "Editor")];
        procs.push(proc(13, "sh", "Editor"));
        let source = source(procs);
        let mut v = view(Page::Processes);
        v.toggled.insert(RowId::Section(Kind::App));
        v.query = "vim".into();
        expand_all(&source, &mut v);
        assert_eq!(v.query, "vim");
        v.query.clear();
        assert_eq!(names(&build(&source, &v)), ["Apps", "Browser", "gpu", "web", "Editor", "sh", "vim"]);
        collapse_all(&mut v);
        assert_eq!(names(&build(&source, &v)), ["Apps", "Browser", "Editor"]);
        v.toggled.insert(RowId::Section(Kind::App));
        collapse_all(&mut v);
        assert_eq!(names(&build(&source, &v)), ["Apps"], "a closed heading stays closed");
    }

    #[test]
    fn without_types_everything_is_one_sorted_list() {
        let mut procs = vec![proc(10, "b", "B"), proc(11, "a", "A"), proc(12, "c", "C")];
        let mut group = (*procs[1].group).clone();
        group.kind = Kind::System;
        procs[1].group = group.into();
        let source = source(procs);
        let mut v = view(Page::Processes);
        assert_eq!(names(&build(&source, &v)), ["Apps", "B", "C", "System processes", "A"]);
        v.grouped = false;
        v.toggled.insert(RowId::Section(Kind::App));
        assert_eq!(names(&build(&source, &v)), ["A", "B", "C"]);
    }

    #[test]
    fn a_group_is_described_by_its_app_and_its_main_process() {
        let mut procs = vec![proc(11, "gpu", "Browser"), proc(10, "electron", "Browser")];
        procs[0].ppid = 10;
        procs[1].package = Some("electron39".into());
        // The app's row names the engine of the process that uses the GPU most, not of the main one.
        (procs[0].gpu, procs[0].gpu_engine) = (9., Some("video".into()));
        (procs[1].gpu, procs[1].gpu_engine) = (2., Some("render".into()));
        (procs[0].power, procs[1].power) = (0.5, 3.);
        let mut v = view(Page::Processes);
        v.toggled.insert(RowId::Group("Browser".into()));
        let cells = |procs: &Vec<Proc>, row: usize| -> Vec<String> {
            let mut s = source(procs.clone());
            Arc::get_mut(&mut s.snapshot).unwrap().power_trends = Arc::new([("Browser".into(), 0.7)].into());
            build(&s, &v)[row].cells[8..].iter().map(|c| c.text.to_string()).collect()
        };
        assert_eq!(cells(&procs, 1), ["App", "electron39", "electron", "/usr/bin/electron", "Video", "Moderate", "Low"]);
        procs[1].app_package = Some("browser".into());
        assert_eq!(cells(&procs, 1)[1], "browser");
        assert_eq!(cells(&procs, 2)[1], "electron39", "a process keeps its own");
        assert_eq!(cells(&procs, 3), ["App", "", "gpu", "/usr/bin/gpu", "Video", "Low", "Very low"]);
        procs[0].gpu_card = Some(1);
        assert_eq!(cells(&procs, 1)[4], "GPU 1 · Video", "with several, it says which");
    }

    #[test]
    fn amounts_turn_into_shares_without_changing_order_or_color() {
        let mut procs = vec![proc(10, "a", "A"), proc(11, "b", "B")];
        procs[0].mem = 1 << 28;
        (procs[0].disk, procs[1].disk) = (Some(3e6), Some(1e6));
        procs[0].net = Some(1e6);
        let mut source = source(procs);
        let s = Arc::get_mut(&mut source.snapshot).unwrap();
        s.disks = vec![Disk { active: 40., read: 2e6, ..Default::default() }];
        let mut v = view(Page::Processes);
        let amounts = build(&source, &v);
        v.percent = Percent { memory: true, disk: true, network: true };
        let cell = |rows: &[Row], row: usize, col: usize| rows[row].cells[col].text.to_string();
        let rows = build(&source, &v);
        assert_eq!([cell(&rows, 1, 4), cell(&rows, 1, 5), cell(&rows, 2, 5)], ["25%", "30%", "10%"]);
        assert_eq!(cell(&rows, 1, 6), cell(&amounts, 1, 6), "no share of an unknown speed");
        for (a, b) in amounts[1].cells.iter().zip(&rows[1].cells) {
            assert_eq!((a.number, a.heat), (b.number, b.heat));
        }
        let s = Arc::get_mut(&mut source.snapshot).unwrap();
        s.nets = vec![Net { up: true, speed_mbit: Some(100), ..Default::default() }];
        let rows = build(&source, &v);
        assert_eq!([cell(&rows, 1, 6), cell(&rows, 2, 6)], ["8.0%", "–"]);
    }

    #[test]
    fn load_marks_a_twentieth_and_a_quarter_of_the_machine() {
        let load = |share| heated("", 1., share).load();
        assert_eq!([load(0.04), load(0.05), load(0.3)], [None, Some(Load::Moderate), Some(Load::High)]);
    }

    #[test]
    fn a_group_shows_its_main_process_and_the_sum_of_what_is_known() {
        let mut procs = vec![proc(10, "web", "Browser"), proc(11, "gpu", "Browser"), proc(12, "vim", "Editor")];
        procs[1].ppid = 10;
        procs[0].net = Some(1024.);
        let rows = build(&source(procs), &view(Page::Processes));
        let cell = |row: usize, col: usize| rows[row].cells[col].text.to_string();
        assert_eq!([cell(1, 1), cell(1, 6)], ["10", "1.0 KB/s"]);
        assert_eq!([cell(2, 1), cell(2, 6)], ["12", "–"]);
    }

    #[test]
    fn kernel_threads_can_be_left_out() {
        let mut procs = vec![proc(2, "kthreadd", "Linux kernel"), proc(12, "vim", "Editor")];
        procs[0].kernel = true;
        let source = source(procs);
        for page in [Page::Processes, Page::Users, Page::Details] {
            let mut v = view(page);
            let all = build(&source, &v);
            v.hide_kernel = true;
            let some = build(&source, &v);
            let kernel = |rows: &[Row]| names(rows).iter().any(|n| n == "Linux kernel" || n == "kthreadd");
            match page {
                // Both belong to one user, whose count tells.
                Page::Users => assert_eq!((all[0].count, some[0].count), (Some(2), None)),
                _ => assert!(kernel(&all) && !kernel(&some), "{page:?}"),
            }
        }
    }
}
