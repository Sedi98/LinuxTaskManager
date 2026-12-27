//! The table behind Processes, App history, Startup apps, Users, Details and Services.

use crate::{
    lang::{fold, tf, tr},
    affinity,
    columns::{self, Layout, MAX_WIDTH, MIN_WIDTH},
    commands::{self, Command, EFFICIENT, PRIORITIES, REALTIME, ServiceCommand, Target},
    dump, format, message,
    monitor::{Access, Monitor},
    ops, properties,
    resources::Resources,
    rows::{self, ColumnSpec, Load, Row, RowId, Source, View},
    sampler::Proc,
    sessions::{Login, Logins},
    settings::Settings,
    shell::Page,
    startup::{self, Impact},
    ui::{count_badge, dot, footer, icon, page_header, placeholder},
    waits,
    windows::{Action, Window as Opened},
};
use gpui_kit::{
    prelude::FluentBuilder as _,
    component::{
        ActiveTheme as _, Disableable as _, ElementExt as _, Selectable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        tab::{Tab, TabBar},
        table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState},
        v_flex,
    },
    *,
};
use std::{collections::HashSet, hash::{DefaultHasher, Hash, Hasher}, path::{Path, PathBuf}, sync::Arc, time::Duration};

pub struct Grid {
    view: View,
    layout: Layout,
    source: Source,
    rows: Vec<Row>,
    /// Follows the row itself, not its position, as rows move.
    selected: Option<RowId>,
    rem: Pixels,
    /// Room for columns, in rems.
    available: f32,
    page: WeakEntity<TablePage>,
}

impl Grid {
    /// The table counts shown columns; cells and sorting use the column's place in `rows::columns`.
    fn spec(&self, shown: usize) -> (usize, &'static ColumnSpec) {
        let ix = self.layout.spec(shown).unwrap_or(0);
        (ix, &rows::columns(self.view.page)[ix])
    }

    /// Applies `change`, rebuilds the rows and moves the selection with its row.
    fn update(
        table: &mut TableState<Self>,
        cx: &mut Context<TableState<Self>>,
        change: impl FnOnce(&mut Self),
    ) {
        let grid = table.delegate_mut();
        change(grid);
        grid.rows = rows::build(&grid.source, &grid.view);
        Self::follow_selection(table, cx);
        cx.notify();
    }

    fn follow_selection(table: &mut TableState<Self>, cx: &mut Context<TableState<Self>>) {
        let grid = table.delegate();
        let now = grid.selected.as_ref().and_then(|id| grid.rows.iter().position(|r| r.id == *id));
        match now {
            Some(ix) if table.selected_row() != Some(ix) => table.set_selected_row(ix, cx),
            None if table.selected_row().is_some() => {
                table.delegate_mut().selected = None;
                table.clear_selection(cx);
            }
            None => table.delegate_mut().selected = None,
            _ => {}
        }
    }

    fn toggle(&mut self, id: &RowId) {
        if !self.view.toggled.remove(id) {
            self.view.toggled.insert(id.clone());
        }
    }

    /// The machine-wide total shown above a usage column's name.
    fn total(&self, key: &str) -> Option<String> {
        if !matches!(self.view.page, Page::Processes | Page::Users) {
            return None;
        }
        let s = &self.source.snapshot;
        Some(match key {
            "cpu" => format!("{:.0}%", s.cpu),
            "memory" => {
                let used = s.mem.total.saturating_sub(s.mem.available);
                format!("{:.0}%", used as f64 / s.mem.total.max(1) as f64 * 100.)
            }
            "disk" => format!("{:.0}%", s.disk_active()),
            "network" => {
                let rate: f64 = s.nets.iter().map(|n| n.rx + n.tx).sum();
                match s.link_speed().filter(|_| self.view.percent.network) {
                    Some(speed) => format::percent((rate / speed * 100.).min(100.) as f32),
                    None => format::rate(rate),
                }
            }
            "gpu" => {
                let busiest = s.gpus.iter().filter_map(|g| g.usage).reduce(f32::max);
                busiest.map_or("–".into(), |usage| format!("{usage:.0}%"))
            }
            _ => return None,
        })
    }
}

impl Grid {
    /// Every cell but the first.
    fn render_value(&self, cell: &rows::Cell, key: &str, cx: &App) -> Div {
        let theme = cx.theme();
        let text = div().min_w_0().truncate().child(cell.text.clone());
        let mono = |this: Div| this.font_family(theme.mono_font_family.clone()).text_xs();
        if matches!(key, "status" | "running") && !cell.text.is_empty() {
            let mark = match cell.key {
                "Efficiency mode" => {
                    return h_flex()
                        .min_w_0()
                        .gap_1()
                        .px_2()
                        .py_0p5()
                        .rounded_full()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.group_box)
                        .text_xs()
                        .child(icon("leaf").xsmall().text_color(theme.green))
                        .child(text);
                }
                "Running" | "Enabled" => theme.green,
                "Suspended" => theme.yellow,
                "Failed" | "Zombie" | rows::NOT_RESPONDING => theme.red,
                _ => theme.muted_foreground.opacity(0.4),
            };
            // Nearly every app is running; only the exceptions need a mark there.
            let usual = self.view.page == Page::Processes || self.view.page == Page::Users;
            return h_flex()
                .min_w_0()
                .gap_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .when(!(usual && cell.key == "Running"), |this| this.child(dot(mark)))
                .child(text);
        }
        if key == "command" {
            return mono(text).text_color(theme.muted_foreground);
        }
        if cell.number.is_none() || matches!(key, "priority" | "impact") {
            return text;
        }
        // The padding is there without a color too, so digits stay in line.
        let words = key.starts_with("power");
        let value = if words { text.text_xs() } else { mono(text) }.px_2().py_0p5().rounded_full();
        match cell.load() {
            Some(Load::High) => value.bg(theme.red_light).text_color(theme.red),
            Some(Load::Moderate) => value.bg(theme.yellow_light).text_color(theme.yellow),
            // Idle rows step back, so the busy ones stand out.
            None if cell.is_nothing() => value.text_color(theme.muted_foreground.opacity(0.7)),
            None => value,
        }
    }
}

impl TableDelegate for Grid {
    fn columns_count(&self, _: &App) -> usize {
        self.layout.count()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, ix: usize, _: &App) -> Column {
        let (ix, spec) = self.spec(ix);
        let column = Column::new(spec.key, tr(spec.name))
            .min_width(self.rem * MIN_WIDTH)
            .max_width(self.rem * MAX_WIDTH)
            .width(self.rem * self.layout.width(ix, self.available))
            .p_0();
        // Name stays in view when the others scroll, and nothing can be dropped before it.
        let column = if ix == 0 { column.fixed_left().movable(false) } else { column };
        let column = if spec.numeric { column.text_right() } else { column };
        match self.view.sort {
            (col, false) if col == ix => column.ascending(),
            (col, true) if col == ix => column.descending(),
            _ => column.sortable(),
        }
    }

    fn perform_sort(
        &mut self,
        col: usize,
        sort: ColumnSort,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let (col, _) = self.spec(col);
        self.view.sort = match sort {
            ColumnSort::Ascending => (col, false),
            ColumnSort::Descending => (col, true),
            ColumnSort::Default => (0, false),
        };
        // The table is still handling the click; the selection follows right after.
        let (table, page) = (cx.weak_entity(), self.page.clone());
        window.defer(cx, move |_, cx| {
            table.update(cx, |table, cx| Grid::update(table, cx, |_| {})).ok();
            page.update(cx, |page, cx| page.save_columns(cx)).ok();
        });
    }

