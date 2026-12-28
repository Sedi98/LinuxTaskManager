//! Live charts and figures for the CPU, memory, disks, network, GPUs and NPUs.

use crate::{
    lang::{tf, tr},
    chart::{Series, TimeChart},
    format::{bytes, count, duration, nice_scale, percent, rate},
    gpu::{Gpu, GpuMemory, pci_location},
    monitor::Monitor,
    network,
    rows::engine_name,
    sampler::{Composition, Disk, Net, Snapshot},
    settings::Settings,
    table_page::ChangeSettings,
    ui::{display_font, dot, footer, icon, page_header, placeholder, tabular_digits},
};
use gpui_kit::{
    component::{
        ActiveTheme as _, StyledExt as _, TitleBar, WindowExt as _,
        button::Button,
        h_flex,
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        notification::Notification,
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
        v_flex, window_corner_radii,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Device {
    Cpu,
    Memory,
    Disk(String),
    Net(String),
    /// By where they are connected.
    Gpu(String),
    Npu(String),
}

fn disk<'a>(s: &'a Snapshot, name: &str) -> Option<&'a Disk> {
    s.disks.iter().find(|d| d.name == name)
}

fn net<'a>(s: &'a Snapshot, name: &str) -> Option<&'a Net> {
    s.nets.iter().find(|n| n.name == name)
}

/// The graphics card or NPU that a card on the page is about.
fn gpu<'a>(s: &'a Snapshot, device: &Device) -> Option<&'a Gpu> {
    let (all, location) = match device {
        Device::Gpu(location) => (&s.gpus, location),
        Device::Npu(location) => (&s.npus, location),
        _ => return None,
    };
    all.iter().find(|g| g.location == *location)
}

/// How busy it is, or a dash when nothing tells.
fn gpu_usage(g: &Gpu) -> String {
    g.usage.map_or("–".into(), percent)
}

fn mem_used(s: &Snapshot) -> f64 {
    s.mem.total.saturating_sub(s.mem.available) as f64
}

/// Charts move a fraction of a pixel per frame, so very fast displays skip some frames.
/// 60 and 75 Hz displays draw every one; 120 and 144 Hz draw every second one.
const MIN_FRAME: Duration = Duration::from_millis(10);

pub struct PerformancePage {
    monitor: Entity<Monitor>,
    device: Device,
    per_core: bool,
    settings: Settings,
    active: bool,
    /// The moment the charts end at in the frame being drawn.
    end: Instant,
    /// Whether the charts are flowing, rather than paused or still.
    flowing: bool,
    frame_pending: bool,
    /// The version of Mesa, which programs draw with, once a window tells it.
    mesa: Option<String>,
    /// The small window with only a chart, which may be closed by now.
    summary: Option<(AnyWindowHandle, Entity<Self>)>,
    /// In that small window: the page it was opened from.
    home: Option<WeakEntity<Self>>,
    _subscription: Subscription,
}

pub enum PerformanceEvent {
    TogglePause,
    Refresh,
    /// Resource Monitor was asked for.
    Resources,
    /// The page wants to be seen again.
    Open,
}

impl EventEmitter<PerformanceEvent> for PerformancePage {}
impl EventEmitter<ChangeSettings> for PerformancePage {}

/// What a device's card and the footer say about it.
struct Card {
    device: Device,
    title: String,
    value: String,
    about: String,
}

/// Everything the detail card shows for a device.
struct Detail {
    model: String,
    charts: Vec<Div>,
    /// What memory is used for; only its own page has this.
    composition: Option<Composition>,
    /// The first two are the device's headline figures.
    counters: Vec<(&'static str, String)>,
    specs: Vec<(String, String)>,
    /// Figures the charts show already, for Copy.
    drawn: Vec<(String, String)>,
    note: Option<&'static str>,
}

/// The figures as text, a line for each.
fn copied(title: &str, detail: &Detail) -> String {
    let mut lines = vec![title.to_string(), detail.model.trim().to_string(), String::new()];
    let figure = |label: &str, value: &str| format!("{label}: {value}");
    lines.extend(detail.counters.iter().map(|(label, value)| figure(label, value)));
    let specs = detail.specs.iter().chain(&detail.drawn).filter(|(_, value)| !value.is_empty());
    lines.extend(specs.map(|(label, value)| figure(label, value)));
    if let Some(c) = &detail.composition {
        let parts = PerformancePage::composition_figures(c).map(|(name, size)| format!("{name} {size}"));
        lines.push(figure(tr("Composition"), &parts.join(", ")));
    }
    lines.join("\n")
}

impl PerformancePage {
    pub fn new(monitor: Entity<Monitor>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&monitor, |this, _, cx| {
            if this.active {
                cx.notify();
            }
        });
        Self {
            monitor,
            device: Device::Cpu,
            per_core: true,
            settings: Settings::default(),
            active: false,
            end: Instant::now(),
            flowing: false,
            frame_pending: false,
            mesa: None,
            summary: None,
            home: None,
            _subscription: subscription,
        }
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        cx.notify();
    }

    pub fn set_preferences(&mut self, settings: &Settings, cx: &mut Context<Self>) {
        let translate = self.settings.language != settings.language;
        self.settings = *settings;
        if let Some((opened, summary)) = &self.summary {
            if translate {
                opened.update(cx, |_, window, _| window.set_window_title(tr("Graph summary"))).ok();
            }
            summary.update(cx, |summary, cx| summary.set_preferences(settings, cx));
        }
        cx.notify();
    }

