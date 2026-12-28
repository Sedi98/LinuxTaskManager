//! Owns sampling: the latest snapshot and the last minute of history.

use crate::{
    lang::tr,
    admin::Helper,
    history::History,
    ops::Failure,
    sampler::{Sampler, Snapshot},
    windows::Desktop,
};
use gpui_kit::{AppContext as _, Context, EventEmitter, Task};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub const HISTORY: Duration = Duration::from_secs(60);

/// How long a sample may take to arrive after its interval has passed.
const LATENESS: Duration = Duration::from_millis(150);

/// Kept beyond `HISTORY`: charts trail the newest sample by up to the longest interval.
const TRAIL: Duration = Duration::from_secs(5);

/// The moment at a chart's right edge. Trailing the clock by one interval means the next
/// sample is already known when the edge gets there, so the line flows instead of jumping.
/// A late sample, or a pause, holds the chart still.
fn playhead(now: Instant, newest: Instant, interval: Option<Duration>) -> Instant {
    let Some(interval) = interval else { return newest };
    now.checked_sub(interval + LATENESS).map_or(newest, |t| t.min(newest))
}

/// How long to wait between samples. `None` while updates are paused.
fn pace(chosen: Option<Duration>, away: bool, minimized: Option<Duration>) -> Option<Duration> {
    let chosen = chosen?;
    Some(minimized.filter(|_| away).map_or(chosen, |m| m.max(chosen)))
}

/// Whether the figures of other users' processes are available.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Access {
    Limited,
    /// The password dialog is open.
    Asking,
    Full,
}

/// The password wasn't given, or full access ended on its own.
pub struct AccessFailed(pub Failure);

impl EventEmitter<AccessFailed> for Monitor {}

/// A sample arrived while the figures on screen are held.
pub struct Waiting;

impl EventEmitter<Waiting> for Monitor {}

pub struct Monitor {
    access: Access,
    /// What was last asked for. It can change while the password dialog is open.
    wants_full: bool,
    snapshot: Arc<Snapshot>,
    /// Snapshots without what only the newest one needs, see `set_aside`.
    history: VecDeque<(Instant, Snapshot)>,
    interval: Option<Duration>,
    /// Whether every window is minimized, and the interval for that time. `None` keeps `interval`.
    away: bool,
    minimized: Option<Duration>,
    /// Since when the screen stays as it is, for as long as somebody holds Ctrl.
    held: Option<Instant>,
    /// What arrived since then, for the charts to go on without a gap.
    waiting: Vec<(Instant, Snapshot)>,
    sampler: Arc<Mutex<Option<Sampler>>>,
    task: Option<Task<()>>,
    /// What every app has used, once its file was read. Has a lock of its own, so that
    /// nothing has to wait for a sample.
    usage: UsageHistory,
    desktop: Desktop,
}

/// The app history and its file, shared with the work in the background.
#[derive(Clone)]
pub struct UsageHistory(Arc<Mutex<(PathBuf, Option<History>)>>);

impl UsageHistory {
    fn with<T>(&self, work: impl FnOnce(&mut History) -> T) -> T {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (file, history) = &mut *guard;
        work(history.get_or_insert_with(|| History::load(file.clone())))
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.with(History::save)
    }

    pub fn clear(&self) -> std::io::Result<()> {
        self.with(History::clear)
    }
}