    fn move_column(&mut self, from: usize, to: usize, _: &mut Window, _: &mut Context<TableState<Self>>) {
        self.layout.move_shown(from, to);
    }

    fn render_th(
        &mut self,
        ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let (ix, spec) = self.spec(ix);
        let theme = cx.theme();
        let sorted = self.view.sort.0 == ix;
        v_flex()
            .w_full()
            .px_3()
            .when(ix == 0, |this| this.pl_4())
            .when(spec.numeric, |this| this.items_end())
            .when_some(self.total(spec.key), |this, total| {
                this.child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .text_color(if sorted { theme.primary } else { theme.foreground })
                        .child(total),
                )
            })
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(if sorted { theme.primary } else { theme.muted_foreground })
                    .child(tr(spec.name)),
            )
    }

    fn render_tr(
        &mut self,
        ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let mut hash = DefaultHasher::new();
        match self.rows.get(ix) {
            Some(row) => row.id.hash(&mut hash),
            None => ix.hash(&mut hash),
        }
        let section = self.rows.get(ix).is_some_and(|r| matches!(r.id, RowId::Section(_)));
        div()
            .id(("row", hash.finish()))
            .when(section, |this| this.bg(cx.theme().sidebar.opacity(0.65)))
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        Some(self.rows.get(row)?.cells.get(self.layout.spec(col)?)?.text.clone())
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(row) = self.rows.get(row_ix) else { return div().into_any_element() };
        let (col, spec) = self.spec(col);
        let cell = &row.cells[col];
        let theme = cx.theme();
        let base = h_flex()
            .size_full()
            .px_3()
            .when(col == 0, |this| this.pl_4())
            .gap_2()
            .text_sm()
            .when(spec.numeric, |this| this.justify_end());
        if col > 0 {
            return base.child(self.render_value(cell, spec.key, cx)).into_any_element();
        }
        let section = matches!(row.id, RowId::Section(_));
        let tree = matches!(self.view.page, Page::Processes | Page::Users);
        let id = row.id.clone();
        let toggle = |open: bool| {
            Button::new("toggle")
                .ghost()
                .xsmall()
                .tab_stop(false)
                .icon(icon(if open { "chevron-down" } else { "chevron-right" }))
                .accessibility_label(match open {
                    true => tf!("Collapse {name}", name = cell.text),
                    false => tf!("Expand {name}", name = cell.text),
                })
                .on_click(cx.listener(move |table, _, _, cx| {
                    cx.stop_propagation();
                    Grid::update(table, cx, |grid| grid.toggle(&id));
                }))
        };
        let count = row.count.map(|n| count_badge(n, cx));
        if section {
            return base
                .children(row.open.map(toggle))
                .child(div().font_semibold().child(cell.text.clone()))
                .children(count)
                .into_any_element();
        }
        base.when(row.depth > 0, |this| this.pl_12())
            .when(tree, |this| {
                this.child(h_flex().flex_none().size_5().children(row.open.map(toggle)))
            })
            .when(self.view.page != Page::Services, |this| {
                let fallback = match self.view.page {
                    Page::Users if row.depth == 0 => "user",
                    _ if matches!(row.id, RowId::Window(_)) => "panel-top",
                    _ => "app-window",
                };
                let image = match &row.icon {
                    Some(path) => {
                        img(path.clone()).map(|i| if tree { i.size_5() } else { i.size_4() }).into_any_element()
                    }
                    None => icon(fallback)
                        .small()
                        .text_color(theme.muted_foreground)
                        .into_any_element(),
                };
                this.child(
                    h_flex()
                        .flex_none()
                        .justify_center()
                        // Child rows stay quieter than the app they belong to.
                        .map(|this| if tree && row.depth == 0 {
                            this.size_8().mr_1().rounded(theme.radius).bg(theme.muted)
                        } else {
                            this.size_5()
                        })
                        .child(image),
                )
            })
            .child(div().min_w_0().truncate().child(cell.text.clone()))
            .children(count)
            .into_any_element()
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if self.view.query.is_empty() && self.source.snapshot.history.since > 0 && self.view.page == Page::History {
            let hint = tr("Apps appear here as they run. The View menu can show other processes too.");
            placeholder("rotate-ccw-clock", tr("No usage yet").into(), Some(hint), cx)
        } else if self.view.query.is_empty() && self.source.resources.is_some() {
            let hidden = self.view.only.as_ref().is_some_and(|only| rows::is_hidden(&self.source.snapshot, only));
            let title = match self.view.page {
                _ if hidden => tr("Hidden from you"),
                Page::Connections => tr("No connections"),
                Page::Ports => tr("No listening ports"),
                _ => tr("No open files"),
            };
            let hint = match (&self.view.only, self.source.snapshot.complete) {
                (Some(_), _) if !hidden => Some(tr("The program has none, or it has ended.")),
                (_, false) => Some(tr("Only admin rights, which Settings can turn on, show what other users’ programs have open.")),
                _ => None,
            };
            placeholder("network", title.into(), hint, cx)
        } else if self.view.query.is_empty() {
            placeholder("loader", tr("Loading…").into(), None, cx)
        } else {
            let title = tf!("Nothing matches “{query}”", query = self.view.query);
            placeholder("search-x", title, Some(tr("Clear the search to see everything.")), cx)
        }
    }

    fn context_menu(
        &mut self,
        ix: usize,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let Some(row) = self.rows.get(ix) else { return menu };
        let Some(page) = self.page.upgrade() else { return menu };
        let context = MenuContext::new(self, row.id.clone(), page);
        // The menu acts on this row, so show it as the selection too.
        self.selected = Some(row.id.clone());
        let table = cx.weak_entity();
        window.defer(cx, move |_, cx| {
            table.update(cx, Grid::follow_selection).ok();
        });
        context.build(menu, window, cx)
    }
}