    /// Moves the charts to the current time and asks for the next frame.
    fn advance(&mut self, window: &Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let monitor = self.monitor.read(cx);
        self.flowing = self.active && !monitor.is_paused() && !cx.reduce_motion();
        self.end = monitor.chart_end(now, self.flowing).unwrap_or(now);
        if self.flowing && !self.frame_pending {
            self.frame_pending = true;
            Self::schedule_frame(now + MIN_FRAME, cx.weak_entity(), window);
        }
    }

    fn schedule_frame(due: Instant, page: WeakEntity<Self>, window: &Window) {
        window.on_next_frame(move |window, cx| {
            if Instant::now() < due {
                return Self::schedule_frame(due, page, window);
            }
            page.update(cx, |page, cx| {
                page.frame_pending = false;
                if page.active {
                    cx.notify();
                }
            })
            .ok();
        });
    }

    fn color(device: &Device, cx: &App) -> Hsla {
        let t = cx.theme();
        match device {
            Device::Cpu => t.chart_1,
            Device::Memory => t.chart_2,
            Device::Disk(_) => t.chart_3,
            Device::Net(_) => t.chart_4,
            Device::Gpu(_) => t.chart_5,
            Device::Npu(_) => t.cyan,
        }
    }

    fn line(&self, color: Hsla, cx: &App, value: impl Fn(&Snapshot) -> f64) -> Series {
        Series { points: self.monitor.read(cx).series(self.end, value), color }
    }

    fn throughput(
        &self,
        id: String,
        color: Hsla,
        cx: &App,
        a: impl Fn(&Snapshot) -> f64,
        b: impl Fn(&Snapshot) -> f64,
    ) -> (TimeChart, f64) {
        let first = self.line(color, cx, a);
        let second = self.line(cx.theme().muted_foreground, cx, b);
        let peak =
            first.points.iter().chain(&second.points).map(|p| p.1).fold(0., f64::max);
        let max = nice_scale(peak);
        let chart = TimeChart::new(vec![second, first], max);
        let id = SharedString::from(format!("scale-{id}"));
        (if self.flowing { chart.ease(id) } else { chart }, max)
    }

    /// The chart a device is known by, used in its card.
    fn main_chart(&self, device: &Device, cx: &App) -> TimeChart {
        let color = Self::color(device, cx);
        let pct = |s: Series| TimeChart::new(vec![s], 100.);
        match device {
            Device::Cpu => pct(self.line(color, cx, |s| s.cpu as f64)),
            Device::Memory => pct(self.line(color, cx, |s| {
                mem_used(s) / s.mem.total.max(1) as f64 * 100.
            })),
            Device::Disk(n) => {
                pct(self.line(color, cx, |s| disk(s, n).map_or(0., |d| d.active as f64)))
            }
            Device::Net(n) => {
                self.throughput(
                    format!("card-{n}"),
                    color,
                    cx,
                    |s| net(s, n).map_or(0., |n| n.rx),
                    |s| net(s, n).map_or(0., |n| n.tx),
                )
                .0
            }
            Device::Gpu(_) | Device::Npu(_) => {
                pct(self.line(color, cx, |s| gpu(s, device).and_then(|g| g.usage).unwrap_or(0.) as f64))
            }
        }
    }

    fn cards(s: &Snapshot) -> Vec<Card> {
        let used = mem_used(s);
        let mut cards = vec![
            Card {
                device: Device::Cpu,
                title: "CPU".into(),
                value: percent(s.cpu),
                about: format!("{:.2} GHz", s.ghz),
            },
            Card {
                device: Device::Memory,
                title: tr("Memory").into(),
                value: percent((used / s.mem.total.max(1) as f64 * 100.) as f32),
                about: format!("{} / {}", bytes(used), bytes(s.mem.total as f64)),
            },
        ];
        cards.extend(s.disks.iter().map(|d| Card {
            device: Device::Disk(d.name.clone()),
            title: tf!("Disk ({name})", name = d.name),
            value: percent(d.active),
            about: if d.ssd { "SSD" } else { "HDD" }.into(),
        }));
        cards.extend(s.nets.iter().map(|n| Card {
            device: Device::Net(n.name.clone()),
            title: if n.wifi { "Wi-Fi" } else { "Ethernet" }.into(),
            value: String::new(),
            about: tf!("S: {sent} · R: {received}", sent = rate(n.tx), received = rate(n.rx)),
        }));
        let mut add = |all: &[Gpu], title: &str, device: fn(String) -> Device| {
            cards.extend(all.iter().enumerate().map(|(ix, g)| Card {
                device: device(g.location.clone()),
                title: if all.len() > 1 { format!("{title} {ix}") } else { title.into() },
                value: gpu_usage(g),
                about: g.freq_mhz.map_or(g.driver.clone(), |f| format!("{} · {f} MHz", g.driver)),
            }));
        };
        add(&s.gpus, "GPU", Device::Gpu);
        add(&s.npus, "NPU", Device::Npu);
        cards
    }

