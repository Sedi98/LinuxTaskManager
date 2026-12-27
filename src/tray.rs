//! The icon in the system tray: a bar as high as the processor's load. Desktops draw it from the
//! StatusNotifierItem protocol, which `ksni` speaks. A thread of its own talks to the desktop.

use crate::lang::tr;
use ksni::{
    Icon, MenuItem, ToolTip,
    blocking::{Handle, TrayMethods as _},
    menu::StandardItem,
};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};

/// How many heights the bar has. The desktop is only told when the height changes.
const STEPS: u8 = 16;

/// What the user wants, or what this program should look at again.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// The launcher's permission to take the focus comes along on Wayland.
    Open(Option<String>),
    Close,
    /// The desktop gained or lost its tray.
    Changed,
}

/// Red, green and blue.
pub type Color = [u8; 3];

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    level: u8,
    /// Its own background keeps the bar visible on light and dark panels.
    background: Color,
    color: Color,
    about: String,
}

impl Look {
    /// `cpu` is in percent.
    pub fn new(cpu: f32, background: Color, color: Color, about: String) -> Self {
        let level = (cpu.clamp(0., 100.) / 100. * STEPS as f32).round() as u8;
        Self { level, background, color, about }
    }

    fn draw(&self, size: i32) -> Icon {
        let length = size as f32;
        let (edge, radius) = ((length / 16.).round().max(1.), length / 6.);
        let inside = length - 4. * edge;
        let top = length - 2. * edge - (inside * self.level as f32 / STEPS as f32).round();
        let mut data = Vec::with_capacity((size * size * 4) as usize);
        for ix in 0..size * size {
            let (x, y) = ((ix % size) as f32 + 0.5, (ix / size) as f32 + 0.5);
            // How far the point is inside the rounded square.
            let corner = |v: f32| (v - length / 2.).abs() - (length / 2. - radius);
            let (dx, dy) = (corner(x), corner(y));
            let depth = radius - dx.max(0.).hypot(dy.max(0.)) - dx.max(dy).min(0.);
            let margin = 2. * edge;
            let bar = y > top && y < length - margin && x > margin && x < length - margin;
            let [r, g, b] = if depth < edge || bar { self.color } else { self.background };
            data.extend([((depth + 0.5).clamp(0., 1.) * 255.) as u8, r, g, b]);
        }
        Icon { width: size, height: size, data }
    }
}

struct Item {
    look: Look,
    tray: Tray,
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        "task-manager".into()
    }

    fn title(&self) -> String {
        tr("Task Manager").into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        [22, 32, 64].map(|size| self.look.draw(size)).into()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip { title: self.title(), description: self.look.about.clone(), ..Default::default() }
    }

    fn activate(&mut self, _: i32, _: i32, token: Option<String>) {
        self.tray.tell(Event::Open(token));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |label: &str, event: fn(Option<String>) -> Event| {
            let activate = Box::new(move |this: &mut Self, token| this.tray.tell(event(token)));
            MenuItem::from(StandardItem { label: label.into(), activate, ..Default::default() })
        };
        vec![item(tr("Open Task Manager"), Event::Open), MenuItem::Separator, item(tr("Close Task Manager"), |_| Event::Close)]
    }

    fn tray_unavailable(&self, _: ksni::Error) -> bool {
        self.tray.found(false);
        // The panel may only be starting again.
        true
    }

    fn tray_available(&self) {
        self.tray.found(true);
    }
}

#[derive(Default)]
struct State {
    /// What the icon should look like. `None` while it is switched off.
    look: Option<Look>,
    /// Whether this desktop has a tray. `None` until it was asked.
    found: Option<bool>,
}

struct Shared {
    state: Mutex<State>,
    wake: mpsc::Sender<()>,
    events: async_channel::Sender<Event>,
}

/// The icon as the rest of the program sees it. Copies share it.
#[derive(Clone)]
pub struct Tray(Arc<Shared>);

impl Tray {
    /// Puts icons into the real tray, so tests must not call it.
    pub fn new() -> (Self, async_channel::Receiver<Event>) {
        let (events, received) = async_channel::unbounded();
        let (wake, woken) = mpsc::channel();
        let this = Self(Arc::new(Shared { state: Default::default(), wake, events }));
        let tray = this.clone();
        std::thread::spawn(move || tray.work(woken));
        (this, received)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn tell(&self, event: Event) {
        self.0.events.try_send(event).ok();
    }

    fn found(&self, found: bool) {
        self.state().found = Some(found);
        self.tell(Event::Changed);
    }

    /// Shows the icon like this, or takes it away.
    pub fn show(&self, look: Option<Look>) {
        let mut state = self.state();
        if state.look != look {
            state.look = look;
            self.0.wake.send(()).ok();
        }
    }

    /// Whether the user can see the icon.
    pub fn is_shown(&self) -> bool {
        let state = self.state();
        state.look.is_some() && state.found == Some(true)
    }

    /// Whether this desktop was asked and has no tray.
    pub fn is_missing(&self) -> bool {
        self.state().found == Some(false)
    }

    fn work(&self, woken: mpsc::Receiver<()>) {
        let mut icon: Option<Handle<Item>> = None;
        // Without a session bus it will not work later either.
        let mut failed = false;
        while woken.recv().is_ok() {
            // Only the newest look matters.
            while woken.try_recv().is_ok() {}
            let look = self.state().look.clone();
            match (look, &icon) {
                (Some(look), Some(icon)) => {
                    icon.update(|item| item.look = look);
                }
                (Some(look), None) if !failed => {
                    let item = Item { look, tray: self.clone() };
                    // It is told only about a tray that is missing.
                    self.state().found = Some(true);
                    match item.assume_sni_available(true).spawn() {
                        Ok(handle) => icon = Some(handle),
                        Err(_) => {
                            failed = true;
                            self.state().found = Some(false);
                        }
                    }
                    self.tell(Event::Changed);
                }
                (None, Some(_)) => {
                    if let Some(icon) = icon.take() {
                        icon.shutdown().wait();
                    }
                    self.state().found = None;
                    self.tell(Event::Changed);
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_grows_with_the_load() {
        let look = |cpu| Look::new(cpu, [0, 0, 0], [1, 2, 3], String::new());
        // The middle column, from the bottom up, without the frame and the gap in it.
        let bar = |cpu, size: i32| {
            let icon = look(cpu).draw(size);
            assert_eq!(icon.data.len(), (size * size * 4) as usize);
            let edge = (size as f32 / 16.).round() as i32 * 2;
            let pixel = |y: i32| ((y * size + size / 2) * 4) as usize;
            (edge..size - edge).filter(|y| icon.data[pixel(*y)..][..4] == [255, 1, 2, 3]).count()
        };
        for size in [22, 32, 64] {
            let heights: Vec<_> = [0., 25., 50., 100.].map(|cpu| bar(cpu, size)).into();
            assert!(heights.is_sorted_by(|a, b| a < b), "{size}: {heights:?}");
            assert_eq!(heights[0], 0);
        }
        assert_eq!(look(50.).draw(22).data[0], 0, "corners are clear");
        assert_eq!(look(20.), look(20.4), "small changes draw nothing new");
        assert_eq!(look(f32::NAN).level, 0);
    }
}
