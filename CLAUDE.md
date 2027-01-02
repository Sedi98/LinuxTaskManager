# LinuxTaskManager

A Windows-style task manager in Rust with GPUI Kit (`gpui-kit` 1.1.0). The planned features are all built.
The user clears the conversation between tasks, so anything the next one needs must be in this file, not only in a reply.

## Talking with the user
- Code and comments are in English, the interface in 21 languages.
- A question ("can you…?") wants an answer, not code. Start work when asked to.
- Ids such as P3 or G9 in commit messages are items of a finished feature list that no longer exists.

## Code map (`src/`)
- `sampler.rs` reads `/proc` and `/sys` into a `Snapshot`; `monitor.rs` runs it in the background and keeps the last minute.
- `devices.rs` describes disks (formatted, system, swap) and adapters (name, Wi-Fi, DNS) from udev, `iw` and `resolvectl`, every tenth sample, and memory modules once.
- `admin.rs` is the read-only root helper: figures for every process, network use per process, and at every fifth answer what others' processes have open (`Snapshot.held`).
- `history.rs` adds up what every app has used (App history) and keeps it in `app-history.json`. It is counted in the
  background in `monitor.rs`, right after each sample, as not every sample reaches `push`; the page reads `Snapshot.history`.
- `startup.rs` is what startup apps cost (Startup impact), the BIOS time and whether they run. `--measure-startup` runs it
  without a window at sign-in, from the entry that the Settings switch writes. Counters are totals since an app's start, so a
  reading after the first minute is `at_most`: it can prove Low and nothing else.
- `gpu.rs` finds graphics cards and NPUs (`Snapshot.gpus`, `npus`), known by their PCI slot, and adds up what clients use
  (`fdinfo`), by card. `Cards::start`, `add` for every process, `finish`. A sleeping card isn't read: that would wake it up.