/// Everything a menu needs, copied out when it opens.
#[derive(Clone)]
struct MenuContext {
    kind: Page,
    page: Entity<TablePage>,
    target: Option<Target>,
    /// The process that commands about a single one mean. Unlike `target`, it can be one that
    /// takes no changes.
    subject: Option<Proc>,
    priority: Option<&'static str>,
    suspended: bool,
    /// Already at the lowest priority.
    efficient: bool,
    has_children: bool,
    service: Option<ops::Service>,
    startup: Option<ops::Startup>,
    /// The app's name in the history, where it may have ended long ago.
    past: Option<String>,
    /// The address or file of a row on Resource Monitor, for Copy.
    copy: Option<(&'static str, String)>,
    /// The file of such a row.
    file: Option<PathBuf>,
    /// The row is a user, who may be signed in.
    user: bool,
    /// The window of this row, or the one of this app that was in front last.
    window: Option<Opened>,
    /// The row is a window, not an app.
    is_window: bool,
    login: Option<Login>,
    /// The login screen can appear while the user stays signed in.
    can_switch: bool,
    account_manager: Option<&'static str>,
}

impl MenuContext {
    fn new(grid: &Grid, id: RowId, page: Entity<TablePage>) -> Self {
        let source = &grid.source;
        let target = rows::target(&source.snapshot, &id);
        let procs: Vec<_> = source
            .snapshot
            .procs
            .iter()
            .filter(|p| target.as_ref().is_some_and(|t| t.ids.contains(&p.id)))
            .collect();
        Self {
            kind: grid.view.page,
            subject: rows::subject(&source.snapshot, &id).cloned(),
            priority: procs.first().map(|p| commands::priority(p)),
            suspended: !procs.is_empty() && procs.iter().all(|p| matches!(p.state, 'T' | 't')),
            efficient: !procs.is_empty() && procs.iter().all(|p| commands::is_efficient(p)),
            has_children: procs
                .iter()
                .any(|p| source.snapshot.procs.iter().any(|c| c.ppid == p.id.pid)),
            service: match &id {
                RowId::Service { unit, user } => source
                    .services
                    .iter()
                    .find(|s| s.unit == **unit && s.user == *user)
                    .cloned(),
                _ => None,
            },
            startup: match &id {
                RowId::Startup(file) => source.startup.iter().find(|s| s.file == **file).cloned(),
                _ => None,
            },
            past: match &id {
                RowId::Past(key) => {
                    source.snapshot.history.apps.iter().find(|a| a.key == *key).map(|a| a.title.to_string())
                }
                _ => None,
            },
            copy: match &id {
                RowId::Socket { inode, .. } => source.resources.iter().flat_map(|r| &r.sockets).find(|s| s.inode == *inode).map(|s| {
                    let (ip, port) = if s.listens() { s.local } else { s.remote };
                    (tr("Copy address"), std::net::SocketAddr::from((ip, port)).to_string())
                }),
                RowId::File { path, .. } => Some((tr("Copy path"), path.to_string())),
                _ => None,
            },
            file: match &id {
                RowId::File { path, .. } => Some(path.trim_end_matches(" (deleted)").into()),
                _ => None,
            },
            user: matches!(id, RowId::User(_)),
            window: match &id {
                RowId::Window(id) => source.snapshot.windows.iter().find(|w| w.id == *id).cloned(),
                RowId::Group(_) => rows::windows_of(&source.snapshot, &procs).first().map(|w| (*w).clone()),
                _ => None,
            },
            is_window: matches!(id, RowId::Window(_)),
            login: match &id {
                RowId::User(name) => source.logins.login(name),
                _ => None,
            },
            can_switch: source.logins.can_switch,
            account_manager: source.logins.account_manager,
            target,
            page,
        }
    }

    fn command(&self, label: &'static str, command: Command) -> PopupMenuItem {
        let (page, target) = (self.page.clone(), self.target.clone());
        PopupMenuItem::new(label).disabled(target.is_none()).on_click(move |_, window, cx| {
            page.update(cx, |page, cx| page.focus_table(window, cx));
            let settings = page.read(cx).settings;
            let snapshot = page.read(cx).monitor.read(cx).snapshot().clone();
            if let Some(target) = target.clone() {
                commands::run(command, target, &snapshot, &settings, window, cx);
            }
        })
    }

    /// Turning it off raises the priority again, for which the system may ask a password.
    fn efficiency(&self) -> Command {
        Command::Nice(if self.efficient { 0 } else { EFFICIENT })
    }

