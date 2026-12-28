//! The window: title bar with search, navigation and the current page.

use crate::{
    lang::{self, Language, tf, tr},
    commands, desktop, format, instance,
    monitor::{Access, AccessFailed, Monitor, Waiting},
    new_task, ops,
    performance::{PerformanceEvent, PerformancePage},
    settings::{Appearance, INTERVALS, MINIMIZED_INTERVALS, Settings},
    rows::RowId,
    shortcut, startup,
    table_page::{ChangeSettings, OpenTab, Reveal, RunNewTask, ShowOnly, TablePage},
    tray::{self, Look, Tray},
    ui::{dot, footer, icon, page_header, panel, tabular_digits},
};
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, TitleBar, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        kbd::Kbd,
        menu::{DropdownMenu as _, PopupMenuItem},
        notification::Notification,
        scroll::ScrollableElement as _,
        switch::Switch,
        v_flex, window_corner_radii,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{path::Path, rc::Rc, time::Duration};

actions!(
    task_manager,
    [EndTask, ToggleRow, FocusSearch, Refresh, NewTask, NextPage, PreviousPage, ToggleEfficiency]
);

pub fn bind_keys(cx: &mut App) {
    // Only inside a table, so Delete in the search box can never end a task.
    const TABLE: Option<&str> = Some("TaskTable > DataTable");
    cx.bind_keys([
        KeyBinding::new("delete", EndTask, TABLE),
        KeyBinding::new("space", ToggleRow, TABLE),
        KeyBinding::new("ctrl-f", FocusSearch, Some("TaskManager")),
        KeyBinding::new("ctrl-n", NewTask, Some("TaskManager")),
        KeyBinding::new("f5", Refresh, Some("TaskManager")),
        KeyBinding::new("ctrl-tab", NextPage, Some("TaskManager")),
        KeyBinding::new("ctrl-shift-tab", PreviousPage, Some("TaskManager")),
        KeyBinding::new("alt-e", EndTask, Some("TaskManager")),
        KeyBinding::new("alt-v", ToggleEfficiency, Some("TaskManager")),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Processes,
    Performance,
    History,
    /// Resource Monitor, together with the two after it, which are its other tabs.
    Connections,
    Ports,
    Files,
    Startup,
    Users,
    Details,
    Services,
    Settings,
}

impl Page {
    /// The entries of the sidebar.
    pub const ALL: [Self; 9] = [
        Self::Processes,
        Self::Performance,
        Self::History,
        Self::Connections,
        Self::Startup,
        Self::Users,
        Self::Details,
        Self::Services,
        Self::Settings,
    ];

    pub const RESOURCES: [Self; 3] = [Self::Connections, Self::Ports, Self::Files];

    pub fn is_resources(self) -> bool {
        Self::RESOURCES.contains(&self)
    }

    /// What the sidebar calls it, and the heading above its tabs.
    pub fn name(self) -> &'static str {
        if self.is_resources() { "Resource Monitor" } else { self.title() }
    }

    /// The entry in the sidebar that leads to it.
    fn entry(self) -> Self {
        if self.is_resources() { Self::Connections } else { self }
    }

    /// Also names the page in the saved settings and columns, so it can't change later.
    pub fn title(self) -> &'static str {
        match self {
            Self::Processes => "Processes",
            Self::Performance => "Performance",
            Self::History => "App history",
            Self::Connections => "Connections",
            Self::Ports => "Listening ports",
            Self::Files => "Open files",
            Self::Startup => "Startup apps",
            Self::Users => "Users",
            Self::Details => "Details",
            Self::Services => "Services",
            Self::Settings => "Settings",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Processes => "layout-grid",
            Self::Performance => "cpu",
            Self::History => "rotate-ccw-clock",
            Self::Connections | Self::Ports | Self::Files => "network",
            Self::Startup => "rocket",
            Self::Users => "users",
            Self::Details => "list",
            Self::Services => "cog",
            Self::Settings => "settings",
        }
    }
}