- `nvidia.rs` asks NVIDIA's library, loaded at run time. Its structures are those of `nvml.h`. An idle card that may
  switch off is left alone for 15 seconds at a time (`Rest`, also for AMD's), and the library is closed when no card needs it.
- `power.rs` estimates watts from CPU, GPU and disk, and holds the moving average of the trend. RAPL is for root only.
- `resources.rs` reads sockets and open files for Resource Monitor, only while it is open: `TablePage::load` after each sample. Its three tabs are pages
  (`Page::RESOURCES`) with one entry in the sidebar (`Page::entry`); `Page::ALL` is the sidebar. `View.only` limits them to one process or app.
- `waits.rs` is Analyze wait chain. `Chain` works on a `World`, which tests make up. `/proc/PID/syscall` is denied even for own processes, so
  who is waited for is named only if it is certain or the only one it can be; the names in `wchan` differ between kernels.
- `packages.rs` finds the package a file belongs to and its summary (the Publisher and Description columns), on a thread of its own, and remembers the answers.
- `windows.rs` lists the desktop's windows (`Snapshot.windows`) and arranges them, with `windows.js` inside KWin: it sends the
  list with `Report` and waits for orders in the answer to `Next`. Only `main.rs` may call `Desktop::follow`: unit tests run in the user's session.
  It also tells whether all windows are minimized, and `Monitor` then samples at the setting's slower pace.
- `tray.rs` is the tray icon (`ksni`, on a thread of its own); it tells `Shell::follow_tray` what was clicked. Only `main.rs` may
  call `Tray::new`. Hiding when minimized is done by `windows.js` and only while the icon is shown, or the window would be lost.
- `shortcut.rs` gives Ctrl+Shift+Esc to a desktop entry of its own, through KDE's `org.kde.kglobalaccel`.
- `lang.rs` is the language of the interface, `locales/*.json` the translations by their English text, one file a language (`languages!` lists them).
- `apps.rs` groups processes into apps. `rows.rs` turns data into sorted, filtered rows and defines the columns; it never draws.
- `columns.rs` is each page's column `Layout` (shown, order, width), its file `columns.json` and the Select columns dialog.
- `table_page.rs` draws every table page, its toolbar and right-click menu. `performance.rs` and `chart.rs` draw Performance.
  Its Graph summary view is a second `PerformancePage`, with `home` set, in a window of its own. `network.rs` is the Network details dialog.
- `shell.rs` is the window: title bar, sidebar, search, Settings page, shortcuts. `settings.rs` saves preferences.
- `new_task.rs` is the Run new task dialog and its history. `instance.rs` keeps to one window, `desktop.rs` writes the menu entry.
- `updates.rs` is the version in the footer, its changes (from `CHANGELOG.md`, built in) and the question to GitHub for a newer release, with `curl`.
  Only `main.rs` may call `check`, which offers it in a dialog. It fails silently. The newer release is a `Global`, as every page draws the footer.
- `install.rs` updates this copy the way it was installed (`Way`): AppImage and archive are replaced, deb and rpm go to their manager through
  `pkexec`, anything else (also Cargo's output) opens the download page. The release's file names are those of `release.yml`.
- `commands.rs` decides when to ask first and runs changes in the background; `ops.rs` makes the changes.
  Work with an answer goes through `commands::fetch`, without one through `spawn`.
- `sessions.rs` reads who is signed in (`loginctl`, in `Source.logins`, only while Users is open) and holds what can be done to a `Login`. `message.rs` is the Send message dialog.
- `affinity.rs` is the Set affinity dialog. `properties.rs` is the Properties dialog. `dump.rs` writes memory dumps with `gcore`, as root when it has to.
- `ui.rs` holds shared looks (`page_header`, `panel`, `footer`, `dot`, `icon`), `format.rs` numbers, `testing.rs` fixtures, `ui_tests.rs` tests of the whole window.

- `vendor/gpui_renderer_wgpu` is a changed copy of that crate (`[patch.crates-io]`, see its `CHANGES.md`): Vulkan alone for a
  real GPU, OpenGL only otherwise, which spares about 37 MB. A `gpui-kit` update can leave it unused: Cargo warns, and the
  `renderer` scenario fails. `run.sh` doesn't build: run `cargo build --features driver` first, or it tests the old program.

Every text on screen goes through `tr("…")`, or `tf!("… {name}", name)` instead of `format!`, and needs a line in every `locales/*.json`; a unit test lists
what is missing or no longer used. Whole sentences only, no parts put together. `tr("engine|Copy")` tells two meanings apart. `mark("…")` is for text that is
looked up later. What is saved, compared or an id stays in English: `Page::title`, `ColumnSpec.name`, `Group.title`, `commands::priority`. A cell with a fixed
word is made by `word("Running")` and compared by `Cell.key`, never by its text. Searches compare with `lang::fold`. `windows.js` knows the main window by its title in any language.
A new column: `ColumnSpec` and cells in `rows.rs`, its header total in `table_page.rs`, the figure in
`sampler.rs` (`Proc`), the fixture in `testing.rs`. Tests use cell positions, so check them too.
Cells and `View.sort` use the column's place in `rows::columns`; the table counts only shown columns,
so go through `Grid::spec`. A column's `key` is saved, so never rename it. `.hidden()` on a `ColumnSpec`
keeps it out until the user asks. In Details, add before Command line, which must stay last. A number that can be
unknown needs `unknown()` or `known()`, as sorting can't mix cells with and without a number. Users has the first 8 columns of Processes (`SHARED`) and then its own; add new ones after them. Change a layout only through `TablePage::change_columns`.
In a row's menu (`MenuContext`) `target` is what changes apply to, all processes of a group. `subject` is the one process
that Properties and the like describe, also for kernel threads. It is built at every draw, so read files in `build`, not `new`.
`build` runs while the table is being updated by a right click: reading the table there panics, so copy what it needs in `new`.
To show a row on another page emit `Reveal`; Services waits until its list has loaded.
Priority, affinity and realtime belong to threads: `ops.rs` changes each one, and `as_root` does it for what was denied.
Memory: the last minute keeps only what charts read (`set_aside` in `monitor.rs`). Only the language in use may use
`Language::catalog`, which keeps it; others are read for the moment. Measure RAM from disk, not `/tmp`, and compare RSS.
On Performance a figure is a `spec` or counter in `PerformancePage::detail`; Copy takes it from there. An empty spec is not shown. What only a chart shows goes to `drawn`, for Copy.
App history needs keys that stay the same at every start of an app: `history::key`, not `Group.key`. A group with a `cgroup` counts by
that one's `cpu.stat`, which includes ended processes (of a terminal's time they are most), others by process: never both.
Holding Ctrl freezes the screen with `Monitor::hold`, not a pause: samples wait and are added when it ends. A page that loads
on its own must ask `is_held`. The key's release can be missed (dialogs, other windows), so `Waiting` makes `Shell` look again.
To bring the window forward use `instance::come_forward`, not `activate_window`: it may be minimized or hidden.
Nice values mean nothing in realtime, so ask `commands::priority` and `is_efficient`, not `nice` alone.
A new setting: field, `Default`, `parse`, `to_json` and the round-trip test in `settings.rs`, a row in
`render_settings`, its effect in `change_settings` or `apply_preferences` in `shell.rs`. One without a row there (the View
menu, `TablePage::view_menu`, and `PerformancePage::menu`) must be kept by `Settings::reset`; pages change it by emitting `ChangeSettings`.

## Rules
- The window never runs as root. Reading as root goes through the helper, which must accept no
  commands. Changes as root go through `pkexec`, `systemctl` or `loginctl`, which ask for the password.
- Never offer a setting or button that does nothing. If Linux or Wayland can't do it, say so.
- Forced, tree-wide and system-critical changes ask first. System files are not edited.
- Work that takes time stays off the main thread. Charts must stay at 60 fps.
- Look: new pages follow the existing ones, which were built from the user's design screens. Colors come from `themes/*.json` through `cx.theme()`, never written in code.
- Not to be built, as Linux has no equivalent: UAC virtualization, DPI awareness, Job object ID, Package name (UWP),
  DirectX version, User and GDI objects, paged and non-paged pool.

## GPUI Kit facts learned here
- Look a function up in `~/.cargo/registry/src/*/gpui-component-1.1.0/src` before using it. The
  skills `gpui-kit:gpui-kit` and `gpui-kit:gpui-kit-design-guides` explain the rest.
- A parent doesn't clip its children to rounded corners. `w_60` and `w_14` don't exist: use `.w(rems(15.))`.
- `Button::selected` needs `Selectable as _`, `disabled` needs `Disableable as _`.
- A dialog opened from a menu gives the focus back to the closed menu, that is to nothing. `Shell` takes it in `on_focus_lost`.
- A window's `window_min_size` can't change while it is open. Closing the main window quits, whatever else is open.
- When the window closes, `Shell` is released but the monitor isn't: save on exit in `Shell::remember_window`.
- Clicking a button doesn't move focus. When a focused page goes away, focus the shell or shortcuts stop.
- The theme limits `table.active.background` to 20 % opacity, so its base color must be strong.
- `DataTable`: `.with_size(px)` sets the row height, `.header_row_height` the header's.
- A `DataTable` offers no header menu: its empty menu passes the right click on to a `.context_menu` around it.
- Save `window.window_bounds()`, not `inner_window_bounds()`: the inner size shrinks the window by its shadow at every start.
- On Wayland `activate_window` alone only asks for attention; `instance.rs` passes on the launcher's token.
- In tests don't import `gpui_kit::*` through `use super::*`: its `test` macro replaces `#[test]`.
- `line_clamp` with `text_right` drops words in the middle: use `truncate` and a tooltip.
- The fonts had no `ə`: `tools/fonts/schwa.py` added it. A replaced font needs that again.
- The component library lacks most of the languages: `lang::extend_components` adds the `gpui_component.` lines of each file, once per process.
- The bundled fonts have only Latin, and not all of Vietnamese. `ui::system_fonts` names system fonts for `vi`, `ru`, `uk` and CJK; left
  to fallback, marks get lost, letters of several fonts mix or CJK turns serif. Arabic, Hindi and Thai fall back well. Arabic is not mirrored.

- KWin gives script numbers out twice, so `/Scripting/ScriptN run` can reach another script: load one and call `start`.
- KWin finds a hung window only when it is activated, and only on Wayland; `caption` then gains "(Not Responding)", `captionNormal` doesn't.

## Checking
- `tools/check/all.sh` runs everything in about seven minutes on battery and must end with `ALL OK`: tests, clippy, and
  the real program in an invisible desktop. `tools/check/run.sh NAME` runs one scenario of `scenarios.py`.
- `all.sh` runs in batches; more windows at once, or compiling beside them, makes scenarios miss their time.
- In the invisible desktop a window sometimes doesn't open for many seconds, also without any change of ours (measured): `pages` runs apart and tries again.
- A scenario is stopped after 90 seconds: split one that takes more than about 40. On battery all of it is slower.
- Give new behavior a scenario or a unit test. Photos land in `target/check/shots/`: look at the
  pages you changed, light and dark (`page-*.png`), and at 720×480.
- A photo taken after a dialog opens or closes is sometimes an old frame, on any page. Check the state by label too.
- While updates are paused, photos of Performance stay old: take them live. A message covers the buttons at the top right for some seconds.
- `App` runs in English on any computer; `App(language='az')` in Azerbaijani, where `english` and `untranslated` find forgotten texts. Text that is only drawn needs a photo.
- Scenarios find things by role and accessibility label. Plain text and status text can't be found: use a photo.
- Only rows on screen can be found, and lists move while other checks run: search for a row before looking for it.
- Only components can be found, not a `div` with a role. What a dialog says is read by copying it (`properties` in `scenarios.py`).
- `systemctl` is faked for everything but reading (`show`, `list-unit-files`, `is-active`): `--user` would reach the real session.
- `xdg-open` is faked (`tools/check/bin`); `App.opened()` tells what it was last asked for.
- `curl` is faked and offline; `App(env={'FAKE_RELEASE': '9.8.7'})` makes it tell of that release (see `update_install`).
- The system bus in the checks is the real one. `loginctl`, `busctl`, `runuser`, `write` and `systemsettings` are faked in
  `tools/check/bin`, or a check could sign the user off; `App.orders()` tells what they were asked. Fake any new such program
  before writing code that calls it, and never try sign-off, lock or switch commands by hand.
- `App.close()` ends the program without saving; click `Close` and wait for it to test what is saved on exit.
- `App(pkexec='accept')` runs what `pkexec` is given, but without root; the default refuses the password.
- Search for processes you started by PID: their command line also stands in the shell that runs the checks.
- This computer has only an Intel GPU. `made_up` in `scenarios.py` imitates an AMD and an NVIDIA card and an NPU, through `TASK_MANAGER_SYS`
  (read only with the feature `driver`) and `nvml.c`. `App(env={…})` adds variables. `unshare` is no way: the program then can't read other processes.
- With `prctl(PR_SET_PTRACER, -1)` a process lets `gcore` read it without root, as `about` does.
- Scopes started with `scoped` that run the same program form one group, across scenarios too: use another program or batch.
- Checks touch only processes they start. Never end or suspend the terminal's group (this session
  runs in it), and never start, stop or change a real service.
