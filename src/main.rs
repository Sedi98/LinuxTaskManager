mod admin;
mod affinity;
mod apps;
mod chart;
mod columns;
mod commands;
mod desktop;
mod devices;
mod dump;
mod format;
mod gpu;
mod history;
mod install;
mod instance;
mod lang;
mod message;
mod monitor;
mod network;
mod new_task;
mod nvidia;
mod ops;
mod packages;
mod performance;
mod power;
mod properties;
mod resources;
mod rows;
mod sampler;
mod sessions;
mod settings;
mod shell;
mod shortcut;
mod startup;
mod table_page;
mod tray;
mod ui;
mod updates;
mod waits;
mod windows;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod ui_tests;

use gpui_kit::{component::TitleBar, *};

fn main() {
    // glibc gives threads that allocate at once pools of their own, and each keeps what it freed.
    // Two are plenty for the little this program does at once.
    #[cfg(target_env = "gnu")]
    // SAFETY: only sets a number, before any other thread exists.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
    if std::env::args().nth(1).as_deref() == Some(admin::HELPER) {
        // An error here means the window is gone, and so is the reason to run.
        admin::run_helper().ok();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some(startup::MEASURE) {
        if let Err(e) = startup::measure(std::env::args().nth(2).as_deref()) {
            eprintln!("Couldn’t save what startup apps used: {e}");
        }
        return;
    }
    let requests = match instance::launch() {
        instance::Launch::HandedOver => return,
        instance::Launch::First(requests) => requests,
    };
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        ui::init(cx);
        shell::bind_keys(cx);
        let settings = settings::Settings::load();
        lang::extend_components();
        lang::set(settings.language);
        ui::use_fonts(cx);
        let (width, height) = settings.size;
        let bounds = Bounds::centered(None, size(px(width as f32), px(height as f32)), cx);
        let options = WindowOptions {
            window_bounds: Some(if settings.maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            }),
            window_min_size: Some(size(px(settings::MIN_SIZE.0 as f32), px(settings::MIN_SIZE.1 as f32))),
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("task-manager".into()),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title(lang::tr("Task Manager"));
            // The small window of Performance doesn't stay alone.
            let main = window.window_handle().window_id();
            cx.on_window_closed(move |cx, closed| {
                if closed == main {
                    cx.quit();
                }
            })
            .detach();
            let desktop = windows::Desktop::follow(settings.always_on_top);
            let monitor = cx.new(|cx| monitor::Monitor::new(settings.interval, history::file(), desktop.clone(), cx));
            if let Some(requests) = requests {
                requests.serve(desktop.clone(), window, cx);
            }
            cx.new(|cx| {
                let mut shell = shell::Shell::new(settings, monitor, window, cx);
                shell.remember_window(window, cx);
                shell.remember_columns(&columns::file(), cx);
                shell.follow_tray(tray::Tray::new(), window, cx);
                updates::check(window, cx);
                shell
            })
        })
        .detach_and_log_err(cx);
    });
}