pub struct Shell {
    settings: Settings,
    page: Page,
    monitor: Entity<Monitor>,
    tables: Vec<(Page, Entity<TablePage>)>,
    performance: Entity<PerformancePage>,
    search: Entity<InputState>,
    /// The distribution and the kernel.
    system: (String, String),
    /// The update speed to go back to after a pause.
    resume: Option<Duration>,
    /// Whether the application menu lists this program.
    in_menu: bool,
    /// Whether startup apps are measured at the next sign-in.
    measuring: bool,
    /// Whether Ctrl+Shift+Esc opens this program. `None` where that can't be set.
    shortcut: Option<bool>,
    /// The icon in the system tray. Tests have none.
    tray: Option<Tray>,
    /// Waits for the window's size to settle.
    save_window: Option<Task<()>>,
    focus: FocusHandle,
    /// The area that shows the current page.
    content: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(
        settings: Settings,
        monitor: Entity<Monitor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        settings.apply_appearance(window, cx);
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(Self::search_hint()));
        let mut subscriptions = vec![
            cx.subscribe_in(&search, window, |this, _, event, window, cx| {
                match event {
                    InputEvent::Change => this.apply_query(cx),
                    // Pages without a list hand the search over to one that has it.
                    InputEvent::PressEnter { .. } if this.table(this.page).is_none() => {
                        this.show(Page::Processes, window, cx);
                    }
                    _ => {}
                }
            }),
            cx.observe_window_appearance(window, |this, window, cx| {
                this.settings.apply_appearance(window, cx);
                // The small window of Performance follows.
                this.apply_preferences(cx);
            }),
            // A dialog opened from a menu gives the focus back to that menu, which is gone by then.
            cx.on_focus_lost(window, |this, window, cx| {
                if !window.has_active_dialog(cx) {
                    this.focus.focus(window, cx);
                }
            }),
        ];
        let tables: Vec<_> =
            [Page::Processes, Page::History, Page::Startup, Page::Users, Page::Details, Page::Services]
                .into_iter()
                .chain(Page::RESOURCES)
                .map(|p| (p, cx.new(|cx| TablePage::new(p, monitor.clone(), window, cx))))
                .collect();
        for (_, table) in &tables {
            subscriptions.push(cx.subscribe_in(table, window, |this, _, Reveal(row): &Reveal, window, cx| {
                // The search may match the row it was typed for but not this one, which would hide it.
                this.search.update(cx, |s, cx| s.set_value("", window, cx));
                let page = if matches!(row, RowId::Service { .. }) { Page::Services } else { Page::Details };
                this.show(page, window, cx);
                if let Some(table) = this.table(page) {
                    table.update(cx, |page, cx| page.reveal(row.clone(), cx));
                }
            }));
            subscriptions.push(cx.subscribe_in(table, window, |this, _, OpenTab(page): &OpenTab, window, cx| {
                this.show(*page, window, cx);
            }));
            subscriptions.push(cx.subscribe_in(table, window, |this, _, ShowOnly(only): &ShowOnly, window, cx| {
                for table in Page::RESOURCES.into_iter().filter_map(|p| this.table(p)) {
                    table.update(cx, |page, cx| page.set_only(only.clone(), cx));
                }
                if only.is_some() {
                    this.search.update(cx, |s, cx| s.set_value("", window, cx));
                    this.show(Page::Connections, window, cx);
                }
            }));
            subscriptions.push(cx.subscribe_in(table, window, |_, _, _: &RunNewTask, window, cx| {
                new_task::open(window, cx);
            }));
            subscriptions.push(cx.subscribe_in(
                table,
                window,
                |this, _, ChangeSettings(change): &ChangeSettings, window, cx| {
                    this.change_settings(window, cx, change);
                },
            ));
        }
        let performance = cx.new(|cx| PerformancePage::new(monitor.clone(), cx));
        subscriptions.push(cx.subscribe_in(
            &performance,
            window,
            |this, _, event: &PerformanceEvent, window, cx| match event {
                PerformanceEvent::TogglePause => {
                    let resume = this.resume;
                    this.change_settings(window, cx, |s| {
                        s.interval = if s.interval.is_some() { None } else { resume };
                    });
                }
                PerformanceEvent::Resources => this.show(Page::Connections, window, cx),
                PerformanceEvent::Refresh => this.monitor.update(cx, |m, cx| m.refresh(cx)),
                PerformanceEvent::Open => {
                    this.show(Page::Performance, window, cx);
                    instance::come_forward(window, this.monitor.read(cx).desktop(), None);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &performance,
            window,
            |this, _, ChangeSettings(change): &ChangeSettings, window, cx| {
                this.change_settings(window, cx, change);
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &monitor,
            window,
            |_, _, AccessFailed(why): &AccessFailed, window, cx| {
                let why = match why {
                    ops::Failure::Cancelled => tr("No password was given."),
                    ops::Failure::Message(m) => m.trim(),
                };
                let text = tf!("{why} Some details of other users’ processes stay hidden.", why);
                window.push_notification(Notification::warning(text), cx);
            },
        ));
        // A dialog that Ctrl opened, or another window, can be what hears that the key was let go.
        subscriptions.push(cx.subscribe_in(&monitor, window, |this, _, _: &Waiting, window, cx| {
            this.hold_while_asked(window, cx);
        }));
        subscriptions.push(
            cx.observe_window_activation(window, |this, window, cx| this.hold_while_asked(window, cx)),
        );
        monitor.update(cx, |m, cx| m.set_minimized_interval(settings.minimized_interval, cx));
        if settings.admin {
            monitor.update(cx, |m, cx| m.set_full_access(true, cx));
        }
        // The sidebar shows live figures.
        subscriptions.push(cx.observe(&monitor, |_, _, cx| cx.notify()));
        let (focus, content) = (cx.focus_handle(), cx.focus_handle());
        focus.focus(window, cx);
        let mut this = Self {
            page: settings.start_page,
            settings,
            performance,
            system: ops::system_name(),
            resume: settings.interval.or(Settings::default().interval),
            in_menu: desktop::installed(),
            measuring: startup::measuring(),
            shortcut: None,
            tray: None,
            save_window: None,
            monitor,
            tables,
            search,
            focus,
            content,
            _subscriptions: subscriptions,
        };
        this.apply_preferences(cx);
        this.show(settings.start_page, window, cx);
        this
    }

    fn search_hint() -> &'static str {
        tr("Search by name, command or PID")
    }

    #[cfg(test)]
    pub fn page(&self) -> Page {
        self.page
    }

    pub fn table(&self, page: Page) -> Option<Entity<TablePage>> {
        self.tables.iter().find(|(p, _)| *p == page).map(|(_, t)| t.clone())
    }

    /// Switches pages; only the visible one does any work.
    pub fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        // The page being left takes its focus with it, and shortcuts need one.
        if self.content.contains_focused(window, cx) {
            self.focus.focus(window, cx);
        }
        self.page = page;
        if page == Page::Settings {
            // Startup apps can switch it off as well.
            self.measuring = startup::measuring();
            self.read_shortcut(cx);
        }
        for (p, table) in &self.tables {
            table.update(cx, |table, cx| table.set_active(*p == page, cx));
        }
        self.performance.update(cx, |p, cx| p.set_active(page == Page::Performance, cx));
        self.apply_query(cx);
        cx.notify();
    }