    fn service_command(&self, label: &'static str, command: ServiceCommand) -> PopupMenuItem {
        let (page, service) = (self.page.clone(), self.service.clone());
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let Some(service) = &service else { return };
            page.update(cx, |page, cx| page.focus_table(window, cx));
            let page = page.clone();
            let done = move |_: &mut Window, cx: &mut App| page.update(cx, TablePage::load);
            commands::run_service(command, service, done, window, cx);
        })
    }

    fn is_empty(&self) -> bool {
        self.subject.is_none() && self.service.is_none() && self.startup.is_none() && self.past.is_none() && self.copy.is_none() && !self.user && self.window.is_none()
    }

    /// An item that opens something without changing anything.
    fn open(&self, label: &'static str, run: impl Fn(&mut Window, &mut App) + 'static) -> PopupMenuItem {
        let page = self.page.clone();
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            page.update(cx, |page, cx| page.focus_table(window, cx));
            run(window, cx);
        })
    }

    fn search_online(&self, name: &str) -> PopupMenuItem {
        let name = name.to_string();
        self.open(tr("Search online"), move |window, cx| {
            let name = name.clone();
            commands::spawn(move || ops::search_online(&name), |_, _| {}, window, cx);
        })
    }

    fn window_command(&self, label: &'static str, window: &Opened, action: Action) -> PopupMenuItem {
        let (page, opened) = (self.page.clone(), window.clone());
        self.open(label, move |window, cx| {
            let page = page.read(cx);
            page.monitor.read(cx).desktop().act(&opened, action);
            if action == Action::Switch && page.settings.minimize_on_use && !opened.is_own() {
                window.minimize_window();
            }
        })
    }

    /// The menu of a window's row. Ending its process would close the app's other windows too,
    /// so that is left to the app's row.
    fn of_window(&self, menu: PopupMenu, window: &Opened, cx: &App) -> PopupMenu {
        let snapshot = self.page.read(cx).monitor.read(cx).snapshot();
        let owner = snapshot.procs.iter().find(|p| p.id.pid == window.pid).map(|p| RowId::Proc(p.id));
        let maximized = window.maximized && !window.minimized;
        menu.item(self.window_command(tr("Switch to"), window, Action::Switch))
            .item(
                self.window_command(tr("Minimize"), window, Action::Minimize)
                    .disabled(window.minimized || !window.can_minimize),
            )
            .item(
                self.window_command(tr("Maximize"), window, Action::Maximize)
                    .disabled(maximized || !window.can_maximize),
            )
            .separator()
            .item(self.go_to(tr("Go to details"), owner))
    }

    fn go_to(&self, label: &'static str, row: Option<RowId>) -> PopupMenuItem {
        let page = self.page.clone();
        PopupMenuItem::new(label).disabled(row.is_none()).on_click(move |_, _, cx| {
            if let Some(row) = row.clone() {
                page.update(cx, |_, cx| cx.emit(Reveal(row)));
            }
        })
    }

    fn priorities(&self, window: &mut Window, cx: &mut App) -> PopupMenuItem {
        let this = self.clone();
        let menu = PopupMenu::build(window, cx, move |menu, _, _| {
            let realtime = this.command(tr("Realtime…"), Command::Realtime).checked(this.priority == Some(REALTIME));
            PRIORITIES.into_iter().fold(menu.item(realtime), |menu, (nice, name)| {
                let current = this.priority == Some(name);
                menu.item(this.command(tr(name), Command::Nice(nice)).checked(current))
            })
        });
        PopupMenuItem::submenu(tr("Set priority"), menu)
    }

    /// Commands that look a process up and leave it as it is.
    fn about(&self, menu: PopupMenu, p: &Proc, cx: &App) -> PopupMenu {
        let mut menu = menu;
        if !p.kernel {
            let exe = p.exe.clone();
            // A row there can be a file as well, with a place of its own.
            let label = if self.kind.is_resources() { tr("Open program location") } else { tr("Open file location") };
            menu = menu.item(self.open(label, move |window, cx| {
                let exe = exe.clone();
                commands::spawn(move || ops::open_location(exe.as_deref()), |_, _| {}, window, cx);
            }));
        }
        menu = menu.item(self.search_online(&p.name));
        if self.target.is_some() {
            let (ready, proc) = (dump::available(), p.clone());
            let label = if ready { tr("Create memory dump…") } else { tr("Create memory dump (needs gdb)") };
            menu = menu
                .item(self.open(label, move |window, cx| commands::dump(&proc, window, cx)).disabled(!ready));
        }
        menu = menu.separator();
        if self.kind != Page::Details {
            menu = menu.item(self.go_to(tr("Go to details"), Some(RowId::Proc(p.id))));
        } else if let Some((unit, user)) = p.service.clone() {
            menu = menu.item(self.go_to(tr("Go to service"), Some(RowId::Service { unit, user })));
        }
        // The whole app where the row stands for all of it, also for processes it starts later.
        let row = match &self.target {
            Some(t) if t.ids.len() == 1 => RowId::Proc(p.id),
            _ => RowId::Group(p.group.key.clone()),
        };
        let all = rows::target(self.page.read(cx).monitor.read(cx).snapshot(), &row);
        if let Some(all) = all.filter(|_| !self.kind.is_resources()) {
            let page = self.page.clone();
            menu = menu.item(self.open(tr("Connections and files"), move |_, cx| {
                let only = Some((all.title.clone(), row.clone()));
                page.update(cx, |_, cx| cx.emit(ShowOnly(only)));
            }));
        }
        let proc = p.clone();
        menu.item(self.open(tr("Properties"), move |window, cx| properties::of_process(&proc, window, cx)))
    }

    /// A command that changes who is signed in or in front. The page reads that again afterwards.
    fn session_command(&self, label: &'static str, login: &Login, work: fn(&Login) -> ops::Res) -> PopupMenuItem {
        let (page, login) = (self.page.clone(), login.clone());
        self.open(label, move |window, cx| {
            let (page, login) = (page.clone(), login.clone());
            let done = move |_: &mut Window, cx: &mut App| page.update(cx, TablePage::load);
            commands::spawn(move || work(&login), done, window, cx);
        })
    }

    /// The menu of a user. Commands that can't work here say why.
    fn of_user(&self, mut menu: PopupMenu) -> PopupMenu {
        if let Some(login) = &self.login {
            menu = menu.item(if login.own {
                let label = if self.can_switch { tr("Disconnect") } else { tr("Disconnect (the login screen can’t do it)") };
                self.session_command(label, login, Login::disconnect)
                    .disabled(!(self.can_switch && login.can_disconnect()))
            } else {
                let waits = login.waiting().is_some();
                let label = if waits { tr("Switch user") } else { tr("Switch user (no desktop on this screen)") };
                self.session_command(label, login, Login::switch).disabled(!waits)
            });
            let (table, leaving, reader) = (self.page.clone(), login.clone(), login.clone());
            menu = menu
                .item(self.open(tr("Sign off…"), move |window, cx| {
                    let table = table.clone();
                    let done = move |_: &mut Window, cx: &mut App| table.update(cx, TablePage::load);
                    commands::sign_off(leaving.clone(), done, window, cx);
                }).danger())
                .separator()
                .item(
                    self.open(tr("Send message…"), move |window, cx| message::open(reader.clone(), window, cx))
                        .disabled(!login.can_read()),
                );
        } else {
            menu = menu.label(tr("Not signed in"));
        }
        match self.account_manager {
            Some(command) => menu.item(self.open(tr("Manage user accounts"), move |window, cx| {
                commands::spawn(move || ops::run_task(command, false), |_, _| {}, window, cx);
            })),
            None => menu.item(PopupMenuItem::new(tr("Manage user accounts (needs System Settings)")).disabled(true)),
        }
    }

    fn build(self, menu: PopupMenu, window: &mut Window, cx: &mut App) -> PopupMenu {
        if let Some(service) = &self.service {
            let running = service.active == "active";
            let menu = if running {
                menu.item(self.service_command(tr("Stop…"), ServiceCommand::Stop))
                    .item(self.service_command(tr("Restart…"), ServiceCommand::Restart))
            } else {
                menu.item(self.service_command(tr("Start"), ServiceCommand::Start))
            };
            let menu = match service.startup.as_str() {
                "enabled" => menu.separator().item(
                    self.service_command(tr("Disable at startup"), ServiceCommand::Disable),
                ),
                "disabled" => menu
                    .separator()
                    .item(self.service_command(tr("Enable at startup"), ServiceCommand::Enable)),
                _ => menu, // static, masked and generated units can't be switched
            };
            let page = self.page.read(cx);
            let procs = &page.monitor.read(cx).snapshot().procs;
            let main = procs.iter().find(|p| service.pid > 0 && p.id.pid == service.pid as i32);
            let menu = menu
                .separator()
                .item(self.go_to(tr("Go to details"), main.map(|p| RowId::Proc(p.id))))
                .item(self.search_online(&ops::service_topic(&service.unit)));
            return match page.service_manager {
                Some(name) => menu.item(self.open(tr("Open Services"), move |window, cx| {
                    commands::spawn(move || ops::run_task(name, false), |_, _| {}, window, cx);
                })),
                None => menu.item(PopupMenuItem::new(tr("Open Services (needs SystemdGenie)")).disabled(true)),
            };
        }
        if let Some(startup) = self.startup.clone() {
            let label = if startup.enabled { tr("Disable") } else { tr("Enable") };
            let (page, entry, shown) = (self.page.clone(), startup.clone(), startup.clone());
            let name = startup.name.clone();
            return menu
                .item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    page.update(cx, |page, cx| page.toggle_startup(&startup, window, cx));
                }))
                .separator()
                .item(self.open(tr("Open file location"), move |window, cx| {
                    let entry = entry.clone();
                    let work = move || {
                        // A program that is gone still leaves the entry that starts it.
                        let file = ops::program(&entry.exec).filter(|p| p.exists()).unwrap_or(entry.path);
                        ops::open_location(Some(&file))
                    };
                    commands::spawn(work, |_, _| {}, window, cx);
                }))
                .item(self.search_online(&name))
                .separator()
                .item(self.open(tr("Properties"), move |window, cx| properties::of_startup(&shown, window, cx)));
        }
        if self.user {
            return self.of_user(menu);
        }
        if self.is_window {
            return match &self.window {
                Some(window) => self.of_window(menu, window, cx),
                None => menu.label(tr("This window is closed")),
            };
        }
        let menu = match self.file.clone() {
            Some(file) => menu.item(self.open(tr("Open folder of this file"), move |window, cx| {
                let file = file.clone();
                commands::spawn(move || ops::open_location(Some(&file)), |_, _| {}, window, cx);
            })),
            None => menu,
        };
        let menu = match self.copy.clone() {
            Some((label, text)) => menu
                .item(self.open(label, move |_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))))
                .separator(),
            None => menu,
        };
        let Some(subject) = self.subject.clone() else {
            if self.kind.is_resources() {
                return menu.label(tr("Only root may know the program"));
            }
            return match &self.past {
                Some(name) => menu.label(tr("Not running")).item(self.search_online(name)),
                None => menu.label(tr("No commands for this row")),
            };
        };
        let Some(target) = self.target.clone() else {
            return self.about(menu, &subject, cx);
        };
        let ask = target.critical;
        let menu = match &self.window {
            Some(window) => menu.item(self.window_command(tr("Switch to"), window, Action::Switch)).separator(),
            None => menu,
        };
        let menu = if ops::is_panel(&subject) {
            menu.item(self.open(tr("Restart…"), commands::restart_panel)).separator()
        } else {
            menu
        };
        let end = self.command(if ask { tr("End task…") } else { tr("End task") }, Command::End);
        let mut menu = menu.item(end).item(self.command(tr("Force end…"), Command::Kill).danger());
        if self.has_children {
            menu = menu.item(self.command(tr("End process tree…"), Command::EndTree).danger());
        }
        menu = menu.separator().item(if self.suspended {
            self.command(tr("Resume"), Command::Resume)
        } else {
            self.command(if ask { tr("Suspend…") } else { tr("Suspend") }, Command::Suspend)
        });
        if self.kind == Page::Processes {
            menu = menu.item(
                self.command(tr("Efficiency mode"), self.efficiency()).checked(self.efficient),
            );
        }
        if self.kind == Page::Details {
            menu = menu.item(self.priorities(window, cx)).item(self.open(tr("Set affinity…"), move |window, cx| {
                affinity::open(target.clone(), window, cx);
            }));
            let (page, proc) = (self.page.clone(), subject.clone());
            menu = menu.item(self.open(tr("Analyze wait chain"), move |window, cx| {
                let snapshot = page.read(cx).monitor.read(cx).snapshot().clone();
                waits::open_dialog(&proc, snapshot, page.clone(), window, cx);
            }));
        }
        self.about(menu.separator(), &subject, cx)
    }
}