    fn render_card(&self, card: Card, cx: &mut Context<Self>) -> AnyElement {
        let Card { device, title, value, about } = card;
        let selected = self.device == device;
        let color = Self::color(&device, cx);
        let chart = self.settings.small_graphs.then(|| self.main_chart(&device, cx).grid(false));
        let theme = cx.theme();
        let mono = theme.mono_font_family.clone();
        let pressed = device.clone();
        let button = Button::new(SharedString::from(format!("{device:?}")))
            .outline()
            .w_full()
            .map(|this| if chart.is_some() { this.h(rems(4.125)).p_3() } else { this.h_12().px_3() })
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(if selected { theme.primary.opacity(0.65) } else { theme.border })
            .bg(theme.group_box)
            .justify_start()
            .aria_selected(selected)
            .accessibility_label(format!("{title}, {value}, {about}"))
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .child(match chart {
                        Some(chart) => div()
                            .flex_none()
                            .w(rems(3.5))
                            .h_10()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.sidebar)
                            .child(chart),
                        None => dot(color),
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                h_flex()
                                    .justify_between()
                                    .gap_1()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .font_semibold()
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_family(mono)
                                            .text_xs()
                                            .text_color(if selected {
                                                theme.primary
                                            } else {
                                                theme.muted_foreground
                                            })
                                            .child(value),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .text_left()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(about),
                            ),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.device = device.clone();
                cx.notify();
            }));
        // The menu's commands are about the device on screen, so a right click shows its card first.
        div()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    this.device = pressed.clone();
                    cx.notify();
                }),
            )
            .child(button)
            .into_any_element()
    }

    fn mono(cx: &App) -> Div {
        div()
            .font_family(cx.theme().mono_font_family.clone())
            .text_xs()
            .text_color(cx.theme().muted_foreground)
    }

    /// The box a chart is drawn in.
    fn frame(chart: TimeChart, cx: &App) -> Div {
        div()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .child(chart)
    }

    fn legend(names: &[(&'static str, Hsla)]) -> impl Iterator<Item = Div> {
        names.iter().map(|(name, color)| h_flex().gap_1p5().child(dot(*color)).child(*name))
    }

    /// `legend` names the lines when there is more than one.
    fn render_chart(
        caption: &'static str,
        legend: &[(&'static str, Hsla)],
        scale: String,
        chart: TimeChart,
        cx: &App,
    ) -> Div {
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_4()
                    .text_xs()
                    .font_medium()
                    .text_color(cx.theme().muted_foreground)
                    .child(caption)
                    .children(Self::legend(legend))
                    .child(div().flex_1())
                    .child(Self::mono(cx).child(scale)),
            )
            .child(Self::frame(chart, cx).flex_1().min_h_0())
            .child(
                h_flex()
                    .justify_between()
                    .child(Self::mono(cx).child(tr("60 seconds")))
                    .child(Self::mono(cx).child("0")),
            )
    }

    /// The use of the processor, or of its logical processor `core`.
    fn cpu_chart(&self, core: Option<usize>, cx: &App) -> TimeChart {
        let of = |all: f32, cores: &[f32]| {
            core.map_or(all, |n| cores.get(n).copied().unwrap_or(0.)) as f64
        };
        let mut lines =
            vec![self.line(Self::color(&Device::Cpu, cx), cx, |s| of(s.cpu, &s.cores))];
        if self.settings.kernel_times {
            let color = cx.theme().muted_foreground;
            lines.push(self.line(color, cx, |s| of(s.kernel, &s.kernel_cores)));
        }
        TimeChart::new(lines, 100.)
    }

    /// Names the lines of `cpu_chart`, if there are two.
    fn cpu_legend(&self, cx: &App) -> Vec<(&'static str, Hsla)> {
        if !self.settings.kernel_times {
            return Vec::new();
        }
        vec![(tr("All"), Self::color(&Device::Cpu, cx)), (tr("Kernel"), cx.theme().muted_foreground)]
    }

    /// One of many charts in a grid, with its name and value above it.
    fn small_chart(name: String, value: String, chart: TimeChart, cx: &App) -> Div {
        v_flex()
            .gap_1()
            .min_w_0()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .text_xs()
                    .font_medium()
                    .text_color(cx.theme().muted_foreground)
                    .child(div().min_w_0().truncate().child(name))
                    .child(Self::mono(cx).flex_none().child(value)),
            )
            .child(Self::frame(chart.grid(false), cx).h_16())
    }

    /// A chart for each engine of the GPU.
    fn render_engines(&self, g: &Gpu, columns: u16, cx: &App) -> Div {
        let color = Self::color(&self.device, cx);
        div().grid().grid_cols(columns).gap_3().children(g.engines.iter().map(|(engine, usage)| {
            let of = |s: &Snapshot| {
                let engines = gpu(s, &self.device).into_iter().flat_map(|g| &g.engines);
                engines.filter(|(name, _)| name == engine).map(|(_, usage)| *usage as f64).sum()
            };
            let chart = TimeChart::new(vec![self.line(color, cx, of)], 100.);
            Self::small_chart(engine_name(engine), percent(*usage), chart, cx)
        }))
    }

    /// What a GPU or NPU uses of one kind of memory. `now` is the newest figure.
    fn gpu_memory_chart(
        &self,
        caption: &'static str,
        now: GpuMemory,
        total: u64,
        of: impl Fn(&Gpu) -> u64,
        cx: &App,
    ) -> Div {
        let of = |s: &Snapshot| gpu(s, &self.device).map_or(0., |g| of(g) as f64);
        let line = self.line(Self::color(&self.device, cx), cx, of);
        // A card that doesn't tell its size gets a scale that fits.
        let max = match now.total.unwrap_or(total) {
            0 => nice_scale(line.points.iter().map(|p| p.1).fold(0., f64::max)),
            total => total as f64,
        };
        Self::render_chart(caption, &[], bytes(max), TimeChart::new(vec![line], max), cx)
    }

    fn render_cores(&self, s: &Snapshot, columns: u16, cx: &App) -> Div {
        let legend = self.cpu_legend(cx);
        let grid = div().grid().grid_cols(columns).gap_3().children((0..s.cores.len()).map(|n| {
            let chart = self.cpu_chart(Some(n), cx);
            Self::small_chart(format!("CPU {n}"), percent(s.cores[n]), chart, cx)
        }));
        v_flex()
            .gap_3()
            .when(!legend.is_empty(), |this| {
                this.child(
                    h_flex()
                        .gap_4()
                        .text_xs()
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr("% Utilization"))
                        .children(Self::legend(&legend)),
                )
            })
            .child(grid)
    }

    /// A bar of what memory is used for, with the amounts under it.
    fn render_composition(c: &Composition, cx: &App) -> Div {
        let theme = cx.theme();
        let total = (c.in_use + c.modified + c.standby + c.free).max(1) as f32;
        let color = Self::color(&Device::Memory, cx);
        let radius = theme.radius - px(1.); // inside the border
        let parts = [
            (c.in_use, color, tr("Used by programs and Linux")),
            (c.modified, theme.chart_4, tr("Must be written to a disk before it can be used again")),
            (c.standby, color.opacity(0.35), tr("Holds files read before, and is given up when needed")),
            (c.free, theme.transparent, tr("Holds nothing")),
        ];
        let tip = |about: &'static str| {
            move |window: &mut Window, cx: &mut App| Tooltip::new(about).build(window, cx)
        };
        let segments = parts.iter().enumerate().map(|(ix, (size, color, about))| {
            div()
                .id(("part", ix))
                .h_full()
                .w(relative(*size as f32 / total))
                .bg(*color)
                // Corners aren't clipped by the frame.
                .when(ix == 0, |this| this.rounded_l(radius))
                .tooltip(tip(about))
        });
        let names = Self::composition_figures(c);
        let labels = names.into_iter().zip(&parts).enumerate().map(|(ix, ((name, size), part))| {
            h_flex()
                .id(("part-name", ix))
                .gap_1p5()
                .child(dot(part.1).when(ix == 3, |dot| dot.border_1().border_color(theme.muted_foreground)))
                .child(name)
                .child(Self::mono(cx).text_color(theme.foreground).child(size))
                .tooltip(tip(part.2))
        });
        v_flex()
            .gap_1p5()
            .text_xs()
            .font_medium()
            .text_color(theme.muted_foreground)
            .child(tr("Memory composition"))
            .child(
                h_flex()
                    .h_6()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .children(segments),
            )
            .child(h_flex().flex_wrap().gap_x_4().gap_y_1().children(labels))
    }

    fn composition_figures(c: &Composition) -> [(&'static str, String); 4] {
        let b = |n: u64| bytes(n as f64);
        [
            (tr("In use"), b(c.in_use)),
            (tr("Modified"), b(c.modified)),
            (tr("Standby"), b(c.standby)),
            (tr("Free"), b(c.free)),
        ]
    }

    fn render_counters(counters: Vec<(&'static str, String)>, cx: &App) -> Div {
        div().grid().grid_cols(2).gap_x_4().gap_y_3().children(
            counters.into_iter().enumerate().map(|(ix, (label, value))| {
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().muted_foreground)
                            .child(label),
                    )
                    .child(
                        div()
                            .font_family(display_font(cx))
                            .font_semibold()
                            .truncate()
                            .map(|this| if ix < 2 { this.text_2xl() } else { this.text_lg() })
                            .when(ix == 0, |this| this.text_color(cx.theme().primary))
                            .child(value),
                    )
            }),
        )
    }

    fn render_specs(specs: Vec<(String, String)>, cx: &App) -> Div {
        v_flex().gap_2().children(specs.into_iter().filter(|(_, v)| !v.is_empty()).map(
            |(label, value)| {
                h_flex()
                    .items_start()
                    .gap_4()
                    .text_xs()
                    .child(
                        div()
                            .flex_none()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{label}:")),
                    )
                    .child(
                        Self::mono(cx)
                            .flex_1()
                            .min_w_0()
                            .text_right()
                            .text_color(cx.theme().foreground)
                            .child(value),
                    )
            },
        ))
    }

    fn detail(&self, s: &Snapshot, columns: u16, cx: &App) -> Detail {
        let color = Self::color(&self.device, cx);
        let second = cx.theme().muted_foreground;
        let main = |caption: &'static str| {
            let chart = self.main_chart(&self.device, cx);
            Self::render_chart(caption, &[], "100%".into(), chart, cx)
        };
        let spec = |label: &str, value: String| (label.to_string(), value);
        let yes = |on: bool| if on { tr("Yes") } else { tr("No") }.to_string();
        match &self.device {
            Device::Cpu => {
                let i = &s.info;
                let ghz = |n: f32| format!("{n:.2} GHz");
                let (levels, sizes): (Vec<_>, Vec<_>) =
                    i.caches.iter().map(|(l, n)| (l.clone(), bytes(*n as f64))).unzip();
                Detail {
                    model: i.model.clone(),
                    charts: vec![if self.per_core {
                        self.render_cores(s, columns, cx)
                    } else {
                        let (chart, legend) = (self.cpu_chart(None, cx), self.cpu_legend(cx));
                        Self::render_chart(tr("% Utilization"), &legend, "100%".into(), chart, cx).h_64()
                    }],
                    composition: None,
                    counters: vec![
                        (tr("Utilization"), percent(s.cpu)),
                        (tr("Speed"), format!("{:.2} GHz", s.ghz)),
                        (tr("Processes"), count(s.procs.len() as u64)),
                        (tr("Threads"), count(s.threads)),
                        (tr("Open files"), count(s.handles)),
                        (tr("Up time"), duration(s.uptime)),
                    ],
                    specs: vec![
                        spec(tr("Base speed"), i.base_ghz.map_or(String::new(), ghz)),
                        spec(tr("Maximum speed"), if i.max_ghz > 0. { ghz(i.max_ghz) } else { String::new() }),
                        spec(tr("Sockets"), i.sockets.to_string()),
                        spec(tr("Cores"), i.cores.to_string()),
                        spec(tr("Logical processors"), i.logical.to_string()),
                        spec(
                            tr("Virtualization"),
                            if i.virt { tr("Supported") } else { tr("Not supported") }.into(),
                        ),
                        spec(&tf!("{levels} cache", levels = levels.join(" / ")), sizes.join(" / ")),
                        spec(
                            tr("Kernel time"),
                            if self.settings.kernel_times { percent(s.kernel) } else { String::new() },
                        ),
                        spec(tr("Temperature"), s.temp.map_or(String::new(), |t| format!("{t:.0}°C"))),
                    ],
                    drawn: Vec::new(),
                    note: None,
                }
            }
            Device::Memory => {
                let (m, hardware) = (&s.mem, &s.modules);
                let b = |n: u64| bytes(n as f64);
                let mut charts = vec![main(tr("Memory usage")).map(|this| {
                    // Two charts and a bar share the height, so the figures stay in view.
                    if m.swap_total > 0 { this.h_32() } else { this.h_56() }
                })];
                if m.swap_total > 0 {
                    let line = self.line(color, cx, |s| s.mem.swap_used as f64);
                    let chart = TimeChart::new(vec![line], m.swap_total as f64);
                    let scale = b(m.swap_total);
                    charts.push(Self::render_chart(tr("Swap usage"), &[], scale, chart, cx).h_20());
                }
                Detail {
                    model: match hardware.installed {
                        0 => tf!("{size} usable", size = b(m.total)),
                        // Without a kind there is a space too many.
                        n => tf!(
                            "{installed} · {size} usable",
                            installed = format!("{} {}", b(n), hardware.kind).trim(),
                            size = b(m.total)
                        ),
                    },
                    charts,
                    composition: Some(m.composition()),
                    counters: vec![
                        (tr("In use"), bytes(mem_used(s))),
                        (tr("Available"), b(m.available)),
                        (tr("Cached"), b(m.cached)),
                        (tr("Free"), b(m.free)),
                    ],
                    specs: vec![
                        spec(tr("Committed"), format!("{} / {}", b(m.committed), b(m.commit_limit))),
                        spec(tr("Swap"), format!("{} / {}", b(m.swap_used), b(m.swap_total))),
                        spec(tr("Kernel objects"), b(m.slab)),
                        spec(tr("Speed"), hardware.speed.map_or(String::new(), |n| format!("{n} MT/s"))),
                        spec(tr("Slots used"), hardware.slots_used()),
                        spec(tr("Form factor"), hardware.form().to_string()),
                        spec(tr("Hardware reserved"), hardware.reserved(m.total).map_or(String::new(), b)),
                    ],
                    drawn: Vec::new(),
                    note: None,
                }
            }
            Device::Disk(name) => {
                let d = disk(s, name).cloned().unwrap_or_default();
                let (chart, max) = self.throughput(
                    format!("detail-{name}"),
                    color,
                    cx,
                    |s| disk(s, name).map_or(0., |d| d.read),
                    |s| disk(s, name).map_or(0., |d| d.write),
                );
                let legend = [(tr("Read"), color), (tr("Write"), second)];
                Detail {
                    model: d.model,
                    charts: vec![
                        main(tr("Active time")).h_48(),
                        Self::render_chart(tr("Transfer rate"), &legend, rate(max), chart, cx).h_32(),
                    ],
                    composition: None,
                    counters: vec![
                        (tr("Active time"), percent(d.active)),
                        (tr("Average response time"), format!("{:.1} ms", d.latency_ms)),
                        (tr("Read speed"), rate(d.read)),
                        (tr("Write speed"), rate(d.write)),
                    ],
                    specs: vec![
                        spec(tr("Capacity"), bytes(d.size as f64)),
                        spec(tr("Formatted"), d.usage.formatted.map_or(String::new(), |n| bytes(n as f64))),
                        spec(tr("System disk"), d.usage.system.map_or(String::new(), yes)),
                        spec(tr("Swap"), yes(d.usage.swap)),
                        spec(tr("Type"), if d.ssd { "SSD" } else { "HDD" }.into()),
                    ],
                    drawn: Vec::new(),
                    note: None,
                }
            }
            Device::Net(name) => {
                let n = net(s, name).cloned().unwrap_or_default();
                let (chart, max) = self.throughput(
                    format!("detail-{name}"),
                    color,
                    cx,
                    |s| net(s, name).map_or(0., |n| n.rx),
                    |s| net(s, name).map_or(0., |n| n.tx),
                );
                let legend = [(tr("network|Receive"), color), (tr("network|Send"), second)];
                let wifi = n.wireless.unwrap_or_default();
                let link = n.speed_mbit.map_or(String::new(), |m| format!("{m} Mbps"));
                Detail {
                    model: if n.model.is_empty() { name.clone() } else { n.model },
                    charts: vec![
                        Self::render_chart(tr("Throughput"), &legend, rate(max), chart, cx).h_64(),
                    ],
                    composition: None,
                    counters: vec![(tr("network|Receive"), rate(n.rx)), (tr("network|Send"), rate(n.tx))],
                    specs: vec![
                        spec(tr("Status"), if n.up { tr("Connected") } else { tr("Not connected") }.into()),
                        spec(tr("Network (SSID)"), wifi.ssid.clone()),
                        spec(tr("Connection type"), if n.wifi { wifi.kind() } else { "Ethernet".into() }),
                        spec(tr("Signal"), wifi.signal().unwrap_or_default()),
                        spec(tr("Link speed"), link),
                        spec(tr("Adapter name"), name.clone()),
                        spec(tr("DNS name"), n.dns),
                        spec(tr("IPv4 address"), n.ipv4),
                        spec(tr("IPv6 address"), n.ipv6),
                    ],
                    drawn: Vec::new(),
                    note: None,
                }
            }
            Device::Gpu(_) | Device::Npu(_) => {
                let npu = matches!(self.device, Device::Npu(_));
                let mut g = gpu(s, &self.device).cloned().unwrap_or_default();
                g.engines.sort_by_key(|(name, _)| engine_name(name));
                let mut charts = vec![main(tr("% Utilization")).map(|this| if npu { this.h_48() } else { this.h_32() })];
                if g.usage.is_none() {
                    charts.clear(); // a line at zero would be wrong
                }
                // An NPU has only one part.
                if !npu && !g.engines.is_empty() {
                    charts.push(self.render_engines(&g, columns, cx));
                }
                let mut counters = vec![
                    (tr("Utilization"), gpu_usage(&g)),
                    (tr("Speed"), g.freq_mhz.map_or("–".into(), |f| format!("{f} MHz"))),
                ];
                let amount = |m: GpuMemory| {
                    let total = m.total.map(|n| format!(" / {}", bytes(n as f64)));
                    bytes(m.used as f64) + &total.unwrap_or_default()
                };
                if let Some(own) = g.dedicated {
                    let used = |g: &Gpu| g.dedicated.map_or(0, |m| m.used);
                    charts.push(self.gpu_memory_chart(tr("Dedicated GPU memory"), own, 0, used, cx).h_24());
                    counters.push((tr("Dedicated GPU memory"), amount(own)));
                }
                if let Some(shared) = g.shared {
                    let caption = if npu { tr("NPU memory") } else { tr("Shared GPU memory") };
                    let used = |g: &Gpu| g.shared.map_or(0, |m| m.used);
                    // Without a limit from the driver, it can take what the computer has.
                    charts.push(self.gpu_memory_chart(caption, shared, s.mem.total, used, cx).h_24());
                    counters.push((caption, amount(shared)));
                }
                // Mesa is what programs draw with on all cards but NVIDIA's.
                let version = match (g.is_nvidia(), npu) {
                    (true, _) => g.version.clone(),
                    (_, true) => String::new(),
                    _ => self.mesa.clone().unwrap_or_default(),
                };
                let note = if g.asleep && !npu {
                    Some(tr("This GPU is switched off to save power. Its figures come back when a program uses it."))
                } else if g.usage.is_none() {
                    Some(tr("NVIDIA’s driver doesn’t answer, so there are no figures. After an update of the driver, restart the computer."))
                } else if g.everyone {
                    None
                } else if npu {
                    Some(tr("Covers only processes you have access to. Other users’ apps are not included."))
                } else {
                    Some(tr("Covers only processes you have access to. The desktop compositor and \
                             other users’ apps are not included."))
                };
                let drawn = g.engines.iter().filter(|_| !npu);
                Detail {
                    drawn: drawn.map(|(name, usage)| (engine_name(name), percent(*usage))).collect(),
                    model: g.name,
                    charts,
                    composition: None,
                    counters,
                    specs: vec![
                        spec(tr("Temperature"), g.temp.map_or(String::new(), |t| format!("{t:.0}°C"))),
                        spec(tr("Driver version"), version),
                        spec(tr("Kernel driver"), format!("{} ({})", g.driver, g.version)),
                        spec(tr("Physical location"), pci_location(&g.location).unwrap_or_default()),
                    ],
                    note,
                }
            }
        }
    }

    fn render_detail(&self, title: String, detail: Detail, wide: bool, cx: &App) -> Div {
        let theme = cx.theme();
        let counters = Self::render_counters(detail.counters, cx);
        let specs = Self::render_specs(detail.specs, cx);
        v_flex()
            .min_h_full()
            .p_6()
            .gap_4()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.group_box)
            .child(
                h_flex()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex_none()
                            .font_family(display_font(cx))
                            .text_lg()
                            .font_semibold()
                            .child(title),
                    )
                    .child(
                        div()
                            .id("model")
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child(detail.model.clone())
                            // Adapters have long names.
                            .tooltip(move |window, cx| {
                                Tooltip::new(detail.model.clone()).build(window, cx)
                            }),
                    ),
            )
            .children(detail.charts)
            .children(detail.composition.map(|c| Self::render_composition(&c, cx)))
            .child(
                div()
                    .grid()
                    .grid_cols(if wide { 2 } else { 1 })
                    .gap_6()
                    .pt_3()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(counters)
                    .child(specs),
            )
            .children(detail.note.map(|note| {
                div().text_xs().text_color(theme.muted_foreground).child(note)
            }))
    }

    /// The page's commands, for its button and a right click.
    fn menu(page: &WeakEntity<Self>, menu: PopupMenu, cx: &App) -> PopupMenu {
        let Some(this) = page.upgrade() else { return menu };
        let (per_core, settings) = (this.read(cx).per_core, this.read(cx).settings);
        let item = |label: &'static str, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let page = page.clone();
            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                page.update(cx, |this, cx| run(this, window, cx)).ok();
            })
        };
        let networks = !this.read(cx).monitor.read(cx).snapshot().nets.is_empty();
        menu.item(item(tr("Graph summary view"), Self::open_summary))
        .when(networks, |menu| {
            menu.item(item(tr("View network details"), |this, window, cx| network::open(&this.monitor, window, cx)))
        })
        .item(item(tr("Open Resource Monitor"), |_, _, cx| cx.emit(PerformanceEvent::Resources)))
        .separator()
        .item(
            item(tr("Show logical processors"), |this, _, cx| {
                this.per_core = !this.per_core;
                this.device = Device::Cpu;
                cx.notify();
            })
            .checked(per_core),
        )
        .item(
            item(tr("Show kernel times"), |this, _, cx| {
                this.device = Device::Cpu;
                cx.emit(ChangeSettings(|s| s.kernel_times = !s.kernel_times));
            })
            .checked(settings.kernel_times),
        )
        .item(
            item(tr("Show small graphs"), |_, _, cx| {
                cx.emit(ChangeSettings(|s| s.small_graphs = !s.small_graphs));
            })
            .checked(settings.small_graphs),
        )
        .separator()
        .item(item(tr("Copy"), Self::copy))
        .item(item(tr("Refresh now"), |_, _, cx| cx.emit(PerformanceEvent::Refresh)))
    }

    /// Copies the figures of the device on screen.
    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.monitor.read(cx).snapshot().clone();
        let cards = Self::cards(&s);
        let Some(card) = cards.iter().find(|c| c.device == self.device) else { return };
        let text = copied(&card.title, &self.detail(&s, 1, cx));
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        window.push_notification(Notification::success(tf!("{title} details copied.", title = card.title)), cx);
    }

    /// Shows only the chart on screen, in a small window of its own: this one can't be made that small.
    fn open_summary(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let device = self.device.clone();
        if let Some((window, summary)) = &self.summary
            && window.update(cx, |_, window, _| window.activate_window()).is_ok()
        {
            return summary.update(cx, |summary, cx| {
                summary.device = device;
                cx.notify();
            });
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(400.), px(260.)), cx)),
            window_min_size: Some(size(px(260.), px(160.))),
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("task-manager".into()),
            ..TitleBar::window_options()
        };
        let (monitor, settings, home) = (self.monitor.clone(), self.settings, cx.weak_entity());
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title(tr("Graph summary"));
            cx.new(|cx| Self { device, settings, active: true, home: Some(home), ..Self::new(monitor, cx) })
        });
        cx.spawn(async move |this, cx| {
            let Ok(opened) = opening.await else { return };
            this.update(cx, |this, _| this.summary = Some(opened)).ok();
        })
        .detach();
    }

    /// Closes the small window and shows its device on the whole page.
    fn leave_summary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let device = self.device.clone();
        if let Some(home) = &self.home {
            home.update(cx, |page, cx| {
                page.device = device;
                page.summary = None;
                cx.emit(PerformanceEvent::Open);
                cx.notify();
            })
            .ok();
        }
        window.remove_window();
    }

    /// The small window: a chart, and above it what it is about.
    fn render_summary(&self, cards: Vec<Card>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let color = Self::color(&self.device, cx);
        let (title, value) = cards
            .iter()
            .find(|c| c.device == self.device)
            .map(|c| (c.title.clone(), if c.value.is_empty() { c.about.clone() } else { c.value.clone() }))
            .unwrap_or_default();
        let (chart, scale) = match &self.device {
            Device::Cpu => (self.cpu_chart(None, cx), None),
            Device::Net(n) => {
                let (rx, tx) = (|n: &Net| n.rx, |n: &Net| n.tx);
                let of = |get: fn(&Net) -> f64| move |s: &Snapshot| net(s, n).map_or(0., get);
                let (chart, max) = self.throughput(format!("summary-{n}"), color, cx, of(rx), of(tx));
                (chart, Some(rate(max)))
            }
            device => (self.main_chart(device, cx), None),
        };
        let devices: Vec<_> = cards.into_iter().map(|c| (c.device, c.title)).collect();
        let (current, page) = (self.device.clone(), cx.weak_entity());
        let theme = cx.theme();
        v_flex()
            .size_full()
            .bg(theme.sidebar)
            .corner_radii(window_corner_radii(window, cx))
            .font_features(tabular_digits())
            .text_color(theme.foreground)
            .child(
                TitleBar::new().bg(theme.transparent).h(rems(2.25)).child(
                    h_flex()
                        .min_w_0()
                        .gap_2()
                        .text_sm()
                        .child(dot(color))
                        .child(div().flex_none().font_semibold().child(title))
                        .child(Self::mono(cx).min_w_0().truncate().child(value)),
                ),
            )
            .child(
                div()
                    .id("summary")
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .pb_2()
                    .child(
                        Self::frame(chart, cx).size_full().relative().bg(theme.group_box).children(
                            scale.map(|scale| div().absolute().top_1().right_2().child(Self::mono(cx).child(scale))),
                        ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            if event.click_count == 2 {
                                this.leave_summary(window, cx);
                            }
                        }),
                    )
                    .context_menu(move |menu, window, _| {
                        let choose = |menu: PopupMenu, (device, title): &(Device, String)| {
                            let (page, device) = (page.clone(), device.clone());
                            let chosen = device == current;
                            menu.item(PopupMenuItem::new(title.clone()).checked(chosen).on_click(move |_, _, cx| {
                                page.update(cx, |this, cx| {
                                    this.device = device.clone();
                                    cx.notify();
                                })
                                .ok();
                            }))
                        };
                        let back = page.clone();
                        devices
                            .iter()
                            .fold(menu, choose)
                            .separator()
                            .item(PopupMenuItem::new(tr("Show the whole page")).on_click(move |_, window, cx| {
                                back.update(cx, |this, cx| this.leave_summary(window, cx)).ok();
                            }))
                            // The menu can't leave the window.
                            .max_h(window.viewport_size().height - px(24.))
                            .scrollable(true)
                    }),
            )
            .into_any_element()
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let paused = self.monitor.read(cx).is_paused();
        let page = cx.weak_entity();
        let round = cx.theme().radius_full();
        page_header(tr("Performance"), "", cx)
            .px_6()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("pause")
                    .outline()
                    .rounded(round)
                    .icon(icon(if paused { "circle-play" } else { "circle-pause" }))
                    .label(if paused { tr("Resume updates") } else { tr("Pause updates") })
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PerformanceEvent::TogglePause))),
            )
            .child(
                Button::new("more-performance")
                    .outline()
                    .rounded(round)
                    .icon(icon("ellipsis"))
                    .accessibility_label(tr("More performance options"))
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                        Self::menu(&page, menu, cx)
                    }),
            )
    }
}