    /// The page `by` places further in the sidebar, and around at the end.
    fn turn_page(&mut self, by: usize, window: &mut Window, cx: &mut Context<Self>) {
        let ix = Page::ALL.iter().position(|p| *p == self.page.entry()).unwrap_or_default();
        self.show(Page::ALL[(ix + by) % Page::ALL.len()], window, cx);
    }

    /// Figures stand still while Ctrl is held in this window, so that a row can be read or hit.
    fn hold_while_asked(&mut self, window: &Window, cx: &mut Context<Self>) {
        let on = window.modifiers().control && window.is_window_active();
        self.monitor.update(cx, |m, cx| m.hold(on, cx));
    }

    fn apply_query(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value();
        if let Some(table) = self.table(self.page) {
            table.update(cx, |table, cx| table.set_query(&query, cx));
        }
    }

    fn apply_preferences(&self, cx: &mut Context<Self>) {
        for (_, table) in &self.tables {
            table.update(cx, |table, cx| table.set_preferences(&self.settings, cx));
        }
        self.performance.update(cx, |page, cx| page.set_preferences(&self.settings, cx));
    }

    fn change_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Settings),
    ) {
        let old = self.settings;
        change(&mut self.settings);
        if old.appearance != self.settings.appearance {
            self.settings.apply_appearance(window, cx);
        }
        if old.language != self.settings.language {
            lang::set(self.settings.language);
            crate::ui::use_fonts(cx);
            window.set_window_title(tr("Task Manager"));
            self.search.update(cx, |s, cx| s.set_placeholder(Self::search_hint(), window, cx));
            cx.refresh_windows();
        }
        if old.interval != self.settings.interval {
            let interval = self.settings.interval;
            self.resume = interval.or(old.interval).or(self.resume);
            self.monitor.update(cx, |m, cx| m.set_interval(interval, cx));
        }
        if old.minimized_interval != self.settings.minimized_interval {
            let interval = self.settings.minimized_interval;
            self.monitor.update(cx, |m, cx| m.set_minimized_interval(interval, cx));
        }
        self.apply_preferences(cx);
        if old.admin != self.settings.admin {
            let admin = self.settings.admin;
            self.monitor.update(cx, |m, cx| m.set_full_access(admin, cx));
        }
        if old.always_on_top != self.settings.always_on_top {
            self.monitor.read(cx).desktop().set_on_top(self.settings.always_on_top);
        }
        self.update_tray(cx);
        if let Err(e) = self.settings.save() {
            window.push_notification(
                Notification::error(tf!("Couldn’t save your settings: {error}.", error = e)),
                cx,
            );
        }
        cx.notify();
    }

    /// Saves the window's size a moment after it stops changing.
    pub fn remember_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._subscriptions.push(cx.observe_window_bounds(window, |this, window, cx| {
            let old = this.settings;
            match window.window_bounds() {
                WindowBounds::Windowed(bounds) => {
                    let length = |l: Pixels| f32::from(l).round().max(0.) as u32;
                    this.settings.size = (length(bounds.size.width), length(bounds.size.height));
                    this.settings.maximized = false;
                }
                // The size to return to stays as it was.
                WindowBounds::Maximized(_) => this.settings.maximized = true,
                WindowBounds::Fullscreen(_) => {}
            }
            if old == this.settings {
                return;
            }
            this.save_window = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                // Not worth a message: the next change tries again.
                this.update(cx, |this, _| this.settings.save().ok()).ok();
            }));
        }));
        // Closing the window drops the shell, and the wait above with it.
        self._subscriptions.push(cx.on_release(|this, cx| {
            if this.save_window.is_some() {
                this.settings.save().ok();
            }
            // The program ends before the monitor is dropped.
            this.monitor.read(cx).usage().save().ok();
            this.monitor.read(cx).desktop().leave();
        }));
    }

    /// Restores every table's columns from `file` and keeps their changes there.
    pub fn remember_columns(&self, file: &Path, cx: &mut Context<Self>) {
        for (_, table) in &self.tables {
            table.update(cx, |table, cx| table.remember_columns(file, cx));
        }
    }

    /// Shows the icon in the system tray and does what is asked for there.
    pub fn follow_tray(
        &mut self,
        (tray, events): (Tray, async_channel::Receiver<tray::Event>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tray = Some(tray);
        self.update_tray(cx);
        self._subscriptions.push(cx.observe(&self.monitor, |this, _, cx| this.update_tray(cx)));
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let done = this.update_in(cx, |this, window, cx| match event {
                    tray::Event::Open(token) => {
                        instance::come_forward(window, this.monitor.read(cx).desktop(), token);
                    }
                    tray::Event::Close => window.remove_window(),
                    tray::Event::Changed => {
                        this.update_tray(cx);
                        cx.notify();
                    }
                });
                if done.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn update_tray(&self, cx: &App) {
        let Some(tray) = &self.tray else { return };
        let (monitor, theme) = (self.monitor.read(cx), cx.theme());
        let s = monitor.snapshot();
        let color = |color: Hsla| {
            let c = color.to_rgb();
            [c.r, c.g, c.b].map(|v| (v * 255.).round() as u8)
        };
        // Whole numbers, so that the desktop isn't told of every small change.
        let mut about = tf!("CPU {percent}%", percent = format!("{:.0}", s.cpu));
        if s.mem.total > 0 {
            let used = (s.mem.total - s.mem.available) as f64 / s.mem.total as f64 * 100.;
            about += &tf!(" · Memory {percent}%", percent = format!("{used:.0}"));
        }
        if monitor.is_paused() {
            about += tr(" · Updates are paused");
        }
        let look = || Look::new(s.cpu, color(theme.background), color(theme.chart_1), about);
        tray.show(self.settings.tray.then(look));
        // A window in neither the taskbar nor the tray would be lost.
        monitor.desktop().set_hides(self.settings.hide_minimized && tray.is_shown());
    }

    /// Asks the desktop in the background, as the user can change it there as well.
    fn read_shortcut(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let state = cx.background_spawn(async { shortcut::state() }).await;
            this.update(cx, |this, cx| {
                this.shortcut = state;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_shortcut(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let shell = cx.weak_entity();
        let done = move |_: &mut Window, cx: &mut App| {
            shell.update(cx, |this, cx| this.read_shortcut(cx)).ok();
        };
        commands::spawn(move || shortcut::set(on), done, window, cx);
    }

    fn set_measuring(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let shell = cx.weak_entity();
        let done = move |_: &mut Window, cx: &mut App| {
            let show = |this: &mut Self, cx: &mut Context<Self>| {
                this.measuring = on;
                cx.notify();
            };
            shell.update(cx, show).ok();
        };
        commands::spawn(move || startup::set_measuring(on), done, window, cx);
    }

    fn set_in_menu(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let shell = cx.weak_entity();
        commands::spawn(
            move || desktop::set_installed(on),
            move |_, cx| {
                shell
                    .update(cx, |this, cx| {
                        this.in_menu = on;
                        cx.notify();
                    })
                    .ok();
            },
            window,
            cx,
        );
    }

    fn is_narrow(window: &Window) -> bool {
        window.viewport_size().width < window.rem_size() * 52.
    }

    fn render_title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let collapsed = self.settings.sidebar_collapsed;
        let theme = cx.theme();
        let logo = h_flex()
            .flex_none()
            .size_8()
            .justify_center()
            .rounded(theme.radius_lg)
            .bg(theme.primary)
            .text_color(theme.primary_foreground)
            .child(icon("chart-spline").small());
        // The window's own surface shows through, so only it has to follow the rounded corners.
        TitleBar::new().bg(theme.transparent).h(rems(3.5)).child(
            h_flex()
                .w_full()
                .gap_3()
                .pr_2()
                .child(logo)
                .child(div().flex_none().text_sm().font_semibold().child(tr("Task Manager")))
                .when(!Self::is_narrow(window), |this| {
                    this.child(
                        Button::new("sidebar")
                            .small()
                            .ghost()
                            .icon(icon("panel-left"))
                            .accessibility_label(if collapsed {
                                tr("Expand sidebar")
                            } else {
                                tr("Collapse sidebar")
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.change_settings(window, cx, |s| {
                                    s.sidebar_collapsed = !s.sidebar_collapsed
                                });
                            })),
                    )
                })
                .child(
                    h_flex().flex_1().min_w_0().justify_center().child(
                        div().w_full().max_w_112().child(
                            Input::new(&self.search)
                                .small()
                                .rounded(cx.theme().radius_full())
                                .cleanable(true)
                                .prefix(icon("search").small())
                                .aria_label(tr("Search")),
                        ),
                    ),
                ),
        )
    }

    fn render_nav_item(&self, page: Page, collapsed: bool, cx: &mut Context<Self>) -> AnyElement {
        let active = self.page.entry() == page;
        let snapshot = self.monitor.read(cx).snapshot();
        let badge = match page {
            _ if collapsed || snapshot.cores.is_empty() => None,
            Page::Processes => Some(format::count(snapshot.procs.len() as u64)),
            Page::Performance => Some(format::percent(snapshot.cpu)),
            _ => None,
        };
        let theme = cx.theme();
        let (circle, mark) = if active {
            (theme.primary_foreground.opacity(0.2), theme.primary_foreground)
        } else {
            (theme.background, theme.muted_foreground)
        };
        Button::new(page.title())
            .map(|this| if active { this.primary() } else { this.ghost() })
            .h_9()
            .px_1()
            .rounded(theme.radius_full())
            .map(|this| if collapsed { this.w_9() } else { this.w_full().justify_start() })
            .aria_selected(active)
            .accessibility_label(tr(page.name()))
            // Also when expanded: a long name is cut short where a figure stands beside it.
            .tooltip(tr(page.name()))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .text_sm()
                    .font_medium()
                    .child(
                        h_flex()
                            .flex_none()
                            .size_7()
                            .justify_center()
                            .rounded_full()
                            .bg(circle)
                            .text_color(mark)
                            .child(icon(page.icon()).small()),
                    )
                    .when(!collapsed, |this| {
                        this.child(div().flex_1().min_w_0().truncate().text_left().child(tr(page.name())))
                    })
                    .when_some(badge, |this, badge| {
                        this.child(
                            div()
                                .flex_none()
                                .px_2()
                                .py_0p5()
                                .mr_1()
                                .rounded_full()
                                .bg(circle)
                                .text_xs()
                                .text_color(mark)
                                .child(badge),
                        )
                    }),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.show(page, window, cx)))
            .into_any_element()
    }

    fn render_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A narrow window gives its room to the content.
        let collapsed = Self::is_narrow(window) || self.settings.sidebar_collapsed;
        let groups = [
            (tr("Monitor"), &[Page::Processes, Page::Performance, Page::History, Page::Connections][..]),
            (tr("System"), &[Page::Startup, Page::Users, Page::Details, Page::Services][..]),
        ];
        let groups: Vec<_> = groups
            .into_iter()
            .map(|(name, pages)| {
                let items: Vec<_> =
                    pages.iter().map(|p| self.render_nav_item(*p, collapsed, cx)).collect();
                v_flex()
                    .gap_1()
                    .when(!collapsed, |this| {
                        this.child(
                            div()
                                .px_3()
                                .pb_1()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().muted_foreground)
                                .child(name),
                        )
                    })
                    .children(items)
            })
            .collect();
        let settings = self.render_nav_item(Page::Settings, collapsed, cx);
        let theme = cx.theme();
        let temperature = self.monitor.read(cx).snapshot().temp;
        let system = v_flex()
            .p_3()
            .gap_1()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.group_box)
            .text_xs()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(div().min_w_0().truncate().font_medium().child(self.system.0.clone()))
                    .children(temperature.map(|t| {
                        div()
                            .flex_none()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.muted_foreground)
                            .child(format!("{t:.0}°C"))
                    })),
            )
            .child(div().truncate().text_color(theme.muted_foreground).child(self.system.1.clone()));
        v_flex()
            .id("navigation")
            .flex_none()
            .h_full()
            .p_3()
            .gap_4()
            .map(|this| if collapsed { this.px_2() } else { this.w(rems(15.)) })
            .child(
                v_flex().id("pages").flex_1().min_h_0().overflow_y_scroll().gap_4().children(groups),
            )
            .child(
                v_flex()
                    .flex_none()
                    .gap_2()
                    .when(!collapsed, |this| {
                        this.pt_3().border_t_1().border_color(theme.border).child(system)
                    })
                    .child(settings),
            )
    }

    /// A button that opens a list to choose one of `options` from.
    fn choice(
        &self,
        id: &'static str,
        name: &'static str,
        options: Vec<(&'static str, bool)>,
        enabled: bool,
        pick: impl Fn(&mut Settings, usize) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (pick, shell) = (Rc::new(pick), cx.weak_entity());
        let current = options.iter().find(|o| o.1).map_or(tr("Choose…"), |o| o.0);
        // The list explains each option; the button only names the current one.
        let current = current.split(" (").next().unwrap_or(current);
        Button::new(id)
            .outline()
            .small()
            .rounded(cx.theme().radius_full())
            .label(current)
            .accessibility_label(format!("{name}: {current}"))
            .dropdown_caret(true)
            .disabled(!enabled)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                // The languages don't fit a small window.
                menu = menu.scrollable(options.len() > 10);
                for (ix, (label, checked)) in options.iter().enumerate() {
                    let (pick, shell) = (pick.clone(), shell.clone());
                    menu = menu.item(PopupMenuItem::new(*label).checked(*checked).on_click(
                        move |_, window, cx| {
                            shell
                                .update(cx, |this, cx| {
                                    this.change_settings(window, cx, |s| pick(s, ix))
                                })
                                .ok();
                        },
                    ));
                }
                menu
            })
            .into_any_element()
    }

    fn switch(
        &self,
        id: &'static str,
        name: &'static str,
        on: bool,
        set: impl Fn(&mut Settings, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> Switch {
        Switch::new(id).accessibility_label(name).checked(on).on_change(cx.listener(
            move |this, on: &bool, window, cx| {
                let on = *on;
                this.change_settings(window, cx, |s| set(s, on));
            },
        ))
    }

    fn render_settings(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.settings;
        let pages = &Page::ALL[..Page::ALL.len() - 1];
        let start_page = self.choice(
            "start-page",
            tr("Default start page"),
            pages.iter().map(|p| (tr(p.name()), *p == s.start_page)).collect(),
            true,
            |s, ix| s.start_page = Page::ALL[ix],
            cx,
        );
        let speed = self.choice(
            "speed",
            tr("Update speed"),
            INTERVALS.iter().map(|i| (tr(i.1), i.0 == s.interval)).collect(),
            true,
            |s, ix| s.interval = INTERVALS[ix].0,
            cx,
        );
        // Only KWin lets a program arrange windows, and tells whether they are minimized.
        let arranges = self.monitor.read(cx).desktop().is_available();
        let minimized_speed = self.choice(
            "minimized-speed",
            tr("Update speed when minimized"),
            MINIMIZED_INTERVALS.iter().map(|i| (tr(i.1), i.0 == s.minimized_interval)).collect(),
            arranges,
            |s, ix| s.minimized_interval = MINIMIZED_INTERVALS[ix].0,
            cx,
        );
        let theme = self.choice(
            "theme",
            tr("Theme"),
            Appearance::ALL.iter().map(|a| (tr(a.1), a.0 == s.appearance)).collect(),
            true,
            |s, ix| s.appearance = Appearance::ALL[ix].0,
            cx,
        );
        let language = self.choice(
            "language",
            tr("Language"),
            std::iter::once((tr("Use system setting"), s.language.is_none()))
                .chain(Language::ALL.into_iter().map(|l| (l.name(), s.language == Some(l))))
                .collect(),
            true,
            |s, ix| s.language = ix.checked_sub(1).map(|ix| Language::ALL[ix]),
            cx,
        );
        let access = self.monitor.read(cx).access();
        let admin = h_flex()
            .gap_3()
            .when(s.admin && access == Access::Limited, |this| {
                this.child(
                    Button::new("retry-admin")
                        .outline()
                        .small()
                        .rounded(cx.theme().radius_full())
                        .label(tr("Enter password…"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.monitor.update(cx, |m, cx| m.set_full_access(true, cx));
                        })),
                )
            })
            .child(self.switch("admin", tr("Start with admin rights"), s.admin, |s, on| s.admin = on, cx))
            .into_any_element();
        let kernel = self
            .switch("kernel", tr("Show kernel processes"), s.show_kernel, |s, on| s.show_kernel = on, cx)
            .into_any_element();
        let ask = self
            .switch("ask", tr("Ask before ending a task"), s.ask_to_end, |s, on| s.ask_to_end = on, cx)
            .into_any_element();
        let ask_efficiency = self
            .switch("ask-efficiency", tr("Ask before Efficiency mode"), s.ask_efficiency, |s, on| s.ask_efficiency = on, cx)
            .into_any_element();
        let on_top = self
            .switch("on-top", tr("Always on top"), s.always_on_top, |s, on| s.always_on_top = on, cx)
            .disabled(!arranges)
            .into_any_element();
        let on_use = self
            .switch("on-use", tr("Minimize on use"), s.minimize_on_use, |s, on| s.minimize_on_use = on, cx)
            .disabled(!arranges)
            .into_any_element();
        let needs_kwin = |about: &'static str| if arranges { about } else { tr("Not possible here: it needs the KDE Plasma 6 desktop") };
        let (tray_shown, tray_missing) =
            self.tray.as_ref().map_or((false, false), |t| (t.is_shown(), t.is_missing()));
        let tray = self
            .switch("tray", tr("Show in the system tray"), s.tray, |s, on| s.tray = on, cx)
            .into_any_element();
        let hide = self
            .switch("hide", tr("Hide when minimized"), s.hide_minimized, |s, on| s.hide_minimized = on, cx)
            // It can always be switched off.
            .disabled(!(arranges && tray_shown) && !s.hide_minimized)
            .into_any_element();
        let hide_about = match (tray_shown, tray_missing) {
            (true, _) => needs_kwin(tr("Leaves only the icon in the system tray")),
            (_, true) => tr("Not possible here: the desktop has no system tray"),
            _ => tr("Needs the icon in the system tray, or nothing would bring the window back"),
        };
        let shortcut = Switch::new("shortcut")
            .accessibility_label(tr("Open with Ctrl+Shift+Esc"))
            .checked(self.shortcut == Some(true))
            .disabled(self.shortcut.is_none())
            .on_change(cx.listener(|this, on: &bool, window, cx| this.set_shortcut(*on, window, cx)))
            .into_any_element();
        let shortcut_about = match self.shortcut {
            Some(_) => tr("Opens Task Manager from anywhere, or brings it to the front"),
            None => tr("Not possible here: it needs KDE’s global shortcuts"),
        };
        let in_menu = Switch::new("in-menu")
            .accessibility_label(tr("Show in the application menu"))
            .checked(self.in_menu)
            .on_change(cx.listener(|this, on: &bool, window, cx| this.set_in_menu(*on, window, cx)))
            .into_any_element();
        let measure = Switch::new("measure-startup")
            .accessibility_label(tr("Measure startup apps"))
            .checked(self.measuring)
            .on_change(cx.listener(|this, on: &bool, window, cx| this.set_measuring(*on, window, cx)))
            .into_any_element();
        let access = s.admin.then(|| match access {
            Access::Full => (cx.theme().green, tr("All details are shown")),
            Access::Asking => (cx.theme().yellow, tr("Waiting for the password…")),
            Access::Limited => (cx.theme().red, tr("Some details are hidden")),
        });
        let reset = Button::new("reset")
            .outline()
            .rounded(cx.theme().radius_full())
            .icon(icon("rotate-ccw").text_color(cx.theme().muted_foreground))
            .label(tr("Reset to defaults"))
            .disabled(s == s.reset())
            .on_click(cx.listener(|this, _, window, cx| {
                this.change_settings(window, cx, |s| *s = s.reset());
            }));

        let theme_colors = cx.theme();
        let muted = theme_colors.muted_foreground;
        // The description on the left, its control on the right.
        let row = |image: &str, title: &'static str, about: &'static str, control: AnyElement| {
            h_flex()
                .px_4()
                .py_3()
                .gap_3()
                .child(
                    h_flex()
                        .flex_none()
                        .size_8()
                        .justify_center()
                        .rounded(theme_colors.radius_lg)
                        .bg(theme_colors.primary.opacity(0.15))
                        .text_color(theme_colors.primary)
                        .child(icon(image).small()),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().text_sm().child(title))
                        .child(div().text_xs().text_color(muted).child(about))
                        .when_some(access.filter(|_| image == "shield-check"), |this, (color, state)| {
                            this.child(
                                h_flex()
                                    .id("admin-state")
                                    .role(Role::Status)
                                    .aria_label(state)
                                    .pt_1()
                                    .gap_2()
                                    .text_xs()
                                    .child(dot(color))
                                    .child(state),
                            )
                        }),
                )
                .child(div().flex_none().child(control))
        };
        let group = |title: &'static str, rows: Vec<Div>| {
            v_flex().gap_2().child(div().px_1().text_sm().font_semibold().child(title)).child(
                panel(cx).p_0().gap_0().children(rows.into_iter().enumerate().map(|(ix, row)| {
                    row.when(ix > 0, |row| row.border_t_1().border_color(theme_colors.border.opacity(0.65)))
                })),
            )
        };
        let keys: [(&str, &[&str]); 9] = [
            (tr("Search"), &["ctrl-f"]),
            (tr("Run a new task"), &["ctrl-n"]),
            (tr("Next page"), &["ctrl-tab"]),
            (tr("Previous page"), &["ctrl-shift-tab"]),
            (tr("Refresh now"), &["f5"]),
            (tr("Hold the figures still, for as long as you press it"), &["ctrl"]),
            (tr("End the selected task"), &["delete", "alt-e"]),
            (tr("Efficiency mode for the selected task, on Processes"), &["alt-v"]),
            (tr("Expand or collapse a group"), &["space"]),
        ];
        let shortcuts = keys.into_iter().map(|(label, keys)| {
            let key = |key: &&'static str| match *key {
                // Alone it would be spelled out, unlike in the others.
                "ctrl" => Kbd::label("Ctrl"),
                key => Keystroke::parse(key).map_or_else(|_| Kbd::label(key), Kbd::new),
            };
            h_flex()
                .px_4()
                .py_2()
                .gap_3()
                .text_sm()
                .child(div().flex_1().min_w_0().child(label))
                .child(h_flex().flex_none().gap_2().children(keys.iter().map(key)))
        });
        let version =
            tf!(
            "Version {version} · {system} · {kernel}",
            version = env!("CARGO_PKG_VERSION"),
            system = self.system.0,
            kernel = self.system.1
        );
        let details = format!("{}\n{}", tr("Task Manager"), version.replace(" · ", "\n"));
        let about = panel(cx).py_3().child(
            h_flex()
                .gap_3()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().text_sm().font_semibold().child(tr("About Task Manager")))
                        .child(
                            div()
                                .text_xs()
                                .font_family(theme_colors.mono_font_family.clone())
                                .text_color(muted)
                                .child(version),
                        ),
                )
                .child(
                    Button::new("copy-about")
                        .outline()
                        .rounded(cx.theme().radius_full())
                        .icon(icon("copy").text_color(theme_colors.primary))
                        .label(tr("Copy details"))
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(details.clone()));
                            window.push_notification(Notification::success(tr("Details copied.")), cx);
                        }),
                ),
        );
        let monitor = self.monitor.read(cx);
        v_flex()
            .size_full()
            .child(
                page_header(tr(Page::Settings.title()), "", cx)
                    .px_6()
                    .border_b_1()
                    .border_color(theme_colors.border)
                    .child(reset),
            )
            .child(
                div().flex_1().min_h_0().child(
                    v_flex().size_full().overflow_y_scrollbar().child(
                        v_flex()
                            .max_w(rems(56.))
                            .p_6()
                            .gap_6()
                            .child(group(
                                tr("General"),
                                vec![
                                    row(
                                        "house",
                                        tr("Default start page"),
                                        tr("The page shown when Task Manager opens"),
                                        start_page,
                                    ),
                                    row(
                                        "gauge",
                                        tr("Update speed"),
                                        tr("How often figures and charts are refreshed; slower uses less power"),
                                        speed,
                                    ),
                                    row(
                                        "timer",
                                        tr("Update speed when minimized"),
                                        needs_kwin(tr("Uses less power while minimized; the tray icon is updated as seldom")),
                                        minimized_speed,
                                    ),
                                    row("palette", tr("Theme"), tr("Colors of the window"), theme),
                                    row(
                                        "languages",
                                        tr("Language"),
                                        tr("What menus, messages and pages are written in"),
                                        language,
                                    ),
                                    row(
                                        "app-window",
                                        tr("Show in the application menu"),
                                        tr("Adds Task Manager to your own menu, not to other users’"),
                                        in_menu,
                                    ),
                                    row(
                                        "keyboard",
                                        tr("Open with Ctrl+Shift+Esc"),
                                        shortcut_about,
                                        shortcut,
                                    ),
                                    row(
                                        "rocket",
                                        tr("Measure startup apps"),
                                        tr("Runs for a minute each time you sign in, without a window, to find their startup impact"),
                                        measure,
                                    ),
                                ],
                            ))
                            .child(group(
                                tr("Window"),
                                vec![
                                    row(
                                        "pin",
                                        tr("Always on top"),
                                        needs_kwin(tr("Keeps Task Manager in front of other windows")),
                                        on_top,
                                    ),
                                    row(
                                        "arrow-down-to-line",
                                        tr("Minimize on use"),
                                        needs_kwin(tr("Minimizes Task Manager when you use “Switch to” on another window")),
                                        on_use,
                                    ),
                                    row(
                                        "chart-no-axes-column",
                                        tr("Show in the system tray"),
                                        if tray_missing {
                                            tr("This desktop has no system tray at the moment")
                                        } else {
                                            tr("An icon that shows how busy the processor is")
                                        },
                                        tray,
                                    ),
                                    row("eye-off", tr("Hide when minimized"), hide_about, hide),
                                ],
                            ))
                            .child(group(
                                tr("Processes"),
                                vec![
                                    row(
                                        "shield-check",
                                        tr("Start with admin rights"),
                                        tr("Asks for the password to read network, disk and GPU use of every process"),
                                        admin,
                                    ),
                                    row(
                                        "cpu",
                                        tr("Show kernel processes"),
                                        tr("List the threads that Linux itself runs"),
                                        kernel,
                                    ),
                                    row(
                                        "circle-stop",
                                        tr("Ask before ending a task"),
                                        tr("System tasks always ask first"),
                                        ask,
                                    ),
                                    row(
                                        "leaf",
                                        tr("Ask before Efficiency mode"),
                                        tr("It can make a task slow; system tasks always ask first"),
                                        ask_efficiency,
                                    ),
                                ],
                            ))
                            .child(group(tr("Keyboard shortcuts"), shortcuts.collect()))
                            .child(about),
                    ),
                ),
            )
            .child(footer(
                tr("Settings · All changes apply immediately"),
                !monitor.is_paused() && !monitor.is_held(),
                monitor.snapshot(),
                window,
                cx,
            ))
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.page {
            Page::Performance => self.performance.clone().into_any_element(),
            Page::Settings => self.render_settings(window, cx).into_any_element(),
            page => self.table(page).map(|t| t.into_any_element()).unwrap_or_else(|| div().into_any_element()),
        };
        let paused = self.monitor.read(cx).is_paused();
        let corner = window_corner_radii(window, cx).bottom_right;
        v_flex()
            .size_full()
            .key_context("TaskManager")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &EndTask, window, cx| {
                if let Some(table) = this.table(this.page) {
                    table.update(cx, |t, cx| t.end_selected(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleRow, _, cx| {
                if let Some(table) = this.table(this.page) {
                    table.update(cx, |t, cx| t.toggle_selected(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleEfficiency, window, cx| {
                if let Some(table) = this.table(this.page) {
                    table.update(cx, |t, cx| t.toggle_efficiency(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &NextPage, window, cx| this.turn_page(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousPage, window, cx| {
                this.turn_page(Page::ALL.len() - 1, window, cx);
            }))
            .on_modifiers_changed(cx.listener(|this, _, window, cx| this.hold_while_asked(window, cx)))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.search.update(cx, |s, cx| s.focus(window, cx));
            }))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.monitor.update(cx, |m, cx| m.refresh(cx));
            }))
            .on_action(cx.listener(|_, _: &NewTask, window, cx| new_task::open(window, cx)))
            .bg(cx.theme().sidebar)
            .corner_radii(window_corner_radii(window, cx))
            .font_features(tabular_digits())
            .text_color(cx.theme().foreground)
            .child(self.render_title_bar(window, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(self.render_sidebar(window, cx))
                    .child(
                        v_flex()
                            .track_focus(&self.content)
                            .flex_1()
                            .min_w_0()
                            .bg(cx.theme().background)
                            .border_l_1()
                            .border_color(cx.theme().border)
                            .rounded_br(corner)
                            // Rows are clipped to a rectangle; keep them out of the round corner.
                            .when(self.page == Page::Settings, |this| this.pb(corner))
                            .when(paused && !matches!(self.page, Page::Settings | Page::Performance), |this| {
                                this.child(
                                    h_flex()
                                        .mx_4()
                                        .mt_3()
                                        .px_3()
                                        .py_2()
                                        .gap_2()
                                        .rounded(cx.theme().radius)
                                        .text_sm()
                                        .bg(cx.theme().muted)
                                        .child(icon("pause").small())
                                        .child(tr("Updates are paused. Press F5 to refresh once.")),
                                )
                            })
                            .child(div().flex_1().min_h_0().child(content)),
                    ),
            )
    }
}