/// Asks the shell to show a process in Details or a service in Services.
pub struct Reveal(pub RowId);

/// Asks the shell for another tab of Resource Monitor.
pub struct OpenTab(pub Page);

/// Asks the shell to show on Resource Monitor what one process or app has open, or everything.
pub struct ShowOnly(pub Option<(SharedString, RowId)>);

/// Asks the shell for the “Run new task” dialog.
pub struct RunNewTask;

/// Asks the shell to change and save the settings.
pub struct ChangeSettings(pub fn(&mut Settings));

pub struct TablePage {
    settings: Settings,
    kind: Page,
    table: Entity<TableState<Grid>>,
    monitor: Entity<Monitor>,
    active: bool,
    /// Where changes to the columns are kept, if they are.
    columns_file: Option<PathBuf>,
    polling: Option<Task<()>>,
    /// What programs have open is being read.
    reading: bool,
    /// On Resource Monitor, what the list is limited to.
    only: Option<SharedString>,
    /// A row to select once it has loaded.
    wanted: Option<RowId>,
    /// Seconds that the firmware took when the computer started, if that is known.
    bios_time: Option<f32>,
    /// The installed program that manages services, if there is one.
    service_manager: Option<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Reveal> for TablePage {}
impl EventEmitter<OpenTab> for TablePage {}
impl EventEmitter<ShowOnly> for TablePage {}
impl EventEmitter<RunNewTask> for TablePage {}
impl EventEmitter<ChangeSettings> for TablePage {}

impl TablePage {
    pub fn new(
        kind: Page,
        monitor: Entity<Monitor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let grid = Grid {
            view: View {
                page: kind,
                sort: (0, false),
                query: String::new(),
                toggled: HashSet::new(),
                hide_kernel: false,
                grouped: true,
                percent: Default::default(),
                full_names: false,
                full_history: false,
                only: None,
            },
            layout: Layout::new(kind),
            source: Source::default(),
            rows: Vec::new(),
            selected: None,
            rem: cx.theme().font_size,
            available: 0.,
            page: cx.weak_entity(),
        };
        let table = cx.new(|cx| {
            TableState::new(grid, window, cx).col_selectable(false)
        });
        let subscriptions = vec![
            cx.subscribe(&table, |this, table, event, cx| {
                match event {
                    TableEvent::ColumnWidthsChanged(widths) => {
                        let grid = table.read(cx).delegate();
                        let (rem, available) = (grid.rem, grid.available);
                        let widths: Vec<f32> = widths.iter().map(|w| *w / rem).collect();
                        this.change_columns(cx, |layout| layout.resize(&widths, available));
                    }
                    TableEvent::MoveColumn(..) => this.save_columns(cx),
                    _ => {}
                }
                table.update(cx, |table, cx| match event {
                    TableEvent::SelectRow(ix) => {
                        let grid = table.delegate_mut();
                        grid.selected = grid.rows.get(*ix).map(|r| r.id.clone());
                    }
                    TableEvent::ClearSelection => table.delegate_mut().selected = None,
                    TableEvent::DoubleClickedRow(ix) => {
                        if let Some(row) = table.delegate().rows.get(*ix)
                            && row.open.is_some()
                        {
                            let id = row.id.clone();
                            Grid::update(table, cx, |grid| grid.toggle(&id));
                        }
                    }
                    _ => {}
                });
                cx.notify();
            }),
            cx.observe(&monitor, |this, _, cx| {
                if this.active {
                    this.sync(cx);
                    // Follows the update speed, pauses and F5 like the figures do.
                    if this.kind.is_resources() && !this.monitor.read(cx).is_held() {
                        this.load(cx);
                    }
                }
            }),
        ];
        Self { kind, table, monitor, settings: Settings::default(), active: false, columns_file: None, polling: None, reading: false, only: None, wanted: None, bios_time: None, service_manager: None, _subscriptions: subscriptions }
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        (self.polling, self.wanted) = (None, None);
        if !active {
            return;
        }
        match self.kind {
            Page::Startup | Page::Connections | Page::Ports | Page::Files => {
                self.sync(cx);
                self.load(cx);
            }
            Page::Services | Page::Users => {
                self.sync(cx);
                self.polling = Some(cx.spawn(async move |this, cx| {
                    let load = |this: &mut Self, cx: &mut Context<Self>| {
                        if !this.monitor.read(cx).is_held() {
                            this.load(cx);
                        }
                    };
                    while this.update(cx, load).is_ok() {
                        cx.background_executor().timer(Duration::from_secs(4)).await;
                    }
                }));
            }
            _ => self.sync(cx),
        }
    }

    pub fn set_preferences(&mut self, settings: &Settings, cx: &mut Context<Self>) {
        let translate = self.settings.language != settings.language;
        self.settings = *settings;
        let new = (
            !settings.show_kernel,
            settings.group_by_type,
            settings.percent,
            settings.full_names,
            settings.full_history,
        );
        self.table.update(cx, |table, cx| {
            let view = &table.delegate().view;
            if (view.hide_kernel, view.grouped, view.percent, view.full_names, view.full_history) != new || translate {
                Grid::update(table, cx, |grid| {
                    let view = &mut grid.view;
                    (view.hide_kernel, view.grouped, view.percent, view.full_names, view.full_history) = new;
                });
            }
            if translate {
                // The table keeps the names of its columns.
                table.refresh(cx);
            }
        });
    }

    /// Restores the columns from `file` and keeps their changes there.
    pub fn remember_columns(&mut self, file: &Path, cx: &mut Context<Self>) {
        let (layout, sort) = columns::load(file, self.kind);
        self.table.update(cx, |table, cx| {
            Grid::update(table, cx, |grid| (grid.layout, grid.view.sort) = (layout, sort));
            table.refresh(cx);
        });
        self.columns_file = Some(file.into());
    }