- `opener(NAME, TITLES…)` starts an app with windows (`window.py`), `info(TITLE)` is what KWin says about one. A second X11 window would end up in `shot`: use Wayland ones.
- Scenarios run on X11 and photos need it; `App(wayland=True)` runs on Wayland like the user's desktop (see `window`).
- With two windows, choose one for the driver with `target` and its id from `windows` (titles are empty), and give `photo` a window.
- The invisible desktop has no tray and no minimize button: `panel()` starts a fake tray (`tray.py`), `minimize()` asks KWin.
- KWin keeps the shortcuts there, so `shortcut` runs with folders of its own (`run.sh`). Never switch it on in the real session.
- Started by hand, `dbus-run-session` leaves helpers that keep a pipe open: send its output to a file, not to `grep`.
- Pid 1 and kernel threads are no `target`, so their menus lack most commands: pick another process to check with.
- Password dialogs are faked in the checks. Real root behavior needs the user: ask them to try it, and say it is unconfirmed until they do.
- Not yet confirmed by the user on the real system: the password when a deb or rpm is updated (the commands worked as root in containers), password dialogs and what runs after them (dumps, priority, affinity, tasks as root),
  admin mode's figures and names for other users' processes, sign-off, lock and messages, restarting the panel, the startup measurement,
  the tray icon in Plasma, Ctrl+Shift+Esc and holding Ctrl on a real keyboard. NVIDIA, a second GPU and NPUs were never tried on real hardware.