impl Monitor {
    pub fn new(
        interval: Option<Duration>,
        usage_file: PathBuf,
        desktop: Desktop,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            access: Access::Limited,
            wants_full: false,
            snapshot: Default::default(),
            history: VecDeque::new(),
            interval,
            away: false,
            minimized: None,
            held: None,
            waiting: Vec::new(),
            sampler: Default::default(),
            task: None,
            usage: UsageHistory(Arc::new(Mutex::new((usage_file, None)))),
            desktop,
        };
        let away = this.desktop.away_changes();
        cx.spawn(async move |this, cx| {
            while let Ok(away) = away.recv().await {
                if this.update(cx, |this, cx| this.repace(cx, |this| this.away = away)).is_err() {
                    return;
                }
            }
        })
        .detach();
        this.start(cx);
        this
    }

    pub fn snapshot(&self) -> &Arc<Snapshot> {
        &self.snapshot
    }

    pub fn is_paused(&self) -> bool {
        self.interval.is_none()
    }

    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// Keeps the figures on screen as they are, or shows what came in meanwhile. Unlike a pause
    /// this goes on sampling, so nothing is missing afterwards.
    pub fn hold(&mut self, on: bool, cx: &mut Context<Self>) {
        if on == self.is_held() {
            return;
        }
        self.held = on.then(Instant::now);
        for (time, snapshot) in std::mem::take(&mut self.waiting) {
            self.show(time, snapshot);
        }
        cx.notify();
    }

    pub fn set_interval(&mut self, interval: Option<Duration>, cx: &mut Context<Self>) {
        self.interval = interval;
        self.start(cx);
    }

    pub fn set_minimized_interval(&mut self, interval: Option<Duration>, cx: &mut Context<Self>) {
        self.repace(cx, |this| this.minimized = interval);
    }

    fn pace(&self) -> Option<Duration> {
        pace(self.interval, self.away, self.minimized)
    }

    /// Makes a change and starts over if it gives another pace, so that a window that comes back
    /// gets fresh figures at once.
    fn repace(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Self)) {
        let old = self.pace();
        change(self);
        if self.pace() != old {
            self.start(cx);
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.start(cx);
    }

    pub fn access(&self) -> Access {
        self.access
    }

    /// Asks for the password, or gives the rights back.
    pub fn set_full_access(&mut self, full: bool, cx: &mut Context<Self>) {
        self.wants_full = full;
        if self.access == Access::Asking || full == (self.access == Access::Full) {
            return;
        }
        let sampler = self.sampler.clone();
        let install = move |helper: Option<Helper>| {
            let mut guard = sampler.lock().unwrap_or_else(|e| e.into_inner());
            guard.get_or_insert_with(Sampler::new).helper = helper;
        };
        if !full {
            self.access = Access::Limited;
            // Waits for a running sample, so it can't happen here.
            cx.background_spawn(async move { install(None) }).detach();
            return cx.notify();
        }
        self.access = Access::Asking;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = cx.background_spawn(async { Helper::start() }).await;
            let wanted = this.read_with(cx, |this, _| this.wants_full).unwrap_or(false);
            let result = match answer {
                Ok(helper) if wanted => {
                    cx.background_spawn(async move { install(Some(helper)) }).await;
                    Ok(true)
                }
                Ok(helper) => {
                    cx.background_spawn(async move { drop(helper) }).await;
                    Ok(false)
                }
                Err(e) => Err(e),
            };
            this.update(cx, |this, cx| {
                this.access = if matches!(result, Ok(true)) { Access::Full } else { Access::Limited };
                match result {
                    Ok(_) => this.refresh(cx),
                    Err(e) if this.wants_full => cx.emit(AccessFailed(e)),
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn desktop(&self) -> &Desktop {
        &self.desktop
    }

    pub fn usage(&self) -> UsageHistory {
        self.usage.clone()
    }

    /// Shows the app history as it is now, also while updates are paused.
    pub fn show_usage(&mut self, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.snapshot).history = self.usage.with(|h| h.usage());
        cx.notify();
    }

    /// Replaces the running loop, so a new interval applies at once.
    fn start(&mut self, cx: &mut Context<Self>) {
        let first = self.history.is_empty();
        let (sampler, usage, interval) = (self.sampler.clone(), self.usage.clone(), self.pace());
        let desktop = self.desktop.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let sample = || {
                let (sampler, usage, desktop) = (sampler.clone(), usage.clone(), desktop.clone());
                executor.spawn(async move {
                    let mut guard = sampler.lock().unwrap_or_else(|e| e.into_inner());
                    let mut snapshot = guard.get_or_insert_with(Sampler::new).sample();
                    snapshot.windows = desktop.windows();
                    // Counted here, as not every sample gets to `push`.
                    snapshot.history = usage.with(|history| {
                        history.record(&snapshot);
                        history.usage()
                    });
                    snapshot
                })
            };
            if first {
                // Rates need two samples; don't make the first screen wait a full interval.
                sample().await;
            }
            executor.timer(Duration::from_millis(300)).await;
            loop {
                let snapshot = sample().await;
                if this.update(cx, |this, cx| this.push(snapshot, cx)).is_err() {
                    return;
                }
                let Some(interval) = interval else { return };
                executor.timer(interval).await;
            }
        }));
    }

    pub fn push(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        if self.access == Access::Full && !snapshot.complete {
            self.access = Access::Limited;
            cx.emit(AccessFailed(Failure::Message(tr("Full access ended unexpectedly.").into())));
        }
        let now = Instant::now();
        if self.is_held() {
            // Only the newest will be shown in full.
            if let Some((_, last)) = self.waiting.last_mut() {
                set_aside(last);
            }
            self.waiting.push((now, snapshot));
            return cx.emit(Waiting);
        }
        self.show(now, snapshot);
        cx.notify();
    }

    fn show(&mut self, time: Instant, mut snapshot: Snapshot) {
        let mut newest = set_aside(&mut snapshot);
        self.history.push_back((time, snapshot.clone()));
        // Keep one point past the edge so the line reaches the chart's border.
        while self.history.get(1).is_some_and(|(t, _)| time - *t > HISTORY + TRAIL) {
            self.history.pop_front();
        }
        put_back(&mut snapshot, &mut newest);
        self.snapshot = Arc::new(snapshot);
    }

    /// The moment charts end at. `None` before the first sample.
    pub fn chart_end(&self, now: Instant, smooth: bool) -> Option<Instant> {
        let newest = self.history.back()?.0;
        let now = self.held.map_or(now, |held| now.min(held));
        Some(if smooth { playhead(now, newest, self.pace()) } else { newest })
    }

    /// `(seconds before end, value)`, oldest first. Samples after `end` are negative.
    pub fn series(&self, end: Instant, value: impl Fn(&Snapshot) -> f64) -> Vec<(f32, f64)> {
        let age = |t: Instant| {
            (end.saturating_duration_since(t)).as_secs_f32()
                - (t.saturating_duration_since(end)).as_secs_f32()
        };
        self.history.iter().map(|(t, s)| (age(*t), value(s))).collect()
    }
}