    fn save_columns(&self, cx: &App) {
        let grid = self.table.read(cx).delegate();
        if let Some(file) = &self.columns_file {
            // Not worth a message: the next change tries again.
            columns::save(file, &grid.layout, grid.view.sort).ok();
        }
    }

    pub fn change_columns(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Layout)) {
        self.table.update(cx, |table, cx| {
            Grid::update(table, cx, |grid| {
                change(&mut grid.layout);
                // An order nobody can see the reason for would only confuse.
                if !grid.layout.shows(grid.view.sort.0) {
                    grid.view.sort = (0, false);
                }
            });
            table.refresh(cx);
        });
        self.save_columns(cx);
        cx.notify();
    }

    /// The menu of the table's header. Its commands come first: a small window cuts the
    /// list of columns off, not them.
    fn columns_menu(page: &Entity<Self>, menu: PopupMenu, window: &Window, cx: &App) -> PopupMenu {
        let layout = &page.read(cx).table.read(cx).delegate().layout;
        let usual = *layout == Layout::new(page.read(cx).kind);
        let (select, reset, current) = (page.clone(), page.clone(), layout.clone());
        let mut menu = menu
            .scrollable(true)
            .max_h(window.viewport_size().height - window.rem_size() * 4.)
            .item(PopupMenuItem::new(tr("Select columns…")).on_click(move |_, window, cx| {
                select.update(cx, |page, cx| page.focus_table(window, cx));
                columns::select(select.clone(), current.clone(), window, cx);
            }))
            .item(PopupMenuItem::new(tr("Reset columns")).disabled(usual).on_click(move |_, _, cx| {
                reset.update(cx, |page, cx| {
                    let usual = Layout::new(page.kind);
                    page.change_columns(cx, |layout| *layout = usual);
                });
            }))
            .separator();
        for (spec, name, shown) in layout.choices() {
            let page = page.clone();
            menu = menu.item(PopupMenuItem::new(name).checked(shown).on_click(move |_, _, cx| {
                page.update(cx, |page, cx| page.change_columns(cx, |l| l.set_shown(spec, !shown)));
            }));
        }
        menu
    }