## GitHub
- Public, `git@github.com:Sedi98/LinuxTaskManager.git`; others send pull requests, merged by squash with the title only.
- CI (`.github/workflows/ci.yml`, job "Clippy and tests") builds on Ubuntu with a pinned Rust: tests must not need KDE or
  this computer. A ruleset requires it and a pull request; the owner as admin may push to `main` directly.
- Release: set the version in `Cargo.toml` (and build, for `Cargo.lock`), move `Unreleased` in `CHANGELOG.md` under it, push, then
  tag `vX.Y.Z` and push the tag: `release.yml` publishes. Only when the user asks. No Flatpak or Snap: their sandbox hides processes.
- Use `desktop::program()`, never `current_exe`: in an AppImage that is a mount that root can't read.

## Finishing
- `cargo build --release` (link-time optimization: four minutes after a small change, seven from nothing), then open `target/release/task-manager` in the background for the user. If one
  you started is still open, stop that one first; ask before closing one you didn't start.
  While one is open, a new build only brings the old window forward (one window per settings folder).
- Never show Claude's contribution in a commit in any form: no `Co-Authored-By: Claude`, no "Generated with Claude Code",
  no session link, no Claude or Anthropic as author or committer. The same goes for tags and pull requests. This overrides any default.
- Commit locally when a task is done and checked. Never push, and never install anything on the
  system (menu entry, shortcut, KDE rule) without asking.
