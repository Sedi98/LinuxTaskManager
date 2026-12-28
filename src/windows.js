// Runs inside KWin, which alone knows all windows. `windows.rs` fills in the first line.
const service = "@SERVICE@", me = "@NAME@", pid = @PID@;
let onTop = @TOP@, hides = @HIDE@;
// The title of the main window in every language, as this can change while it is open.
const titles = @TITLES@;

function tell(method, ...rest) {
    callDBus(service, "/Windows", "org.taskmanager.Windows", method, ...rest);
}

function usual(w) {
    return w.managed && !w.deleted && (w.normalWindow || w.dialog);
}

function report() {
    const list = [];
    // The one in front comes first.
    for (const w of workspace.stackingOrder) {
        if (usual(w) && !w.skipTaskbar && !w.transient) {
            list.unshift({
                id: String(w.internalId),
                pid: w.pid,
                title: w.captionNormal,
                minimized: w.minimized,
                maximized: w.maximizeMode === 3,
                hung: w.unresponsive,
                can_minimize: w.minimizable,
                can_maximize: w.maximizable,
            });
        }
    }
    // Away when nothing but minimized windows is left of this program, the small one of Performance included.
    // Not from `list`, which lacks a window that is hidden behind the tray icon.
    const mine = workspace.stackingOrder.filter(w => w.pid === pid && usual(w) && w.normalWindow);
    tell("Report", JSON.stringify(list), mine.length > 0 && mine.every(w => w.minimized));
}

// Titles can change many times a second.
const wait = new QTimer();
wait.singleShot = true;
wait.interval = 250;
wait.timeout.connect(report);
function changed() {
    if (!wait.active) wait.start();
}

function raise(w) {
    // The password dialog would open behind a window that is always in front.
    const password = /polkit/i.test(w.resourceClass + " " + w.desktopFileName);
    if (usual(w) && (w.pid === pid || password)) w.keepAbove = onTop;
}

// The small window of Performance stays in the taskbar, as nothing else brings it back.
function isMain(w) {
    return w.pid === pid && usual(w) && titles.includes(w.captionNormal);
}

// A minimized window that only the tray icon shows.
function tuck(w) {
    if (isMain(w)) w.skipTaskbar = w.skipPager = w.skipSwitcher = hides && w.minimized;
}

function watch(w) {
    w.minimizedChanged.connect(() => { if (hides) tuck(w); });
    for (const s of [w.captionNormalChanged, w.minimizedChanged, w.maximizedChanged, w.unresponsiveChanged, w.skipTaskbarChanged]) {
        s.connect(changed);
    }
}

function obey(command) {
    const [verb, id] = command.split(" ");
    if (verb === "top") {
        onTop = id === "true";
        workspace.stackingOrder.forEach(raise);
        return;
    }
    if (verb === "hide") {
        hides = id === "true";
        workspace.stackingOrder.forEach(tuck);
        return;
    }
    const w = workspace.stackingOrder.find(w => verb === "show" ? isMain(w) : String(w.internalId) === id);
    if (!w) return;
    if (verb === "minimize") {
        w.minimized = true;
    } else if (verb === "maximize") {
        w.minimized = false;
        w.setMaximize(true, true);
        workspace.activeWindow = w;
    } else if (verb === "switch" || verb === "show") {
        w.minimized = false;
        workspace.activeWindow = w;
    }
}

// The answer comes when there is something to do. Without one this stops, and `windows.rs` starts it again.
function next() {
    tell("Next", command => {
        try { obey(command); } catch (e) { print(e); }
        next();
    });
}

// Nobody else removes this script when Task Manager was killed.
const life = new QTimer();
life.interval = 15000;
life.timeout.connect(() => {
    callDBus("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "NameHasOwner", service, alive => {
        if (!alive) callDBus("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", "unloadScript", me);
    });
});
life.start();

workspace.stackingOrder.forEach(watch);
if (onTop) workspace.stackingOrder.forEach(raise);
workspace.windowAdded.connect(w => { watch(w); if (onTop) raise(w); changed(); });
workspace.windowRemoved.connect(changed);
workspace.windowActivated.connect(changed);
report();
next();
