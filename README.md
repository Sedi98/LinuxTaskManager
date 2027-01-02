# LinuxTaskManager

[![CI](https://github.com/Sedi98/LinuxTaskManager/actions/workflows/ci.yml/badge.svg)](https://github.com/Sedi98/LinuxTaskManager/actions/workflows/ci.yml)

A Windows-style task manager for Linux, written in Rust with [GPUI Kit](https://gpui-kit.com).

## Install

The [Releases page](https://github.com/Sedi98/LinuxTaskManager/releases) has AppImage, deb, rpm and tar.gz packages
for x64 and ARM64. They need glibc 2.39 or newer (Ubuntu 24.04, Debian 13, Fedora 40 and later).

To build from source, run `cargo run --release`. [CONTRIBUTING.md](CONTRIBUTING.md) lists what you need for that.

## Pages and keys

Pages: Processes, Performance, App history, Resource Monitor, Startup apps, Users, Details, Services, Settings.

| Key | Action |
| --- | --- |
| `Delete` | End the selected task |
| `Space` or double-click | Expand or collapse a group |
| `Ctrl+F` | Search; on Performance and Settings, `Enter` shows the matches in Processes |
| `Ctrl+N` | Run a new task |
| `F5` | Refresh now |
| `Ctrl+Tab`, `Ctrl+Shift+Tab` | Next or previous page |
| `Ctrl`, while held | Figures and rows stand still; nothing is missing from the charts afterwards |
| `Alt+E` | End the selected task, also from the search box |
| `Alt+V` | Efficiency mode for the selected task, on Processes |
| `Ctrl+Shift+Esc` | Open Task Manager from anywhere, once switched on in Settings |

## How it works

- `sampler.rs` reads `/proc` and `/sys`; `apps.rs` groups processes by systemd cgroup.
- `ops.rs` changes the system: signals, priority, systemd units, autostart entries.
- `commands.rs` decides when to ask first and runs every change in the background.
- `sessions.rs` knows who is signed in, and signs off, switches and sends messages.
- `history.rs` adds up what every app has used.
- `startup.rs` finds out what startup apps cost, and `power.rs` estimates how much power programs take.
- `devices.rs` finds out what the disks and network adapters are.
- `resources.rs` reads what programs have open, and `waits.rs` what a process waits for.
- `tray.rs` is the icon in the system tray, and `shortcut.rs` sets Ctrl+Shift+Esc.
- `windows.rs` follows the desktop's windows through a small script inside KWin, `windows.js`.
- `lang.rs` looks up the text of the interface in `locales/`.
- `rows.rs` turns data into table rows; `columns.rs` keeps which columns are shown and how;
  `table_page.rs`, `performance.rs` and `shell.rs` draw.

The window never runs as root. When a change needs it, `pkexec`, `systemctl` or `loginctl` asks for a password.
Startup changes are written to `~/.config/autostart`; system files stay untouched.

## Limits

- Without admin rights, disk and GPU use covers only your own processes and network use is
  hidden: Linux keeps these from other users.
- Network use counts TCP and UDP. A connection that opens and closes between two updates can
  be missed, and traffic inside the computer is not counted.
- GPU figures come from the kernel's per-process statistics, those of NVIDIA's own driver from its library
  (`libnvidia-ml`, part of the driver). It doesn't tell 3D from compute, nor how much of the computer's memory is used.
- Several graphics cards, NVIDIA's driver and NPUs have only been tried with imitated ones, not with real hardware.
- NPUs are shown for the drivers `intel_vpu` and `amdxdna`; others don't tell how busy they are.
- Memory is each process's private part (resident minus shared), so that memory shared between processes isn't
  counted again for each of them.

## Settings

Settings has the start page, update speed, theme and language. It also has switches for always on top, minimize on
use, the tray icon, hiding when minimized, the application menu entry, Ctrl+Shift+Esc, measuring startup apps, admin
rights and listing kernel threads. Two more choose whether ending a task or turning on Efficiency mode asks first.
Changes apply at once. They are kept in `~/.config/task-manager/settings.json`, together with the window's size.

"Show in the application menu" writes `task-manager.desktop` and its icon to `~/.local/share`, and
removes them when switched off. The entry opens the program from where it was when you switched it on.

## Language

21 languages: English, Arabic, Azerbaijani, Chinese (Simplified and Traditional), Dutch, French, German, Hindi,
Indonesian, Italian, Japanese, Korean, Polish, Portuguese (Brazil), Russian, Spanish, Thai, Turkish, Ukrainian and
Vietnamese. "Language" in Settings changes it at once; "Use system setting" goes by `LC_ALL`, `LC_MESSAGES`
or `LANG` and by `LANGUAGE`, and is English for any other language.

Names of programs, descriptions of services and packages, and messages from programs such as `systemctl` are not
translated. Numbers are written the same way in every language. If the application menu entry lacks the name in your
language, switch it off and on again. Arabic keeps the left-to-right layout. No native
speaker has checked the translations other than Azerbaijani, and corrections are welcome.

Arabic, Hindi, Thai, Chinese, Japanese and Korean need fonts of the system that have their letters. Noto (with Noto CJK)
looks best and is also what Russian, Ukrainian and Vietnamese are shown in, where it is installed.

Another language is one more file next to `locales/az.json`, with the English text on the left, and a line in
`languages!` in `src/lang.rs`. A test lists what is missing.

## Columns

Right-click a table's header to show or hide columns, open "Select columns…" or go back to the usual
ones. Drag a header to move its column and its edge to resize it. Name always stays first. Each page
keeps its columns and sorting in `~/.config/task-manager/columns.json`.

On Processes, Type, Publisher, Process name, Command line, GPU engine and the two for power are hidden until you choose them
there. Details has many more. Where Linux keeps a figure from you, the table shows "–"; admin rights fill
in the I/O and GPU ones.

- **Working set**: all memory of the process that is loaded, also what it shares with others. Peak is the
  most so far, and delta the change since the last update. Memory, the usual column, leaves the shared part out.
- **Commit size**: private memory the process may write to, whether it uses it yet or not.
- **I/O reads, writes and bytes**: everything it read and wrote since it started: files, pipes and devices,
  also what came from memory instead of the disk. The Disk column on Processes counts only the disk.
- **Handles**: open files, sockets and the like.
- **Session ID**: the login session it was started from. System services have none.
- **Elevated**: whether it runs as root.
- **Description**: what the package it comes from says about itself. Only `pacman` has been tried.
- **GPU engine**: the part of the GPU it uses most at the moment. Empty while it uses none.
- **Power usage**: an estimate from Very low to Very high. Linux measures power only for the whole processor
  and lets only root read it, so this goes by processor, GPU and disk use. One processor that is always busy
  counts as High. **Power usage trend** is the same over the last minutes.
- **GPU memory**: on a GPU without memory of its own, this is part of the computer's memory.

Publisher is the package a program was installed from, as Linux programs name no publisher. It is asked
from `pacman`, `dpkg` or `rpm`, and read from the path for Flatpak and Snap; only `pacman` has been tried.
It stays empty for programs that no package installed, for containers, and for other users' processes
that don't tell their full path.

## View

The View button on Processes and Users expands or collapses everything, takes away the Apps, Background
and System headings, and shows memory, disk or network as percent:

- Memory: of all memory.
- Disk: an estimate. Linux tells how busy a disk is but not for whom, so that time is divided by how much
  each process reads and writes.
- Network: of the connection's speed. For Wi-Fi this needs the `iw` program; without it the choice is off.

## Windows

On Processes, an app opens to list its windows by title, above its processes. A search finds titles too.

- **Switch to** brings a window to the front, also from another virtual desktop or when it was minimized. On an app's
  row it means the window that was in front last. **Minimize** and **Maximize** are on the window's own row.
- A window has no End task, as that would close the app's other windows too: end the app or its process.
- **Not responding** is what KDE found when it last asked the window, which it does when you turn to it. A frozen window
  that nobody touches still counts as running, and so do frozen programs that use the older X11.
- **Always on top** in Settings keeps Task Manager in front of other windows, except password dialogs.
- **Minimize on use** minimizes Task Manager when you use "Switch to".

All of this needs KDE Plasma 6. Wayland tells programs nothing about each other's windows, so Task Manager loads a small
script into KDE's window manager while it is open. Closing takes it out; after a crash it leaves by itself within seconds.
On other desktops no windows are listed and both settings are off.

## System tray

The icon's bar shows how busy the processor is, and its tooltip adds the memory. A click opens Task Manager; a right
click offers that and closing it. "Show in the system tray" in Settings takes the icon away.

"Hide when minimized" also takes the minimized window out of the taskbar. It needs KDE Plasma 6 and the icon. If the
tray goes away meanwhile, the window returns to the taskbar, so it can't get lost.

## Ctrl+Shift+Esc

"Open with Ctrl+Shift+Esc" in Settings asks KDE to open Task Manager with these keys, also when it isn't running. It writes
`task-manager-shortcut.desktop` to `~/.local/share/applications`, and switching it off removes that. If another program
has the keys, you are told which one and nothing changes. KDE lists the shortcut in System Settings too.
Like the menu entry, it opens the program from where it was when you switched it on.

## Performance

The button with three dots, or a right click on the page, offers:

- **Show logical processors** and **Show kernel times**: a chart for each processor, and a second line for the
  time Linux itself used, interrupts included. The first is on whenever the program starts.
- **Show small graphs**: off, the cards on the left take less room.
- **Graph summary view**: only the chart, in a small window of its own. A double click on a chart opens it too.
  A right click in it chooses another device, and a double click goes back to the page.
- **View network details**: a table of all network adapters, with totals since Linux found each of them.
- **Copy**: the figures on screen as text. For Wi-Fi this includes the network's name and your addresses.

Some figures need explaining; what the system doesn't tell is left out:

- **Memory composition**: Modified is waiting to be written to a disk. Standby holds files read before and
  is given up when programs need it. In use, Modified, Standby and Free add up to all of the memory.
- **Speed, slots and form factor** of memory are what the firmware tells, through udev, so no password is
  needed. Virtual machines often tell nothing. Chips soldered to the main board use no slots.
- **Hardware reserved**: what is installed but not usable. The firmware, the graphics in the processor and
  Linux itself take it while the computer starts.
- **GPU engines**: a chart for each part of the GPU, such as 3D, copy and video. Some drivers name an engine
  only once a program has used it.
- **Dedicated GPU memory** is on the card itself, **shared** is the computer's own. Graphics inside a processor
  have only shared memory. AMD's driver counts all programs, others only those you have access to.
- **Driver version** of the GPU is that of Mesa, which programs draw with, or of NVIDIA's own driver. The kernel's own driver has none
  apart from the version of Linux. A GPU inside a processor has no temperature of its own.
- **Several GPUs** are numbered by where they are connected, and GPU engine then says which one. The GPU column is
  the busiest part of any of them. One that Linux switched off to save power is not woken up; an idle NVIDIA or AMD card
  that may switch off is asked only every 15 seconds, so new work on it can show up that much later.
- **NPU**: a processor for neural networks, with its use, speed and memory. Intel's driver counts all programs,
  AMD's only those you have access to.
- **Base speed**: of the fastest cores, from the processor's driver or the firmware.
- **Formatted**: the size of all file systems on the disk, mounted or not. **Swap** says whether the disk holds
  a swap partition or file; swap kept in memory (zram) is on no disk.
- **Network, connection type, signal and speed** of Wi-Fi come from `iw` and are refreshed every tenth update.
- **DNS name**: the domain the connection adds to short names. It needs systemd-resolved, and most home
  networks have none.

## App history

The processor time and network use of each app since the date at the top. All starts of an app count together,
and it stays in the list after it has ended. The View menu adds background and system processes.

- Linux keeps no such history, so Task Manager counts while it is open. When it opens again, it also adds the
  processor time that programs still running have used meanwhile. What started and ended in between is missing.
- Processor time comes from the app's control group where it has one, so commands that ended in a terminal
  count too. Otherwise a process that ends between two updates loses its last moments.
- **Network** is counted only with admin rights, and shows "–" until then.
- **Metered network** is the part that went through a connection with a data limit. NetworkManager tells which
  one that is, and it is asked every tenth update; without it the column stays "–".
- **Delete usage history** starts again from zero, after asking.

The history is in `~/.config/task-manager/app-history.json`, which only you can read. It is saved every minute and
when the window closes, and keeps the 1,000 most used names.

## Resource Monitor

What programs have open right now, in three lists. "Open Resource Monitor" in the menu of Performance leads here too.
**Connections and files** in the menu of a process or app limits all three to it, until you press "Only …" at the top.

- **Connections**: TCP and UDP connections with both addresses. Those that are only being closed by Linux are left out.
- **Listening ports**: where programs wait for others. "Open to: Network" means that the program accepts other
  computers; a firewall may still keep them out. UDP ports that a program only sends from are listed too.
- **Open files**: files, folders and devices, and whether they were opened to read or write. "(deleted)" is a file that
  is gone from its folder but still takes room until the program closes it.

Without admin rights, connections and ports of other users' programs are listed without the program's name, and their files
not at all. With them, those are looked up at every fifth update. Containers have networks of their own, which aren't listed.
Linux doesn't tell how much is read from or written to a single file.

## Startup apps

- **Startup impact**: what an app took in its first minute after you signed in, with the limits of Windows. High is
  more than a second of processor time or 3 MB on disks, Low at most 300 ms and 300 KB. Disabled apps have None.
- Linux doesn't measure this, and nobody can find it out later. **Measure startup apps** in Settings adds a
  startup entry that runs Task Manager without a window for a minute at each sign-in and writes the result to
  `~/.config/task-manager/startup-impact.json`. It is off at first and shows up in the list like any other.
- Without it, only what an app has used until now is known. If that is little, its impact was Low for certain;
  otherwise the column says "Not measured". An app that has ended may leave only its processor time.
- **Disk I/O** and **CPU at startup** are hidden until you choose them in the header. "≤" marks a total that also
  holds what came after the start.
- **Running now** also counts an app that you started yourself.
- **Last BIOS time**, at the top, is what the firmware took before the boot loader. Not every computer tells.

Measuring needs a desktop that starts these apps through systemd, as KDE does.

## Menu commands

Right-click a row, or select it and press the button with three dots.

- **Restart**, only for the Plasma panel, starts it again. Open windows stay.
- **Search online** opens DuckDuckGo in your browser. Only the name of the program or service is sent.
- **Properties** shows where a program is, its size, package, start time, user, folder and command line.
  For an app with several processes it describes the main one, whose PID the row shows.
- **Create memory dump** writes a process's memory to `/var/tmp`, where the system deletes old files.
  It uses `gcore` from gdb and is off without it. The process pauses meanwhile. The file can hold passwords;
  only you can read it. Most systems let only root read another program's memory, so it asks for the
  password. Root then writes to a private folder only, and Task Manager saves the file as you.
- **Set affinity** (Details) chooses the processors a process may run on, for all its threads. Programs it
  starts later inherit the choice. It is gone when the process ends.
- **Analyze wait chain** (Details) shows what a process waits for, which process holds that, and what that one waits for.
  If processes wait for each other's file locks, it says so: they stay stuck until one ends. Linux tells only root which
  lock or file a thread waits for, so the other side is named for file locks, child processes and debuggers, and for a pipe or
  socket only if the process has no other. Threads that wait for each other inside a program are not told apart. For
  other users' processes only file locks can be found.
- **Go to service** (Details) and **Go to details** (Services) lead from one to the other.
- **Open Services** starts SystemdGenie or SysD Manager, if one is installed.

Group, on Services, is the systemd slice a service runs in. Units that aren't loaded have none.

## Users

A user's row has commands of its own. Who is signed in comes from `loginctl`, every four seconds. ID, Session
and Client name are hidden until you choose them in the table's header.

- **Disconnect** locks your screen and shows the login screen; your programs keep running. Only your own
  desktop can be left this way, and only if the login screen supports it, as those of KDE do.
- **Switch user** locks your screen and brings a desktop to the front that somebody left open on this computer.
- **Sign off** always asks first. On KDE your own programs may ask you to save. On other desktops, and for
  other users, everything closes at once.
- **Send message** shows a notification on the user's desktop, or writes to their terminals if they have no desktop.
- **Manage user accounts** opens the page for accounts in System Settings, or in GNOME's settings.
- **Show full account name**, in the View menu, puts the full name in front of the account name.

Signing off another user or sending them a message needs a password. "Disconnected" means that all of a user's
sessions are in the background.

## One window

Opening the program again brings the open window forward. On Wayland only a launcher, such as the
application menu, can hand over the focus; from a terminal the window may just ask for attention.

## New versions

When it opens, the program asks GitHub once, with `curl`, for the latest release, and sends nothing about you or the
computer. If there is a newer one, a dialog shows what changed. "Update" downloads it, compares its SHA-256 with the
one GitHub gives, and installs it: an AppImage or the program from the archive is replaced, a deb or rpm goes to
`apt-get`, `dnf` or `zypper` through `pkexec`, which asks for the password. "Later" closes the dialog; the new number
stays beside yours at the bottom right, and a click there opens it again. Nothing is installed without asking.

A copy you built yourself, or one in a folder where you can't write, opens the download page instead. Without a
connection only your version is shown; click it to read what is new in it.

## Run new task

`Browse…` picks a program, and the arrow in the field lists the last 15 commands, kept in
`~/.config/task-manager/history.json`. "Run with administrator rights" asks for the password through
`pkexec`. Such a task runs as root and keeps running when Task Manager closes. Some programs with a
window refuse to run as root.

## Admin rights

"Start with admin rights" in Settings asks for the password when the program opens. It then runs
a second copy of itself through `pkexec` (`admin.rs`) that reads every process's disk, network and
GPU use and the files and sockets it has open. That copy only answers with figures; it accepts no commands and stops with the window.
Ending another user's process still asks for the password.

`pkexec` runs whatever file is at this program's path. If you install it for good, put it where only
root can write, such as `/usr/local/bin`.

## Efficiency mode

Gives a task the lowest priority (nice 19), so it runs when nothing else needs the processor.
Returning to normal priority needs a password for other users' processes, and for your own unless the
system's limits allow it (`ulimit -e` of 20 or more). The program tells you when it will.
It asks before turning on; "Ask before Efficiency mode" in Settings stops that, except for system tasks.

## Realtime priority

"Set priority" on Details also offers Realtime. Such a process runs before all usual ones, so one that never
rests can make the computer stop responding; it always asks first. It uses the lowest realtime level of
Linux (`SCHED_RR` 1), so sound and the kernel's own work still come before it. Threads and programs that the
process starts afterwards run normally. Any other priority ends it. Most systems ask for a password.

## Fonts

`fonts/` holds Instrument Sans, Red Hat Display and Red Hat Mono, built into the program under the
SIL Open Font License. The licence texts are next to them. The letters ə and Ə were added to all of them by
`tools/fonts/schwa.py`, made from the letter e of the same font.

## Tests

    cargo test             # logic, and the window with fixed data
    tools/check/all.sh     # also clippy and the real program in an invisible desktop

The second needs KWin, Xwayland, ImageMagick, Python with PyQt6, `busctl` and `xprop`; it saves photos in `target/check/shots`.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md), also for the libraries needed to build.

## License

[MIT](LICENSE). The fonts in `fonts/` have their own license, the SIL Open Font License (`fonts/*-OFL.txt`).