/// Takes out what the charts don't read, so that the last minute doesn't keep a copy of it for
/// every sample. `put_back` returns it.
fn set_aside(s: &mut Snapshot) -> Snapshot {
    let mut aside = Snapshot::default();
    put_back(&mut aside, s);
    aside
}

fn put_back(to: &mut Snapshot, from: &mut Snapshot) {
    use std::mem::swap;
    swap(&mut to.procs, &mut from.procs);
    swap(&mut to.history, &mut from.history);
    swap(&mut to.windows, &mut from.windows);
    swap(&mut to.held, &mut from.held);
    swap(&mut to.power_trends, &mut from.power_trends);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charts_flow_without_jumping_when_a_sample_arrives() {
        let start = Instant::now() + Duration::from_secs(100);
        let interval = Duration::from_secs(1);
        let ms = |n| start + Duration::from_millis(n);
        // Samples arrive a little late, as real ones do.
        let samples = [0, 1010, 2060, 3070, 4100];
        let mut last = None;
        for t in (1200..5000).step_by(16) {
            let newest = *samples.iter().rfind(|s| **s <= t).unwrap();
            let edge = playhead(ms(t), ms(newest), Some(interval));
            if let Some(last) = last {
                assert_eq!(edge - last, Duration::from_millis(16), "at {t} ms");
            }
            last = Some(edge);
        }
    }

    #[test]
    fn the_past_keeps_only_what_charts_read() {
        let full = || Snapshot {
            cpu: 5.,
            procs: crate::testing::snapshot(vec![crate::testing::proc(1, "a", "A")]).procs,
            history: Arc::new(crate::history::Usage { since: 1, apps: Vec::new() }),
            power_trends: Arc::new([("a".into(), 1.)].into()),
            ..Default::default()
        };
        let mut monitor = Monitor::fixed(Default::default());
        monitor.show(Instant::now(), full());
        let (_, past) = &monitor.history[0];
        assert_eq!((past.cpu, past.procs.len(), past.history.since, past.power_trends.len()), (5., 0, 0, 0));
        let now = monitor.snapshot();
        assert_eq!((now.cpu, now.procs.len(), now.history.since, now.power_trends.len()), (5., 1, 1, 1));
    }

    #[test]
    fn a_minimized_window_is_sampled_less_often() {
        let s = Duration::from_secs;
        assert_eq!(pace(Some(s(1)), false, Some(s(30))), Some(s(1)));
        assert_eq!(pace(Some(s(1)), true, Some(s(30))), Some(s(30)));
        assert_eq!(pace(Some(s(1)), true, None), Some(s(1)));
        assert_eq!(pace(None, true, Some(s(30))), None, "paused stays paused");
    }

    #[test]
    fn charts_hold_still_when_paused_or_late() {
        let newest = Instant::now() + Duration::from_secs(100);
        let later = newest + Duration::from_secs(30);
        assert_eq!(playhead(later, newest, None), newest);
        assert_eq!(playhead(later, newest, Some(Duration::from_secs(1))), newest);
    }
}

#[cfg(test)]
impl Monitor {
    /// Shows `snapshot` and never samples the system.
    pub fn fixed(snapshot: Snapshot) -> Self {
        Self {
            access: Access::Limited,
            wants_full: false,
            snapshot: Arc::new(snapshot),
            history: VecDeque::new(),
            interval: Some(Duration::from_secs(1)),
            away: false,
            minimized: None,
            held: None,
            waiting: Vec::new(),
            sampler: Default::default(),
            task: None,
            usage: UsageHistory(Arc::new(Mutex::new((PathBuf::new(), None)))),
            desktop: Desktop::unknown(),
        }
    }
}