impl Render for PerformancePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.monitor.read(cx).snapshot().clone();
        if s.cores.is_empty() {
            return placeholder("loader", tr("Loading…").into(), None, cx).into_any_element();
        }
        let gone = match &self.device {
            Device::Disk(n) => disk(&s, n).is_none(),
            Device::Net(n) => net(&s, n).is_none(),
            device @ (Device::Gpu(_) | Device::Npu(_)) => gpu(&s, device).is_none(),
            Device::Cpu | Device::Memory => false,
        };
        if gone {
            self.device = Device::Cpu; // unplugged
        }
        self.advance(window, cx);
        if self.home.is_some() {
            return self.render_summary(Self::cards(&s), window, cx);
        }
        if self.mesa.is_none() {
            let version = window.gpu_specs().filter(|gpu| !gpu.is_software_emulated).map(|gpu| gpu.driver_info);
            self.mesa = version.filter(|version| version.starts_with("Mesa"));
        }

        let width = window.viewport_size().width / window.rem_size();
        let (wide, roomy) = (width >= 74., width >= 60.);
        let cards = Self::cards(&s);
        let current = cards.iter().find(|c| c.device == self.device);
        let title = current.map_or(String::new(), |c| c.title.clone());
        let mut detail = self.detail(&s, if wide { 4 } else if roomy { 3 } else { 2 }, cx);
        detail.model = detail.model.trim().to_string();
        let charts = std::mem::take(&mut detail.charts).into_iter().map(|chart| {
            chart.on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if event.click_count == 2 {
                        this.open_summary(window, cx);
                    }
                }),
            )
        });
        detail.charts = charts.collect();
        let summary = [
            title.clone(),
            detail.model.clone(),
            current.map_or(String::new(), |c| {
                if c.value.is_empty() { c.about.clone() } else { c.value.clone() }
            }),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        let paused = self.monitor.read(cx).is_paused();
        let summary = match paused {
            true => tf!("Paused: {summary}", summary),
            false => tf!("Monitoring: {summary}", summary),
        };
        let cards: Vec<_> = cards.into_iter().map(|c| self.render_card(c, cx)).collect();
        let page = cx.weak_entity();
        v_flex()
            .size_full()
            .child(self.render_header(cx))
            .child(
                h_flex()
                    .id("devices")
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(
                        div()
                            .flex_none()
                            .map(|this| if roomy { this.w(rems(18.)) } else { this.w(rems(15.)) })
                            .h_full()
                            .child(
                                v_flex().size_full().overflow_y_scrollbar().child(
                                    v_flex()
                                        .gap_2()
                                        .map(|this| {
                                            if roomy { this.pl_6().py_6() } else { this.pl_4().py_4() }
                                        })
                                        .children(cards),
                                ),
                            ),
                    )
                    .child(
                        div().flex_1().min_w_0().h_full().child(
                            v_flex().size_full().overflow_y_scrollbar().child(
                                v_flex()
                                    .min_h_full()
                                    .pl_4()
                                    .map(|this| {
                                        if roomy { this.pr_6().py_6() } else { this.pr_4().py_4() }
                                    })
                                    .child(self.render_detail(title, detail, wide, cx).flex_1()),
                            ),
                        ),
                    )
                    .context_menu(move |menu, _, cx| Self::menu(&page, menu, cx)),
            )
            .child(footer(summary, !paused, &s, window, cx))
            .into_any_element()
    }
}
