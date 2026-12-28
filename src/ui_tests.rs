//! Drives the real window with fixed data: input, selection and confirmation.

use crate::{
    monitor::Monitor,
    rows::RowId,
    sampler::Proc,
    settings::Settings,
    shell::{self, Page, Shell},
    testing::{proc, snapshot},
};
use gpui_kit::{
    AppContext as _, Entity, Focusable as _, Modifiers, TestAppContext, VisualTestContext,
    component::WindowExt as _,
};

struct Setup {
    shell: Entity<Shell>,
    monitor: Entity<Monitor>,
}

fn procs() -> Vec<Proc> {
    // PIDs far above the kernel's limit: a bug here can't signal anything real.
    let mut v = vec![
        proc(900_000_010, "alpha", "Alpha"),
        proc(900_000_020, "beta", "Beta"),
        proc(900_000_030, "gamma", "Gamma"),
    ];
    v[0].cpu = 30.;
    v[1].cpu = 20.;
    v[2].cpu = 10.;
    v
}

fn open(cx: &mut TestAppContext) -> (Setup, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::init(cx);
        shell::bind_keys(cx);
    });
    let mut monitor = None;
    let (root, cx) = cx.add_window_view(|window, cx| {
        let m = cx.new(|_| Monitor::fixed(snapshot(procs())));
        monitor = Some(m.clone());
        let shell = cx.new(|cx| Shell::new(Settings::default(), m, window, cx));
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let shell = root.read_with(cx, |root, _| root.view().clone().downcast::<Shell>().unwrap());
    let setup = Setup { shell, monitor: monitor.unwrap() };
    draw(cx);
    (setup, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn select(setup: &Setup, name: &str, cx: &mut VisualTestContext) {
    let page = setup.shell.read_with(cx, |s, _| s.table(Page::Processes).unwrap());
    cx.update(|window, cx| {
        let ix = page.read(cx).row_names(cx).iter().position(|n| n == name).unwrap();
        let table = page.read(cx).table().clone();
        table.update(cx, |t, cx| {
            t.set_selected_row(ix, cx);
            t.focus_handle(cx).focus(window, cx);
        });
    });
    draw(cx);
}

fn selected(setup: &Setup, cx: &mut VisualTestContext) -> Option<RowId> {
    setup.shell.read_with(cx, |s, cx| s.table(Page::Processes).unwrap().read(cx).selected_id(cx))
}

fn dialog_open(cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| window.has_active_dialog(cx))
}

#[gpui_kit::test]
fn selection_follows_its_row(cx: &mut TestAppContext) {
    let (setup, cx) = open(cx);
    select(&setup, "Beta", cx);
    let beta = Some(RowId::Group("Beta".into()));
    assert_eq!(selected(&setup, cx), beta);

    let page = setup.shell.read_with(cx, |s, _| s.table(Page::Processes).unwrap());
    page.update(cx, |p, cx| p.sort_by(3, false, cx));
    draw(cx);
    assert_eq!(selected(&setup, cx), beta);

    // The next sample puts Beta last.
    setup.monitor.update(cx, |m, cx| {
        let mut p = procs();
        p[1].cpu = 90.;
        m.push(snapshot(p), cx);
    });
    draw(cx);
    assert_eq!(selected(&setup, cx), beta);
    page.read_with(cx, |p, cx| {
        let ix = p.table().read(cx).selected_row().unwrap();
        assert_eq!((ix, p.row_names(cx)[ix].as_str()), (3, "Beta"));
    });

    // Beta ends: nothing else may take over its selection.
    setup.monitor.update(cx, |m, cx| {
        let mut p = procs();
        p.remove(1);
        m.push(snapshot(p), cx);
    });
    draw(cx);
    assert_eq!(selected(&setup, cx), None);
}

/// A critical target asks first, so an open dialog shows that Delete got through.
fn make_critical(setup: &Setup, cx: &mut VisualTestContext) {
    setup.monitor.update(cx, |m, cx| {
        let mut p = procs();
        for p in &mut p {
            let mut group = (*p.group).clone();
            group.critical = true;
            p.group = group.into();
        }
        m.push(snapshot(p), cx);
    });
    draw(cx);
}

#[gpui_kit::test]
fn delete_ends_tasks_only_from_the_table(cx: &mut TestAppContext) {
    let (setup, cx) = open(cx);
    make_critical(&setup, cx);
    select(&setup, "Beta", cx);

    cx.simulate_keystrokes("ctrl-f");
    draw(cx);
    cx.simulate_keystrokes("a delete backspace delete");
    draw(cx);
    assert!(!dialog_open(cx), "Delete in the search box must not end a task");

    select(&setup, "Beta", cx);
    cx.simulate_keystrokes("delete");
    draw(cx);
    assert!(dialog_open(cx));
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(!dialog_open(cx));
}

#[gpui_kit::test]
fn search_filters_rows(cx: &mut TestAppContext) {
    let (setup, cx) = open(cx);
    cx.simulate_keystrokes("ctrl-f");
    draw(cx);
    cx.simulate_input("gam");
    draw(cx);
    setup.shell.read_with(cx, |s, cx| {
        assert_eq!(s.table(Page::Processes).unwrap().read(cx).row_names(cx), ["Apps", "Gamma"]);
    });
}

#[gpui_kit::test]
fn shortcuts_work_after_leaving_a_focused_table(cx: &mut TestAppContext) {
    let (setup, cx) = open(cx);
    select(&setup, "Beta", cx);
    cx.update(|window, cx| {
        setup.shell.update(cx, |s, cx| s.show(Page::Details, window, cx));
    });
    draw(cx);
    cx.simulate_keystrokes("ctrl-f");
    draw(cx);
    cx.simulate_input("gam");
    draw(cx);
    setup.shell.read_with(cx, |s, cx| {
        assert_eq!(s.table(Page::Details).unwrap().read(cx).row_names(cx), ["gamma"]);
    });
}

#[gpui_kit::test]
fn columns_come_back_and_a_hidden_one_stops_sorting(cx: &mut TestAppContext) {
    let (setup, cx) = open(cx);
    let file = std::env::temp_dir().join(format!("task-manager-ui-{}/c.json", std::process::id()));
    let page = setup.shell.read_with(cx, |s, _| s.table(Page::Processes).unwrap());
    setup.shell.update(cx, |s, cx| s.remember_columns(&file, cx));
    page.update(cx, |p, cx| {
        p.sort_by(3, false, cx);
        p.change_columns(cx, |l| l.move_shown(3, 1));
    });
    draw(cx);
    assert_eq!(page.read_with(cx, |p, cx| p.table().read(cx).headers(cx).len()), 8, "some start hidden");
    let first = |cx: &mut VisualTestContext| page.read_with(cx, |p, cx| p.row_names(cx)[1].clone());
    let headers = |cx: &mut VisualTestContext| page.read_with(cx, |p, cx| p.table().read(cx).headers(cx));
    assert_eq!((first(cx).as_str(), &headers(cx)[..3]), ("Gamma", &["Name", "CPU", "PID"].map(String::from)[..]));

    page.update(cx, |p, cx| p.change_columns(cx, |l| l.set_shown(3, false)));
    draw(cx);
    assert_eq!((first(cx).as_str(), headers(cx).len()), ("Alpha", 7));

    page.update(cx, |p, cx| p.change_columns(cx, |l| *l = crate::columns::Layout::new(Page::Processes)));
    assert_eq!(headers(cx).len(), 8);
    page.update(cx, |p, cx| p.change_columns(cx, |l| l.set_shown(1, false)));
    page.update(cx, |p, cx| p.remember_columns(&file, cx));
    draw(cx);
    assert_eq!(headers(cx)[1], "Status");
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

fn page(setup: &Setup, cx: &mut VisualTestContext) -> Page {
    setup.shell.read_with(cx, |s, _| s.page())
}

#[gpui_kit::test]
fn ctrl_tab_turns_pages_and_alt_commands_work_everywhere(cx: &mut TestAppContext) {
    let (setup, cx) = open(cx);
    make_critical(&setup, cx);
    select(&setup, "Beta", cx);
    cx.simulate_keystrokes("ctrl-tab");
    draw(cx);
    assert_eq!(page(&setup, cx), Page::Performance);
    cx.simulate_keystrokes("ctrl-shift-tab ctrl-shift-tab");
    draw(cx);
    assert_eq!(page(&setup, cx), Page::Settings, "around the start");
    cx.simulate_keystrokes("ctrl-tab ctrl-f ctrl-tab ctrl-shift-tab");
    draw(cx);
    assert_eq!(page(&setup, cx), Page::Processes, "also from the search box");

    // All three are critical, so both commands ask.
    for keys in ["alt-e", "alt-v"] {
        select(&setup, "Beta", cx);
        cx.simulate_keystrokes("ctrl-f");
        draw(cx);
        cx.simulate_keystrokes(keys);
        draw(cx);
        assert!(dialog_open(cx), "{keys}");
        cx.simulate_keystrokes("ctrl-tab");
        draw(cx);
        assert_eq!(page(&setup, cx), Page::Processes, "nothing moves behind a dialog");
        cx.simulate_keystrokes("escape");
        draw(cx);
    }
}

#[gpui_kit::test]
fn figures_hold_still_while_ctrl_is_down(cx: &mut TestAppContext) {
    let (setup, cx) = open(cx);
    let sample = |cpu: f32, cx: &mut VisualTestContext| {
        setup.monitor.update(cx, |m, cx| {
            let mut s = snapshot(procs());
            s.cpu = cpu;
            s.history = std::sync::Arc::new(crate::history::Usage { since: cpu as u64, apps: Vec::new() });
            m.push(s, cx);
        });
        draw(cx);
    };
    let cpu = |cx: &mut VisualTestContext| setup.monitor.read_with(cx, |m, _| m.snapshot().cpu);
    let samples = |cx: &mut VisualTestContext| {
        setup.monitor.read_with(cx, |m, _| m.series(std::time::Instant::now(), |s| s.cpu as f64).len())
    };
    cx.update(|window, _| window.activate_window());
    draw(cx);
    sample(1., cx);

    cx.simulate_modifiers_change(Modifiers::control());
    sample(2., cx);
    sample(3., cx);
    assert_eq!((cpu(cx), samples(cx)), (1., 1));
    cx.simulate_modifiers_change(Modifiers::none());
    draw(cx);
    assert_eq!((cpu(cx), samples(cx)), (3., 3), "nothing is missing afterwards");
    assert_eq!(setup.monitor.read_with(cx, |m, _| m.snapshot().procs.len()), 3);
    // Also what the earlier waiting samples had to give up.
    assert_eq!(setup.monitor.read_with(cx, |m, _| m.snapshot().history.since), 3);

    // The dialog that Ctrl+N opens has the focus when Ctrl is let go.
    cx.simulate_modifiers_change(Modifiers::control());
    cx.simulate_keystrokes("ctrl-n");
    draw(cx);
    assert!(dialog_open(cx));
    cx.simulate_modifiers_change(Modifiers::none());
    sample(4., cx);
    assert_eq!(cpu(cx), 4.);
    cx.simulate_keystrokes("escape");
    draw(cx);

    // Another window never tells that the key was let go.
    cx.simulate_modifiers_change(Modifiers::control());
    sample(5., cx);
    assert_eq!(cpu(cx), 4.);
    cx.deactivate_window();
    draw(cx);
    assert_eq!(cpu(cx), 5.);
}