    /// How the list is arranged and what its figures mean.
    fn view_menu(page: &Entity<Self>, menu: PopupMenu, cx: &App) -> PopupMenu {
        let this = page.read(cx);
        let grid = this.table.read(cx).delegate();
        let has = |open: bool| {
            grid.rows.iter().any(|r| r.open == Some(open) && !(open && matches!(r.id, RowId::Section(_))))
        };
        let arrange = |label: &'static str, possible: bool, change: fn(&mut Grid)| {
            let page = page.clone();
            PopupMenuItem::new(label).disabled(!possible).on_click(move |_, _, cx| {
                page.update(cx, |page, cx| {
                    page.table.update(cx, |table, cx| Grid::update(table, cx, change));
                    cx.notify();
                });
            })
        };
        let setting = |label: &'static str, on: bool, change: fn(&mut Settings)| {
            let page = page.clone();
            PopupMenuItem::new(label).checked(on).on_click(move |_, _, cx| {
                page.update(cx, |_, cx| cx.emit(ChangeSettings(change)));
            })
        };
        let (s, percent) = (&this.settings, this.settings.percent);
        if this.kind == Page::History {
            let all = tr("Show history for all processes");
            return menu.item(setting(all, s.full_history, |s| s.full_history = !s.full_history));
        }
        let speed = grid.source.snapshot.link_speed().is_some();
        menu.when(this.kind == Page::Processes, |menu| {
            menu.item(setting(tr("Group by type"), s.group_by_type, |s| s.group_by_type = !s.group_by_type))
                .separator()
        })
        .when(this.kind == Page::Users, |menu| {
            menu.item(setting(tr("Show full account name"), s.full_names, |s| s.full_names = !s.full_names)).separator()
        })
        .item(arrange(tr("Expand all"), has(false), |grid| rows::expand_all(&grid.source, &mut grid.view)))
        .item(arrange(tr("Collapse all"), has(true), |grid| rows::collapse_all(&mut grid.view)))
        .separator()
        .label(tr("Show as percent"))
        .item(setting(tr("Memory"), percent.memory, |s| s.percent.memory = !s.percent.memory))
        .item(setting(tr("Disk"), percent.disk, |s| s.percent.disk = !s.percent.disk))
        .item(
            setting(
                if speed { tr("Network") } else { tr("Network (connection speed unknown)") },
                percent.network && speed,
                |s| s.percent.network = !s.percent.network,
            )
            .disabled(!speed),
        )
    }

    /// Limits Resource Monitor to one process or app, or shows everything again.
    pub fn set_only(&mut self, only: Option<(SharedString, RowId)>, cx: &mut Context<Self>) {
        let (title, row) = only.unzip();
        self.only = title;
        self.table.update(cx, |table, cx| Grid::update(table, cx, |grid| grid.view.only = row));
        cx.notify();
    }

    pub fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = fold(query.trim());
        self.table.update(cx, |table, cx| {
            if table.delegate().view.query != query {
                Grid::update(table, cx, |grid| grid.view.query = query);
            }
        });
    }

    /// Shows the current snapshot; services, the list of startup apps and who is signed in load on their own.
    fn sync(&mut self, cx: &mut Context<Self>) {
        if self.kind == Page::Services {
            return;
        }
        let snapshot = self.monitor.read(cx).snapshot().clone();
        self.table.update(cx, |table, cx| {
            Grid::update(table, cx, |grid| grid.source.snapshot = snapshot);
        });
        cx.notify();
    }

    /// Reads services, startup apps or who is signed in, in the background.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        enum Loaded {
            Services(Vec<ops::Service>, Option<&'static str>),
            Startup(Vec<ops::Startup>, Option<f32>),
            Logins(Logins),
            Resources(Resources),
        }
        let kind = self.kind;
        if kind.is_resources() && std::mem::replace(&mut self.reading, true) {
            return;
        }
        let held = self.monitor.read(cx).snapshot().held.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    match kind {
                        Page::Services => Loaded::Services(ops::services(), ops::service_manager()),
                        Page::Users => Loaded::Logins(Logins::read()),
                        kind if kind.is_resources() => Loaded::Resources(Resources::read(&held)),
                        _ => Loaded::Startup(ops::startup_apps(), startup::bios_time()),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.reading = false;
                match &loaded {
                    Loaded::Services(_, manager) => this.service_manager = *manager,
                    Loaded::Startup(_, time) => this.bios_time = *time,
                    Loaded::Logins(_) | Loaded::Resources(_) => {}
                }
                this.table.update(cx, |table, cx| {
                    Grid::update(table, cx, |grid| {
                        match loaded {
                            Loaded::Services(services, _) => grid.source.services = services,
                            Loaded::Startup(startup, _) => grid.source.startup = startup,
                            Loaded::Logins(logins) => grid.source.logins = logins,
                            Loaded::Resources(open) => grid.source.resources = Some(Arc::new(open)),
                        }
                    });
                });
                if let Some(row) = this.wanted.take() {
                    this.reveal(row, cx);
                    // One that is gone must not keep clearing what the user selects next.
                    this.wanted = None;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The menu is gone once its command runs. Without this, a dialog the command
    /// opens would give focus back to nothing and shortcuts would stop working.
    fn focus_table(&self, window: &mut Window, cx: &mut App) {
        let focus = self.table.focus_handle(cx);
        focus.focus(window, cx);
    }

    /// Selects a row and scrolls to it, now or once it has loaded.
    pub fn reveal(&mut self, row: RowId, cx: &mut Context<Self>) {
        let found = self.table.update(cx, |table, cx| {
            Grid::update(table, cx, |grid| grid.selected = Some(row.clone()));
            let ix = table.selected_row().filter(|_| table.delegate().selected.is_some());
            if let Some(ix) = ix {
                table.scroll_to_row(ix, cx);
            }
            ix.is_some()
        });
        self.wanted = (!found).then_some(row);
    }

    fn selected<'a>(&self, cx: &'a App) -> Option<&'a RowId> {
        self.table.read(cx).delegate().selected.as_ref()
    }

    fn selected_target(&self, cx: &App) -> Option<Target> {
        rows::target(&self.table.read(cx).delegate().source.snapshot, self.selected(cx)?)
    }

    pub fn end_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selected_target(cx) {
            let snapshot = self.monitor.read(cx).snapshot().clone();
            commands::run(Command::End, target, &snapshot, &self.settings, window, cx);
        }
    }

    /// Turns Efficiency mode of the selected task on or off. Only Processes offers it.
    pub fn toggle_efficiency(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.kind != Page::Processes {
            return;
        }
        let Some(id) = self.selected(cx).cloned() else { return };
        let context = MenuContext::new(self.table.read(cx).delegate(), id, cx.entity());
        if let Some(target) = context.target.clone() {
            let snapshot = self.monitor.read(cx).snapshot().clone();
            commands::run(context.efficiency(), target, &snapshot, &self.settings, window, cx);
        }
    }

    pub fn toggle_selected(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let grid = table.delegate();
            if let Some(row) = grid.rows.iter().find(|r| Some(&r.id) == grid.selected.as_ref())
                && row.open.is_some()
            {
                let id = row.id.clone();
                Grid::update(table, cx, |grid| grid.toggle(&id));
            }
        });
    }

    fn toggle_startup(
        &mut self,
        startup: &ops::Startup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (startup, page) = (startup.clone(), cx.entity());
        commands::spawn(
            move || ops::set_startup(&startup, !startup.enabled),
            move |_, cx| page.update(cx, Self::load),
            window,
            cx,
        );
    }

    /// The table keeps a thin empty strip after its last column.
    fn available(width: Pixels, rem: Pixels) -> f32 {
        width / rem - 1.
    }

    fn needs_fit(&self, width: Pixels, rem: Pixels, cx: &App) -> bool {
        let grid = self.table.read(cx).delegate();
        let changed = (grid.available - Self::available(width, rem)).abs() > 0.01;
        grid.rem != rem || changed
    }

    /// Lays columns out for a new window width or zoom.
    fn fit_columns(&mut self, width: Pixels, rem: Pixels, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let grid = table.delegate_mut();
            (grid.rem, grid.available) = (rem, Self::available(width, rem));
            table.refresh(cx);
        });
        cx.notify();
    }

    fn render_toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let round = cx.theme().radius_full();
        // Without room for names, the buttons keep them as tooltips.
        let roomy = window.viewport_size().width >= window.rem_size() * 72.;
        let grid = self.table.read(cx).delegate();
        let context = self.selected(cx).map(|id| MenuContext::new(grid, id.clone(), cx.entity()));
        let has_menu = context.as_ref().is_some_and(|c| !c.is_empty());
        let end = match self.kind {
            Page::Processes | Page::Details | Page::Users | Page::Connections | Page::Ports | Page::Files => {
                let target = context.as_ref().and_then(|c| c.target.as_ref());
                let label = if target.is_some_and(|t| t.critical) { tr("End task…") } else { tr("End task") };
                Some(
                    Button::new("end-task")
                        .danger()
                        .rounded(round)
                        .icon(icon("circle-stop"))
                        .label(label)
                        .disabled(target.is_none())
                        .on_click(cx.listener(|this, _, window, cx| this.end_selected(window, cx))),
                )
            }
            _ => None,
        };
        let toggle = context.as_ref().and_then(|c| c.startup.clone());
        let tasks = (self.kind == Page::Processes).then(|| {
            let efficient = context.as_ref().is_some_and(|c| c.efficient);
            let password = efficient
                && context.as_ref().and_then(|c| c.target.as_ref()).is_some_and(|t| ops::normal_needs_password(&t.ids));
            let ready = context.as_ref().is_some_and(|c| c.target.is_some());
            let named = |button: Button, name: &'static str, tip: &'static str| {
                let button = button.outline().rounded(round).accessibility_label(name).tooltip(tip);
                if roomy { button.label(name) } else { button }
            };
            [
                named(Button::new("new-task"), tr("Run new task…"), tr("Start a program or command"))
                    .icon(icon("square-plus").text_color(cx.theme().primary))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(RunNewTask))),
                named(
                    Button::new("efficiency"),
                    tr("Efficiency mode"),
                    if password {
                        tr("Return to normal priority. This needs a password.")
                    } else if efficient {
                        tr("Return to normal priority")
                    } else {
                        tr("Lower the task’s priority, so others get the processor first")
                    },
                )
                .icon(icon("leaf").text_color(cx.theme().green))
                .selected(efficient)
                .disabled(!ready)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_efficiency(window, cx))),
            ]
        });
        h_flex()
            .gap_2()
            .children(tasks.into_iter().flatten())
            .children(end)
            .when(self.kind == Page::History, |this| {
                let monitor = self.monitor.clone();
                let empty = monitor.read(cx).snapshot().history.apps.is_empty();
                this.child(
                    Button::new("delete-history")
                        .outline()
                        .rounded(round)
                        .icon(icon("trash").when(!empty, |i| i.text_color(cx.theme().red)))
                        .accessibility_label(tr("Delete usage history…"))
                        .map(|this| match roomy {
                            true => this.label(tr("Delete usage history…")),
                            false => this.tooltip(tr("Delete usage history…")),
                        })
                        .disabled(empty)
                        .on_click(move |_, window, cx| commands::delete_history(monitor.clone(), window, cx)),
                )
            })
            .when(matches!(self.kind, Page::Processes | Page::Users | Page::History), |this| {
                let page = cx.entity();
                this.child(
                    Button::new("view")
                        .outline()
                        .rounded(round)
                        .icon(icon("sliders-horizontal").text_color(cx.theme().muted_foreground))
                        .accessibility_label(tr("View"))
                        .map(|this| if roomy { this.label(tr("View")) } else { this.tooltip(tr("View")) })
                        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                            Self::view_menu(&page, menu, cx)
                        }),
                )
            })
            .when(self.kind == Page::Startup, |this| {
                let enabled = toggle.as_ref().is_some_and(|s| s.enabled);
                this.child(
                    Button::new("toggle-startup")
                        .outline()
                        .rounded(round)
                        .label(if enabled { tr("Disable") } else { tr("Enable") })
                        .disabled(toggle.is_none())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(s) = &toggle {
                                this.toggle_startup(s, window, cx);
                            }
                        })),
                )
            })
            .when_some(self.service_manager, |this, name| {
                this.child(Button::new("open-services").outline().rounded(round).label(tr("Open Services")).on_click(
                    move |_, window, cx| {
                        commands::spawn(move || ops::run_task(name, false), |_, _| {}, window, cx);
                    },
                ))
            })
            .child(
                Button::new("more")
                    .outline()
                    .rounded(round)
                    .icon(icon("ellipsis"))
                    .accessibility_label(tr("More commands for the selected row"))
                    .disabled(!has_menu)
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
                        match &context {
                            Some(c) => c.clone().build(menu, window, cx),
                            None => menu,
                        }
                    }),
            )
    }

    /// The tabs of Resource Monitor, and what the lists are limited to.
    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = Page::RESOURCES.iter().position(|p| *p == self.kind).unwrap_or(0);
        h_flex()
            .flex_none()
            .px_6()
            .pt_4()
            .gap_3()
            .justify_between()
            .child(
                TabBar::new("resources")
                    .segmented()
                    .selected_index(current)
                    .children(Page::RESOURCES.map(|p| Tab::new().label(tr(p.title()))))
                    .on_click(cx.listener(|_, ix: &usize, _, cx| cx.emit(OpenTab(Page::RESOURCES[*ix])))),
            )
            .children(self.only.clone().map(|title| {
                Button::new("show-all")
                    .outline()
                    .small()
                    .min_w_0()
                    .rounded(cx.theme().radius_full())
                    .icon(icon("x"))
                    .accessibility_label(tr("Show all programs"))
                    .tooltip(tr("Show all programs"))
                    .child(div().min_w_0().truncate().child(tf!("Only {title}", title)))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ShowOnly(None))))
            }))
    }

    fn summary(&self, cx: &App) -> String {
        let grid = self.table.read(cx).delegate();
        match self.kind {
            Page::Services => {
                let running = grid.source.services.iter().filter(|s| s.sub == "running").count();
                tf!("{total} services, {running} running", total = grid.source.services.len(), running)
            }
            Page::Startup => {
                let on = grid.source.startup.iter().filter(|s| s.enabled).count();
                let unknown = |s: &ops::Startup| Impact::new(s.enabled, s.usage) == Impact::Unknown;
                let hint = match grid.source.startup.iter().any(unknown) {
                    true => tr(" · Settings can have their impact measured when you sign in"),
                    false => "",
                };
                tf!("{total} apps, {on} enabled", total = grid.source.startup.len(), on) + hint
            }
            Page::History if self.monitor.read(cx).access() == Access::Full => {
                tr("Programs that start and end while Task Manager is closed are not counted").into()
            }
            Page::History => tr("Network use is counted only with admin rights, which Settings can turn on").into(),
            page if page.is_resources() => {
                if grid.source.resources.is_none() {
                    return String::new();
                }
                let hidden = match page {
                    _ if grid.view.only.is_some() => tr(" · What this program has open needs admin rights, which Settings can turn on"),
                    Page::Files => tr(" · Files of other users’ programs need admin rights, which Settings can turn on"),
                    _ => tr(" · “–” is a program that only admin rights, which Settings can turn on, can name"),
                };
                let unnamed = |r: &Row| matches!(r.id, RowId::Socket { holder: None, .. });
                // With them, a socket without a program is one of Linux itself.
                let missing = match &grid.view.only {
                    Some(only) => rows::is_hidden(&grid.source.snapshot, only),
                    None => !grid.source.snapshot.complete && (page == Page::Files || grid.rows.iter().any(unnamed)),
                };
                tf!("{count} listed", count = format::count(grid.rows.len() as u64)) + if missing { hidden } else { "" }
            }
            _ => {
                let Some(row) = self
                    .selected(cx)
                    .and_then(|id| grid.rows.iter().find(|r| r.id == *id))
                    .filter(|r| !matches!(r.id, RowId::Section(_)))
                else {
                    return tr("Select a process to see more").into();
                };
                let name = &row.cells[0].text;
                match (&row.id, row.count) {
                    (_, Some(n)) => tf!("Selected: {name} · {n} processes", name, n),
                    (RowId::Proc(id), _) => tf!("Selected: {name} · PID {pid}", name, pid = id.pid),
                    (id, _) => match rows::target(&grid.source.snapshot, id) {
                        Some(t) => tf!("Selected: {name} · PID {pid}", name, pid = t.ids[0].pid),
                        None => tf!("Selected: {name}", name),
                    },
                }
            }
        }
    }
}

