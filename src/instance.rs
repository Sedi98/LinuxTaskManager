//! One window at a time: a second launch asks the first to come forward, then ends.

use crate::{settings, windows::Desktop};
use gpui_kit::{App, Window};
use raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle, RawWindowHandle};
use std::{
    fs,
    hash::{DefaultHasher, Hash as _, Hasher as _},
    io::{self, BufRead as _, BufReader, Write as _},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};
use wayland_client::{
    Connection, Dispatch, Proxy as _, QueueHandle,
    backend::{Backend, ObjectId},
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry, wl_surface::WlSurface},
};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::{self, XdgActivationV1};

/// Another launch wants the window. It waits for the answer.
struct Request {
    /// The launcher's permission to take the focus, which Wayland requires.
    token: Option<String>,
    shown: mpsc::Sender<()>,
}

pub enum Launch {
    /// Another window took over; this process has nothing left to do.
    HandedOver,
    First(Option<Requests>),
}

pub struct Requests(async_channel::Receiver<Request>);

/// Call this before the application starts: that takes the launcher's token away.
pub fn launch() -> Launch {
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    match socket() {
        Some(path) => launch_at(&path, &token, Duration::from_secs(5)),
        None => Launch::First(None),
    }
}

/// One per settings folder, inside a directory only this user can open.
fn socket() -> Option<PathBuf> {
    let mut hash = DefaultHasher::new();
    settings::dir().hash(&mut hash);
    let run = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty())?;
    Some(Path::new(&run).join(format!("task-manager-{:016x}.sock", hash.finish())))
}

fn launch_at(path: &Path, token: &str, patience: Duration) -> Launch {
    match UnixStream::connect(path) {
        Ok(stream) => match ask(stream, token, patience) {
            Ok(()) => return Launch::HandedOver,
            // It hangs or is just closing. A window that works matters more than a single one.
            Err(_) => return Launch::First(None),
        },
        // Left behind by a process that is gone.
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
            fs::remove_file(path).ok();
        }
        Err(_) => {}
    }
    Launch::First(UnixListener::bind(path).ok().map(listen))
}

fn ask(mut stream: UnixStream, token: &str, patience: Duration) -> io::Result<()> {
    stream.set_read_timeout(Some(patience))?;
    writeln!(stream, "{token}")?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    if answer == "shown\n" { Ok(()) } else { Err(io::ErrorKind::UnexpectedEof.into()) }
}

fn listen(listener: UnixListener) -> Requests {
    let (requests, received) = async_channel::unbounded();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            stream.set_read_timeout(Some(Duration::from_secs(1))).ok();
            let mut token = String::new();
            if BufReader::new(&stream).read_line(&mut token).is_err() {
                continue;
            }
            let token = Some(token.trim().to_string()).filter(|t| !t.is_empty());
            let (shown, done) = mpsc::channel();
            if requests.send_blocking(Request { token, shown }).is_err() {
                return;
            }
            if done.recv_timeout(Duration::from_secs(5)).is_ok() {
                (&stream).write_all(b"shown\n").ok();
            }
        }
    });
    Requests(received)
}

impl Requests {
    /// Brings `window` forward whenever another launch asks for it.
    pub fn serve(self, desktop: Desktop, window: &mut Window, cx: &mut App) {
        window
            .spawn(cx, async move |cx| {
                while let Ok(request) = self.0.recv().await {
                    if cx.update(|window, _| come_forward(window, &desktop, request.token)).is_err() {
                        return;
                    }
                    request.shown.send(()).ok();
                }
            })
            .detach();
    }
}

/// Brings the window to the front, also when it is minimized or hidden. `token` is the launcher's.
pub fn come_forward(window: &Window, desktop: &Desktop, token: Option<String>) {
    let raised = token.is_some_and(|t| activate(window, t).is_some());
    // On Wayland, GPUI's own way often only asks for attention.
    if !desktop.show() && !raised {
        window.activate_window();
    }
}

/// Uses the launcher's token on Wayland. GPUI can only use one for a new window.
fn activate(window: &Window, token: String) -> Option<()> {
    let RawWindowHandle::Wayland(surface) =
        raw_window_handle::HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: both pointers belong to the open window, which outlives this call, and a
    // foreign display is not closed when the backend is dropped.
    let (connection, surface) = unsafe {
        let backend = Backend::from_foreign_display(display.display.as_ptr().cast());
        let id = ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()).ok()?;
        let connection = Connection::from_backend(backend);
        let surface = WlSurface::from_id(&connection, id).ok()?;
        (connection, surface)
    };
    let (globals, queue) = registry_queue_init::<Events>(&connection).ok()?;
    let activation: XdgActivationV1 = globals.bind(&queue.handle(), 1..=1, ()).ok()?;
    activation.activate(token, &surface);
    activation.destroy();
    connection.flush().ok()
}

/// Nothing here needs an answer from the compositor.
struct Events;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Events {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgActivationV1, ()> for Events {
    fn event(
        _: &mut Self,
        _: &XdgActivationV1,
        _: xdg_activation_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_launch_hands_over_unless_the_first_hangs() {
        let path = std::env::temp_dir().join(format!("task-manager-test-{}.sock", std::process::id()));
        let wait = Duration::from_millis(300);
        // A socket nobody listens on any more must not stop a launch.
        drop(UnixListener::bind(&path).unwrap());
        // A process another test is just starting can hold a copy of it for a moment.
        while UnixStream::connect(&path).is_ok() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let Launch::First(Some(first)) = launch_at(&path, "", wait) else { panic!("not first") };

        let answer = std::thread::spawn(move || {
            let request = first.0.recv_blocking().unwrap();
            request.shown.send(()).unwrap();
            (request.token, first)
        });
        assert!(matches!(launch_at(&path, "abc", wait), Launch::HandedOver));
        let (token, _first) = answer.join().unwrap();
        assert_eq!(token.as_deref(), Some("abc"));

        // Nobody answers this time.
        assert!(matches!(launch_at(&path, "", wait), Launch::First(None)));
        fs::remove_file(path).unwrap();
    }
}