impl Render for TablePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rem = window.rem_size();
        let page = cx.weak_entity();
        let menu_page = page.clone();
        let tall = matches!(self.kind, Page::Processes | Page::Users);
        let about = match self.monitor.read(cx).snapshot().history.since {
            since if self.kind == Page::History && since > 0 => {
                tf!("Usage since {time}", time = ops::local_time(since as i64))
            }
            _ => match self.bios_time {
                Some(secs) => tf!("Last BIOS time: {secs} seconds", secs = format!("{secs:.1}")),
                None => String::new(),
            },
        };
        v_flex()
            .size_full()
            .child(
                page_header(tr(self.kind.name()), about, cx)
                    .px_6()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(self.render_toolbar(window, cx)),
            )
            .when(self.kind.is_resources(), |this| this.child(self.render_tabs(cx)))
            .child(
                div()
                    .key_context("TaskTable")
                    .map(|this| if window.viewport_size().width < rem * 60. { this.m_3() } else { this.m_6() })
                    .rounded(cx.theme().radius_lg)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().group_box)
                    // Rows are clipped to a rectangle; keep them out of the round corners.
                    .pb(cx.theme().radius_lg)
                    .flex_1()
                    .min_h_0()
                    .on_prepaint(move |bounds, window, cx| {
                        let width = bounds.size.width;
                        let rem = window.rem_size();
                        if !page.upgrade().is_some_and(|p| p.read(cx).needs_fit(width, rem, cx)) {
                            return;
                        }
                        // State can't change while drawing; apply it before the next frame.
                        window.on_next_frame(move |window, cx| {
                            let rem = window.rem_size();
                            page.update(cx, |p, cx| p.fit_columns(width, rem, cx)).ok();
                        });
                    })
                    .child(
                    DataTable::new(&self.table)
                        .with_size(rem * if tall { 3. } else { 2.25 })
                        .bordered(false)
                        .fixed_cols_border(false)
                        .accessibility_label(tr(self.kind.title()))
                        .when(tall, |this| this.header_row_height(rem * 3.)),
                )
                // Rows have a menu of their own; this one opens where the table offers none.
                .context_menu(move |menu, window, cx| match menu_page.upgrade() {
                    Some(page) => Self::columns_menu(&page, menu, window, cx),
                    None => menu,
                }),
            )
            .child({
                let monitor = self.monitor.read(cx);
                footer(self.summary(cx), !monitor.is_paused() && !monitor.is_held(), monitor.snapshot(), window, cx)
            })
    }
}

#[cfg(test)]
impl TablePage {
    pub fn table(&self) -> &Entity<TableState<Grid>> {
        &self.table
    }

    pub fn selected_id(&self, cx: &App) -> Option<RowId> {
        self.selected(cx).cloned()
    }

    pub fn row_names(&self, cx: &App) -> Vec<String> {
        self.table.read(cx).delegate().rows.iter().map(|r| r.cells[0].text.to_string()).collect()
    }

    pub fn sort_by(&mut self, col: usize, desc: bool, cx: &mut Context<Self>) {
        self.table.update(cx, |t, cx| Grid::update(t, cx, |g| g.view.sort = (col, desc)));
    }
}

